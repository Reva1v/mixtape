//! The stream-link chain of the desktop app: direct InnerTube clients first
//! ([`VisitedDirect`](crate::visitor::VisitedDirect)), the yt-dlp resolver
//! ([`StreamResolver`]) for whatever direct could not serve.
//!
//! The direct path never decides that a track cannot be played: every direct error passes the
//! track to yt-dlp. A track yt-dlp had to serve is remembered ([`Memo`]) and goes straight to
//! yt-dlp from then on; [`DIRECT_STRIKES`] such tracks in a row pause the direct path for
//! [`DIRECT_PAUSE`] ([`DirectHealth`]). A direct link googlevideo refuses right away counts the
//! same way. Both tiers sit behind small traits so the chain is tested without HTTP or processes.

use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::task::Poll;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use mixtape_core::TrackId;
use serde::{Deserialize, Serialize};
use tokio::sync::{Semaphore, watch};

use crate::direct::no_direct_url;
use crate::resolver::{
    BatchFuture, Resolve, ResolveFuture, ResolvedStream, StreamResolver, YtdlpRun, clone_result,
    no_data,
};
use crate::visitor::VisitedDirect;
use crate::{Result, YtError};

/// Tracks in a row that yt-dlp had to serve before the direct path is paused.
pub const DIRECT_STRIKES: u32 = 3;
/// How long the direct path is skipped after [`DIRECT_STRIKES`].
pub const DIRECT_PAUSE: Duration = Duration::from_secs(15 * 60);
/// A direct link refused sooner than this after it was given counts as a failure of direct;
/// an older one is ordinary expiry.
pub const REFUSED_WITHIN: Duration = Duration::from_secs(120);
/// Direct resolves running at the same time.
pub const DIRECT_CONCURRENCY: usize = 3;
/// Tracks remembered as yt-dlp-only, the oldest dropped first.
pub const MEMO_CAP: usize = 2_000;
/// Ways remembered for `way_of` and the refused-link rule.
const WAYS_CAP: usize = 256;

/// Where a link came from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Way {
    /// A direct client, by its name in `clients.json` (`Android VR 1.61`).
    Direct {
        client: String,
    },
    Ytdlp(YtdlpRun),
}

impl fmt::Display for Way {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Direct { client } => write!(f, "direct:{client}"),
            Self::Ytdlp(YtdlpRun::Signed) => f.write_str("ytdlp:signed"),
            Self::Ytdlp(YtdlpRun::Anonymous) => f.write_str("ytdlp:anonymous"),
        }
    }
}

/// «Stream links» in Settings.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ChainMode {
    /// Direct first, yt-dlp for the rest.
    #[default]
    Auto,
    /// Today's behaviour: never ask direct.
    YtdlpOnly,
}

impl ChainMode {
    fn to_u8(self) -> u8 {
        match self {
            Self::Auto => 0,
            Self::YtdlpOnly => 1,
        }
    }

    fn from_u8(n: u8) -> Self {
        if n == 1 { Self::YtdlpOnly } else { Self::Auto }
    }
}

/// The last link the chain resolved (cache hits do not count).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Served {
    pub track_id: TrackId,
    pub way: Way,
    /// Unix milliseconds.
    pub at_ms: u64,
}

// ---------------------------------------------------------------------------------------
// Pure helpers
// ---------------------------------------------------------------------------------------

/// How the direct path is doing: strikes in a row and, after [`DIRECT_STRIKES`], a pause.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DirectHealth {
    pub strikes: u32,
    pub paused_until: Option<Instant>,
}

impl DirectHealth {
    /// Whether direct may be asked at `now`.
    pub fn allows(&self, now: Instant) -> bool {
        self.paused_until.is_none_or(|t| now >= t)
    }

    /// A track direct could not serve but yt-dlp did. Returns whether this strike started a
    /// pause (the strikes start again from zero after it). Strikes during a pause (answers of
    /// resolves that began before it) are ignored.
    pub fn strike(&mut self, now: Instant) -> bool {
        if !self.allows(now) {
            return false;
        }
        self.strikes += 1;
        if self.strikes >= DIRECT_STRIKES {
            self.strikes = 0;
            self.paused_until = Some(now + DIRECT_PAUSE);
            return true;
        }
        false
    }

    /// Direct served a track: the strikes in a row start again. Returns the strikes there were,
    /// for [`Self::refused`] in case the link turns out to be refused.
    pub fn success(&mut self) -> u32 {
        std::mem::take(&mut self.strikes)
    }

    /// A link that [`Self::success`] counted (with `before` strikes behind it) was refused
    /// right away, so that success did not happen: the strikes it cleared come back, and the
    /// refusal is one more. Returns whether this started a pause.
    pub fn refused(&mut self, now: Instant, before: u32) -> bool {
        self.strikes = self.strikes.max(before);
        self.strike(now)
    }

    /// Forgets a pause that is over; returns whether there was one.
    pub fn expire(&mut self, now: Instant) -> bool {
        match self.paused_until {
            Some(t) if now >= t => {
                self.paused_until = None;
                true
            }
            _ => false,
        }
    }
}

/// Tracks in insertion order with a cap: the oldest is dropped, re-adding moves to the newest.
struct Recent<V> {
    cap: usize,
    seq: u64,
    map: HashMap<TrackId, (u64, V)>,
    order: BTreeMap<u64, TrackId>,
}

impl<V> Recent<V> {
    fn new(cap: usize) -> Self {
        Self {
            cap,
            seq: 0,
            map: HashMap::new(),
            order: BTreeMap::new(),
        }
    }

    fn insert(&mut self, id: TrackId, v: V) {
        if let Some((old, _)) = self.map.remove(&id) {
            self.order.remove(&old);
        }
        self.seq += 1;
        self.order.insert(self.seq, id.clone());
        self.map.insert(id, (self.seq, v));
        while self.map.len() > self.cap {
            let Some((_, oldest)) = self.order.pop_first() else {
                break;
            };
            self.map.remove(&oldest);
        }
    }

    fn get(&self, id: &TrackId) -> Option<&V> {
        self.map.get(id).map(|(_, v)| v)
    }

    fn remove(&mut self, id: &TrackId) -> Option<V> {
        let (seq, v) = self.map.remove(id)?;
        self.order.remove(&seq);
        Some(v)
    }
}

/// Tracks that only yt-dlp could serve, with when they were added; at most [`MEMO_CAP`].
pub struct Memo(Recent<Instant>);

impl Default for Memo {
    fn default() -> Self {
        Self::new()
    }
}

impl Memo {
    pub fn new() -> Self {
        Self::with_cap(MEMO_CAP)
    }

    pub fn with_cap(cap: usize) -> Self {
        Self(Recent::new(cap))
    }

    /// Adds `id`, or moves it to the newest place; the oldest goes when the cap is exceeded.
    pub fn add(&mut self, id: TrackId, now: Instant) {
        self.0.insert(id, now);
    }

    pub fn contains(&self, id: &TrackId) -> bool {
        self.0.get(id).is_some()
    }

    pub fn added_at(&self, id: &TrackId) -> Option<Instant> {
        self.0.get(id).copied()
    }

    pub fn remove(&mut self, id: &TrackId) {
        self.0.remove(id);
    }

    pub fn len(&self) -> usize {
        self.0.map.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.map.is_empty()
    }
}

/// The error to show when both ways failed: yt-dlp's, except that its tool, parse and «no
/// data» errors give way to direct's own reason from YouTube (`Unplayable`, or `Unavailable`
/// that is not the generic «no stream»); a dead sign-in (`Auth` from yt-dlp) always wins.
///
/// The chain stays conservative about marking a track: direct's `Unplayable` is kept only
/// when yt-dlp failed in a way that says nothing (`Tool`, `Parse`, no data). A yt-dlp rate
/// limit, network error, sign-in error or transient `Unavailable` wins, so no mark follows;
/// yt-dlp's own `Unplayable` is final.
pub fn pick_error(direct: Option<YtError>, ytdlp: YtError) -> YtError {
    if matches!(ytdlp, YtError::Auth) {
        return ytdlp;
    }
    match (direct, &ytdlp) {
        (Some(e @ YtError::Unplayable(_)), YtError::Tool(_) | YtError::Parse(_)) => e,
        (Some(YtError::Unavailable(reason)), YtError::Tool(_) | YtError::Parse(_))
            if YtError::Unavailable(reason.clone()).to_string() != no_direct_url().to_string() =>
        {
            YtError::Unavailable(reason)
        }
        _ => ytdlp,
    }
}

/// Runs the futures side by side on the current task; results in input order.
async fn join_all<'a, T>(futs: Vec<Pin<Box<dyn Future<Output = T> + Send + 'a>>>) -> Vec<T> {
    let mut slots: Vec<_> = futs.into_iter().map(|f| (f, None)).collect();
    std::future::poll_fn(|cx| {
        let mut pending = false;
        for (f, out) in slots.iter_mut() {
            if out.is_none() {
                match f.as_mut().poll(cx) {
                    Poll::Ready(v) => *out = Some(v),
                    Poll::Pending => pending = true,
                }
            }
        }
        if pending {
            Poll::Pending
        } else {
            Poll::Ready(())
        }
    })
    .await;
    slots.into_iter().filter_map(|(_, out)| out).collect()
}

// ---------------------------------------------------------------------------------------
// Tiers
// ---------------------------------------------------------------------------------------

/// The answer of [`DirectTier::resolve`]: the stream and the name of the client that gave it.
pub type DirectFuture<'a> =
    Pin<Box<dyn Future<Output = Result<(ResolvedStream, String)>> + Send + 'a>>;

/// The answer of [`FallbackTier::resolve`]: each id with its result, in input order.
pub type FallbackFuture<'a> =
    Pin<Box<dyn Future<Output = Vec<(TrackId, Result<(ResolvedStream, YtdlpRun)>)>> + Send + 'a>>;

/// The first way: direct clients. Implemented by [`VisitedDirect`].
pub trait DirectTier: Send + Sync {
    /// Asks YouTube (the chain looks at [`Self::cached`] first).
    fn resolve<'a>(&'a self, id: &'a TrackId) -> DirectFuture<'a>;
    /// A URL still in memory that is fresh.
    fn cached(&self, id: &TrackId) -> Option<ResolvedStream>;
    fn invalidate(&self, id: &TrackId);
}

/// The safety net: yt-dlp. Implemented by [`StreamResolver`].
pub trait FallbackTier: Send + Sync {
    fn resolve<'a>(&'a self, ids: &'a [TrackId]) -> FallbackFuture<'a>;
    fn cached(&self, id: &TrackId) -> Option<ResolvedStream>;
    fn invalidate(&self, id: &TrackId);
}

impl DirectTier for VisitedDirect {
    fn resolve<'a>(&'a self, id: &'a TrackId) -> DirectFuture<'a> {
        Box::pin(VisitedDirect::resolve(self, id))
    }

    fn cached(&self, id: &TrackId) -> Option<ResolvedStream> {
        VisitedDirect::cached(self, id)
    }

    fn invalidate(&self, id: &TrackId) {
        VisitedDirect::invalidate(self, id);
    }
}

impl FallbackTier for StreamResolver {
    fn resolve<'a>(&'a self, ids: &'a [TrackId]) -> FallbackFuture<'a> {
        Box::pin(async move {
            StreamResolver::resolve(self, ids)
                .await
                .into_iter()
                .map(|(id, res)| {
                    let res = res.map(|s| {
                        let run = self.served_by(&id).unwrap_or(YtdlpRun::Anonymous);
                        (s, run)
                    });
                    (id, res)
                })
                .collect()
        })
    }

    fn cached(&self, id: &TrackId) -> Option<ResolvedStream> {
        StreamResolver::cached(self, id)
    }

    fn invalidate(&self, id: &TrackId) {
        StreamResolver::invalidate(self, id);
    }
}

// ---------------------------------------------------------------------------------------
// The chain
// ---------------------------------------------------------------------------------------

type Clock = Arc<dyn Fn() -> Instant + Send + Sync>;
type Pending = watch::Receiver<Option<Result<ResolvedStream>>>;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

struct State {
    health: DirectHealth,
    memo: Memo,
    /// The way of the latest links, with when they were given.
    ways: Recent<(Way, Instant, u32)>,
    last: Option<Served>,
}

/// Direct links first, yt-dlp for the rest; see the module docs.
pub struct ChainResolver {
    direct: Arc<dyn DirectTier>,
    fallback: Arc<dyn FallbackTier>,
    clock: Clock,
    mode: AtomicU8,
    state: Mutex<State>,
    /// Ids a chain run is resolving right now; the answer arrives through the channel.
    inflight: Mutex<HashMap<TrackId, Pending>>,
    gate: Semaphore,
}

impl ChainResolver {
    pub fn new(direct: Arc<dyn DirectTier>, fallback: Arc<dyn FallbackTier>) -> Self {
        Self {
            direct,
            fallback,
            clock: Arc::new(Instant::now),
            mode: AtomicU8::new(ChainMode::Auto.to_u8()),
            state: Mutex::new(State {
                health: DirectHealth::default(),
                memo: Memo::new(),
                ways: Recent::new(WAYS_CAP),
                last: None,
            }),
            inflight: Mutex::new(HashMap::new()),
            gate: Semaphore::new(DIRECT_CONCURRENCY),
        }
    }

    /// Replaces the clock that times the pause and the refused-link rule (tests).
    pub fn with_clock(mut self, clock: impl Fn() -> Instant + Send + Sync + 'static) -> Self {
        self.clock = Arc::new(clock);
        self
    }

    /// Applies at once to the next resolve; one already running keeps its decision.
    pub fn set_mode(&self, mode: ChainMode) {
        self.mode.store(mode.to_u8(), Ordering::Relaxed);
    }

    pub fn mode(&self) -> ChainMode {
        ChainMode::from_u8(self.mode.load(Ordering::Relaxed))
    }

    /// The last link that was resolved (not served from a cache).
    pub fn last_served(&self) -> Option<Served> {
        lock(&self.state).last.clone()
    }

    /// The way of the latest link of `id`, while it is among the last few hundred.
    pub fn way_of(&self, id: &TrackId) -> Option<Way> {
        lock(&self.state).ways.get(id).map(|(w, _, _)| w.clone())
    }

    /// Whether direct is paused right now.
    pub fn direct_paused(&self) -> bool {
        !lock(&self.state).health.allows((self.clock)())
    }

    /// A fresh URL of either tier.
    pub fn cached(&self, id: &TrackId) -> Option<ResolvedStream> {
        let now = now_unix();
        self.direct
            .cached(id)
            .or_else(|| self.fallback.cached(id))
            .filter(|s| s.is_fresh(now))
    }

    /// Forgets the URL in both tiers. A link that came from direct less than
    /// [`REFUSED_WITHIN`] ago counts as refused: the track goes to yt-dlp from now on and
    /// direct gets a strike. An older one is ordinary expiry.
    pub fn invalidate(&self, id: &TrackId) {
        self.direct.invalidate(id);
        self.fallback.invalidate(id);
        let now = (self.clock)();
        let mut st = lock(&self.state);
        let Some((Way::Direct { client }, at, before)) = st.ways.remove(id) else {
            return;
        };
        if now.saturating_duration_since(at) >= REFUSED_WITHIN {
            return;
        }
        tracing::info!(%id, %client, "direct link refused right away, this track goes to yt-dlp");
        st.memo.add(id.clone(), now);
        if st.health.refused(now, before) {
            tracing::info!(
                minutes = DIRECT_PAUSE.as_secs() / 60,
                "direct stream links paused"
            );
        }
    }

    /// Every id, one result per input id in input order; ids are resolved once however often
    /// they repeat and however many calls ask for them at the same time.
    pub async fn resolve(&self, ids: &[TrackId]) -> Vec<(TrackId, Result<ResolvedStream>)> {
        let mut done: HashMap<TrackId, Result<ResolvedStream>> = HashMap::new();
        let mut todo: Vec<TrackId> = Vec::new();
        for id in ids {
            if !todo.contains(id) {
                todo.push(id.clone());
            }
        }
        while !todo.is_empty() {
            let mut claim = Claim {
                chain: self,
                ids: Vec::new(),
            };
            let mut waits: Vec<(TrackId, Pending)> = Vec::new();
            {
                let mut inflight = lock(&self.inflight);
                for id in todo.drain(..) {
                    if let Some(s) = self.cached(&id) {
                        done.insert(id, Ok(s));
                    } else if let Some(rx) = inflight.get(&id) {
                        waits.push((id, rx.clone()));
                    } else {
                        let (tx, rx) = watch::channel(None);
                        inflight.insert(id.clone(), rx);
                        claim.ids.push((id, tx));
                    }
                }
            }
            let mine: Vec<TrackId> = claim.ids.iter().map(|(id, _)| id.clone()).collect();
            if !mine.is_empty() {
                for (id, res) in self.run_claimed(&mine).await {
                    claim.publish(&id, &res);
                    done.insert(id, res);
                }
            }
            drop(claim);
            for (id, mut rx) in waits {
                let answer = rx
                    .wait_for(Option::is_some)
                    .await
                    .ok()
                    .and_then(|v| v.as_ref().map(clone_result));
                match answer {
                    Some(res) => {
                        done.insert(id, res);
                    }
                    // The call resolving it was dropped before the answer: try again.
                    None => todo.push(id),
                }
            }
        }
        ids.iter()
            .map(|id| {
                let res = match done.get(id) {
                    Some(r) => clone_result(r),
                    None => Err(no_data()),
                };
                (id.clone(), res)
            })
            .collect()
    }

    /// One chain run over ids this call owns: direct for those allowed, then a single yt-dlp
    /// call for the rest and for every direct failure.
    async fn run_claimed(&self, ids: &[TrackId]) -> Vec<(TrackId, Result<ResolvedStream>)> {
        let started = Instant::now();
        // One decision for the whole run: a mode change or a pause that starts meanwhile
        // applies to the next one.
        let mode = self.mode();
        let now = (self.clock)();
        let (try_direct, _straight): (Vec<TrackId>, Vec<TrackId>) = {
            let mut st = lock(&self.state);
            if st.health.expire(now) {
                tracing::info!("direct stream links are back after the pause");
            }
            let open = mode == ChainMode::Auto && st.health.allows(now);
            ids.iter()
                .cloned()
                .partition(|id| open && id.is_safe() && !st.memo.contains(id))
        };

        let futs: Vec<Pin<Box<dyn Future<Output = _> + Send + '_>>> = try_direct
            .iter()
            .map(|id| -> Pin<Box<dyn Future<Output = _> + Send + '_>> {
                Box::pin(async move {
                    let _permit = self.gate.acquire().await.ok();
                    (id.clone(), self.direct.resolve(id).await)
                })
            })
            .collect();
        let mut direct_ok: HashMap<TrackId, (ResolvedStream, String)> = HashMap::new();
        let mut direct_err: HashMap<TrackId, YtError> = HashMap::new();
        for (id, res) in join_all(futs).await {
            match res {
                Ok(v) => {
                    direct_ok.insert(id, v);
                }
                Err(e) => {
                    tracing::debug!(%id, "direct stream link failed: {e}");
                    direct_err.insert(id, e);
                }
            }
        }

        let to_fallback: Vec<TrackId> = ids
            .iter()
            .filter(|id| !direct_ok.contains_key(*id))
            .cloned()
            .collect();
        let mut fb: HashMap<TrackId, Result<(ResolvedStream, YtdlpRun)>> = HashMap::new();
        if !to_fallback.is_empty() {
            for (id, res) in self.fallback.resolve(&to_fallback).await {
                fb.insert(id, res);
            }
        }

        let now = (self.clock)();
        let ms = started.elapsed().as_millis() as u64;
        let mut st = lock(&self.state);
        ids.iter()
            .map(|id| {
                let res = if let Some((s, client)) = direct_ok.remove(id) {
                    let before = st.health.success();
                    self.note(&mut st, id, Way::Direct { client }, now, ms, before);
                    Ok(s)
                } else {
                    let direct_failed = direct_err.contains_key(id);
                    match fb.remove(id) {
                        Some(Ok((s, run))) => {
                            if direct_failed {
                                st.memo.add(id.clone(), now);
                                if st.health.strike(now) {
                                    tracing::info!(
                                        minutes = DIRECT_PAUSE.as_secs() / 60,
                                        "direct stream links paused"
                                    );
                                }
                            }
                            self.note(&mut st, id, Way::Ytdlp(run), now, ms, 0);
                            Ok(s)
                        }
                        Some(Err(e)) => Err(pick_error(direct_err.remove(id), e)),
                        None => Err(pick_error(direct_err.remove(id), no_data())),
                    }
                };
                (id.clone(), res)
            })
            .collect()
    }

    /// Records and logs the way a link was served.
    fn note(&self, st: &mut State, id: &TrackId, way: Way, now: Instant, ms: u64, before: u32) {
        tracing::info!(%id, %way, ms, "stream link");
        st.ways.insert(id.clone(), (way.clone(), now, before));
        st.last = Some(Served {
            track_id: id.clone(),
            way,
            at_ms: now_unix_ms(),
        });
    }
}

impl Resolve for ChainResolver {
    fn resolve_one<'a>(&'a self, id: &'a TrackId) -> ResolveFuture<'a> {
        Box::pin(async move {
            self.resolve(std::slice::from_ref(id))
                .await
                .pop()
                .map(|(_, r)| r)
                .unwrap_or_else(|| Err(no_data()))
        })
    }

    fn invalidate(&self, id: &TrackId) {
        ChainResolver::invalidate(self, id);
    }

    fn cached(&self, id: &TrackId) -> Option<ResolvedStream> {
        ChainResolver::cached(self, id)
    }

    fn resolve_batch<'a>(&'a self, ids: &'a [TrackId]) -> BatchFuture<'a> {
        Box::pin(ChainResolver::resolve(self, ids))
    }
}

/// Ids one `resolve` call took on. Whatever it did not answer leaves the in-flight map when
/// the call ends or is dropped, so the waiters retry instead of hanging.
struct Claim<'a> {
    chain: &'a ChainResolver,
    ids: Vec<(TrackId, watch::Sender<Option<Result<ResolvedStream>>>)>,
}

impl Claim<'_> {
    fn publish(&mut self, id: &TrackId, res: &Result<ResolvedStream>) {
        let Some(i) = self.ids.iter().position(|(c, _)| c == id) else {
            return;
        };
        let (id, tx) = self.ids.swap_remove(i);
        lock(&self.chain.inflight).remove(&id);
        tx.send_replace(Some(clone_result(res)));
    }
}

impl Drop for Claim<'_> {
    fn drop(&mut self) {
        let mut inflight = lock(&self.chain.inflight);
        for (id, _) in &self.ids {
            inflight.remove(id);
        }
    }
}

fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::resolver::Container;
    use mixtape_core::{Unplayable, UnplayableKind};
    use std::sync::atomic::AtomicUsize;
    use tokio::sync::Notify;

    fn id(s: &str) -> TrackId {
        TrackId::new(s)
    }

    /// 11-character ids: `t00`, `t01`, … so `is_safe` is happy.
    fn tid(n: usize) -> TrackId {
        TrackId::new(format!("track{n:06}"))
    }

    fn stream(tag: &str) -> ResolvedStream {
        ResolvedStream {
            url: format!("https://example.invalid/{tag}"),
            itag: 251,
            container: Container::Webm,
            size: None,
            duration_ms: 1000,
            expires_at: u64::MAX / 2,
        }
    }

    // ---- pure helpers ----

    #[test]
    fn health_pauses_at_three_strikes_not_two() {
        let t0 = Instant::now();
        let mut h = DirectHealth::default();
        assert!(!h.strike(t0));
        assert!(!h.strike(t0));
        assert!(h.allows(t0), "two strikes: no pause");
        assert!(h.strike(t0), "the third starts it");
        assert!(!h.allows(t0));
        assert_eq!(h.strikes, 0);
    }

    #[test]
    fn a_success_between_strikes_resets_them() {
        let t0 = Instant::now();
        let mut h = DirectHealth::default();
        h.strike(t0);
        h.strike(t0);
        h.success();
        assert!(!h.strike(t0));
        assert!(!h.strike(t0));
        assert!(h.allows(t0));
        assert!(h.strike(t0));
    }

    #[test]
    fn the_pause_is_over_at_exactly_fifteen_minutes() {
        let t0 = Instant::now();
        let mut h = DirectHealth::default();
        for _ in 0..DIRECT_STRIKES {
            h.strike(t0);
        }
        assert!(!h.allows(t0 + DIRECT_PAUSE - Duration::from_secs(1)));
        assert!(h.allows(t0 + DIRECT_PAUSE));
        assert!(!h.expire(t0 + DIRECT_PAUSE - Duration::from_secs(1)));
        assert!(h.expire(t0 + DIRECT_PAUSE));
        assert!(!h.expire(t0 + DIRECT_PAUSE), "only once");
        // Three more strikes, not one, pause it again.
        let t1 = t0 + DIRECT_PAUSE;
        assert!(!h.strike(t1));
        assert!(!h.strike(t1));
        assert!(h.strike(t1));
    }

    #[test]
    fn strikes_during_a_pause_do_not_extend_it() {
        let t0 = Instant::now();
        let mut h = DirectHealth::default();
        for _ in 0..DIRECT_STRIKES {
            h.strike(t0);
        }
        let until = h.paused_until;
        let later = t0 + Duration::from_secs(60);
        assert!(!h.strike(later));
        assert!(!h.strike(later));
        assert!(!h.strike(later));
        assert_eq!(h.paused_until, until);
        assert_eq!(h.strikes, 0);
    }

    #[test]
    fn memo_keeps_the_newest_two_thousand() {
        let t0 = Instant::now();
        let mut m = Memo::new();
        for n in 0..MEMO_CAP {
            m.add(tid(n), t0);
        }
        assert_eq!(m.len(), 2_000);
        assert!(m.contains(&tid(0)));
        m.add(tid(MEMO_CAP), t0);
        assert_eq!(m.len(), 2_000);
        assert!(!m.contains(&tid(0)), "the oldest is dropped");
        assert!(m.contains(&tid(1)));
        assert!(m.contains(&tid(MEMO_CAP)));
    }

    #[test]
    fn re_adding_refreshes_the_position_and_time() {
        let t0 = Instant::now();
        let mut m = Memo::with_cap(3);
        m.add(tid(1), t0);
        m.add(tid(2), t0);
        m.add(tid(3), t0);
        let t1 = t0 + Duration::from_secs(5);
        m.add(tid(1), t1);
        assert_eq!(m.len(), 3, "no duplicate");
        assert_eq!(m.added_at(&tid(1)), Some(t1));
        m.add(tid(4), t1);
        assert!(m.contains(&tid(1)), "refreshed, so kept");
        assert!(!m.contains(&tid(2)), "the oldest is now 2");
        m.remove(&tid(1));
        assert!(!m.contains(&tid(1)));
        assert_eq!(m.len(), 2);
    }

    fn unavailable(s: &str) -> YtError {
        YtError::Unavailable(s.to_owned())
    }

    #[test]
    fn pick_error_prefers_youtubes_reason_over_tool_parse_and_no_data() {
        for weak in [
            YtError::Tool("boom".into()),
            YtError::Parse("bad".into()),
            crate::resolver::no_data(),
        ] {
            match pick_error(Some(unavailable("Private video")), weak) {
                YtError::Unavailable(r) => assert_eq!(r, "Private video"),
                other => panic!("{other:?}"),
            }
        }
    }

    #[test]
    fn pick_error_keeps_ytdlps_reason_otherwise() {
        // The generic «no stream» text is not YouTube's reason.
        let e = pick_error(Some(no_direct_url()), YtError::Tool("boom".into()));
        assert!(matches!(e, YtError::Tool(ref s) if s == "boom"), "{e:?}");
        // yt-dlp's own Unavailable stays.
        let e = pick_error(
            Some(unavailable("Private video")),
            unavailable("Video removed"),
        );
        assert!(
            matches!(e, YtError::Unavailable(ref s) if s == "Video removed"),
            "{e:?}"
        );
        // Direct's bot check never replaces a yt-dlp reason.
        let e = pick_error(Some(YtError::RateLimited), YtError::Tool("boom".into()));
        assert!(matches!(e, YtError::Tool(_)), "{e:?}");
        let e = pick_error(Some(YtError::RateLimited), unavailable("Private video"));
        assert!(matches!(e, YtError::Unavailable(_)), "{e:?}");
        // Network vs network: yt-dlp's.
        let e = pick_error(
            Some(YtError::Network("a".into())),
            YtError::Network("b".into()),
        );
        assert!(matches!(e, YtError::Network(ref s) if s == "b"), "{e:?}");
        // Direct's network error does not hide yt-dlp's tool error either.
        let e = pick_error(
            Some(YtError::Network("a".into())),
            YtError::Tool("boom".into()),
        );
        assert!(matches!(e, YtError::Tool(_)), "{e:?}");
        // No direct error: yt-dlp's.
        let e = pick_error(None, YtError::Tool("boom".into()));
        assert!(matches!(e, YtError::Tool(_)), "{e:?}");
    }

    #[test]
    fn auth_from_ytdlp_always_wins() {
        for direct in [
            None,
            Some(unavailable("Private video")),
            Some(YtError::RateLimited),
            Some(YtError::Network("x".into())),
            Some(YtError::Parse("x".into())),
        ] {
            assert!(matches!(pick_error(direct, YtError::Auth), YtError::Auth));
        }
    }

    #[test]
    fn way_displays_for_logs_and_serializes_for_the_status() {
        let d = Way::Direct {
            client: "Android VR 1.61".into(),
        };
        assert_eq!(d.to_string(), "direct:Android VR 1.61");
        assert_eq!(Way::Ytdlp(YtdlpRun::Signed).to_string(), "ytdlp:signed");
        assert_eq!(
            Way::Ytdlp(YtdlpRun::Anonymous).to_string(),
            "ytdlp:anonymous"
        );
        assert_eq!(
            serde_json::to_string(&d).unwrap(),
            r#"{"direct":{"client":"Android VR 1.61"}}"#
        );
        assert_eq!(
            serde_json::to_string(&Way::Ytdlp(YtdlpRun::Anonymous)).unwrap(),
            r#"{"ytdlp":"anonymous"}"#
        );
        assert_eq!(
            serde_json::to_string(&ChainMode::YtdlpOnly).unwrap(),
            r#""ytdlpOnly""#
        );
        assert_eq!(ChainMode::default(), ChainMode::Auto);
    }

    // ---- fake tiers ----

    #[derive(Clone, Copy)]
    enum Ans {
        Ok,
        RateLimited,
        Unavailable,
        Unplayable,
        NoUrl,
        Network,
        Parse,
    }

    fn gone(kind: UnplayableKind, reason: &str) -> YtError {
        YtError::Unplayable(Unplayable { kind, reason: reason.into() })
    }

    fn direct_err(a: Ans) -> YtError {
        match a {
            Ans::Ok => unreachable!(),
            Ans::RateLimited => YtError::RateLimited,
            Ans::Unavailable => unavailable("Private video"),
            Ans::Unplayable => gone(UnplayableKind::Copyright, "direct text"),
            Ans::NoUrl => no_direct_url(),
            Ans::Network => YtError::Network("down".into()),
            Ans::Parse => YtError::Parse("bad json".into()),
        }
    }

    #[derive(Default)]
    struct FakeDirect {
        script: Mutex<HashMap<String, Ans>>,
        fail_all: Mutex<Option<Ans>>,
        calls: Mutex<Vec<String>>,
        cache: Mutex<HashMap<String, ResolvedStream>>,
        invalidated: Mutex<Vec<String>>,
        gate: Mutex<Option<Arc<Notify>>>,
        yields: usize,
        active: AtomicUsize,
        max_active: AtomicUsize,
    }

    impl FakeDirect {
        fn failing(a: Ans) -> Arc<Self> {
            let f = Self::default();
            *f.fail_all.lock().unwrap() = Some(a);
            Arc::new(f)
        }
        fn script(&self, id: &str, a: Ans) {
            self.script.lock().unwrap().insert(id.to_owned(), a);
        }
        fn calls(&self) -> Vec<String> {
            self.calls.lock().unwrap().clone()
        }
    }

    impl DirectTier for FakeDirect {
        fn resolve<'a>(&'a self, id: &'a TrackId) -> DirectFuture<'a> {
            Box::pin(async move {
                self.calls.lock().unwrap().push(id.to_string());
                let now = self.active.fetch_add(1, Ordering::SeqCst) + 1;
                self.max_active.fetch_max(now, Ordering::SeqCst);
                let gate = self.gate.lock().unwrap().clone();
                if let Some(g) = gate {
                    g.notified().await;
                }
                for _ in 0..self.yields {
                    tokio::task::yield_now().await;
                }
                self.active.fetch_sub(1, Ordering::SeqCst);
                let ans = self
                    .script
                    .lock()
                    .unwrap()
                    .get(id.as_str())
                    .copied()
                    .or(*self.fail_all.lock().unwrap())
                    .unwrap_or(Ans::Ok);
                match ans {
                    Ans::Ok => Ok((stream(id.as_str()), "Fake VR 1".to_owned())),
                    a => Err(direct_err(a)),
                }
            })
        }

        fn cached(&self, id: &TrackId) -> Option<ResolvedStream> {
            self.cache.lock().unwrap().get(id.as_str()).cloned()
        }

        fn invalidate(&self, id: &TrackId) {
            self.invalidated.lock().unwrap().push(id.to_string());
        }
    }

    #[derive(Clone, Copy)]
    enum Fb {
        Ok(YtdlpRun),
        /// A broadcast: the answer is an HLS playlist.
        Live(YtdlpRun),
        Tool,
        Unavailable,
        Unplayable,
        Auth,
        Network,
        RateLimited,
    }

    #[derive(Default)]
    struct FakeFallback {
        script: Mutex<HashMap<String, Fb>>,
        calls: Mutex<Vec<Vec<String>>>,
        cache: Mutex<HashMap<String, ResolvedStream>>,
        invalidated: Mutex<Vec<String>>,
    }

    impl FakeFallback {
        fn script(&self, id: &str, a: Fb) {
            self.script.lock().unwrap().insert(id.to_owned(), a);
        }
        fn calls(&self) -> Vec<Vec<String>> {
            self.calls.lock().unwrap().clone()
        }
    }

    impl FallbackTier for FakeFallback {
        fn resolve<'a>(&'a self, ids: &'a [TrackId]) -> FallbackFuture<'a> {
            Box::pin(async move {
                self.calls
                    .lock()
                    .unwrap()
                    .push(ids.iter().map(|i| i.to_string()).collect());
                tokio::task::yield_now().await;
                ids.iter()
                    .map(|i| {
                        let a = self
                            .script
                            .lock()
                            .unwrap()
                            .get(i.as_str())
                            .copied()
                            .unwrap_or(Fb::Ok(YtdlpRun::Anonymous));
                        let r = match a {
                            Fb::Ok(run) => Ok((stream(i.as_str()), run)),
                            Fb::Live(run) => Ok((
                                ResolvedStream {
                                    container: Container::Hls,
                                    itag: 234,
                                    duration_ms: 0,
                                    ..stream(i.as_str())
                                },
                                run,
                            )),
                            Fb::Tool => Err(YtError::Tool("boom".into())),
                            Fb::Unavailable => Err(unavailable("Video removed")),
                            Fb::Unplayable => Err(gone(UnplayableKind::Removed, "yt-dlp text")),
                            Fb::RateLimited => Err(YtError::RateLimited),
                            Fb::Auth => Err(YtError::Auth),
                            Fb::Network => Err(YtError::Network("offline".into())),
                        };
                        (i.clone(), r)
                    })
                    .collect()
            })
        }

        fn cached(&self, id: &TrackId) -> Option<ResolvedStream> {
            self.cache.lock().unwrap().get(id.as_str()).cloned()
        }

        fn invalidate(&self, id: &TrackId) {
            self.invalidated.lock().unwrap().push(id.to_string());
        }
    }

    /// A clock the test moves by hand.
    #[derive(Clone)]
    struct TestClock {
        base: Instant,
        offset: Arc<Mutex<Duration>>,
    }

    impl TestClock {
        fn new() -> Self {
            Self {
                base: Instant::now(),
                offset: Arc::new(Mutex::new(Duration::ZERO)),
            }
        }
        fn advance(&self, d: Duration) {
            *self.offset.lock().unwrap() += d;
        }
        fn clock(&self) -> impl Fn() -> Instant + Send + Sync + 'static {
            let me = self.clone();
            move || me.base + *me.offset.lock().unwrap()
        }
    }

    struct Rig {
        chain: ChainResolver,
        direct: Arc<FakeDirect>,
        fallback: Arc<FakeFallback>,
        time: TestClock,
    }

    fn rig_with(direct: Arc<FakeDirect>) -> Rig {
        let fallback = Arc::new(FakeFallback::default());
        let time = TestClock::new();
        let chain = ChainResolver::new(direct.clone(), fallback.clone()).with_clock(time.clock());
        Rig {
            chain,
            direct,
            fallback,
            time,
        }
    }

    fn rig() -> Rig {
        rig_with(Arc::new(FakeDirect::default()))
    }

    impl Rig {
        fn strikes(&self) -> u32 {
            lock(&self.chain.state).health.strikes
        }
        fn in_memo(&self, id: &TrackId) -> bool {
            lock(&self.chain.state).memo.contains(id)
        }
    }

    // ---- the chain ----

    #[tokio::test]
    async fn direct_ok_never_calls_the_fallback() {
        let r = rig();
        let a = tid(1);
        let s = r.chain.resolve_one(&a).await.unwrap();
        assert_eq!(s, stream(a.as_str()));
        assert_eq!(r.direct.calls(), vec![a.to_string()]);
        assert!(r.fallback.calls().is_empty());
        assert_eq!(
            r.chain.way_of(&a),
            Some(Way::Direct {
                client: "Fake VR 1".into()
            })
        );
        assert!(!r.in_memo(&a));
    }

    #[tokio::test]
    async fn a_live_id_the_direct_tier_cannot_answer_falls_through_to_ytdlp_which_answers_hls() {
        let r = rig_with(FakeDirect::failing(Ans::NoUrl));
        r.fallback.script("live0000001", Fb::Live(YtdlpRun::Anonymous));
        let a = id("live0000001");
        let s = r.chain.resolve_one(&a).await.expect("the fallback answers the broadcast");
        assert_eq!(s.container, Container::Hls);
        assert!(s.is_live());
        assert_eq!(s.duration_ms, 0);
        assert_eq!(r.direct.calls(), vec![a.to_string()]);
        assert_eq!(r.fallback.calls(), vec![vec![a.to_string()]]);
        assert_eq!(r.chain.way_of(&a), Some(Way::Ytdlp(YtdlpRun::Anonymous)));
    }

    #[tokio::test]
    async fn every_direct_error_kind_falls_through_to_the_fallback() {
        for kind in [
            Ans::RateLimited,
            Ans::Unavailable,
            Ans::NoUrl,
            Ans::Network,
            Ans::Parse,
        ] {
            let r = rig_with(FakeDirect::failing(kind));
            let a = tid(1);
            let s = r
                .chain
                .resolve_one(&a)
                .await
                .expect("direct must not decide");
            assert_eq!(s, stream(a.as_str()));
            assert_eq!(r.fallback.calls(), vec![vec![a.to_string()]]);
            assert_eq!(r.chain.way_of(&a), Some(Way::Ytdlp(YtdlpRun::Anonymous)));
        }
    }

    #[tokio::test]
    async fn a_fallback_success_adds_to_the_memo_and_a_strike() {
        let r = rig_with(FakeDirect::failing(Ans::RateLimited));
        let a = tid(1);
        r.chain.resolve_one(&a).await.unwrap();
        assert!(r.in_memo(&a));
        assert_eq!(r.strikes(), 1);
    }

    #[tokio::test]
    async fn a_fallback_failure_adds_neither() {
        let r = rig_with(FakeDirect::failing(Ans::Network));
        let a = tid(1);
        r.fallback.script(a.as_str(), Fb::Network);
        let e = r.chain.resolve_one(&a).await.unwrap_err();
        assert!(matches!(e, YtError::Network(_)), "{e:?}");
        assert!(!r.in_memo(&a));
        assert_eq!(r.strikes(), 0);
        assert!(!r.chain.direct_paused());
        assert!(r.chain.last_served().is_none());
    }

    #[tokio::test]
    async fn a_failure_of_both_shows_the_most_telling_reason() {
        // Direct has YouTube's reason, yt-dlp only a tool error.
        let r = rig_with(FakeDirect::failing(Ans::Unavailable));
        let a = tid(1);
        r.fallback.script(a.as_str(), Fb::Tool);
        let e = r.chain.resolve_one(&a).await.unwrap_err();
        assert!(
            matches!(e, YtError::Unavailable(ref s) if s == "Private video"),
            "{e:?}"
        );
        // A dead sign-in still shows as one.
        r.fallback.script(a.as_str(), Fb::Auth);
        let e = r.chain.resolve_one(&a).await.unwrap_err();
        assert!(matches!(e, YtError::Auth), "{e:?}");
        // yt-dlp's own reason beats a bot check of direct's.
        let r = rig_with(FakeDirect::failing(Ans::RateLimited));
        r.fallback.script(a.as_str(), Fb::Unavailable);
        let e = r.chain.resolve_one(&a).await.unwrap_err();
        assert!(
            matches!(e, YtError::Unavailable(ref s) if s == "Video removed"),
            "{e:?}"
        );
        // Without a direct attempt (yt-dlp only) the error is yt-dlp's.
        let r = rig();
        r.chain.set_mode(ChainMode::YtdlpOnly);
        r.fallback.script(a.as_str(), Fb::Tool);
        let e = r.chain.resolve_one(&a).await.unwrap_err();
        assert!(matches!(e, YtError::Tool(_)), "{e:?}");
    }

    #[test]
    fn pick_error_table_for_a_refusal_for_good() {
        let direct = || Some(gone(UnplayableKind::Copyright, "direct text"));
        // Direct wins over yt-dlp saying nothing.
        for weak in [YtError::Tool("boom".into()), YtError::Parse("bad".into()), crate::resolver::no_data()] {
            match pick_error(direct(), weak) {
                YtError::Unplayable(u) => assert_eq!((u.kind, u.reason.as_str()), (UnplayableKind::Copyright, "direct text")),
                other => panic!("{other:?}"),
            }
        }
        // yt-dlp's rate limit, network error and dead sign-in win: nothing is marked.
        for strong in [YtError::RateLimited, YtError::Network("x".into()), YtError::Auth] {
            let e = pick_error(direct(), strong);
            assert!(e.unplayable().is_none(), "{e:?}");
        }
        // yt-dlp's transient Unavailable wins too (the chain stays conservative).
        let e = pick_error(direct(), unavailable("Video unavailable"));
        assert!(matches!(e, YtError::Unavailable(_)), "{e:?}");
        // yt-dlp's own verdict is kept, whatever direct said.
        let e = pick_error(direct(), gone(UnplayableKind::Region, "yt-dlp text"));
        assert!(matches!(&e, YtError::Unplayable(u) if u.kind == UnplayableKind::Region), "{e:?}");
        let e = pick_error(None, gone(UnplayableKind::Region, "yt-dlp text"));
        assert!(e.unplayable().is_some());
        let e = pick_error(Some(unavailable("Private video")), gone(UnplayableKind::Removed, "t"));
        assert!(e.unplayable().is_some(), "{e:?}");
        // No direct verdict and yt-dlp saying nothing: nothing to mark.
        let e = pick_error(None, YtError::Tool("boom".into()));
        assert!(e.unplayable().is_none());
    }

    #[tokio::test]
    async fn the_chain_still_asks_ytdlp_after_a_direct_verdict_and_keeps_it_only_if_ytdlp_says_nothing() {
        let a = tid(1);
        // yt-dlp crashes: direct's refusal for good is the answer.
        let r = rig_with(FakeDirect::failing(Ans::Unplayable));
        r.fallback.script(a.as_str(), Fb::Tool);
        let e = r.chain.resolve_one(&a).await.unwrap_err();
        assert!(matches!(&e, YtError::Unplayable(u) if u.reason == "direct text"), "{e:?}");
        assert_eq!(r.fallback.calls().len(), 1, "direct never decides: yt-dlp was asked");
        // yt-dlp is rate limited: no mark.
        r.fallback.script(a.as_str(), Fb::RateLimited);
        let e = r.chain.resolve_one(&a).await.unwrap_err();
        assert!(matches!(e, YtError::RateLimited), "{e:?}");
        // yt-dlp has its own verdict.
        r.fallback.script(a.as_str(), Fb::Unplayable);
        let e = r.chain.resolve_one(&a).await.unwrap_err();
        assert!(matches!(&e, YtError::Unplayable(u) if u.reason == "yt-dlp text"), "{e:?}");
        // yt-dlp plays it: no error at all.
        r.fallback.script(a.as_str(), Fb::Ok(YtdlpRun::Anonymous));
        assert!(r.chain.resolve_one(&a).await.is_ok());
    }

    #[tokio::test]
    async fn a_remembered_track_skips_direct() {
        let r = rig_with(FakeDirect::failing(Ans::RateLimited));
        let a = tid(1);
        r.chain.resolve_one(&a).await.unwrap();
        assert_eq!(r.direct.calls().len(), 1);
        r.chain.resolve_one(&a).await.unwrap();
        assert_eq!(r.direct.calls().len(), 1, "memo: no second direct call");
        assert_eq!(r.fallback.calls().len(), 2);
        // Going straight to yt-dlp adds no strike.
        assert_eq!(r.strikes(), 1);
    }

    #[tokio::test]
    async fn three_strikes_pause_direct_for_fifteen_minutes() {
        let r = rig_with(FakeDirect::failing(Ans::RateLimited));
        for n in 0..3 {
            r.chain.resolve_one(&tid(n)).await.unwrap();
        }
        assert!(r.chain.direct_paused());
        assert_eq!(r.direct.calls().len(), 3);
        // New tracks go straight to yt-dlp.
        r.chain.resolve_one(&tid(10)).await.unwrap();
        assert_eq!(r.direct.calls().len(), 3);
        r.time.advance(DIRECT_PAUSE - Duration::from_secs(1));
        r.chain.resolve_one(&tid(11)).await.unwrap();
        assert_eq!(r.direct.calls().len(), 3, "15 min - 1 s: still paused");
        r.time.advance(Duration::from_secs(1));
        r.chain.resolve_one(&tid(12)).await.unwrap();
        assert_eq!(r.direct.calls().len(), 4, "15 min: asked again");
        assert!(!r.chain.direct_paused());
    }

    #[tokio::test]
    async fn a_direct_success_resets_the_strikes() {
        let r = rig_with(FakeDirect::failing(Ans::RateLimited));
        r.direct.script(tid(2).as_str(), Ans::Ok);
        for n in [0, 1, 2, 3, 4] {
            r.chain.resolve_one(&tid(n)).await.unwrap();
        }
        // fail, fail, ok (reset), fail, fail: never three in a row.
        assert!(!r.chain.direct_paused());
        assert_eq!(r.strikes(), 2);
        r.chain.resolve_one(&tid(5)).await.unwrap();
        assert!(r.chain.direct_paused());
    }

    #[tokio::test]
    async fn a_ytdlp_failure_adds_no_strike() {
        let r = rig_with(FakeDirect::failing(Ans::Network));
        for n in 0..5 {
            r.fallback.script(tid(n).as_str(), Fb::Network);
            r.chain.resolve_one(&tid(n)).await.unwrap_err();
        }
        assert_eq!(r.strikes(), 0);
        assert!(!r.chain.direct_paused(), "offline must not pause direct");
    }

    #[tokio::test]
    async fn ytdlp_only_makes_no_direct_calls_and_no_strikes() {
        let r = rig_with(FakeDirect::failing(Ans::RateLimited));
        r.chain.set_mode(ChainMode::YtdlpOnly);
        assert_eq!(r.chain.mode(), ChainMode::YtdlpOnly);
        for n in 0..5 {
            r.chain.resolve_one(&tid(n)).await.unwrap();
        }
        assert!(r.direct.calls().is_empty());
        assert_eq!(r.strikes(), 0);
        assert!(!r.chain.direct_paused());
        assert_eq!(lock(&r.chain.state).memo.len(), 0);
        r.chain.set_mode(ChainMode::Auto);
        r.chain.resolve_one(&tid(9)).await.unwrap();
        assert_eq!(r.direct.calls().len(), 1);
    }

    #[tokio::test]
    async fn a_batch_sends_its_direct_failures_to_one_fallback_call() {
        let r = rig();
        let ids: Vec<TrackId> = (0..7).map(tid).collect();
        r.direct.script(tid(2).as_str(), Ans::RateLimited);
        r.direct.script(tid(5).as_str(), Ans::NoUrl);
        let res = r.chain.resolve_batch(&ids).await;
        assert_eq!(res.len(), 7);
        for (i, (rid, s)) in res.iter().enumerate() {
            assert_eq!(*rid, ids[i], "input order");
            assert_eq!(s.as_ref().unwrap(), &stream(ids[i].as_str()));
        }
        assert_eq!(
            r.fallback.calls(),
            vec![vec![tid(2).to_string(), tid(5).to_string()]]
        );
        assert_eq!(r.direct.calls().len(), 7);
        assert_eq!(
            r.chain.way_of(&tid(2)),
            Some(Way::Ytdlp(YtdlpRun::Anonymous))
        );
        assert_eq!(
            r.chain.way_of(&tid(3)),
            Some(Way::Direct {
                client: "Fake VR 1".into()
            })
        );
    }

    #[tokio::test]
    async fn a_batch_resolves_every_id_not_just_the_first() {
        let r = rig();
        let ids: Vec<TrackId> = (0..4).map(tid).collect();
        let res = r.chain.resolve_batch(&ids).await;
        assert_eq!(res.len(), 4);
        assert!(res.iter().all(|(_, s)| s.is_ok()));
        assert_eq!(r.direct.calls().len(), 4);
    }

    #[tokio::test]
    async fn duplicate_ids_in_a_batch_are_resolved_once_and_answered_each() {
        let r = rig();
        let (a, b) = (tid(1), tid(2));
        let ids = [a.clone(), b.clone(), a.clone()];
        let res = r.chain.resolve_batch(&ids).await;
        assert_eq!(res.len(), 3);
        assert_eq!(res[0].0, a);
        assert_eq!(res[1].0, b);
        assert_eq!(res[2].0, a);
        assert!(res.iter().all(|(_, s)| s.is_ok()));
        assert_eq!(r.direct.calls().len(), 2);
    }

    #[tokio::test]
    async fn an_empty_batch_is_an_empty_result() {
        let r = rig();
        assert!(r.chain.resolve_batch(&[]).await.is_empty());
        assert!(r.direct.calls().is_empty());
        assert!(r.fallback.calls().is_empty());
    }

    #[tokio::test]
    async fn concurrent_resolves_of_one_id_share_one_direct_call() {
        let d = Arc::new(FakeDirect {
            yields: 5,
            ..FakeDirect::default()
        });
        let r = rig_with(d);
        let a = tid(1);
        let (x, y, z) = tokio::join!(
            r.chain.resolve_one(&a),
            r.chain.resolve_one(&a),
            r.chain.resolve_batch(std::slice::from_ref(&a))
        );
        assert!(x.is_ok() && y.is_ok() && z[0].1.is_ok());
        assert_eq!(r.direct.calls().len(), 1);
        assert!(lock(&r.chain.inflight).is_empty());
    }

    #[tokio::test]
    async fn concurrent_resolves_share_the_failure_too() {
        let d = FakeDirect::failing(Ans::RateLimited);
        let r = rig_with(d);
        let a = tid(1);
        r.fallback.script(a.as_str(), Fb::Tool);
        let (x, y) = tokio::join!(r.chain.resolve_one(&a), r.chain.resolve_one(&a));
        assert!(matches!(x, Err(YtError::Tool(_))));
        assert!(matches!(y, Err(YtError::Tool(_))));
        assert_eq!(r.fallback.calls().len(), 1);
    }

    #[tokio::test]
    async fn a_dropped_resolve_lets_its_waiter_retry() {
        let gate = Arc::new(Notify::new());
        let d = Arc::new(FakeDirect::default());
        *d.gate.lock().unwrap() = Some(gate.clone());
        let r = rig_with(d);
        let a = tid(1);
        let first = tokio::time::timeout(Duration::from_millis(50), r.chain.resolve_one(&a));
        let waiter = async {
            tokio::task::yield_now().await;
            assert!(lock(&r.chain.inflight).contains_key(&a));
            // Lets the retry through once the first call is cut off.
            tokio::time::sleep(Duration::from_millis(100)).await;
            gate.notify_one();
            r.chain.resolve_one(&a).await
        };
        let (first, waited) = tokio::join!(first, waiter);
        assert!(first.is_err(), "the first call is cut off");
        assert!(waited.is_ok());
        assert!(lock(&r.chain.inflight).is_empty());
    }

    #[tokio::test]
    async fn at_most_three_direct_resolves_run_at_once() {
        let d = Arc::new(FakeDirect {
            yields: 4,
            ..FakeDirect::default()
        });
        let r = rig_with(d);
        let ids: Vec<TrackId> = (0..8).map(tid).collect();
        let res = r.chain.resolve_batch(&ids).await;
        assert!(res.iter().all(|(_, s)| s.is_ok()));
        assert_eq!(
            r.direct.max_active.load(Ordering::SeqCst),
            DIRECT_CONCURRENCY
        );
        assert_eq!(r.direct.calls().len(), 8);
    }

    #[tokio::test]
    async fn invalidate_reaches_both_tiers() {
        let r = rig();
        let a = tid(1);
        r.chain.invalidate(&a);
        assert_eq!(*r.direct.invalidated.lock().unwrap(), vec![a.to_string()]);
        assert_eq!(*r.fallback.invalidated.lock().unwrap(), vec![a.to_string()]);
        // Nothing was resolved: no refused-link effect.
        assert!(!r.in_memo(&a));
        assert_eq!(r.strikes(), 0);
    }

    #[tokio::test]
    async fn a_direct_link_refused_within_two_minutes_goes_to_the_memo_with_a_strike() {
        let r = rig();
        let a = tid(1);
        r.chain.resolve_one(&a).await.unwrap();
        r.time.advance(Duration::from_secs(119));
        r.chain.invalidate(&a);
        assert!(r.in_memo(&a));
        assert_eq!(r.strikes(), 1);
        // The next resolve goes to yt-dlp.
        r.chain.resolve_one(&a).await.unwrap();
        assert_eq!(r.direct.calls().len(), 1);
        assert_eq!(r.fallback.calls().len(), 1);
        assert_eq!(r.chain.way_of(&a), Some(Way::Ytdlp(YtdlpRun::Anonymous)));
    }

    #[tokio::test]
    async fn a_direct_link_that_died_after_two_minutes_is_ordinary_expiry() {
        let r = rig();
        let a = tid(1);
        r.chain.resolve_one(&a).await.unwrap();
        r.time.advance(Duration::from_secs(121));
        r.chain.invalidate(&a);
        assert!(!r.in_memo(&a));
        assert_eq!(r.strikes(), 0);
        r.chain.resolve_one(&a).await.unwrap();
        assert_eq!(r.direct.calls().len(), 2, "direct is asked again");
    }

    #[tokio::test]
    async fn refused_links_count_towards_the_pause_and_only_once_each() {
        let r = rig();
        for n in 0..3 {
            r.chain.resolve_one(&tid(n)).await.unwrap();
        }
        for n in 0..2 {
            r.chain.invalidate(&tid(n));
            // A second invalidate of the same link is not another refusal.
            r.chain.invalidate(&tid(n));
        }
        assert!(!r.chain.direct_paused(), "two refusals: strikes 2");
        assert_eq!(r.strikes(), 2);
        r.chain.invalidate(&tid(2));
        assert!(r.chain.direct_paused());
    }

    #[tokio::test]
    async fn ok_then_refused_again_and_again_reaches_the_pause() {
        let r = rig();
        for n in 0..3 {
            // The link is given (a success), then refused right away.
            r.chain.resolve_one(&tid(n)).await.unwrap();
            r.chain.invalidate(&tid(n));
            r.time.advance(Duration::from_secs(5));
            if n < 2 {
                assert!(!r.chain.direct_paused(), "after {} refusals", n + 1);
                assert_eq!(r.strikes(), n as u32 + 1);
            }
        }
        assert!(r.chain.direct_paused(), "ok/refused x3 pauses direct");
        // New tracks now go straight to yt-dlp.
        r.chain.resolve_one(&tid(9)).await.unwrap();
        assert_eq!(r.direct.calls().len(), 3);
    }

    #[tokio::test]
    async fn a_refused_link_brings_back_the_strikes_its_success_cleared() {
        let r = rig_with(FakeDirect::failing(Ans::RateLimited));
        r.direct.script(tid(2).as_str(), Ans::Ok);
        r.chain.resolve_one(&tid(0)).await.unwrap();
        r.chain.resolve_one(&tid(1)).await.unwrap();
        assert_eq!(r.strikes(), 2);
        r.chain.resolve_one(&tid(2)).await.unwrap();
        assert_eq!(r.strikes(), 0, "a success clears them at once");
        r.time.advance(Duration::from_secs(30));
        r.chain.invalidate(&tid(2));
        assert!(r.chain.direct_paused(), "2 earlier strikes + the refusal");
    }

    #[tokio::test]
    async fn a_success_that_survives_two_minutes_really_resets() {
        let r = rig_with(FakeDirect::failing(Ans::RateLimited));
        r.direct.script(tid(2).as_str(), Ans::Ok);
        r.chain.resolve_one(&tid(0)).await.unwrap();
        r.chain.resolve_one(&tid(1)).await.unwrap();
        r.chain.resolve_one(&tid(2)).await.unwrap();
        r.time.advance(Duration::from_secs(121));
        // The link only ran out: ordinary expiry, no strike, and the old strikes stay cleared.
        r.chain.invalidate(&tid(2));
        assert_eq!(r.strikes(), 0);
        assert!(!r.in_memo(&tid(2)));
        r.chain.resolve_one(&tid(3)).await.unwrap();
        r.chain.resolve_one(&tid(4)).await.unwrap();
        assert!(!r.chain.direct_paused(), "two new strikes only");
        assert_eq!(r.strikes(), 2);
    }

    #[test]
    fn health_refused_restores_the_cleared_strikes() {
        let t0 = Instant::now();
        let mut h = DirectHealth::default();
        h.strike(t0);
        h.strike(t0);
        let before = h.success();
        assert_eq!((before, h.strikes), (2, 0));
        assert!(h.refused(t0, before), "2 + 1 = 3");
        assert!(!h.allows(t0));
        // Without earlier strikes a refusal is just one.
        let mut h = DirectHealth::default();
        let before = h.success();
        assert!(!h.refused(t0, before));
        assert_eq!(h.strikes, 1);
        // Strikes made since are kept, not lowered to `before`.
        let mut h = DirectHealth::default();
        h.strike(t0);
        h.success();
        h.strike(t0);
        h.strike(t0);
        assert!(h.refused(t0, 1));
    }

    #[tokio::test]
    async fn a_ytdlp_link_refused_is_not_a_direct_strike() {
        let r = rig_with(FakeDirect::failing(Ans::Network));
        let a = tid(1);
        r.chain.resolve_one(&a).await.unwrap();
        let strikes = r.strikes();
        r.chain.invalidate(&a);
        assert_eq!(r.strikes(), strikes);
    }

    #[tokio::test]
    async fn cached_comes_from_either_tier_and_never_stale() {
        let r = rig();
        let (a, b, c) = (tid(1), tid(2), tid(3));
        assert!(r.chain.cached(&a).is_none());
        r.direct
            .cache
            .lock()
            .unwrap()
            .insert(a.to_string(), stream("d"));
        r.fallback
            .cache
            .lock()
            .unwrap()
            .insert(b.to_string(), stream("f"));
        let stale = ResolvedStream {
            expires_at: 1,
            ..stream("old")
        };
        r.fallback
            .cache
            .lock()
            .unwrap()
            .insert(c.to_string(), stale);
        assert_eq!(r.chain.cached(&a), Some(stream("d")));
        assert_eq!(r.chain.cached(&b), Some(stream("f")));
        assert!(
            r.chain.cached(&c).is_none(),
            "stale entries are not handed out"
        );
        // A cached link is returned without any tier being asked, and is not "served".
        let res = r.chain.resolve_batch(&[a.clone(), b.clone()]).await;
        assert!(res.iter().all(|(_, s)| s.is_ok()));
        assert!(r.direct.calls().is_empty());
        assert!(r.fallback.calls().is_empty());
        assert!(r.chain.last_served().is_none());
        // The stale one is resolved afresh.
        r.chain.resolve_one(&c).await.unwrap();
        assert_eq!(r.direct.calls(), vec![c.to_string()]);
    }

    #[tokio::test]
    async fn a_mode_change_during_a_direct_resolve_applies_to_the_next_one() {
        let gate = Arc::new(Notify::new());
        let d = Arc::new(FakeDirect::default());
        *d.gate.lock().unwrap() = Some(gate.clone());
        let r = rig_with(d);
        let (a, b) = (tid(1), tid(2));
        let switcher = async {
            while r.direct.calls().is_empty() {
                tokio::task::yield_now().await;
            }
            r.chain.set_mode(ChainMode::YtdlpOnly);
            gate.notify_one();
        };
        let (res, ()) = tokio::join!(r.chain.resolve_one(&a), switcher);
        assert!(res.is_ok());
        assert_eq!(
            r.chain.way_of(&a),
            Some(Way::Direct {
                client: "Fake VR 1".into()
            })
        );
        r.chain.resolve_one(&b).await.unwrap();
        assert_eq!(
            r.direct.calls(),
            vec![a.to_string()],
            "the next one follows the new mode"
        );
        assert_eq!(r.chain.way_of(&b), Some(Way::Ytdlp(YtdlpRun::Anonymous)));
    }

    #[tokio::test]
    async fn last_served_and_way_of_for_every_way() {
        let r = rig();
        let (d, s, an) = (tid(1), tid(2), tid(3));
        r.direct.script(s.as_str(), Ans::RateLimited);
        r.direct.script(an.as_str(), Ans::RateLimited);
        r.fallback.script(s.as_str(), Fb::Ok(YtdlpRun::Signed));
        r.fallback.script(an.as_str(), Fb::Ok(YtdlpRun::Anonymous));

        r.chain.resolve_one(&d).await.unwrap();
        let last = r.chain.last_served().unwrap();
        assert_eq!(last.track_id, d);
        assert_eq!(
            last.way,
            Way::Direct {
                client: "Fake VR 1".into()
            }
        );
        assert!(last.at_ms > 0);

        r.chain.resolve_one(&s).await.unwrap();
        assert_eq!(
            r.chain.last_served().unwrap().way,
            Way::Ytdlp(YtdlpRun::Signed)
        );
        r.chain.resolve_one(&an).await.unwrap();
        let last = r.chain.last_served().unwrap();
        assert_eq!(
            (last.track_id, last.way),
            (an.clone(), Way::Ytdlp(YtdlpRun::Anonymous))
        );

        assert_eq!(
            r.chain.way_of(&d),
            Some(Way::Direct {
                client: "Fake VR 1".into()
            })
        );
        assert_eq!(r.chain.way_of(&s), Some(Way::Ytdlp(YtdlpRun::Signed)));
        assert_eq!(r.chain.way_of(&an), Some(Way::Ytdlp(YtdlpRun::Anonymous)));
        assert_eq!(r.chain.way_of(&tid(99)), None);
    }

    #[tokio::test]
    async fn an_unsafe_id_goes_straight_to_the_fallback() {
        let r = rig();
        let bad = id("../evil");
        r.chain.resolve_one(&bad).await.unwrap();
        assert!(r.direct.calls().is_empty());
        assert_eq!(r.fallback.calls().len(), 1);
        assert_eq!(r.strikes(), 0);
        assert!(!r.in_memo(&bad));
    }

    #[tokio::test]
    async fn the_memo_never_outgrows_its_cap_in_a_run() {
        let r = rig_with(FakeDirect::failing(Ans::RateLimited));
        // Fill the memo past its cap directly, then check a resolve still works.
        {
            let now = Instant::now();
            let mut st = lock(&r.chain.state);
            for n in 0..(MEMO_CAP + 5) {
                st.memo.add(tid(n), now);
            }
            assert_eq!(st.memo.len(), MEMO_CAP);
        }
        let first = tid(0);
        assert!(
            !r.in_memo(&first),
            "dropped, so direct is tried for it again"
        );
        r.chain.resolve_one(&first).await.unwrap();
        assert_eq!(r.direct.calls(), vec![first.to_string()]);
        assert_eq!(lock(&r.chain.state).memo.len(), MEMO_CAP);
    }

    #[tokio::test]
    async fn a_mixed_batch_sends_memo_ids_and_direct_failures_in_one_call() {
        let r = rig();
        let ids: Vec<TrackId> = (0..4).map(tid).collect();
        lock(&r.chain.state)
            .memo
            .add(ids[1].clone(), Instant::now());
        r.direct.script(ids[3].as_str(), Ans::Parse);
        let res = r.chain.resolve_batch(&ids).await;
        assert!(res.iter().all(|(_, s)| s.is_ok()));
        assert_eq!(
            r.direct.calls(),
            vec![ids[0].to_string(), ids[2].to_string(), ids[3].to_string()]
        );
        assert_eq!(
            r.fallback.calls(),
            vec![vec![ids[1].to_string(), ids[3].to_string()]]
        );
        // Only the direct failure got a strike (and joined the memo).
        assert_eq!(r.strikes(), 1);
        assert!(r.in_memo(&ids[3]));
        assert!(!r.in_memo(&ids[0]) && !r.in_memo(&ids[2]));
    }

    #[test]
    fn the_generic_no_stream_error_is_recognised() {
        match no_direct_url() {
            YtError::Unavailable(s) => assert!(!s.is_empty()),
            other => panic!("{other:?}"),
        }
    }
}

/// The real tiers together: [`VisitedDirect`] against a local fake of the player API and
/// [`StreamResolver`] running a fake `yt-dlp.cmd`. Nothing here goes online.
#[cfg(all(test, windows))]
mod integration {
    use super::*;
    use crate::direct::{DEFAULT_CLIENTS, DirectResolver, parse_clients};
    use crate::visitor::Visitor;
    use serde_json::Value;
    use std::path::PathBuf;
    use std::sync::atomic::AtomicUsize;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    const TRACK: &str = "aaaaaaaaaaa";

    fn id(s: &str) -> TrackId {
        TrackId::new(s)
    }

    fn fixture(name: &str) -> Value {
        let path = format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"));
        serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
    }

    /// A local fake of the player API that answers every request with `body`; counts them.
    async fn serve(body: Value) -> (String, Arc<AtomicUsize>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let hits = Arc::new(AtomicUsize::new(0));
        let count = hits.clone();
        let body = body.to_string();
        tokio::spawn(async move {
            loop {
                let Ok((mut sock, _)) = listener.accept().await else {
                    return;
                };
                count.fetch_add(1, Ordering::SeqCst);
                let body = body.clone();
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 8192];
                    let _ = sock.read(&mut buf).await;
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = sock.write_all(resp.as_bytes()).await;
                });
            }
        });
        (format!("http://{addr}"), hits)
    }

    struct Rig {
        chain: ChainResolver,
        dir: PathBuf,
        direct_hits: Arc<AtomicUsize>,
        clients: usize,
        hook_calls: Arc<AtomicUsize>,
        hook_failed: Arc<Mutex<Vec<usize>>>,
    }

    impl Rig {
        async fn new(player_answer: Value) -> Self {
            let (api, direct_hits) = serve(player_answer).await;
            let clients = parse_clients(DEFAULT_CLIENTS).unwrap();
            let n = clients.len();
            let direct =
                DirectResolver::new(reqwest::Client::new(), clients, "en", "US").with_api(api);
            let visitor =
                Visitor::new(Box::new(|_| Box::pin(async { Some("visitor".to_owned()) })));
            let visited = Arc::new(VisitedDirect::new(direct, visitor));

            // A yt-dlp that logs its call and prints the fixture batch.
            let dir = std::env::temp_dir().join(format!("mixtape-yt-chain-{}", fastrand::u64(..)));
            std::fs::create_dir_all(&dir).unwrap();
            let batch = format!(
                "{}/tests/fixtures/ytdlp_batch.jsonl",
                env!("CARGO_MANIFEST_DIR")
            );
            std::fs::copy(batch, dir.join("batch.jsonl")).unwrap();
            let script = dir.join("yt-dlp.cmd");
            std::fs::write(
                &script,
                "@echo off\r\necho %* >> \"%~dp0calls.txt\"\r\ntype \"%~dp0batch.jsonl\"\r\n",
            )
            .unwrap();
            let ytdlp = Arc::new(StreamResolver::new(
                script,
                "deno.exe".into(),
                dir.join("tmp"),
            ));
            let hook_calls = Arc::new(AtomicUsize::new(0));
            let hook_failed = Arc::new(Mutex::new(Vec::new()));
            {
                let (calls, failed) = (hook_calls.clone(), hook_failed.clone());
                ytdlp.set_batch_hook(move |ids, _| {
                    calls.fetch_add(1, Ordering::SeqCst);
                    failed.lock().unwrap().push(ids.len());
                });
            }
            Self {
                chain: ChainResolver::new(visited, ytdlp),
                dir,
                direct_hits,
                clients: n,
                hook_calls,
                hook_failed,
            }
        }

        fn ytdlp_runs(&self) -> usize {
            std::fs::read_to_string(self.dir.join("calls.txt"))
                .map(|s| s.lines().count())
                .unwrap_or(0)
        }
    }

    impl Drop for Rig {
        fn drop(&mut self) {
            std::fs::remove_dir_all(&self.dir).ok();
        }
    }

    #[tokio::test]
    async fn an_ok_player_answer_never_runs_ytdlp_nor_fires_the_hook() {
        let r = Rig::new(fixture("player_ok.json")).await;
        let s = r.chain.resolve_one(&id(TRACK)).await.unwrap();
        assert_eq!(s.itag, 251);
        assert_eq!(r.ytdlp_runs(), 0, "yt-dlp must not start");
        assert_eq!(
            r.hook_calls.load(Ordering::SeqCst),
            0,
            "the batch hook is for yt-dlp runs"
        );
        assert_eq!(
            r.direct_hits.load(Ordering::SeqCst),
            1,
            "the first client answered"
        );
        assert!(matches!(
            r.chain.way_of(&id(TRACK)),
            Some(Way::Direct { .. })
        ));
    }

    #[tokio::test]
    async fn login_required_on_every_client_runs_ytdlp_once_and_fires_the_hook_once() {
        let r = Rig::new(fixture("player_unplayable.json")).await;
        let s = r.chain.resolve_one(&id(TRACK)).await.unwrap();
        assert_eq!(s.itag, 140, "the fake yt-dlp's answer for this id");
        assert_eq!(
            r.direct_hits.load(Ordering::SeqCst),
            r.clients,
            "every client was asked"
        );
        assert_eq!(r.ytdlp_runs(), 1);
        assert_eq!(r.hook_calls.load(Ordering::SeqCst), 1);
        assert_eq!(
            *r.hook_failed.lock().unwrap(),
            vec![0],
            "no failed ids in that batch"
        );
        assert_eq!(
            r.chain.way_of(&id(TRACK)),
            Some(Way::Ytdlp(YtdlpRun::Anonymous))
        );
        assert!(lock(&r.chain.state).memo.contains(&id(TRACK)));
    }

    #[tokio::test]
    async fn a_bot_check_on_every_client_falls_through_to_ytdlp_too() {
        let r = Rig::new(fixture("player_bot.json")).await;
        let s = r.chain.resolve_one(&id(TRACK)).await.unwrap();
        assert_eq!(s.itag, 140);
        assert_eq!(r.ytdlp_runs(), 1);
        assert_eq!(r.hook_calls.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn a_memo_track_goes_straight_to_ytdlp_on_the_next_resolve() {
        let r = Rig::new(fixture("player_unplayable.json")).await;
        // The fixture's link for this id carries no `expire`, so it is cached for hours:
        // forget it, as the player does after a refused link.
        r.chain.resolve_one(&id(TRACK)).await.unwrap();
        r.chain.invalidate(&id(TRACK));
        let hits = r.direct_hits.load(Ordering::SeqCst);
        r.chain.resolve_one(&id(TRACK)).await.unwrap();
        assert_eq!(
            r.direct_hits.load(Ordering::SeqCst),
            hits,
            "direct is skipped"
        );
        assert_eq!(r.ytdlp_runs(), 2);
    }
}
