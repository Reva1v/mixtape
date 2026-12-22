//! The downloader meets a permanent refusal from YouTube (spec 017): it marks the track and does
//! not retry. A temporary one (rate limit) keeps today's behaviour. No network: the resolver is
//! a fake and never hands out a URL.

use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};
use mixtape_core::{ArtistRef, UnplayableKind};
use mixtape_library::jobs::JobStatus;
use mixtape_library::repo::TrackMeta;
use mixtape_yt::resolver::{BatchFuture, ResolveFuture};

const VIDEO: &str = "baAsUR851Eg";

fn id(s: &str) -> TrackId {
    TrackId::new(s)
}

/// Fails every resolve with the error `make` builds, and counts the attempts.
struct Failing {
    make: fn() -> YtError,
    calls: AtomicUsize,
}

impl Resolve for Failing {
    fn resolve_one<'a>(&'a self, _: &'a TrackId) -> ResolveFuture<'a> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        let e = (self.make)();
        Box::pin(async move { Err(e) })
    }

    fn invalidate(&self, _: &TrackId) {}

    fn resolve_batch<'a>(&'a self, ids: &'a [TrackId]) -> BatchFuture<'a> {
        Box::pin(async move {
            let mut out = Vec::new();
            for i in ids.iter().take(1) {
                out.push((i.clone(), self.resolve_one(i).await));
            }
            out
        })
    }
}

#[derive(Default)]
struct Spy {
    unplayable: Mutex<Vec<(TrackId, UnplayableKind)>>,
    finished: AtomicUsize,
}

impl Hooks for Spy {
    fn analyze(&self, _: &Path) -> Analysis {
        Analysis::default()
    }
    fn progress(&self, _: &DownloadsProgress) {}
    fn finished(&self, _: &TrackId) {
        self.finished.fetch_add(1, Ordering::SeqCst);
    }
    fn auth_expired(&self) {}
    fn low_space(&self) {}
    fn unplayable(&self, track: &TrackId, why: &Unplayable) {
        self.unplayable
            .lock()
            .unwrap()
            .push((track.clone(), why.kind));
    }
}

struct Rig {
    _dir: tempfile::TempDir,
    db: Db,
    dl: Downloader,
    hooks: Arc<Spy>,
    resolver: Arc<Failing>,
    job: i64,
}

impl Rig {
    fn new(make: fn() -> YtError) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open(&dir.path().join("t.db")).unwrap();
        let meta = TrackMeta {
            id: id(VIDEO),
            title: "Song".into(),
            artists: vec![ArtistRef {
                id: None,
                name: "Artist".into(),
            }],
            album: None,
            track_no: None,
            duration_ms: 200_000,
            cover_key: None,
        };
        db.write(move |t| repo::upsert_track(t, &meta)).unwrap();
        let job = db
            .write(|t| jobs::enqueue(t, &id(VIDEO), "liked"))
            .unwrap()
            .expect("a job");
        let resolver = Arc::new(Failing {
            make,
            calls: AtomicUsize::new(0),
        });
        let hooks = Arc::new(Spy::default());
        let dl = Downloader::start(
            &tokio::runtime::Handle::current(),
            db.clone(),
            resolver.clone(),
            reqwest::Client::new(),
            dir.path().to_path_buf(),
            hooks.clone(),
        );
        Self {
            _dir: dir,
            db,
            dl,
            hooks,
            resolver,
            job,
        }
    }

    fn status(&self) -> JobStatus {
        let job = self.job;
        self.db
            .read(move |c| Ok(jobs::get(c, job)?.unwrap().status))
            .unwrap()
    }

    fn error(&self) -> Option<String> {
        let job = self.job;
        self.db
            .read(move |c| Ok(jobs::get(c, job)?.unwrap().error))
            .unwrap()
    }

    fn mark(&self) -> Option<Unplayable> {
        self.db
            .read(|c| unplayable::get(c, &id(VIDEO), repo::now_ms()))
            .unwrap()
    }
}

async fn until(what: &str, cond: impl Fn() -> bool) {
    let t = Instant::now();
    while !cond() {
        assert!(
            t.elapsed() < Duration::from_secs(15),
            "timed out waiting for {what}"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

fn copyright() -> YtError {
    YtError::Unplayable(Unplayable {
        kind: UnplayableKind::Copyright,
        reason: "This video is no longer available due to a copyright claim".into(),
    })
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_permanently_unplayable_track_is_marked_failed_and_not_retried() {
    let rig = Rig::new(copyright);
    rig.dl.wake();
    until("the job to fail", || rig.status() == JobStatus::Failed).await;

    // The mark is stored with the reason, the hook was called once, the job says why.
    let mark = rig.mark().expect("a mark");
    assert_eq!(mark.kind, UnplayableKind::Copyright);
    assert!(mark.reason.contains("copyright"));
    assert_eq!(
        rig.error().as_deref(),
        Some(UnplayableKind::Copyright.label())
    );
    assert_eq!(
        *rig.hooks.unplayable.lock().unwrap(),
        [(id(VIDEO), UnplayableKind::Copyright)]
    );
    assert_eq!(rig.hooks.finished.load(Ordering::SeqCst), 0);

    // No retry: more wake-ups and a pause for the pacer find nothing to do.
    rig.dl.wake();
    tokio::time::sleep(Duration::from_millis(600)).await;
    rig.dl.wake();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(
        rig.resolver.calls.load(Ordering::SeqCst),
        1,
        "resolved once, never again"
    );
    assert_eq!(rig.status(), JobStatus::Failed);
    assert_eq!(rig.hooks.unplayable.lock().unwrap().len(), 1);
    // The track stays remote (nothing was downloaded).
    let state = rig
        .db
        .read(|c| Ok(repo::track(c, &id(VIDEO))?.unwrap().state))
        .unwrap();
    assert_eq!(state, mixtape_core::TrackState::Remote);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn every_kind_is_stored_with_its_own_label() {
    for kind in [
        UnplayableKind::Private,
        UnplayableKind::Region,
        UnplayableKind::Removed,
    ] {
        fn make_private() -> YtError {
            YtError::Unplayable(Unplayable {
                kind: UnplayableKind::Private,
                reason: "p".into(),
            })
        }
        fn make_region() -> YtError {
            YtError::Unplayable(Unplayable {
                kind: UnplayableKind::Region,
                reason: "r".into(),
            })
        }
        fn make_removed() -> YtError {
            YtError::Unplayable(Unplayable {
                kind: UnplayableKind::Removed,
                reason: "x".into(),
            })
        }
        let make = match kind {
            UnplayableKind::Private => make_private,
            UnplayableKind::Region => make_region,
            _ => make_removed,
        };
        let rig = Rig::new(make);
        rig.dl.wake();
        until("the job to fail", || rig.status() == JobStatus::Failed).await;
        assert_eq!(rig.mark().map(|m| m.kind), Some(kind));
        assert_eq!(rig.error().as_deref(), Some(kind.label()));
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_rate_limit_still_requeues_the_job_and_marks_nothing() {
    let rig = Rig::new(|| YtError::RateLimited);
    rig.dl.wake();
    until("the first resolve", || {
        rig.resolver.calls.load(Ordering::SeqCst) >= 1
    })
    .await;
    tokio::time::sleep(Duration::from_millis(200)).await;

    assert_ne!(
        rig.status(),
        JobStatus::Failed,
        "a rate limit is not a failure of the job"
    );
    assert_eq!(rig.mark(), None);
    assert!(rig.hooks.unplayable.lock().unwrap().is_empty());
    assert_eq!(rig.hooks.finished.load(Ordering::SeqCst), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_ordinary_error_fails_the_job_without_a_mark() {
    let rig = Rig::new(|| YtError::Parse("boom".into()));
    rig.dl.wake();
    until("the job to fail", || rig.status() == JobStatus::Failed).await;
    assert_eq!(rig.mark(), None);
    assert!(rig.hooks.unplayable.lock().unwrap().is_empty());
}
