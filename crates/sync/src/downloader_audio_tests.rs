//! The downloader with audio versions and removed tracks (spec 008): a local HTTP server stands
//! in for googlevideo, a fake resolver for the chain and a fake lookup for YouTube Music.

use super::*;
use crate::audio_source::{AudioMap, Checker, Lookup, MappedResolver};
use crate::test_http::{self, Mode};
use mixtape_artwork::CoverStore;
use mixtape_core::ArtistRef;
use mixtape_library::repo::TrackMeta;
use mixtape_yt::api::{VideoKind, YtTrack};
use mixtape_yt::radio::SeedVersions;
use mixtape_yt::resolver::{BatchFuture, Container, ResolveFuture};

const CLIP: &str = "clipAAAAAAA";
const AUDIO: &str = "audioBBBBBB";

fn id(s: &str) -> TrackId {
    TrackId::new(s)
}

type Log = Arc<Mutex<Vec<String>>>;

/// Videos the resolver answers as broadcasts.
#[derive(Default)]
struct Air {
    on: std::collections::HashSet<TrackId>,
    /// Their first link is an expired file link; by the next request they are on air.
    going: std::collections::HashSet<TrackId>,
}

/// Hands out the test server's URL for every id and logs what it was asked.
struct UrlResolver {
    url: String,
    expired: String,
    size: u64,
    log: Log,
    air: Arc<Mutex<Air>>,
}

impl Resolve for UrlResolver {
    fn resolve_one<'a>(&'a self, id: &'a TrackId) -> ResolveFuture<'a> {
        self.log.lock().unwrap().push(format!("resolve:{id}"));
        let mut stream = ResolvedStream {
            url: self.url.clone(),
            itag: 251,
            container: Container::Webm,
            size: Some(self.size),
            duration_ms: 1000,
            expires_at: u64::MAX,
        };
        let mut air = self.air.lock().unwrap();
        if air.on.contains(id) {
            stream = ResolvedStream {
                url: format!("{}.m3u8", self.url),
                itag: 234,
                container: Container::Hls,
                size: None,
                duration_ms: 0,
                ..stream
            };
        } else if air.going.remove(id) {
            stream.url = self.expired.clone();
            air.on.insert(id.clone());
        }
        Box::pin(async move { Ok(stream) })
    }

    fn invalidate(&self, _: &TrackId) {}

    fn resolve_batch<'a>(&'a self, ids: &'a [TrackId]) -> BatchFuture<'a> {
        Box::pin(async move {
            match ids.first() {
                Some(id) => vec![(id.clone(), self.resolve_one(id).await)],
                None => Vec::new(),
            }
        })
    }
}

/// YouTube Music pairs every clip with `AUDIO`.
struct PairedLookup {
    log: Log,
}

impl Lookup for PairedLookup {
    async fn seed_versions(&self, clip: &TrackId) -> Result<SeedVersions, YtError> {
        self.log.lock().unwrap().push(format!("check:{clip}"));
        Ok(SeedVersions {
            seed_kind: VideoKind::Video,
            audio: Some(yt_track(AUDIO, VideoKind::Audio)),
        })
    }

    async fn search_songs(&self, _: &str) -> Result<Vec<YtTrack>, YtError> {
        Ok(Vec::new())
    }
}

fn yt_track(id_: &str, kind: VideoKind) -> YtTrack {
    YtTrack {
        id: id(id_),
        title: "Song".into(),
        artists: vec![ArtistRef {
            id: None,
            name: "Artist".into(),
        }],
        album: None,
        duration_ms: 200_000,
        thumbnail: None,
        kind,
        track_no: None,
        plays: None,
    }
}

/// Counts finished jobs and runs a closure once when a file is being analysed (just before its
/// commit), so a test can change the world at that exact moment.
#[derive(Default)]
struct TestHooks {
    finished: Mutex<Vec<TrackId>>,
    on_analyze: Mutex<Option<Box<dyn FnOnce() + Send>>>,
}

impl Hooks for TestHooks {
    fn analyze(&self, _: &Path) -> Analysis {
        if let Some(f) = self.on_analyze.lock().unwrap().take() {
            f();
        }
        Analysis::default()
    }
    fn progress(&self, _: &DownloadsProgress) {}
    fn finished(&self, track: &TrackId) {
        self.finished.lock().unwrap().push(track.clone());
    }
    fn auth_expired(&self) {}
    fn low_space(&self) {}
}

struct Rig {
    dir: tempfile::TempDir,
    db: Db,
    dl: Downloader,
    hooks: Arc<TestHooks>,
    log: Log,
    map: AudioMap,
    body: Arc<Vec<u8>>,
    air: Arc<Mutex<Air>>,
}

impl Rig {
    async fn new(mode: Mode) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open(&dir.path().join("t.db")).unwrap();
        let body = test_http::data(30_000);
        let server = test_http::serve(body.clone(), mode).await;
        let log: Log = Arc::default();
        let map = AudioMap::default();
        let air: Arc<Mutex<Air>> = Arc::default();
        let resolver: Arc<dyn Resolve> = Arc::new(MappedResolver::new(
            Arc::new(UrlResolver {
                url: server.base.clone(),
                expired: server.expired.clone(),
                size: body.len() as u64,
                log: log.clone(),
                air: air.clone(),
            }),
            map.clone(),
        ));
        let hooks = Arc::new(TestHooks::default());
        let dl = Downloader::start(
            &tokio::runtime::Handle::current(),
            db.clone(),
            resolver,
            reqwest::Client::new(),
            dir.path().to_path_buf(),
            hooks.clone(),
        );
        Self {
            dir,
            db,
            dl,
            hooks,
            log,
            map,
            body,
            air,
        }
    }

    fn marked_live(&self, tid: &str) -> bool {
        let key = id(tid);
        self.db.read(move |c| live::is_live(c, &key)).unwrap()
    }

    fn job_error(&self, job: i64) -> Option<String> {
        self.db
            .read(move |c| Ok(jobs::get(c, job)?.and_then(|j| j.error)))
            .unwrap()
    }

    /// Files in `library/` whose name starts with `tid` (the download or its partial file).
    fn library_files(&self, tid: &str) -> Vec<String> {
        let Ok(dir) = std::fs::read_dir(self.root().join("library")) else {
            return Vec::new();
        };
        dir.filter_map(|e| e.ok()?.file_name().into_string().ok())
            .filter(|n| n.starts_with(tid) && !n.ends_with(".src"))
            .collect()
    }

    fn root(&self) -> &Path {
        self.dir.path()
    }

    fn track(&self, tid: &str) {
        let meta = TrackMeta {
            id: id(tid),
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
        self.db
            .write(move |t| repo::upsert_track(t, &meta))
            .unwrap();
    }

    /// The audio version's own row and the clip pointing at it (the state after a check).
    fn found(&self) {
        self.track(AUDIO);
        self.db
            .write(|t| audio_source::set_found(t, &id(CLIP), &id(AUDIO)).map(|_| ()))
            .unwrap();
        self.map.reload(&self.db).unwrap();
    }

    fn queue(&self, tid: &str, source: &'static str) -> i64 {
        let tid = id(tid);
        self.db
            .write(move |t| jobs::enqueue(t, &tid, source))
            .unwrap()
            .expect("a job")
    }

    fn put_file(&self, tid: &str, rel: &str, location: FileLocation, content: &[u8]) {
        let full = self.root().join(rel);
        std::fs::create_dir_all(full.parent().unwrap()).unwrap();
        std::fs::write(&full, content).unwrap();
        let media = MediaFile {
            track_id: id(tid),
            path: rel.into(),
            container: "webm".into(),
            itag: Some(251),
            size_bytes: content.len() as u64,
            sample_rate: None,
            location,
        };
        self.db
            .write(move |t| repo::put_media_file(t, &media))
            .unwrap();
    }

    fn media(&self, tid: &str) -> Option<repo::MediaInfo> {
        let key = id(tid);
        self.db.read(move |c| repo::media_file(c, &key)).unwrap()
    }

    fn file_source(&self, tid: &str) -> Option<TrackId> {
        let key = id(tid);
        self.db
            .read(move |c| audio_source::file_source(c, &key))
            .unwrap()
    }

    fn job_status(&self, job: i64) -> Option<String> {
        self.db
            .read(move |c| Ok(jobs::get(c, job)?.map(|j| format!("{:?}", j.status))))
            .unwrap()
    }

    fn log(&self) -> Vec<String> {
        self.log.lock().unwrap().clone()
    }

    fn log_without_resolver(&self) -> Vec<String> {
        self.log()
            .into_iter()
            .filter(|l| !l.starts_with("resolve:"))
            .collect()
    }

    fn removed(&self, tid: &str) -> bool {
        let key = id(tid);
        self.db.read(move |c| removal::is_removed(c, &key)).unwrap()
    }
}

/// Polls `cond` for up to 15 s.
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

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unchecked_clip_is_checked_before_it_resolves_and_the_audio_version_is_downloaded() {
    let rig = Rig::new(Mode::Partial).await;
    rig.track(CLIP);
    rig.db
        .write(|t| {
            t.execute("UPDATE tracks SET liked = 1 WHERE id = ?1", [CLIP])
                .map(|_| ())
                .map_err(Into::into)
        })
        .unwrap();
    let job = rig.queue(CLIP, "liked");
    let covers = CoverStore::new(rig.root().join("covers"));
    let checker = Arc::new(Checker::new(
        Arc::new(PairedLookup {
            log: rig.log.clone(),
        }),
        rig.db.clone(),
        covers,
        rig.map.clone(),
    ));
    rig.dl.set_checker(checker);

    rig.dl.wake();
    until("the job", || rig.hooks.finished.lock().unwrap().len() == 1).await;

    // Check first, then resolve, and the resolver was asked for the audio version.
    assert_eq!(rig.log(), ["check:clipAAAAAAA", "resolve:audioBBBBBB"]);
    let media = rig.media(CLIP).unwrap();
    assert_eq!(media.path, "library/clipAAAAAAA~audioBBBBBB.webm");
    assert_eq!(
        std::fs::read(rig.root().join(&media.path)).unwrap(),
        *rig.body
    );
    assert_eq!(rig.file_source(CLIP), Some(id(AUDIO)));
    assert_eq!(rig.job_status(job).as_deref(), Some("Done"));
    let key = id(CLIP);
    let state = rig
        .db
        .read(move |c| Ok(repo::track(c, &key)?.unwrap().state))
        .unwrap();
    assert_eq!(state, mixtape_core::TrackState::Downloaded);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_track_that_needs_no_check_is_not_checked_and_keeps_its_plain_name() {
    let rig = Rig::new(Mode::Partial).await;
    rig.track(CLIP);
    // Known to be a song: not a candidate.
    rig.db
        .write(|t| audio_source::set_kind(t, &id(CLIP), audio_source::Kind::Audio))
        .unwrap();
    rig.queue(CLIP, "liked");
    let covers = CoverStore::new(rig.root().join("covers"));
    rig.dl.set_checker(Arc::new(Checker::new(
        Arc::new(PairedLookup {
            log: rig.log.clone(),
        }),
        rig.db.clone(),
        covers,
        rig.map.clone(),
    )));

    rig.dl.wake();
    until("the job", || rig.hooks.finished.lock().unwrap().len() == 1).await;

    assert!(
        rig.log_without_resolver().is_empty(),
        "no check ran: {:?}",
        rig.log()
    );
    assert_eq!(rig.media(CLIP).unwrap().path, "library/clipAAAAAAA.webm");
    assert_eq!(rig.file_source(CLIP), Some(id(CLIP)));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_replacement_deletes_the_old_file_only_after_the_new_one_is_committed() {
    let rig = Rig::new(Mode::Partial).await;
    rig.track(CLIP);
    rig.put_file(
        CLIP,
        "library/clipAAAAAAA.webm",
        FileLocation::Library,
        b"the clip",
    );
    rig.found();
    let old = rig.root().join("library/clipAAAAAAA.webm");
    let new = rig.root().join("library/clipAAAAAAA~audioBBBBBB.webm");
    let job = rig
        .db
        .write(|t| jobs::enqueue_replace(t, &id(CLIP), "audio"))
        .unwrap()
        .expect("a replacement job");
    // Just before the commit both files exist: the old one is still the track's.
    let (old2, new2, seen) = (old.clone(), new.clone(), Arc::new(Mutex::new(None)));
    let seen2 = seen.clone();
    *rig.hooks.on_analyze.lock().unwrap() = Some(Box::new(move || {
        *seen2.lock().unwrap() = Some((old2.is_file(), new2.is_file()));
    }));

    rig.dl.wake();
    until("the replacement", || {
        rig.hooks.finished.lock().unwrap().len() == 1
    })
    .await;

    assert_eq!(
        *seen.lock().unwrap(),
        Some((true, true)),
        "old kept until the commit"
    );
    assert!(!old.exists(), "deleted once the new row is in");
    assert_eq!(
        rig.media(CLIP).unwrap().path,
        "library/clipAAAAAAA~audioBBBBBB.webm"
    );
    assert_eq!(rig.file_source(CLIP), Some(id(AUDIO)));
    assert_eq!(rig.job_status(job).as_deref(), Some("Done"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failed_replacement_leaves_the_old_file_and_record() {
    let rig = Rig::new(Mode::Forbidden).await;
    rig.track(CLIP);
    rig.put_file(
        CLIP,
        "library/clipAAAAAAA.webm",
        FileLocation::Library,
        b"the clip",
    );
    rig.found();
    let job = rig
        .db
        .write(|t| jobs::enqueue_replace(t, &id(CLIP), "audio"))
        .unwrap()
        .unwrap();

    rig.dl.wake();
    until("the failure", || {
        rig.job_status(job).as_deref() == Some("Failed")
    })
    .await;

    assert_eq!(
        std::fs::read(rig.root().join("library/clipAAAAAAA.webm")).unwrap(),
        b"the clip"
    );
    assert_eq!(rig.media(CLIP).unwrap().path, "library/clipAAAAAAA.webm");
    assert_eq!(
        rig.file_source(CLIP),
        Some(id(CLIP)),
        "still the clip's file"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cancelling_a_track_stops_its_job_and_leaves_no_part_file() {
    let rig = Rig::new(Mode::Stall(5000)).await;
    rig.track(CLIP);
    let job = rig.queue(CLIP, "liked");
    let part = rig.root().join("library/clipAAAAAAA.webm.part");

    rig.dl.wake();
    until("bytes on disk", || {
        part.metadata().is_ok_and(|m| m.len() > 0)
    })
    .await;
    rig.dl.cancel_track(&id(CLIP));

    until("the job to go", || rig.job_status(job).is_none()).await;
    until("the part file to go", || !part.exists()).await;
    assert!(rig.media(CLIP).is_none());
    assert!(rig.hooks.finished.lock().unwrap().is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn pausing_still_keeps_the_part_file_for_a_resume() {
    let rig = Rig::new(Mode::Stall(5000)).await;
    rig.track(CLIP);
    rig.queue(CLIP, "liked");
    let part = rig.root().join("library/clipAAAAAAA.webm.part");

    rig.dl.wake();
    until("bytes on disk", || {
        part.metadata().is_ok_and(|m| m.len() > 0)
    })
    .await;
    rig.dl.pause();
    tokio::time::sleep(Duration::from_millis(300)).await;

    assert!(part.exists(), "only a removed track loses its partial file");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_tombstoned_track_is_not_promoted_from_the_cache_and_its_job_is_dropped() {
    let rig = Rig::new(Mode::Partial).await;
    rig.track(CLIP);
    rig.put_file(
        CLIP,
        "cache/clipAAAAAAA.webm",
        FileLocation::Cache,
        b"cached",
    );
    let job = rig.queue(CLIP, "liked");
    // A job that outlived the removal (the removal drops queued ones; this is the race).
    rig.db
        .write(|t| {
            t.execute(
                "INSERT INTO removed_tracks(track_id, removed_at) VALUES (?1, 1)",
                [CLIP],
            )
            .map(|_| ())
            .map_err(Into::into)
        })
        .unwrap();

    rig.dl.wake();
    until("the job to go", || rig.job_status(job).is_none()).await;

    assert!(
        rig.root().join("cache/clipAAAAAAA.webm").is_file(),
        "the cached copy stays where it is"
    );
    assert_eq!(rig.media(CLIP).unwrap().path, "cache/clipAAAAAAA.webm");
    assert!(rig.removed(CLIP));
    assert!(rig.log().is_empty(), "nothing resolved, nothing fetched");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_cached_copy_of_the_right_version_moves_into_the_library_without_a_download() {
    let rig = Rig::new(Mode::Partial).await;
    rig.track(CLIP);
    rig.put_file(
        CLIP,
        "cache/clipAAAAAAA.webm",
        FileLocation::Cache,
        b"cached",
    );
    let job = rig.queue(CLIP, "liked");

    rig.dl.wake();
    until("the job", || rig.job_status(job).as_deref() == Some("Done")).await;

    assert_eq!(rig.media(CLIP).unwrap().path, "library/clipAAAAAAA.webm");
    assert!(rig.log().is_empty(), "no network");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_cached_copy_of_the_wrong_version_is_not_promoted_and_the_right_one_is_downloaded() {
    let rig = Rig::new(Mode::Partial).await;
    rig.track(CLIP);
    rig.put_file(
        CLIP,
        "cache/clipAAAAAAA.webm",
        FileLocation::Cache,
        b"the clip, cached",
    );
    rig.found();
    let job = rig.queue(CLIP, "liked");

    rig.dl.wake();
    until("the download", || {
        rig.hooks.finished.lock().unwrap().len() == 1
    })
    .await;

    assert_eq!(rig.job_status(job).as_deref(), Some("Done"));
    let media = rig.media(CLIP).unwrap();
    assert_eq!(media.path, "library/clipAAAAAAA~audioBBBBBB.webm");
    assert_eq!(rig.log(), ["resolve:audioBBBBBB"]);
    assert!(
        !rig.root().join("cache/clipAAAAAAA.webm").exists(),
        "the wrong copy is gone"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_track_removed_while_it_downloads_keeps_no_file_and_no_record() {
    let rig = Rig::new(Mode::Partial).await;
    rig.track(CLIP);
    rig.queue(CLIP, "liked");
    let db = rig.db.clone();
    *rig.hooks.on_analyze.lock().unwrap() = Some(Box::new(move || {
        db.write(|t| {
            t.execute(
                "INSERT INTO removed_tracks(track_id, removed_at) VALUES (?1, 1)",
                [CLIP],
            )
            .map(|_| ())
            .map_err(Into::into)
        })
        .unwrap();
    }));

    rig.dl.wake();
    until("the file to be dropped", || {
        rig.hooks.on_analyze.lock().unwrap().is_none()
            && !rig.root().join("library/clipAAAAAAA.webm").exists()
    })
    .await;
    tokio::time::sleep(Duration::from_millis(200)).await;

    assert!(rig.media(CLIP).is_none());
    assert!(rig.hooks.finished.lock().unwrap().is_empty());
    assert!(rig.removed(CLIP));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_source_that_moves_during_a_download_queues_the_replacement() {
    let rig = Rig::new(Mode::Partial).await;
    rig.track(CLIP);
    rig.queue(CLIP, "liked");
    // The check finds the audio version while the clip's file is being analysed.
    let (db, map) = (rig.db.clone(), rig.map.clone());
    let audio_row = TrackMeta {
        id: id(AUDIO),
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
    *rig.hooks.on_analyze.lock().unwrap() = Some(Box::new(move || {
        db.write(move |t| repo::upsert_track(t, &audio_row)).unwrap();
        db.write(|t| audio_source::set_found(t, &id(CLIP), &id(AUDIO)).map(|_| ()))
            .unwrap();
        map.reload(&db).unwrap();
    }));

    rig.dl.wake();
    // Two files in the end: the clip's, then the audio version's replaces it.
    until("both downloads", || {
        rig.hooks.finished.lock().unwrap().len() == 2
    })
    .await;

    assert_eq!(
        rig.media(CLIP).unwrap().path,
        "library/clipAAAAAAA~audioBBBBBB.webm"
    );
    assert!(!rig.root().join("library/clipAAAAAAA.webm").exists());
    assert_eq!(rig.file_source(CLIP), Some(id(AUDIO)));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_broadcast_job_fails_with_the_reason_and_the_rest_of_the_batch_downloads() {
    let rig = Rig::new(Mode::Partial).await;
    rig.track(CLIP);
    rig.track(AUDIO);
    rig.air.lock().unwrap().on.insert(id(CLIP));
    let on_air = rig.queue(CLIP, "liked");
    let file = rig.queue(AUDIO, "liked");
    rig.dl.wake();
    until("both jobs", || {
        rig.job_status(on_air).as_deref() == Some("Failed")
            && rig.job_status(file).as_deref() == Some("Done")
    })
    .await;
    assert_eq!(rig.job_error(on_air).as_deref(), Some(live_refusal()));
    assert!(rig.marked_live(CLIP));
    assert!(rig.media(CLIP).is_none());
    assert_eq!(rig.library_files(CLIP), Vec::<String>::new(), "no partial file is claimed");
    let key = id(CLIP);
    let refused = rig.db.read(move |c| unplayable::get(c, &key, repo::now_ms())).unwrap();
    assert!(refused.is_none(), "a broadcast plays: it is not a refused track");
    assert_eq!(rig.media(AUDIO).unwrap().path, "library/audioBBBBBB.webm");
    assert!(!rig.marked_live(AUDIO));
    assert_eq!(*rig.hooks.finished.lock().unwrap(), [id(AUDIO)]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_file_answer_clears_the_live_mark() {
    let rig = Rig::new(Mode::Partial).await;
    rig.track(CLIP);
    rig.db
        .write(|t| live::set_live(t, &id(CLIP), true, 1))
        .unwrap();
    let job = rig.queue(CLIP, "liked");
    rig.dl.wake();
    until("the job", || rig.job_status(job).as_deref() == Some("Done")).await;
    assert!(!rig.marked_live(CLIP));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_video_that_is_on_air_by_the_fresh_link_fails_the_job_and_leaves_no_partial_file() {
    let rig = Rig::new(Mode::Partial).await;
    rig.track(CLIP);
    rig.air.lock().unwrap().going.insert(id(CLIP));
    let job = rig.queue(CLIP, "liked");
    rig.dl.wake();
    until("the job", || rig.job_status(job).as_deref() == Some("Failed")).await;
    assert_eq!(rig.job_error(job).as_deref(), Some(live_refusal()));
    assert!(rig.marked_live(CLIP));
    assert_eq!(rig.library_files(CLIP), Vec::<String>::new());
}
