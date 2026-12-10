//! The one radio path (specs 011 and 013): a mix over `1..=MAX_SEEDS` seeds.
//!
//! YouTube Music has a radio for one track only, so a mix from several tracks is built here: one
//! radio per seed, blended round-robin, with the seeds, their audio versions and same-song twins
//! kept out. This file holds the pure parts (`spread`, `interleave`, [`Avoid`]), seed preparation
//! and [`page_of`], the single converter from a YouTube radio page into the player's [`MixPage`].
//! The PC session and the phone both call it, so a mix behaves the same on both.

use crate::sources;
use mixtape_artwork::CoverStore;
use mixtape_core::{AppError, Track, TrackId};
use mixtape_library::likes::is_youtube_track;
use mixtape_library::twins::{PAIR_TOLERANCE_MS, SongKey, same_song};
use mixtape_library::{Db, repo};
use mixtape_player::{Cursor, CursorUpdate, Feed, MixChip, MixPage, MorePage, MoreRequest};
use mixtape_yt::YtError;
use mixtape_yt::api::YtTrack;
use mixtape_yt::innertube::InnerTube;
use mixtape_yt::radio::RadioPage;
use mixtape_core::tr;
use serde::Serialize;
use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::pin::Pin;
use std::task::Poll;
use ts_rs::TS;

/// Most seeds one mix is built from. Each seed costs a `next` call to start and one per top-up,
/// and past five a seed's share of the blend is too thin to hear (011 plan D1).
pub const MAX_SEEDS: usize = 5;

/// Radio requests running at once: enough to start five seeds in about three round trips
/// without bursting at YouTube.
pub const IN_FLIGHT: usize = 2;

// ---------- the source of radios ----------

/// What the blend asks YouTube Music; [`InnerTube`] answers it, tests fake it.
///
/// The futures are `Send` (written out, not `async fn`) because the shells spawn the fetch on
/// the async runtime (011 plan D12).
pub trait RadioSource {
    /// First page of the radio of `seed`.
    fn radio(&self, seed: &TrackId)
    -> impl Future<Output = Result<RadioPage, YtError>> + Send;

    /// The page after `continuation` of a running radio.
    fn radio_more(
        &self,
        playlist_id: &str,
        continuation: &str,
    ) -> impl Future<Output = Result<RadioPage, YtError>> + Send;
}

impl RadioSource for InnerTube {
    async fn radio(&self, seed: &TrackId) -> Result<RadioPage, YtError> {
        InnerTube::radio(self, seed).await
    }

    async fn radio_more(
        &self,
        playlist_id: &str,
        continuation: &str,
    ) -> Result<RadioPage, YtError> {
        InnerTube::radio_more(self, playlist_id, continuation).await
    }
}

// ---------- pure parts ----------

/// `k` items spread evenly over `items`, in order, the first and the last always among them:
/// index `round(i * (n - 1) / (k - 1))`. At most `k` items already fit, so they all stay; `k == 1`
/// keeps the first (the formula would divide by zero, and the first is the one the owner listed
/// first); `k == 0` keeps nothing.
///
/// With `n > k` the step between indices is above 1, so rounding never lands two picks on the
/// same index.
pub fn spread<T: Clone>(items: &[T], k: usize) -> Vec<T> {
    let n = items.len();
    if k == 0 {
        return Vec::new();
    }
    if n <= k {
        return items.to_vec();
    }
    if k == 1 {
        return vec![items[0].clone()];
    }
    // Integer `round(i * (n - 1) / (k - 1))`, halves up.
    let (num, den) = (n - 1, k - 1);
    (0..k)
        .map(|i| items[(2 * i * num + den) / (2 * den)].clone())
        .collect()
}

/// Round-robin over the feeds: turn `t` takes item `t` of every feed, in feed order, skipping a
/// feed that has run out. No weights: every seed gets the same share while it lasts (011 plan D4).
pub fn interleave<T>(feeds: Vec<Vec<T>>) -> Vec<T> {
    let mut feeds: Vec<_> = feeds.into_iter().map(Vec::into_iter).collect();
    let mut out = Vec::new();
    loop {
        let before = out.len();
        for feed in &mut feeds {
            out.extend(feed.next());
        }
        if out.len() == before {
            return out;
        }
    }
}

/// The comparison key of a catalog track for the same-song rule.
pub fn key_of_yt(t: &YtTrack) -> SongKey {
    SongKey {
        title: t.title.clone(),
        first_artist: t.artists.first().map(|a| a.name.clone()).unwrap_or_default(),
        duration_ms: t.duration_ms,
    }
}

/// The comparison key of a library track.
pub fn key_of_track(t: &Track) -> SongKey {
    SongKey {
        title: t.title.clone(),
        first_artist: t.artists.first().map(|a| a.name.clone()).unwrap_or_default(),
        duration_ms: t.duration_ms,
    }
}

/// What a blend must not contain: the seeds, what is already queued, and everything the same
/// song as one of them. Pre-load it with [`add`](Self::add) / [`add_sourced`](Self::add_sourced);
/// [`admit`](Self::admit) then filters a candidate list and remembers what it let through, so the
/// first occurrence of a song wins and later ones (another radio, a twin) drop (011 plan D5).
///
/// A candidate is refused when (a) its id, (b) the video it streams as (`source_of`), or (c) its
/// [`SongKey`] is the same song as something in the set, by the library's `same_song` rule at
/// `PAIR_TOLERANCE_MS`.
#[derive(Debug, Clone, Default)]
pub struct Avoid {
    ids: HashSet<TrackId>,
    keys: Vec<SongKey>,
}

impl Avoid {
    /// Adds an id and, when known, its song key. Leave the key out for something that must match
    /// by id only (a local import: its twin on YouTube is a different, playable file).
    pub fn add(&mut self, id: TrackId, key: Option<SongKey>) {
        self.ids.insert(id);
        self.keys.extend(key);
    }

    /// [`add`](Self::add) plus the video `id` streams as, so a clip also blocks its audio version
    /// by id even when the title or length differ too much for the twin rule.
    pub fn add_sourced(
        &mut self,
        id: TrackId,
        key: Option<SongKey>,
        source_of: &dyn Fn(&TrackId) -> TrackId,
    ) {
        self.ids.insert(source_of(&id));
        self.add(id, key);
    }

    /// Whether something already in the set is `id`, its source, or the same song as `key`.
    pub fn contains(
        &self,
        id: &TrackId,
        key: Option<&SongKey>,
        source_of: &dyn Fn(&TrackId) -> TrackId,
    ) -> bool {
        self.ids.contains(id)
            || self.ids.contains(&source_of(id))
            || key.is_some_and(|cand| {
                // `same_song` reads «clip → candidate» and is not symmetric (the clip's title is
                // the one that may carry a «by Artist -» prefix), so ask both ways.
                self.keys.iter().any(|have| {
                    same_song(have, cand, PAIR_TOLERANCE_MS)
                        || same_song(cand, have, PAIR_TOLERANCE_MS)
                })
            })
    }

    /// `true` when `t` is new; it is then remembered so a later duplicate is refused.
    pub fn admit(&mut self, t: &YtTrack, source_of: &dyn Fn(&TrackId) -> TrackId) -> bool {
        let key = key_of_yt(t);
        if self.contains(&t.id, Some(&key), source_of) {
            return false;
        }
        self.add_sourced(t.id.clone(), Some(key), source_of);
        true
    }
}

// ---------- seeds ----------

/// The library rows of `ids` by id.
fn known_tracks(db: &Db, ids: &[TrackId]) -> mixtape_library::Result<HashMap<TrackId, Track>> {
    Ok(db
        .read(|c| repo::tracks_by_ids(c, ids))?
        .into_iter()
        .map(|t| (t.id.clone(), t))
        .collect())
}

/// The same-song key of a library track, for a YouTube id the library knows. A local import gets
/// none: its namesake on YouTube is a different, playable file, so it matches by id only; an
/// unknown track has no metadata to compare.
fn library_key(known: &HashMap<TrackId, Track>, id: &TrackId) -> Option<SongKey> {
    is_youtube_track(id)
        .then(|| known.get(id).map(key_of_track))
        .flatten()
}

/// What a mix started from `ids` must not repeat: each id, the video it streams as and its song key.
fn avoid_of(
    db: &Db,
    ids: &[TrackId],
    source_of: &dyn Fn(&TrackId) -> TrackId,
) -> mixtape_library::Result<Avoid> {
    let known = known_tracks(db, ids)?;
    let mut avoid = Avoid::default();
    for id in ids {
        avoid.add_sourced(id.clone(), library_key(&known, id), source_of);
    }
    Ok(avoid)
}

/// A selection turned into what a mix starts from.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Seeds {
    /// YouTube tracks that get a radio, at most `MAX_SEEDS`, in list order.
    pub picked: Vec<TrackId>,
    /// What the player queues at once, in list order: `picked` plus every non-YouTube track
    /// (those play but seed no radio). Seeds `spread` away are not queued.
    pub queue_seeds: Vec<TrackId>,
    /// How many ids were passed in (the owner's own count, duplicates included).
    pub selected: usize,
    /// Non-YouTube tracks among the kept ones.
    pub local: usize,
    /// Ids dropped as the same id, source or song as an earlier one.
    pub duplicates: usize,
}

/// Dedupes a selection and picks the radio seeds. The first of any group of the same id, source
/// or song (the twin rule, with library metadata) stays. Non-YouTube ids are kept for the queue,
/// dedupe by id only and take no part in `spread`: they cannot seed a radio, so they must not
/// crowd out one that can. A track the library does not know keeps its id and dedupes by id
/// (and source) only.
pub fn prepare_seeds(
    db: &Db,
    ids: &[TrackId],
    source_of: &dyn Fn(&TrackId) -> TrackId,
) -> mixtape_library::Result<Seeds> {
    let known = known_tracks(db, ids)?;
    let mut avoid = Avoid::default();
    let mut kept: Vec<TrackId> = Vec::with_capacity(ids.len());
    for id in ids {
        let key = library_key(&known, id);
        if avoid.contains(id, key.as_ref(), source_of) {
            continue;
        }
        avoid.add_sourced(id.clone(), key, source_of);
        kept.push(id.clone());
    }
    let (youtube, other): (Vec<_>, Vec<_>) = kept.iter().cloned().partition(is_youtube_track);
    let picked = spread(&youtube, MAX_SEEDS);
    let queue_seeds = if picked.len() == youtube.len() {
        kept.clone()
    } else {
        let keep: HashSet<&TrackId> = picked.iter().chain(&other).collect();
        kept.iter().filter(|id| keep.contains(id)).cloned().collect()
    };
    Ok(Seeds {
        picked,
        queue_seeds,
        selected: ids.len(),
        local: other.len(),
        duplicates: ids.len() - kept.len(),
    })
}

// ---------- pages ----------

/// Stores the page's tracks (they stay `remote`) and turns it into the player's shape. The one
/// converter: home mixes, chip switches and the blend all come through here.
pub async fn page_of(
    http: &reqwest::Client,
    db: &Db,
    covers: &CoverStore,
    radio: RadioPage,
) -> Result<MixPage, AppError> {
    let tracks = sources::store_tracks(http, db, covers, radio.tracks).await?;
    Ok(MixPage {
        tracks,
        chips: radio
            .chips
            .into_iter()
            .map(|c| MixChip {
                id: c.id,
                title: c.title,
                playlist_id: c.playlist_id,
                params: c.params,
                selected: c.selected,
            })
            .collect(),
        continuation: radio.continuation,
        playlist_id: radio.playlist_id,
        more_feeds: Vec::new(),
    })
}

// ---------- starting and continuing a blend ----------

/// `prepare_seeds`' `source_of`, `Sync` so the futures below stay `Send` and a shell can spawn
/// them (011 plan D12). Any `Fn` closure over shared state coerces to it.
pub type SourceOf<'a> = &'a (dyn Fn(&TrackId) -> TrackId + Sync);

/// A mix built from the radios of its seeds, ready for `Player::start_blend`.
#[derive(Debug, Clone)]
pub struct Blend {
    /// Feed 0 in the old fields, feeds 1.. in `more_feeds`, chips only when one radio answered.
    pub page: MixPage,
    /// The seeds that got a radio, in feed order: `seeds[i]` is the seed of feed `i`. Use
    /// [`Blend::queue_order`] to turn the queued seeds into what `start_blend` takes.
    pub seeds: Vec<TrackId>,
    /// Seeds whose radio could not be had (unavailable, no queue panel, network, an empty
    /// page), in seed order; the toast says how many.
    pub failed: Vec<TrackId>,
}

impl Blend {
    /// The seeds in the order `Player::start_blend` expects: the first one is the seed of
    /// feed 0, because the player files the page's first radio under `seeds[0]` and names the
    /// mix (`QueueContext::Mix`, `MixSession::seed`) after it.
    ///
    /// Normally `queue_seeds` already starts with that seed and comes back unchanged. When the
    /// first seed has no radio (it failed, or it is a local file) the first seed that has one
    /// moves to the front and the rest keep their order, so the mix is never named after a
    /// seed whose radio it does not hold. Seeds without a radio stay in the queue.
    pub fn queue_order(&self, queue_seeds: &[TrackId]) -> Vec<TrackId> {
        let Some(lead) = self.seeds.first() else {
            return queue_seeds.to_vec();
        };
        if queue_seeds.first() == Some(lead) {
            return queue_seeds.to_vec();
        }
        std::iter::once(lead.clone())
            .chain(queue_seeds.iter().filter(|s| *s != lead).cloned())
            .collect()
    }
}

/// Why no blend came out of the radios.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BlendErrorKind {
    /// No seed got a radio (or there were no seeds).
    NoRadio,
    /// Every request failed for lack of a connection.
    Offline,
    /// At least one request was refused for the sign-in.
    Auth,
    /// The radios answered but the library could not take their tracks.
    Library,
}

/// Every radio failed; the shell keeps the seeds playing and tells the owner why.
#[derive(Debug)]
pub struct BlendError {
    pub kind: BlendErrorKind,
    /// The seeds that had no radio, in seed order.
    pub failed: Vec<TrackId>,
    /// The library error behind [`BlendErrorKind::Library`].
    pub cause: Option<AppError>,
}

impl std::fmt::Display for BlendError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match (&self.cause, self.kind) {
            (Some(cause), _) => write!(f, "{cause}"),
            (None, BlendErrorKind::Auth) => write!(f, "{}", YtError::Auth),
            (None, BlendErrorKind::Offline) => write!(
                f,
                "{}",
                tr(
                    "No connection to YouTube",
                    "Немає з'єднання з YouTube",
                    "нет соединения с YouTube"
                )
            ),
            (None, _) => write!(
                f,
                "{}",
                tr(
                    "YouTube Music didn't make a mix",
                    "YouTube Music не зібрав мікс",
                    "YouTube Music не собрал микс"
                )
            ),
        }
    }
}

impl std::error::Error for BlendError {}

impl From<mixtape_library::Error> for BlendError {
    fn from(e: mixtape_library::Error) -> Self {
        Self {
            kind: BlendErrorKind::Library,
            failed: Vec::new(),
            cause: Some(e.into()),
        }
    }
}

/// Runs `jobs` with at most `limit` in flight at once, starting the next as one finishes, and
/// returns the outputs in the order the jobs were given. No spawning, so the jobs may borrow.
///
/// The jobs come as a `Vec`, not an iterator: an iterator of closures that return the trait's
/// `impl Future + Send` held across the await trips rustc's higher-ranked `Send` check
/// («`FnOnce` is not general enough»), which would stop a shell from spawning `start` / `more`.
async fn bounded<F: Future>(limit: usize, jobs: Vec<F>) -> Vec<F::Output> {
    let mut waiting = jobs.into_iter().enumerate();
    let mut running: Vec<(usize, Pin<Box<F>>)> = Vec::new();
    let mut done: Vec<(usize, F::Output)> = Vec::new();
    std::future::poll_fn(|cx| {
        loop {
            while running.len() < limit.max(1) {
                match waiting.next() {
                    Some((i, job)) => running.push((i, Box::pin(job))),
                    None => break,
                }
            }
            if running.is_empty() {
                return Poll::Ready(());
            }
            let before = done.len();
            let mut k = 0;
            while k < running.len() {
                if let Poll::Ready(out) = running[k].1.as_mut().poll(cx) {
                    let (i, _) = running.swap_remove(k);
                    done.push((i, out));
                } else {
                    k += 1;
                }
            }
            if done.len() == before {
                return Poll::Pending;
            }
        }
    })
    .await;
    done.sort_by_key(|(i, _)| *i);
    done.into_iter().map(|(_, out)| out).collect()
}

/// The error of a seed that answered with nothing to play.
fn empty_radio() -> YtError {
    YtError::Unavailable(
        tr(
            "No mix for this track",
            "Мікс для цього треку недоступний",
            "микс для этого трека недоступен",
        )
        .into(),
    )
}

fn kind_of(errors: &[YtError]) -> BlendErrorKind {
    if errors.iter().any(|e| matches!(e, YtError::Auth)) {
        BlendErrorKind::Auth
    } else if !errors.is_empty() && errors.iter().all(|e| matches!(e, YtError::Network(_))) {
        BlendErrorKind::Offline
    } else {
        BlendErrorKind::NoRadio
    }
}

/// The mix of `seeds` (the first `MAX_SEEDS` after `spread`): their radios, blended.
///
/// Radios are fetched at most [`IN_FLIGHT`] at a time. A seed whose radio fails (or answers
/// with no tracks and no continuation) is collected in [`Blend::failed`]; the rest blend. The
/// seeds, their audio versions and same-song twins stay out of the blend. Needs no account
/// (the PC checks it before calling).
///
/// A radio that answers with tracks, or at least a continuation, is a feed even when
/// everything in it was already taken by an earlier radio: its continuation may still bring
/// new songs.
pub async fn start<S: RadioSource + Sync>(
    src: &S,
    http: &reqwest::Client,
    db: &Db,
    covers: &CoverStore,
    seeds: &[TrackId],
    source_of: SourceOf<'_>,
) -> Result<Blend, BlendError> {
    // `prepare_seeds` already dedupes a selection; a caller that did not must not pay for the same
    // radio twice.
    let mut seen = HashSet::new();
    let seeds: Vec<TrackId> = seeds.iter().filter(|s| seen.insert(*s)).cloned().collect();
    let seeds = spread(&seeds, MAX_SEEDS);
    let avoid = avoid_of(db, &seeds, source_of)?;
    blend_first(src, http, db, covers, &seeds, avoid, source_of).await
}

/// The part of [`start`] that does not care where the avoid set came from: the seeds'
/// first radio pages, blended against `avoid`. `after_queue` (013) is this with one seed and
/// an avoid set filled with the queue.
async fn blend_first<S: RadioSource + Sync>(
    src: &S,
    http: &reqwest::Client,
    db: &Db,
    covers: &CoverStore,
    seeds: &[TrackId],
    mut avoid: Avoid,
    source_of: SourceOf<'_>,
) -> Result<Blend, BlendError> {
    let jobs: Vec<_> = seeds.iter().map(|s| src.radio(s)).collect();
    let answers = bounded(IN_FLIGHT, jobs).await;
    let mut feeds: Vec<(TrackId, RadioPage)> = Vec::new();
    let mut failed = Vec::new();
    let mut errors = Vec::new();
    for (seed, answer) in seeds.iter().zip(answers) {
        match answer {
            Ok(page) if !page.tracks.is_empty() || page.continuation.is_some() => {
                feeds.push((seed.clone(), page));
            }
            Ok(_) => {
                failed.push(seed.clone());
                errors.push(empty_radio());
            }
            Err(e) => {
                failed.push(seed.clone());
                errors.push(e);
            }
        }
    }
    if feeds.is_empty() {
        return Err(BlendError {
            kind: kind_of(&errors),
            failed,
            cause: None,
        });
    }

    let lead_seeds: Vec<TrackId> = feeds.iter().map(|(s, _)| s.clone()).collect();
    // A blend has no chips (they filter one radio); a lone radio keeps its own.
    let chips = if feeds.len() == 1 {
        std::mem::take(&mut feeds[0].1.chips)
    } else {
        Vec::new()
    };
    let more_feeds: Vec<Feed> = feeds
        .iter()
        .skip(1)
        .map(|(seed, page)| Feed {
            seed: seed.clone(),
            playlist_id: page.playlist_id.clone(),
            continuation: page.continuation.clone(),
        })
        .collect();
    let continuation = feeds[0].1.continuation.clone();
    let playlist_id = feeds[0].1.playlist_id.clone();
    let tracks: Vec<YtTrack> = interleave(feeds.into_iter().map(|(_, p)| p.tracks).collect())
        .into_iter()
        .filter(|t| avoid.admit(t, source_of))
        .collect();

    let mut page = page_of(
        http,
        db,
        covers,
        RadioPage {
            tracks,
            chips,
            continuation,
            playlist_id,
        },
    )
    .await
    .map_err(|cause| BlendError {
        kind: BlendErrorKind::Library,
        failed: failed.clone(),
        cause: Some(cause),
    })?;
    page.more_feeds = more_feeds;
    Ok(Blend {
        page,
        seeds: lead_seeds,
        failed,
    })
}

/// The next page of every feed of a running mix, blended like the first.
///
/// All cursors are fetched at most [`IN_FLIGHT`] at a time. The tracks already in `queued`
/// (and their twins) stay out. Each answered feed gets an update, an ended one with no
/// continuation; a feed that failed gets none, so its cursor stays and the next low-water check
/// asks for it again. When every feed failed the first error comes back. The error is an
/// `AppError`, not a `YtError`, because storing the page can fail in the library too.
pub async fn more<S: RadioSource + Sync>(
    src: &S,
    http: &reqwest::Client,
    db: &Db,
    covers: &CoverStore,
    req: &MoreRequest,
    queued: &[TrackId],
    source_of: SourceOf<'_>,
) -> Result<MorePage, AppError> {
    if req.cursors.is_empty() {
        return Ok(MorePage::default());
    }
    let mut avoid = avoid_of(db, queued, source_of)?;
    let jobs: Vec<_> = req
        .cursors
        .iter()
        .map(|c| src.radio_more(&c.playlist_id, &c.continuation))
        .collect();
    let answers = bounded(IN_FLIGHT, jobs).await;
    let mut lists = Vec::new();
    let mut updates = Vec::new();
    let mut first_error = None;
    for (cursor, answer) in req.cursors.iter().zip(answers) {
        match answer {
            Ok(page) => {
                updates.push(CursorUpdate {
                    feed: cursor.feed,
                    playlist_id: page.playlist_id,
                    continuation: page.continuation,
                });
                lists.push(page.tracks);
            }
            Err(e) => {
                first_error.get_or_insert(e);
            }
        }
    }
    if updates.is_empty() {
        return Err(first_error.map_or_else(
            || {
                AppError::new(
                    mixtape_core::ErrorKind::YouTube,
                    tr(
                        "No answer from YouTube",
                        "Немає відповіді від YouTube",
                        "нет ответа от YouTube",
                    ),
                )
            },
            AppError::from,
        ));
    }
    let fresh: Vec<YtTrack> = interleave(lists)
        .into_iter()
        .filter(|t| avoid.admit(t, source_of))
        .collect();
    let tracks = if fresh.is_empty() {
        Vec::new()
    } else {
        sources::store_tracks(http, db, covers, fresh).await?
    };
    Ok(MorePage { tracks, updates })
}

/// Extra pages `after_queue` reads when a page is left empty by the dedupe (spec 013 FR-002): the
/// radio of an album's last track often opens with the album itself, so a second look usually
/// finds new songs, and a third is the most a quiet end of an album is worth.
pub const MAX_EMPTY_PAGES: usize = 2;

/// The radio that follows a finished queue (spec 013): one seed, normally the queue's last track,
/// with everything in `queued` (and the seed itself) kept out: ids, the audio version of a clip,
/// and the same song under another id. `queued` is every track the player holds, so no album
/// track comes back.
///
/// When the first page is left empty by that, up to [`MAX_EMPTY_PAGES`] continuation pages are
/// read, so at most `1 + MAX_EMPTY_PAGES` requests go out. Nothing new in any of them is
/// [`BlendErrorKind::NoRadio`], and the queue then ends as it would have. A failure on a later
/// page is mapped like one on the first: no connection is `Offline` (the shell retries when the
/// network is back), a refused sign-in is `Auth`. The chips and the cursor are the last page's
/// (a continuation page brings no chips, so the first page's stay).
pub async fn after_queue<S: RadioSource + Sync>(
    src: &S,
    http: &reqwest::Client,
    db: &Db,
    covers: &CoverStore,
    seed: &TrackId,
    queued: &[TrackId],
    source_of: SourceOf<'_>,
) -> Result<MixPage, BlendError> {
    let mut held = queued.to_vec();
    if !held.contains(seed) {
        held.push(seed.clone());
    }
    let avoid = avoid_of(db, &held, source_of)?;
    let mut page = blend_first(
        src,
        http,
        db,
        covers,
        std::slice::from_ref(seed),
        avoid,
        source_of,
    )
    .await?
    .page;
    for _ in 0..MAX_EMPTY_PAGES {
        if !page.tracks.is_empty() {
            break;
        }
        let (Some(playlist_id), Some(continuation)) =
            (page.playlist_id.clone(), page.continuation.clone())
        else {
            break;
        };
        let req = MoreRequest {
            generation: 0,
            cursors: vec![Cursor {
                feed: 0,
                playlist_id,
                continuation,
            }],
        };
        let next = more(src, http, db, covers, &req, &held, source_of)
            .await
            .map_err(|e| BlendError {
                kind: match e.kind {
                    mixtape_core::ErrorKind::Network => BlendErrorKind::Offline,
                    mixtape_core::ErrorKind::Auth => BlendErrorKind::Auth,
                    mixtape_core::ErrorKind::YouTube => BlendErrorKind::NoRadio,
                    _ => BlendErrorKind::Library,
                },
                failed: vec![seed.clone()],
                cause: Some(e),
            })?;
        page.tracks = next.tracks;
        // The feed ended (no update, or an update without a continuation): nothing more to read.
        page.continuation = None;
        for u in next.updates {
            page.continuation = u.continuation;
            if u.playlist_id.is_some() {
                page.playlist_id = u.playlist_id;
            }
        }
    }
    if page.tracks.is_empty() {
        return Err(BlendError {
            kind: BlendErrorKind::NoRadio,
            failed: vec![seed.clone()],
            cause: None,
        });
    }
    Ok(page)
}

// ---------- what the shell tells the owner ----------

/// How a mix start went, for the toast. The PC command returns it as is, and the phone's shell
/// builds the same one through [`report`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct MixStartReport {
    /// YouTube seeds the mix was made from (after dedupe and `spread`).
    pub seeds: u32,
    /// How many tracks the owner selected (duplicates and spread-away ones included).
    pub selected: u32,
    /// Seeds that got no radio.
    pub failed: u32,
    /// Nothing selected could seed a radio: every kept track is a local file.
    pub local_only: bool,
    pub outcome: Outcome,
    /// Why only the seeds play; absent for a blend.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub reason: Option<SeedsOnlyReason>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum Outcome {
    /// The blend replaced the seeds' queue.
    Blend,
    /// Only the seeds play.
    SeedsOnly,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum SeedsOnlyReason {
    Offline,
    /// No account connected, or its sign-in expired.
    NoAccount,
    /// YouTube Music made no radio for any seed.
    NoRadio,
    /// Only local files were selected.
    LocalOnly,
}

/// What happened after the seeds were prepared.
#[derive(Debug, Clone, Copy)]
pub enum Attempt<'a> {
    /// [`start`] answered.
    Blend(&'a Blend),
    /// [`start`] failed.
    Failed(&'a BlendError),
    /// No request was sent (offline, no account).
    Skipped(SeedsOnlyReason),
}

/// The report for `seeds` and what became of them. Pure, so both shells map outcomes alike.
/// No YouTube seed is `LocalOnly` whatever else was true: nothing could have been asked.
pub fn report(seeds: &Seeds, attempt: Attempt<'_>) -> MixStartReport {
    let count = |n: usize| u32::try_from(n).unwrap_or(u32::MAX);
    let local_only = seeds.picked.is_empty() && seeds.local > 0;
    let (outcome, reason, failed) = match attempt {
        _ if seeds.picked.is_empty() => (Outcome::SeedsOnly, Some(SeedsOnlyReason::LocalOnly), 0),
        Attempt::Blend(b) => (Outcome::Blend, None, b.failed.len()),
        Attempt::Failed(e) => (
            Outcome::SeedsOnly,
            Some(match e.kind {
                BlendErrorKind::Offline => SeedsOnlyReason::Offline,
                BlendErrorKind::Auth => SeedsOnlyReason::NoAccount,
                BlendErrorKind::NoRadio | BlendErrorKind::Library => SeedsOnlyReason::NoRadio,
            }),
            e.failed.len(),
        ),
        Attempt::Skipped(why) => (Outcome::SeedsOnly, Some(why), 0),
    };
    MixStartReport {
        seeds: count(seeds.picked.len()),
        selected: count(seeds.selected),
        failed: count(failed),
        local_only,
        outcome,
        reason,
    }
}

#[cfg(test)]
#[path = "radio_mix_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "radio_mix_blend_tests.rs"]
mod blend_tests;
