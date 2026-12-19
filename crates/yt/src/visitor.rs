//! `visitorData` for the direct stream clients (Android VR, visionOS, Android Reel). Without it
//! YouTube answers them with a bot check, so every resolve makes sure one is known first, and
//! a bot check fetches a fresh one once and tries again.
//!
//! Ported from mixtape-android (`src-tauri/src/visitor.rs`) with the same behaviour; the phone
//! keeps its own copy until it moves to this one.

use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

use mixtape_core::TrackId;

use crate::direct::DirectResolver;
use crate::innertube::InnerTube;
use crate::resolver::ResolvedStream;
use crate::{Result, YtError};

/// A bot check soon after a fetch is not the visitor's fault: no new fetch then.
pub const REFRESH_AFTER: Duration = Duration::from_secs(60);

pub type FetchFuture = Pin<Box<dyn Future<Output = Option<String>> + Send>>;
pub type Fetch = Box<dyn Fn(TrackId) -> FetchFuture + Send + Sync>;

/// The shared `visitorData`, fetched once however many resolves ask at the same time.
pub struct Visitor {
    value: RwLock<Option<String>>,
    /// Bumped by every fetch, so concurrent bot checks refresh it once.
    generation: AtomicU64,
    fetched_at: Mutex<Option<Instant>>,
    fetching: tokio::sync::Mutex<()>,
    fetch: Fetch,
}

impl Visitor {
    /// Takes it from `next` for the track about to be resolved (works signed out). Give it an
    /// `InnerTube` that never gets cookies, so the direct clients see nothing of the account.
    pub fn from_innertube(yt: Arc<InnerTube>) -> Arc<Self> {
        Self::new(Box::new(move |id| {
            let yt = yt.clone();
            Box::pin(async move {
                match yt.track_info(&id).await {
                    Ok(info) => info.visitor_data,
                    Err(e) => {
                        tracing::warn!(%id, error = %e, "no visitorData from YouTube");
                        None
                    }
                }
            })
        }))
    }

    pub fn new(fetch: Fetch) -> Arc<Self> {
        Arc::new(Self {
            value: RwLock::new(None),
            generation: AtomicU64::new(0),
            fetched_at: Mutex::new(None),
            fetching: tokio::sync::Mutex::new(()),
            fetch,
        })
    }

    pub fn current(&self) -> Option<String> {
        self.value.read().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// One seen in another answer (a link's track lookup); kept unless one is known.
    pub fn offer(&self, v: Option<String>) {
        let mut cur = self.value.write().unwrap_or_else(|e| e.into_inner());
        if cur.is_none() && v.is_some() {
            *cur = v;
        }
    }

    async fn run_fetch(&self, id: &TrackId) -> Option<String> {
        let v = (self.fetch)(id.clone()).await;
        *self.fetched_at.lock().unwrap_or_else(|e| e.into_inner()) = Some(Instant::now());
        self.generation.fetch_add(1, Ordering::SeqCst);
        if v.is_some() {
            *self.value.write().unwrap_or_else(|e| e.into_inner()) = v.clone();
        }
        v.or_else(|| self.current())
    }

    /// Fetches one in the background at startup, so the first play does not wait for it.
    /// Needs a running tokio runtime.
    pub fn warm(self: &Arc<Self>, id: TrackId) {
        let me = self.clone();
        tokio::spawn(async move {
            me.ensure(&id).await;
        });
    }

    /// The known one, or one fetched now (once, however many callers wait); with the
    /// generation it belongs to.
    pub async fn ensure(&self, id: &TrackId) -> (Option<String>, u64) {
        if let Some(v) = self.current() {
            return (Some(v), self.generation.load(Ordering::SeqCst));
        }
        let _g = self.fetching.lock().await;
        if self.current().is_none() {
            self.run_fetch(id).await;
        }
        (self.current(), self.generation.load(Ordering::SeqCst))
    }

    /// After a bot check with the one of generation `seen`: a fresh one, unless another call
    /// already fetched one since (that one is returned) or the last fetch was less than
    /// [`REFRESH_AFTER`] ago (`None`: give up).
    pub async fn refresh_after_bot_check(&self, id: &TrackId, seen: u64) -> Option<String> {
        let _g = self.fetching.lock().await;
        if self.generation.load(Ordering::SeqCst) != seen {
            return self.current();
        }
        let recent = self
            .fetched_at
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_some_and(|t| t.elapsed() < REFRESH_AFTER);
        if recent {
            return None;
        }
        self.run_fetch(id).await
    }
}

/// The direct clients with the shared `visitorData`: ensures a visitor, asks the clients and,
/// on a bot check, refreshes the visitor once and asks again.
pub struct VisitedDirect {
    pub direct: DirectResolver,
    pub visitor: Arc<Visitor>,
}

impl VisitedDirect {
    pub fn new(direct: DirectResolver, visitor: Arc<Visitor>) -> Self {
        Self { direct, visitor }
    }

    /// The stream of `id` and the name of the client that gave it. Asks YouTube every time;
    /// callers look at [`DirectResolver::cached`] first.
    pub async fn resolve(&self, id: &TrackId) -> Result<(ResolvedStream, String)> {
        let (v, seen) = self.visitor.ensure(id).await;
        self.direct.set_visitor_data(v);
        match self.direct.resolve_with_client(id).await {
            Err(YtError::RateLimited) => match self.visitor.refresh_after_bot_check(id, seen).await
            {
                Some(v) => {
                    tracing::info!(%id, "bot check: trying again with a fresh visitorData");
                    self.direct.set_visitor_data(Some(v));
                    self.direct.resolve_with_client(id).await
                }
                None => Err(YtError::RateLimited),
            },
            r => r,
        }
    }

    pub fn cached(&self, id: &TrackId) -> Option<ResolvedStream> {
        self.direct.cached(id)
    }

    pub fn invalidate(&self, id: &TrackId) {
        use crate::resolver::Resolve;
        self.direct.invalidate(id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::direct::{DEFAULT_CLIENTS, parse_clients};
    use serde_json::Value;
    use std::sync::atomic::AtomicUsize;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    fn fixture(name: &str) -> Value {
        let path = format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"));
        serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
    }

    /// A visitor whose fetch answers with `answers` in turn (then `None`), counting fetches.
    fn visitor(answers: Vec<&'static str>) -> (Arc<Visitor>, Arc<AtomicUsize>) {
        let fetches = Arc::new(AtomicUsize::new(0));
        let f = fetches.clone();
        let v = Visitor::new(Box::new(move |_| {
            let n = f.fetch_add(1, Ordering::SeqCst);
            let v = answers.get(n).map(|s| s.to_string());
            Box::pin(async move {
                // Lets concurrent callers pile up behind the fetch.
                tokio::task::yield_now().await;
                v
            })
        }));
        (v, fetches)
    }

    fn age(v: &Visitor) {
        *v.fetched_at.lock().unwrap() = Some(Instant::now() - REFRESH_AFTER * 2);
    }

    #[tokio::test]
    async fn ten_concurrent_ensures_fetch_once() {
        let (v, fetches) = visitor(vec!["good"]);
        let id = TrackId::new("a");
        let results = futures_join(10, |_| {
            let v = v.clone();
            let id = id.clone();
            async move { v.ensure(&id).await }
        })
        .await;
        assert_eq!(fetches.load(Ordering::SeqCst), 1);
        assert!(
            results
                .iter()
                .all(|(val, g)| val.as_deref() == Some("good") && *g == 1)
        );
    }

    /// Runs `n` copies of `f` concurrently on spawned tasks.
    async fn futures_join<T, F, Fut>(n: usize, f: F) -> Vec<T>
    where
        T: Send + 'static,
        F: Fn(usize) -> Fut,
        Fut: Future<Output = T> + Send + 'static,
    {
        let handles: Vec<_> = (0..n).map(|i| tokio::spawn(f(i))).collect();
        let mut out = Vec::new();
        for h in handles {
            out.push(h.await.unwrap());
        }
        out
    }

    #[tokio::test]
    async fn a_bot_check_refreshes_once_per_generation() {
        let (v, fetches) = visitor(vec!["first", "second", "third"]);
        let id = TrackId::new("a");
        let (_, seen) = v.ensure(&id).await;
        age(&v);
        // Two bot checks that both saw generation `seen`: one fetch, both get the new value.
        let a = v.refresh_after_bot_check(&id, seen).await;
        let b = v.refresh_after_bot_check(&id, seen).await;
        assert_eq!(a.as_deref(), Some("second"));
        assert_eq!(b.as_deref(), Some("second"));
        assert_eq!(fetches.load(Ordering::SeqCst), 2);
        // A bot check of the new generation, once it is old enough, fetches again.
        age(&v);
        let (_, seen2) = v.ensure(&id).await;
        assert_eq!(
            v.refresh_after_bot_check(&id, seen2).await.as_deref(),
            Some("third")
        );
        assert_eq!(fetches.load(Ordering::SeqCst), 3);
    }

    #[tokio::test]
    async fn no_refresh_within_sixty_seconds_of_the_last_fetch() {
        let (v, fetches) = visitor(vec!["first", "second"]);
        let id = TrackId::new("a");
        let (_, seen) = v.ensure(&id).await;
        assert!(v.refresh_after_bot_check(&id, seen).await.is_none());
        assert_eq!(fetches.load(Ordering::SeqCst), 1);
        assert_eq!(v.current().as_deref(), Some("first"));
        // Just inside the window still gives up, just outside fetches.
        *v.fetched_at.lock().unwrap() =
            Some(Instant::now() - (REFRESH_AFTER - Duration::from_secs(1)));
        assert!(v.refresh_after_bot_check(&id, seen).await.is_none());
        *v.fetched_at.lock().unwrap() =
            Some(Instant::now() - (REFRESH_AFTER + Duration::from_secs(1)));
        assert_eq!(
            v.refresh_after_bot_check(&id, seen).await.as_deref(),
            Some("second")
        );
    }

    #[tokio::test]
    async fn a_failed_fetch_leaves_none_and_keeps_an_old_value() {
        let (v, fetches) = visitor(vec![]);
        let id = TrackId::new("a");
        let (val, _) = v.ensure(&id).await;
        assert!(val.is_none());
        assert!(v.current().is_none());
        // Nothing known: the next ensure tries again.
        v.ensure(&id).await;
        assert_eq!(fetches.load(Ordering::SeqCst), 2);

        // A failed refresh keeps the value that was there.
        let (v, _) = visitor(vec!["kept"]);
        let (_, seen) = v.ensure(&id).await;
        age(&v);
        assert_eq!(
            v.refresh_after_bot_check(&id, seen).await.as_deref(),
            Some("kept")
        );
        assert_eq!(v.current().as_deref(), Some("kept"));
    }

    #[test]
    fn offer_keeps_a_known_one() {
        let v = Visitor::new(Box::new(|_| Box::pin(async { None })));
        v.offer(None);
        assert!(v.current().is_none());
        v.offer(Some("a".into()));
        v.offer(Some("b".into()));
        assert_eq!(v.current().as_deref(), Some("a"));
    }

    /// A local fake of the player API: answers request `n` with `bodies[n]` (the last repeats);
    /// counts requests.
    async fn serve(bodies: Vec<Value>) -> (String, Arc<AtomicUsize>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let hits = Arc::new(AtomicUsize::new(0));
        let count = hits.clone();
        tokio::spawn(async move {
            loop {
                let Ok((mut sock, _)) = listener.accept().await else {
                    return;
                };
                let n = count.fetch_add(1, Ordering::SeqCst);
                let body = bodies[n.min(bodies.len() - 1)].to_string();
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

    fn visited(api: String, v: Arc<Visitor>) -> (VisitedDirect, usize) {
        let clients = parse_clients(DEFAULT_CLIENTS).unwrap();
        let n = clients.len();
        let direct = DirectResolver::new(reqwest::Client::new(), clients, "en", "US").with_api(api);
        (VisitedDirect::new(direct, v), n)
    }

    #[tokio::test]
    async fn bot_check_then_ok_gives_the_stream_after_one_refresh() {
        let n = parse_clients(DEFAULT_CLIENTS).unwrap().len();
        // The first round (every client) is a bot check, the second answers.
        let mut bodies = vec![fixture("player_bot.json"); n];
        bodies.push(fixture("player_ok.json"));
        let (api, hits) = serve(bodies).await;
        let (v, fetches) = visitor(vec!["stale", "fresh"]);
        // Pretend the first fetch is old enough to be refreshed: it happens inside `ensure`.
        let (vd, _) = visited(api, v.clone());
        v.ensure(&TrackId::new("dQw4w9WgXcQ")).await;
        age(&v);
        let (s, client) = vd.resolve(&TrackId::new("dQw4w9WgXcQ")).await.unwrap();
        assert_eq!(s.itag, 251);
        assert!(!client.is_empty());
        assert_eq!(fetches.load(Ordering::SeqCst), 2, "one refresh");
        assert_eq!(v.current().as_deref(), Some("fresh"));
        assert_eq!(hits.load(Ordering::SeqCst), n + 1);
    }

    #[tokio::test]
    async fn a_bot_check_inside_the_window_is_returned_without_a_second_round() {
        let n = parse_clients(DEFAULT_CLIENTS).unwrap().len();
        let (api, hits) = serve(vec![fixture("player_bot.json")]).await;
        let (v, fetches) = visitor(vec!["stale", "fresh"]);
        let (vd, _) = visited(api, v);
        let e = vd.resolve(&TrackId::new("dQw4w9WgXcQ")).await.unwrap_err();
        assert!(matches!(e, YtError::RateLimited), "{e:?}");
        assert_eq!(fetches.load(Ordering::SeqCst), 1);
        assert_eq!(hits.load(Ordering::SeqCst), n);
    }

    #[tokio::test]
    async fn a_failed_visitor_fetch_still_asks_the_clients() {
        let (api, hits) = serve(vec![fixture("player_ok.json")]).await;
        let (v, fetches) = visitor(vec![]);
        let (vd, _) = visited(api, v.clone());
        let (s, _) = vd.resolve(&TrackId::new("dQw4w9WgXcQ")).await.unwrap();
        assert_eq!(s.itag, 251);
        assert_eq!(fetches.load(Ordering::SeqCst), 1);
        assert!(v.current().is_none());
        assert!(!vd.direct.has_visitor_data());
        assert_eq!(hits.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn an_unavailable_answer_is_not_retried_with_a_new_visitor() {
        let (api, _) = serve(vec![fixture("player_unplayable.json")]).await;
        let (v, fetches) = visitor(vec!["a", "b"]);
        let (vd, _) = visited(api, v);
        let e = vd.resolve(&TrackId::new("dQw4w9WgXcQ")).await.unwrap_err();
        assert!(
            matches!(&e, YtError::Unplayable(u) if u.kind == mixtape_core::UnplayableKind::Private),
            "a private video is a verdict, not a visitor problem: {e:?}"
        );
        assert_eq!(fetches.load(Ordering::SeqCst), 1);
    }
}
