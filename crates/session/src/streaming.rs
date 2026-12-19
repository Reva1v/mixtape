//! Streaming for tracks without audio on disk (US3): resolves the URL, fills a sparse
//! cache file from the network while the engine plays it, moves the finished file into
//! `cache/`, measures its loudness and keeps the cache under its limit. This is the
//! player's [`StreamProvider`].
//!
//! Network use is kept low: URLs of the upcoming tracks are resolved in one yt-dlp run once
//! fewer than [`RESOLVE_LOW_WATER`] are left, and the next track is downloaded only after
//! the current one's download has ended (or right away when the current track is on disk).
//!
//! Loudness for normalisation: YouTube's value comes from one `player` call per track (signed
//! in only), sent for the current and the upcoming tracks alongside their yt-dlp runs (it
//! answers much sooner), so it is usually stored before the first sample plays. A late
//! answer, and the R128 measurement of a finished download, make the player glide to the new
//! gain.

use mixtape_audio::{SparseCacheFile, Source};
use mixtape_core::{AppError, TrackId, Unplayable, tr, trf};
use mixtape_library::{Db, audio_source, cache_lru, repo};
use mixtape_player::prefetch::{CACHE_AHEAD, RESOLVE_LOW_WATER};
use mixtape_player::{OpenError, Opened, Player, StreamProvider};
use mixtape_sync::audio_source::AudioMap;
use mixtape_sync::fetch;
use mixtape_sync::stream::StreamFill;
use mixtape_yt::innertube::InnerTube;
use mixtape_yt::resolver::{Container, Resolve};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, Weak};
use tauri::{AppHandle, Manager};
use tokio::sync::{Notify, OnceCell};

/// A download in progress (or just finished) for one track.
struct Active {
    /// The video the bytes come from: the track's audio version, else the track itself.
    source: TrackId,
    file: Arc<SparseCacheFile>,
    container: Container,
    itag: u32,
    fill: StreamFill,
}

type Slot = Arc<OnceCell<Arc<Active>>>;

pub struct AppStreams {
    me: Weak<AppStreams>,
    app: AppHandle,
    rt: tokio::runtime::Handle,
    db: Db,
    root: PathBuf,
    resolver: Arc<dyn Resolve>,
    /// Clip → audio version: which video a track's bytes and loudness come from.
    audio: AudioMap,
    http: mixtape_sync::reqwest::Client,
    yt: Arc<InnerTube>,
    /// Told when a track's loudness becomes known; set once the player exists.
    player: OnceLock<Weak<Player>>,
    /// Tracks whose YouTube loudness was asked for this session (asked once, even if absent).
    loudness_asked: Mutex<HashSet<TrackId>>,
    active: Mutex<HashMap<TrackId, Slot>>,
    /// The current track and the ones after it: kept from eviction and cancellation.
    wanted: Mutex<Vec<TrackId>>,
    /// The track playing now, as of the last prefetch.
    current: Mutex<Option<TrackId>>,
    /// Bumped by every prefetch: work started by an older one stops waiting.
    generation: AtomicU64,
    /// Woken when the wanted tracks change or a download ends.
    changed: Notify,
}

/// A fresh URL for the download in progress, which has `itag`. A different itag is another
/// format: its bytes cannot continue the file, so that is an error with the reason.
async fn refreshed_url(resolver: &dyn Resolve, id: &TrackId, itag: u32) -> Result<String, String> {
    resolver.invalidate(id);
    let stream = resolver.resolve_one(id).await.map_err(|e| AppError::from(e).message)?;
    if stream.itag != itag {
        tracing::info!(%id, was = itag, now = stream.itag, "fresh link has another format, restarting the download");
        return Err(tr(
            "The stream's format changed, starting the track over",
            "Формат потоку змінився, трек почнеться спочатку",
            "Формат потока изменился, трек начнётся сначала",
        )
        .into());
    }
    Ok(stream.url)
}

/// What a failed resolve or open tells the player: the text for the toast, and, when YouTube
/// refuses the track for good, the structured reason (never for a transient failure).
fn open_error(e: mixtape_yt::YtError) -> OpenError {
    let unplayable = e.unplayable().cloned();
    OpenError { message: AppError::from(e).message, unplayable }
}

/// Resolves the whole window in one call, so a resolver that can batch does it once. Returns
/// the tracks YouTube refuses for good, in window order.
async fn warm(resolver: &dyn Resolve, ids: &[TrackId]) -> Vec<(TrackId, Unplayable)> {
    resolver
        .resolve_batch(ids)
        .await
        .into_iter()
        .filter_map(|(id, res)| res.err().and_then(|e| e.unplayable().cloned()).map(|u| (id, u)))
        .collect()
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl AppStreams {
    pub fn new(
        app: AppHandle,
        rt: tokio::runtime::Handle,
        db: Db,
        root: PathBuf,
        resolver: Arc<dyn Resolve>,
        audio: AudioMap,
        yt: Arc<InnerTube>,
    ) -> Arc<Self> {
        let http = yt.http().clone();
        Arc::new_cyclic(|me| Self {
            me: me.clone(),
            app,
            rt,
            db,
            root,
            resolver,
            audio,
            http,
            yt,
            player: OnceLock::new(),
            loudness_asked: Mutex::new(HashSet::new()),
            active: Mutex::new(HashMap::new()),
            wanted: Mutex::new(Vec::new()),
            current: Mutex::new(None),
            generation: AtomicU64::new(0),
            changed: Notify::new(),
        })
    }

    pub fn set_player(&self, player: &Arc<Player>) {
        let _ = self.player.set(Arc::downgrade(player));
    }

    /// Tells the player that YouTube refuses `id` for good, found while looking ahead: it marks
    /// the track and lines up the next playable one.
    fn report_unplayable(&self, id: &TrackId, u: Unplayable) {
        if let Some(p) = self.player.get().and_then(Weak::upgrade) {
            p.note_unplayable(id, u);
        }
    }

    fn refresh_gain(&self, id: &TrackId) {
        if let Some(p) = self.player.get().and_then(Weak::upgrade) {
            p.refresh_gain(id);
        }
    }

    /// Whether YouTube should be asked for `id`'s loudness: signed in (a guest gets no player
    /// config), nothing known about it yet, and not asked before in this session.
    fn wants_loudness(&self, id: &TrackId) -> bool {
        if !self.yt.is_authenticated() || lock(&self.loudness_asked).contains(id) {
            return false;
        }
        let known = self.db.read(|c| repo::track_loudness(c, id)).map(|l| l.lufs.is_some());
        !known.unwrap_or(true) && lock(&self.loudness_asked).insert(id.clone())
    }

    /// Asks YouTube for the loudness of each of `ids` that lacks it, one after another, stores
    /// it and lets the player apply it.
    async fn fetch_loudness(&self, ids: Vec<TrackId>) {
        for id in ids.into_iter().filter(|id| self.wants_loudness(id)) {
            // A clip that plays as its audio version takes that video's loudness, stored under it.
            let source = self.audio.source(&id);
            match self.yt.loudness(&source).await {
                Ok(Some(lufs)) => {
                    let id2 = source.clone();
                    if self.db.write(move |t| repo::set_track_loudness(t, &id2, lufs)).is_ok() {
                        tracing::debug!(%id, lufs, "loudness from YouTube");
                        self.refresh_gain(&id);
                    }
                }
                Ok(None) => tracing::debug!(%id, "YouTube sent no loudness"),
                Err(e) => tracing::debug!(%id, error = %e, "loudness request failed"),
            }
        }
    }

    /// The file name stem: the track's id, and the audio version's after a `~` when it differs, so
    /// the files of two versions never share a name (nor with the audio version's own track).
    fn stem(id: &TrackId, source: &TrackId) -> String {
        if source == id { id.as_str().to_owned() } else { format!("{id}~{source}") }
    }

    fn part_path(&self, id: &TrackId, source: &TrackId, c: Container) -> PathBuf {
        self.root.join("cache").join(format!("{}.{}.part", Self::stem(id, source), c.as_str()))
    }

    fn rel_final(id: &TrackId, source: &TrackId, c: Container) -> String {
        format!("cache/{}.{}", Self::stem(id, source), c.as_str())
    }

    fn has_audio(&self, id: &TrackId) -> bool {
        self.db.read(|c| repo::media_file(c, id)).ok().flatten().is_some()
    }

    /// Whether a download of `id` may start now: it is the current track, or the current
    /// track no longer needs the network (it is on disk, or its download has ended).
    fn may_download(&self, id: &TrackId) -> bool {
        let Some(current) = lock(&self.current).clone() else { return true };
        if &current == id {
            return true;
        }
        let slot = lock(&self.active).get(&current).cloned();
        match slot {
            // Still resolving, or downloading.
            Some(slot) => slot.get().is_some_and(|a| a.fill.done() || a.file.is_complete()),
            // Not started yet, or finished and moved into the cache.
            None => self.has_audio(&current),
        }
    }

    /// Waits until `id` may download. Gives up (`false`) once a newer prefetch came — with
    /// `strict` at once, else only when it no longer wants `id`.
    async fn wait_turn(&self, id: &TrackId, generation: u64, strict: bool) -> bool {
        loop {
            let notified = self.changed.notified();
            let moved_on = self.generation.load(Ordering::SeqCst) != generation;
            if moved_on && (strict || !lock(&self.wanted).contains(id)) {
                return false;
            }
            if self.may_download(id) {
                return true;
            }
            notified.await;
        }
    }

    /// The download for `id`, started on first use; concurrent callers share it.
    async fn start(&self, id: &TrackId) -> Result<Arc<Active>, OpenError> {
        let slot = lock(&self.active).entry(id.clone()).or_default().clone();
        let res = slot.get_or_try_init(|| self.begin(id)).await.cloned();
        if res.is_err() {
            let mut active = lock(&self.active);
            if active.get(id).is_some_and(|s| Arc::ptr_eq(s, &slot)) {
                active.remove(id);
            }
        }
        res
    }

    async fn begin(&self, id: &TrackId) -> Result<Arc<Active>, OpenError> {
        // The id becomes a file name under `cache/`: never let a stray one escape it.
        if !id.is_safe() {
            return Err(format!("invalid track id {:?}", id.as_str()).into());
        }
        let source = self.audio.source(id);
        if !source.is_safe() {
            return Err(format!("invalid track id {:?}", source.as_str()).into());
        }
        let mut stream = self.resolver.resolve_one(id).await.map_err(open_error)?;
        let len = match fetch::exact_len(&self.http, &stream.url).await {
            Ok(n) => n,
            Err(fetch::FetchError::Expired) => {
                self.resolver.invalidate(id);
                stream = self.resolver.resolve_one(id).await.map_err(open_error)?;
                fetch::exact_len(&self.http, &stream.url).await.map_err(|e| e.to_string())?
            }
            Err(e) => return Err(e.to_string().into()),
        };
        let file = SparseCacheFile::create(self.part_path(id, &source, stream.container), len).map_err(|e| {
            trf!("Couldn't create the cache file: {e}", "Не вдалося створити файл кешу: {e}", "Не удалось создать файл кэша: {e}")
        })?;
        let me = self.me.clone();
        let id2 = id.clone();
        let fill = StreamFill::start(self.http.clone(), stream.url.clone(), file.clone(), move || {
            if let Some(s) = me.upgrade() {
                s.refresh_url(id2.clone());
            }
        });
        let active = Arc::new(Active { source, file, container: stream.container, itag: stream.itag, fill });
        if let Some(s) = self.me.upgrade() {
            let (id, active) = (id.clone(), active.clone());
            self.rt.spawn(async move { s.finish(id, active).await });
        }
        Ok(active)
    }

    /// googlevideo answered 403: resolve a fresh URL and point the download at it, when it is
    /// the same format (the sparse file cannot hold two). When no URL comes, or the format
    /// differs, the download ends with the reason instead of waiting forever; the next
    /// request for the track starts a new download.
    fn refresh_url(&self, id: TrackId) {
        let Some(s) = self.me.upgrade() else { return };
        self.rt.spawn(async move {
            let Some(a) = lock(&s.active).get(&id).and_then(|slot| slot.get().cloned()) else { return };
            match refreshed_url(s.resolver.as_ref(), &id, a.itag).await {
                Ok(url) => a.fill.retarget(url),
                Err(message) => {
                    a.file.fail(message);
                    a.fill.cancel();
                }
            }
        });
    }

    /// Waits for the download to end; a complete file moves into `cache/` and gets its loudness.
    async fn finish(self: Arc<Self>, id: TrackId, a: Arc<Active>) {
        let end = a.fill.ended().await;
        // The next track may start downloading now.
        self.changed.notify_waiters();
        if !a.file.is_complete() {
            // Failed, or stopped without a fresh URL: forget it so the next request starts
            // afresh. (A download dropped as unwanted is gone from the map already.)
            tracing::debug!(%id, ?end, "stream download ended incomplete");
            let mut active = lock(&self.active);
            if active.get(&id).and_then(|s| s.get()).is_some_and(|x| Arc::ptr_eq(x, &a)) {
                active.remove(&id);
            }
            return;
        }
        let rel = Self::rel_final(&id, &a.source, a.container);
        let path = self.root.join(&rel);
        if let Err(e) = a.file.finalize(&path) {
            tracing::warn!(%id, error = %e, "finalizing the stream cache failed");
            return;
        }
        let s = self.clone();
        let _ = tokio::task::spawn_blocking(move || s.store(&id, &a, &rel, &path)).await;
    }

    fn store(&self, id: &TrackId, a: &Active, rel: &str, path: &std::path::Path) {
        let size = a.file.total_len();
        let (id2, rel2, container, itag, source) = (id.clone(), rel.to_owned(), a.container, a.itag, a.source.clone());
        let stored = self.db.write(move |t| {
            let kept = cache_lru::register_cached(t, &id2, &rel2, container.as_str(), Some(itag), size)?;
            if !kept {
                return Ok((false, None));
            }
            audio_source::set_file_source(t, &id2, &source)?;
            // The source moved while this streamed (a check, the user's choice): the record of
            // the wrong version goes at once, its file with it.
            let follow = audio_source::apply_source_change(t, &id2)?;
            Ok((true, follow.delete))
        });
        match stored {
            Ok((true, None)) => {}
            Ok((true, Some(wrong))) => {
                tracing::debug!(%id, "streamed file is of the old version, dropped");
                let _ = std::fs::remove_file(self.root.join(wrong));
                lock(&self.active).remove(id);
                return;
            }
            Ok((false, _)) => {
                // Already in the library: the extra copy is not needed.
                let _ = std::fs::remove_file(path);
                lock(&self.active).remove(id);
                return;
            }
            Err(e) => {
                tracing::warn!(%id, error = %e, "registering the cached stream failed");
                return;
            }
        }
        lock(&self.active).remove(id);
        if let Ok(l) = mixtape_audio::measure_loudness(path) {
            let id2 = id.clone();
            if self.db.write(move |t| repo::set_loudness(t, &id2, l.lufs, l.true_peak)).is_ok() {
                self.refresh_gain(id);
            }
        }
        let protect = lock(&self.wanted).clone();
        let limit = cache_lru::cache_limit(&self.db).unwrap_or(cache_lru::DEFAULT_CACHE_LIMIT);
        let root = self.root.clone();
        if let Ok(evicted) = self.db.write(move |t| cache_lru::evict(t, &root, limit, &protect))
            && !evicted.is_empty()
        {
            tracing::info!(n = evicted.len(), "stream cache trimmed");
        }
        crate::host::emit(&self.app, "queue:changed", ());
        if let Some(st) = self.app.try_state::<Arc<crate::state::Session>>()
            && let Some(e) = st.running()
        {
            e.analyzer.kick();
        }
    }

    /// Stops downloads nobody waits for any more and removes their partial files.
    fn drop_unwanted(&self, keep: &HashSet<&TrackId>) {
        let dropped: Vec<(TrackId, Slot)> = {
            let mut active = lock(&self.active);
            let ids: Vec<TrackId> = active.keys().filter(|id| !keep.contains(id)).cloned().collect();
            ids.into_iter().filter_map(|id| active.remove(&id).map(|s| (id, s))).collect()
        };
        for (id, slot) in dropped {
            if let Some(a) = slot.get()
                && !a.file.is_complete()
            {
                a.fill.cancel();
                a.file.cancel();
                let _ = std::fs::remove_file(self.part_path(&id, &a.source, a.container));
            }
        }
    }

    /// Whether `id` has a URL or a download already.
    fn ready(&self, id: &TrackId) -> bool {
        lock(&self.active).contains_key(id) || self.resolver.cached(id).is_some()
    }
}

impl StreamProvider for AppStreams {
    fn open(&self, id: &TrackId, done: Opened) {
        let Some(s) = self.me.upgrade() else { return };
        let id = id.clone();
        let generation = self.generation.load(Ordering::SeqCst);
        // In parallel with the URL: a `player` call answers well before yt-dlp does.
        let (s2, id2) = (s.clone(), id.clone());
        self.rt.spawn(async move { s2.fetch_loudness(vec![id2]).await });
        self.rt.spawn(async move {
            if !s.wait_turn(&id, generation, false).await {
                done(Err(tr("The track is no longer in the queue", "Трека більше немає в черзі", "Трек больше не в очереди").into()));
                return;
            }
            match s.start(&id).await {
                Ok(a) => {
                    let _ = s.db.write({
                        let id = id.clone();
                        move |t| cache_lru::touch(t, &id)
                    });
                    done(Ok(Source::stream(id.as_str(), a.file.clone(), a.container.as_str(), 0.0)));
                }
                Err(e) => done(Err(e)),
            }
        });
    }

    fn prefetch(&self, current: Option<&TrackId>, upcoming: &[TrackId]) {
        *lock(&self.wanted) = current.into_iter().chain(upcoming).cloned().collect();
        *lock(&self.current) = current.cloned();
        let generation = self.generation.fetch_add(1, Ordering::SeqCst) + 1;
        // Partial downloads anywhere in the window survive a mere re-order.
        let keep: HashSet<&TrackId> = current.into_iter().chain(upcoming).collect();
        self.drop_unwanted(&keep);
        self.changed.notify_waiters();
        let Some(s) = self.me.upgrade() else { return };
        let cache: Vec<TrackId> = upcoming.iter().take(CACHE_AHEAD).cloned().collect();
        // Low-water mark: one yt-dlp run for the whole window once few URLs are left (or the
        // track to cache next lacks one), instead of a run per track change.
        let ready = upcoming.iter().filter(|id| self.ready(id)).count();
        let low = ready < RESOLVE_LOW_WATER.min(upcoming.len()) || cache.iter().any(|id| !self.ready(id));
        let to_resolve: Vec<TrackId> = match low {
            true => upcoming.iter().filter(|id| !self.ready(id)).cloned().collect(),
            false => Vec::new(),
        };
        let (s2, loudness) = (s.clone(), upcoming.to_vec());
        self.rt.spawn(async move { s2.fetch_loudness(loudness).await });
        self.rt.spawn(async move {
            // Each refused track is reported once per look-ahead, however it came to light.
            let mut reported: HashSet<TrackId> = HashSet::new();
            if !to_resolve.is_empty() {
                for (id, u) in warm(s.resolver.as_ref(), &to_resolve).await {
                    if reported.insert(id.clone()) {
                        s.report_unplayable(&id, u);
                    }
                }
            }
            for id in cache {
                if reported.contains(&id) {
                    continue;
                }
                if !s.wait_turn(&id, generation, true).await {
                    return;
                }
                if let Err(e) = s.start(&id).await {
                    tracing::debug!(%id, error = %e.message, "prefetch failed");
                    if let Some(u) = e.unplayable
                        && reported.insert(id.clone())
                    {
                        s.report_unplayable(&id, u);
                    }
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mixtape_core::UnplayableKind;
    use mixtape_yt::YtError;
    use mixtape_yt::resolver::{BatchFuture, ResolveFuture, ResolvedStream};

    fn stream(url: &str, itag: u32) -> ResolvedStream {
        ResolvedStream {
            url: url.into(),
            itag,
            container: Container::Webm,
            size: None,
            duration_ms: 1000,
            expires_at: u64::MAX,
        }
    }

    /// Answers `next` and counts the calls.
    #[derive(Default)]
    struct Fake {
        next: Mutex<Option<Result<ResolvedStream, YtError>>>,
        ones: Mutex<Vec<TrackId>>,
        batches: Mutex<Vec<Vec<TrackId>>>,
        invalidated: Mutex<Vec<TrackId>>,
    }

    impl Resolve for Fake {
        fn resolve_one<'a>(&'a self, id: &'a TrackId) -> ResolveFuture<'a> {
            lock(&self.ones).push(id.clone());
            let r = lock(&self.next).take().expect("no answer queued");
            Box::pin(async move { r })
        }

        fn invalidate(&self, id: &TrackId) {
            lock(&self.invalidated).push(id.clone());
        }

        fn resolve_batch<'a>(&'a self, ids: &'a [TrackId]) -> BatchFuture<'a> {
            lock(&self.batches).push(ids.to_vec());
            Box::pin(async move { ids.iter().map(|i| (i.clone(), Ok(stream("u", 251)))).collect() })
        }
    }

    fn id(s: &str) -> TrackId {
        TrackId::new(s)
    }

    #[tokio::test]
    async fn same_itag_gives_the_fresh_url() {
        let f = Fake::default();
        *lock(&f.next) = Some(Ok(stream("https://new", 251)));
        let url = refreshed_url(&f, &id("aaaaaaaaaaa"), 251).await.unwrap();
        assert_eq!(url, "https://new");
        assert_eq!(*lock(&f.invalidated), [id("aaaaaaaaaaa")], "the refused link is dropped first");
    }

    #[tokio::test]
    async fn another_itag_is_refused_with_a_reason() {
        let f = Fake::default();
        *lock(&f.next) = Some(Ok(stream("https://new", 140)));
        let err = refreshed_url(&f, &id("aaaaaaaaaaa"), 251).await.unwrap_err();
        assert!(!err.is_empty());
    }

    #[tokio::test]
    async fn a_failed_resolve_is_an_error() {
        let f = Fake::default();
        *lock(&f.next) = Some(Err(YtError::Unavailable("gone".into())));
        assert!(refreshed_url(&f, &id("aaaaaaaaaaa"), 251).await.is_err());
    }

    #[tokio::test]
    async fn the_window_is_one_batch_call() {
        let f = Fake::default();
        let ids = [id("aaaaaaaaaaa"), id("bbbbbbbbbbb"), id("ccccccccccc")];
        assert!(warm(&f, &ids).await.is_empty());
        assert_eq!(*lock(&f.batches), [ids.to_vec()]);
        assert!(lock(&f.ones).is_empty());
    }

    fn refusal(kind: UnplayableKind) -> Unplayable {
        Unplayable { kind, reason: "because".into() }
    }

    /// A resolver whose batch refuses some tracks for good and fails others for a moment.
    struct Mixed;

    impl Resolve for Mixed {
        fn resolve_one<'a>(&'a self, _id: &'a TrackId) -> ResolveFuture<'a> {
            Box::pin(async { Err(YtError::Unplayable(refusal(UnplayableKind::Private))) })
        }

        fn invalidate(&self, _id: &TrackId) {}

        fn resolve_batch<'a>(&'a self, ids: &'a [TrackId]) -> BatchFuture<'a> {
            Box::pin(async move {
                ids.iter()
                    .map(|i| {
                        let res = match i.as_str() {
                            "aaaaaaaaaaa" => Err(YtError::Unplayable(refusal(UnplayableKind::Copyright))),
                            "bbbbbbbbbbb" => Err(YtError::Unavailable("offline".into())),
                            _ => Ok(stream("u", 251)),
                        };
                        (i.clone(), res)
                    })
                    .collect()
            })
        }
    }

    #[tokio::test]
    async fn the_window_reports_each_refused_track_and_only_those() {
        let ids = [id("aaaaaaaaaaa"), id("bbbbbbbbbbb"), id("ccccccccccc")];
        let refused = warm(&Mixed, &ids).await;
        assert_eq!(refused, [(id("aaaaaaaaaaa"), refusal(UnplayableKind::Copyright))], "a transient failure is not a refusal");
    }

    #[test]
    fn a_refusal_becomes_a_structured_open_error_and_other_failures_do_not() {
        let e = open_error(YtError::Unplayable(refusal(UnplayableKind::Region)));
        assert_eq!(e.unplayable, Some(refusal(UnplayableKind::Region)));
        assert!(!e.message.is_empty());
        for transient in [YtError::Unavailable("gone".into()), YtError::Tool("yt-dlp exited".into())] {
            let e = open_error(transient);
            assert_eq!(e.unplayable, None);
            assert!(!e.message.is_empty());
        }
    }

    #[tokio::test]
    async fn a_refusal_from_the_resolver_reaches_open_as_the_kind() {
        // The path `begin` takes: resolve_one's error through `open_error`.
        let res = Mixed.resolve_one(&id("ddddddddddd")).await.map_err(open_error);
        assert_eq!(res.unwrap_err().unplayable.map(|u| u.kind), Some(UnplayableKind::Private));
    }
}
