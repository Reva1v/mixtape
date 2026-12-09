//! Audio instead of clips (spec 008): the map from a clip to the audio version it plays as, the
//! resolver that follows it, the rule that picks an audio version, and the background checker
//! that asks YouTube Music.
//!
//! The track row stays the library item; only the video id streamed and downloaded changes. The
//! database holds the truth (`library::audio_source`); [`AudioMap`] is its in-memory copy for the
//! resolver, so nothing on the play path reads the database for it.

use crate::sources;
use mixtape_artwork::CoverStore;
use mixtape_core::TrackId;
use mixtape_library::audio_source::{self as lib, Candidate, Followup, SourceChange};
use mixtape_library::twins::{self, PAIR_TOLERANCE_MS, SEARCH_TOLERANCE_MS, SongKey};
use mixtape_library::{Db, repo};
use mixtape_yt::YtError;
use mixtape_yt::api::{VideoKind, YtTrack};
use mixtape_yt::innertube::InnerTube;
use mixtape_yt::limits::{Outcome, Pacer, PacerConfig};
use mixtape_yt::radio::SeedVersions;
use mixtape_yt::resolver::{BatchFuture, Resolve, ResolveFuture, ResolvedStream};
use mixtape_yt::search::SearchKind;
use std::collections::{HashMap, HashSet, VecDeque};
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, RwLock};

/// Candidates one sweep looks at, at most (FR-008).
pub const SWEEP_LIMIT: usize = 100;

// ---------- the map and the resolver ----------

/// Track → the video id it streams and downloads as, only for tracks whose source is not
/// themselves. Cloning shares the map.
#[derive(Clone, Default)]
pub struct AudioMap(Arc<RwLock<HashMap<TrackId, TrackId>>>);

impl AudioMap {
    /// The map as the database has it now.
    pub fn load(db: &Db) -> mixtape_library::Result<Self> {
        let map = Self::default();
        map.reload(db)?;
        Ok(map)
    }

    /// Replaces the map with the database's.
    pub fn reload(&self, db: &Db) -> mixtape_library::Result<()> {
        let fresh = db.read(lib::sources)?;
        *self.0.write().unwrap_or_else(|e| e.into_inner()) = fresh;
        Ok(())
    }

    /// The source of `id` when it is not `id` itself.
    pub fn get(&self, id: &TrackId) -> Option<TrackId> {
        self.0
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .get(id)
            .cloned()
    }

    /// The video id `id` streams as: its audio version, else `id`.
    pub fn source(&self, id: &TrackId) -> TrackId {
        self.get(id).unwrap_or_else(|| id.clone())
    }

    /// Points `id` at `source`; a source equal to `id` removes the entry.
    pub fn set(&self, id: &TrackId, source: &TrackId) {
        let mut map = self.0.write().unwrap_or_else(|e| e.into_inner());
        if source == id {
            map.remove(id);
        } else {
            map.insert(id.clone(), source.clone());
        }
    }

    pub fn len(&self) -> usize {
        self.0.read().unwrap_or_else(|e| e.into_inner()).len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// A [`Resolve`] that swaps a clip's id for its audio version's before asking the inner
/// resolver (the chain of direct clients and yt-dlp). Streaming and downloads get this one, so
/// nothing else on the URL path knows about audio versions. Ids without an entry (and clips the
/// user switched back to) pass through.
pub struct MappedResolver<R: ?Sized> {
    inner: Arc<R>,
    map: AudioMap,
}

impl<R: ?Sized> MappedResolver<R> {
    pub fn new(inner: Arc<R>, map: AudioMap) -> Self {
        Self { inner, map }
    }

    pub fn map(&self) -> &AudioMap {
        &self.map
    }
}

impl<R: Resolve + ?Sized> Resolve for MappedResolver<R> {
    fn resolve_one<'a>(&'a self, id: &'a TrackId) -> ResolveFuture<'a> {
        Box::pin(async move {
            let source = self.map.source(id);
            self.inner.resolve_one(&source).await
        })
    }

    fn invalidate(&self, id: &TrackId) {
        self.inner.invalidate(&self.map.source(id));
    }

    fn cached(&self, id: &TrackId) -> Option<ResolvedStream> {
        self.inner.cached(&self.map.source(id))
    }

    fn resolve_batch<'a>(&'a self, ids: &'a [TrackId]) -> BatchFuture<'a> {
        Box::pin(async move {
            // Original ids by the source they were swapped for, in request order; a source
            // asked for twice (a clip and its audio version) is resolved once.
            let mut asked: HashMap<TrackId, VecDeque<TrackId>> = HashMap::new();
            let mut sources = Vec::with_capacity(ids.len());
            for id in ids {
                let source = self.map.source(id);
                let originals = asked.entry(source.clone()).or_default();
                if originals.is_empty() {
                    sources.push(source);
                }
                originals.push_back(id.clone());
            }
            let results = self.inner.resolve_batch(&sources).await;
            results
                .into_iter()
                .map(|(source, r)| {
                    let original = asked.get_mut(&source).and_then(VecDeque::pop_front);
                    (original.unwrap_or(source), r)
                })
                .collect()
        })
    }
}

// ---------- the rule ----------

/// What the lookups say about a clip.
#[derive(Debug, Clone, PartialEq)]
pub enum Decision {
    /// The track is a song itself.
    IsAudio,
    /// Play this audio version instead.
    Found(YtTrack),
    /// No audio version of the same song.
    NotFound,
    /// The queue panel had no pairing: search songs and decide again with the hits.
    NeedSearch,
}

fn key_of(t: &YtTrack) -> SongKey {
    SongKey {
        title: t.title.clone(),
        first_artist: t
            .artists
            .first()
            .map(|a| a.name.clone())
            .unwrap_or_default(),
        duration_ms: t.duration_ms,
    }
}

fn clip_key(c: &Candidate) -> SongKey {
    SongKey {
        title: c.title.clone(),
        first_artist: c.first_artist.clone(),
        duration_ms: c.duration_ms,
    }
}

/// Pure decision. `seed` is what the queue panel said about the clip; `songs` the first page of
/// a songs search (`None`: not searched yet). A paired audio version is accepted when it is the
/// same song within [`PAIR_TOLERANCE_MS`]; a pairing the rule rejects falls back to the search
/// like no pairing. A search hit must be an audio upload of the same song within
/// [`SEARCH_TOLERANCE_MS`]; the closest length wins. The clip's own id among the hits as a song
/// means the clip is a song itself.
pub fn decide(clip: &Candidate, seed: &SeedVersions, songs: Option<&[YtTrack]>) -> Decision {
    if seed.seed_kind == VideoKind::Audio {
        return Decision::IsAudio;
    }
    let wanted = clip_key(clip);
    if let Some(paired) = &seed.audio
        && paired.id != clip.id
        && twins::same_song(&wanted, &key_of(paired), PAIR_TOLERANCE_MS)
    {
        return Decision::Found(paired.clone());
    }
    let Some(songs) = songs else {
        return Decision::NeedSearch;
    };
    if songs
        .iter()
        .any(|s| s.id == clip.id && s.kind == VideoKind::Audio)
    {
        return Decision::IsAudio;
    }
    songs
        .iter()
        .filter(|s| s.kind == VideoKind::Audio && s.id != clip.id)
        .filter(|s| twins::same_song(&wanted, &key_of(s), SEARCH_TOLERANCE_MS))
        .min_by_key(|s| s.duration_ms.abs_diff(clip.duration_ms))
        .map_or(Decision::NotFound, |s| Decision::Found(s.clone()))
}

/// The songs search for a clip: its first artist and the title without video marks.
pub fn search_query(clip: &Candidate) -> String {
    let title = twins::clean_title(&clip.title);
    if clip.first_artist.is_empty() {
        title
    } else {
        format!("{} {title}", clip.first_artist)
    }
}

// ---------- asking YouTube ----------

/// What the check asks YouTube Music; the real client and the test fakes implement it.
pub trait Lookup: Send + Sync {
    /// The kind of `id` and its paired audio version (one `next` call). An error means «could
    /// not tell», never «no pairing».
    fn seed_versions(
        &self,
        id: &TrackId,
    ) -> impl Future<Output = Result<SeedVersions, YtError>> + Send;
    /// The first page of a songs search.
    fn search_songs(
        &self,
        query: &str,
    ) -> impl Future<Output = Result<Vec<YtTrack>, YtError>> + Send;
}

impl Lookup for InnerTube {
    async fn seed_versions(&self, id: &TrackId) -> Result<SeedVersions, YtError> {
        InnerTube::seed_versions(self, id).await
    }

    async fn search_songs(&self, query: &str) -> Result<Vec<YtTrack>, YtError> {
        Ok(self.search(query, SearchKind::Tracks).await?.tracks)
    }
}

/// A clip that now plays as its audio version.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Applied {
    pub clip: TrackId,
    pub change: SourceChange,
    /// What to do about the old file: a cache file to delete, a replacement download queued.
    pub followup: Followup,
}

/// How a check ended (the answers it wrote).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Checked {
    IsAudio,
    NotFound,
    Found(Applied),
}

fn lib_err(e: mixtape_library::Error) -> YtError {
    crate::catalog::lib_err(e)
}

/// Asks YouTube about one clip and writes the answer. A network error, a rate limit or a clip
/// with no queue panel (`Unavailable`) is returned and nothing is written, so the clip stays a
/// candidate.
pub async fn check<L: Lookup>(
    lookup: &L,
    db: &Db,
    covers: &CoverStore,
    map: &AudioMap,
    clip: &Candidate,
) -> Result<Checked, YtError> {
    let seed = lookup.seed_versions(&clip.id).await?;
    let mut decision = decide(clip, &seed, None);
    if decision == Decision::NeedSearch {
        let songs = lookup.search_songs(&search_query(clip)).await?;
        decision = decide(clip, &seed, Some(&songs));
    }
    let now = repo::now_ms();
    match decision {
        Decision::IsAudio => {
            let id = clip.id.clone();
            db.write(move |t| lib::set_is_audio(t, &id, now))
                .map_err(lib_err)?;
            Ok(Checked::IsAudio)
        }
        Decision::NotFound | Decision::NeedSearch => {
            let id = clip.id.clone();
            db.write(move |t| lib::set_not_found(t, &id, now))
                .map_err(lib_err)?;
            Ok(Checked::NotFound)
        }
        Decision::Found(audio) => {
            let audio_id = audio.id.clone();
            // The audio version needs a row of its own before the clip can point at it.
            sources::store_tracks_now(db, covers, vec![audio]).map_err(lib_err)?;
            let clip_id = clip.id.clone();
            let (change, followup) = db
                .write(move |t| {
                    let change = lib::set_found(t, &clip_id, &audio_id)?;
                    let followup = lib::apply_source_change(t, &clip_id)?;
                    Ok((change, followup))
                })
                .map_err(lib_err)?;
            map.set(&clip.id, &change.to);
            Ok(Checked::Found(Applied {
                clip: clip.id.clone(),
                change,
                followup,
            }))
        }
    }
}

// ---------- the background checker ----------

/// What one [`Checker::sweep`] did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SweepReport {
    /// Clips that got an answer.
    pub checked: usize,
    pub found: usize,
    pub is_audio: usize,
    /// Another sweep was running: this one did nothing.
    pub busy: bool,
    /// YouTube limited requests, or the network or the account failed: the run stopped early.
    pub stopped: bool,
}

type OnChange = Arc<dyn Fn(&Applied) + Send + Sync>;

/// Runs the checks one at a time with their own pacing (1–3 s between them, backoff on a rate
/// limit), at most [`SWEEP_LIMIT`] per sweep and one sweep at a time.
pub struct Checker<L> {
    lookup: Arc<L>,
    db: Db,
    covers: CoverStore,
    map: AudioMap,
    pacer: Pacer,
    sweeping: AtomicBool,
    /// Clips YouTube could not tell about in this session (no queue panel): not asked again
    /// until the next start, or they would crowd the sweep.
    skipped: Mutex<HashSet<TrackId>>,
    on_change: OnceLock<OnChange>,
}

/// Clears the «sweeping» flag when the sweep ends, however it ends.
struct SweepGuard<'a>(&'a AtomicBool);

impl Drop for SweepGuard<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

impl<L: Lookup> Checker<L> {
    pub fn new(lookup: Arc<L>, db: Db, covers: CoverStore, map: AudioMap) -> Self {
        let pacer = Pacer::with_config(PacerConfig {
            max_parallel: 1,
            ..PacerConfig::default()
        });
        Self {
            lookup,
            db,
            covers,
            map,
            pacer,
            sweeping: AtomicBool::new(false),
            skipped: Mutex::new(HashSet::new()),
            on_change: OnceLock::new(),
        }
    }

    /// Time left in the checker's rate-limit backoff.
    pub fn backoff_remaining(&self) -> Option<std::time::Duration> {
        self.pacer.backoff_remaining()
    }

    /// Told after every clip that switched to an audio version (set once, by the app: it deletes
    /// the old cache file, wakes the downloader and tells the UI).
    pub fn set_on_change(&self, f: impl Fn(&Applied) + Send + Sync + 'static) {
        let _ = self.on_change.set(Arc::new(f));
    }

    fn skipped(&self) -> std::sync::MutexGuard<'_, HashSet<TrackId>> {
        self.skipped.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// One paced check of `clip`, with the pacer told how it went.
    async fn run_one(&self, clip: &Candidate) -> Result<Checked, YtError> {
        let permit = self.pacer.acquire().await;
        let res = check(&*self.lookup, &self.db, &self.covers, &self.map, clip).await;
        self.pacer.report(match &res {
            Ok(_) => Outcome::Ok,
            Err(YtError::RateLimited) => Outcome::RateLimited,
            Err(_) => Outcome::OtherError,
        });
        drop(permit);
        match &res {
            Ok(Checked::Found(applied)) => {
                if let Some(f) = self.on_change.get() {
                    f(applied);
                }
            }
            Err(YtError::Unavailable(_) | YtError::Parse(_) | YtError::Tool(_)) => {
                self.skipped().insert(clip.id.clone());
            }
            _ => {}
        }
        res
    }

    /// Checks up to `limit` candidates (queued downloads first, then likes), one after another.
    /// A rate limit, a network or sign-in error ends the run: the next trigger resumes.
    pub async fn sweep(&self, limit: usize) -> SweepReport {
        let mut report = SweepReport::default();
        if self.sweeping.swap(true, Ordering::SeqCst) {
            report.busy = true;
            return report;
        }
        let _guard = SweepGuard(&self.sweeping);
        let now = repo::now_ms();
        let skipped = self.skipped().clone();
        let extra = skipped.len();
        let Ok(candidates) = self
            .db
            .read(move |c| lib::candidates(c, now, limit + extra))
        else {
            return report;
        };
        for clip in candidates
            .into_iter()
            .filter(|c| !skipped.contains(&c.id))
            .take(limit)
        {
            // The downloader or the user may have settled it while the sweep waited.
            let id = clip.id.clone();
            if !matches!(
                self.db
                    .read(move |c| lib::needs_check(c, &id, repo::now_ms())),
                Ok(true)
            ) {
                continue;
            }
            match self.run_one(&clip).await {
                Ok(checked) => {
                    report.checked += 1;
                    match checked {
                        Checked::Found(_) => report.found += 1,
                        Checked::IsAudio => report.is_audio += 1,
                        Checked::NotFound => {}
                    }
                }
                Err(YtError::RateLimited | YtError::Network(_) | YtError::Auth) => {
                    report.stopped = true;
                    break;
                }
                Err(e) => tracing::debug!(id = %clip.id, error = %e, "audio check skipped"),
            }
        }
        if report.checked > 0 {
            tracing::info!(?report, "audio version sweep done");
        }
        report
    }

    /// The downloader's check of the track it is about to fetch: nothing when the track needs
    /// none. Waits for its turn behind a running sweep; errors are only logged.
    pub async fn check_now(&self, id: &TrackId) -> Option<Checked> {
        // During a rate-limit backoff the download goes on with the clip: a sweep fixes it later.
        if self.skipped().contains(id) || self.pacer.backoff_remaining().is_some() {
            return None;
        }
        let clip = {
            let id = id.clone();
            self.db
                .read(move |c| {
                    let now = repo::now_ms();
                    if !lib::needs_check(c, &id, now)? {
                        return Ok(None);
                    }
                    Ok(repo::track(c, &id)?.map(|t| Candidate {
                        id: t.id.clone(),
                        first_artist: t
                            .artists
                            .first()
                            .map(|a| a.name.clone())
                            .unwrap_or_default(),
                        title: t.title,
                        duration_ms: t.duration_ms,
                    }))
                })
                .ok()
                .flatten()?
        };
        match self.run_one(&clip).await {
            Ok(checked) => Some(checked),
            Err(e) => {
                tracing::debug!(%id, error = %e, "inline audio check failed");
                None
            }
        }
    }
}

/// What the downloader calls before it resolves a job's track.
pub trait InlineCheck: Send + Sync {
    fn check_now<'a>(&'a self, id: &'a TrackId) -> Pin<Box<dyn Future<Output = ()> + Send + 'a>>;
}

impl<L: Lookup + 'static> InlineCheck for Checker<L> {
    fn check_now<'a>(&'a self, id: &'a TrackId) -> Pin<Box<dyn Future<Output = ()> + Send + 'a>> {
        Box::pin(async move {
            Checker::check_now(self, id).await;
        })
    }
}

#[cfg(test)]
#[path = "audio_source_tests.rs"]
mod tests;
