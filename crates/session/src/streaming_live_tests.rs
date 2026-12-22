//! The broadcast branch of [`AppStreams`]: a scripted resolver, a tiny HLS server on
//! 127.0.0.1 and a recording shell. No network beyond the loopback, no engine, no sound: a
//! source is only handed over, never opened.

use super::*;
use mixtape_library::{live, unplayable};
use mixtape_yt::YtError;
use mixtape_yt::resolver::{BatchFuture, ResolveFuture, ResolvedStream};
use std::collections::VecDeque;
use std::sync::atomic::AtomicUsize;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::oneshot;

const SEGMENT: &[u8] = include_bytes!("../../sync/tests/fixtures/live_seg_234_0.aac");
const ID: &str = "liveAAAAAAA";
const OTHER: &str = "otherBBBBBB";

fn id(s: &str) -> TrackId {
    TrackId::new(s)
}

/// The paths asked of the server, in order.
type Log = Arc<Mutex<Vec<String>>>;

struct Server {
    base: String,
    log: Log,
}

impl Server {
    /// `/on/…` a running broadcast, `/over/…` one with `#EXT-X-ENDLIST`, `/dead/…` an expired
    /// link (403), `/seg/…` its segments; anything else is 403 too.
    async fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let log: Log = Arc::default();
        let (seen, root) = (log.clone(), base.clone());
        tokio::spawn(async move {
            while let Ok((mut sock, _)) = listener.accept().await {
                let (seen, root) = (seen.clone(), root.clone());
                tokio::spawn(async move {
                    let mut head = Vec::new();
                    let mut tmp = [0u8; 1024];
                    while !head.windows(4).any(|w| w == b"\r\n\r\n") {
                        match sock.read(&mut tmp).await {
                            Ok(0) | Err(_) => return,
                            Ok(n) => head.extend_from_slice(&tmp[..n]),
                        }
                    }
                    let head = String::from_utf8_lossy(&head);
                    let path = head.split_whitespace().nth(1).unwrap_or("").to_owned();
                    seen.lock().unwrap().push(path.clone());
                    let playlist = |end: &str| {
                        let mut text = "#EXTM3U\n#EXT-X-TARGETDURATION:5\n#EXT-X-MEDIA-SEQUENCE:0\n"
                            .to_owned();
                        for seq in 0..3 {
                            text += &format!("#EXTINF:5.0,\n{root}/seg/{seq}.aac\n");
                        }
                        (text + end).into_bytes()
                    };
                    let (status, body) = if path.starts_with("/on/") {
                        ("200 OK", playlist(""))
                    } else if path.starts_with("/over/") {
                        ("200 OK", playlist("#EXT-X-ENDLIST\n"))
                    } else if path.starts_with("/seg/") {
                        ("200 OK", SEGMENT.to_vec())
                    } else {
                        ("403 Forbidden", Vec::new())
                    };
                    let mut out = format!(
                        "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    )
                    .into_bytes();
                    out.extend_from_slice(&body);
                    let _ = sock.write_all(&out).await;
                    let _ = sock.shutdown().await;
                });
            }
        });
        Self { base, log }
    }

    fn count(&self, path: &str) -> usize {
        self.log.lock().unwrap().iter().filter(|p| p.starts_with(path)).count()
    }

    fn requests(&self) -> usize {
        self.log.lock().unwrap().len()
    }
}

/// One answer of the resolver.
#[derive(Clone, Copy)]
enum Answer {
    /// A broadcast whose playlist is at this path.
    Live(&'static str),
    /// A file at this path.
    File(&'static str),
    Fail,
}

/// Gives `answers` in order, the last one for good.
struct Script {
    base: String,
    answers: Mutex<VecDeque<Answer>>,
    /// Holds every answer back until a permit is added.
    gate: Option<Arc<tokio::sync::Semaphore>>,
    resolved: AtomicUsize,
    invalidated: Mutex<Vec<TrackId>>,
}

impl Resolve for Script {
    fn resolve_one<'a>(&'a self, _: &'a TrackId) -> ResolveFuture<'a> {
        let answer = {
            let mut a = lock(&self.answers);
            if a.len() > 1 { a.pop_front() } else { a.front().copied() }
        };
        self.resolved.fetch_add(1, Ordering::SeqCst);
        Box::pin(async move {
            match &self.gate {
                Some(gate) => drop(gate.acquire().await),
                // One turn of the scheduler, so concurrent callers overlap.
                None => tokio::task::yield_now().await,
            }
            let stream = |path: &str, itag, container| ResolvedStream {
                url: format!("{}{path}", self.base),
                itag,
                container,
                size: None,
                duration_ms: 0,
                expires_at: u64::MAX,
            };
            match answer.expect("an answer") {
                Answer::Live(path) => Ok(stream(path, 234, Container::Hls)),
                Answer::File(path) => Ok(stream(path, 251, Container::Webm)),
                Answer::Fail => Err(YtError::Unavailable("not now".into())),
            }
        })
    }

    fn invalidate(&self, id: &TrackId) {
        lock(&self.invalidated).push(id.clone());
    }

    fn resolve_batch<'a>(&'a self, _: &'a [TrackId]) -> BatchFuture<'a> {
        Box::pin(async { Vec::new() })
    }
}

#[derive(Default)]
struct Recorder {
    ended: Arc<Mutex<Vec<TrackId>>>,
}

impl Shell for Recorder {
    fn cached(&self) {}

    fn live_ended(&self, id: &TrackId) {
        lock(&self.ended).push(id.clone());
    }
}

const ON: &str = "/on/index.m3u8";
const OVER: &str = "/over/index.m3u8";
const DEAD: &str = "/dead/index.m3u8";
const FILE: &str = "/file?clen=30000";

struct Rig {
    _dir: tempfile::TempDir,
    db: Db,
    server: Server,
    resolver: Arc<Script>,
    streams: Arc<AppStreams>,
    ended: Arc<Mutex<Vec<TrackId>>>,
}

impl Rig {
    async fn new(answers: &[Answer]) -> Self {
        Self::gated(answers, None).await
    }

    async fn gated(answers: &[Answer], gate: Option<Arc<tokio::sync::Semaphore>>) -> Self {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("cache")).unwrap();
        let db = Db::open(&dir.path().join("t.db")).unwrap();
        let server = Server::start().await;
        let resolver = Arc::new(Script {
            base: server.base.clone(),
            answers: Mutex::new(answers.iter().copied().collect()),
            gate,
            resolved: AtomicUsize::new(0),
            invalidated: Mutex::default(),
        });
        let shell = Recorder::default();
        let ended = shell.ended.clone();
        let streams = AppStreams::with_shell(
            Box::new(shell),
            tokio::runtime::Handle::current(),
            db.clone(),
            dir.path().to_path_buf(),
            resolver.clone(),
            AudioMap::default(),
            Arc::new(InnerTube::new("ru", "RU").unwrap()),
        );
        Self { _dir: dir, db, server, resolver, streams, ended }
    }

    /// `id` is the track that plays, as the player tells it.
    fn playing(&self, track: &str) {
        self.streams.prefetch(Some(&id(track)), &[]);
    }

    /// Asks as the player does.
    fn open(&self, track: &str) -> oneshot::Receiver<Result<Source, OpenError>> {
        let (tx, rx) = oneshot::channel();
        self.streams.open(&id(track), Box::new(move |res| drop(tx.send(res))));
        rx
    }

    fn marked(&self, track: &str) -> bool {
        self.db.read(|c| live::is_live(c, &id(track))).unwrap()
    }

    fn live(&self, track: &str) -> Option<Arc<LiveStream>> {
        match lock(&self.streams.active).get(&id(track)).and_then(|s| s.get()) {
            Some(Active::Live(l)) => Some(l.clone()),
            _ => None,
        }
    }

    fn ended(&self) -> Vec<TrackId> {
        lock(&self.ended).clone()
    }
}

async fn until(what: &str, done: impl Fn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(20);
    while !done() {
        assert!(Instant::now() < deadline, "timed out waiting: {what}");
        sleep(Duration::from_millis(20)).await;
    }
}

async fn answer(rx: oneshot::Receiver<Result<Source, OpenError>>) -> Result<Source, OpenError> {
    tokio::time::timeout(Duration::from_secs(20), rx).await.expect("no answer").expect("dropped")
}

#[tokio::test]
async fn a_broadcast_that_does_not_play_is_refused_without_a_fill_and_marked() {
    let rig = Rig::new(&[Answer::Live(ON)]).await;
    rig.playing(OTHER);
    assert!(!rig.marked(ID));
    let ahead = rig.streams.start(&id(ID), Want::Ahead).await.map(|_| ()).unwrap_err();
    assert_eq!(ahead.message, LIVE_NOT_AHEAD);
    assert_eq!(ahead.unplayable, None, "a broadcast is never a refused track");
    let started = std::time::Instant::now();
    let asked = rig.streams.start(&id(ID), Want::Now).await.map(|_| ()).unwrap_err();
    assert_eq!((asked.message.as_str(), asked.unplayable), (LIVE_NOT_AHEAD, None));
    assert!(started.elapsed() >= LIVE_CURRENT_GRACE, "the player's open waits to be named");
    assert!(rig.marked(ID), "the mark is set all the same");
    assert!(lock(&rig.streams.active).is_empty());
    assert_eq!(rig.server.requests(), 0, "no fill, so nothing was fetched");
    assert!(rig.db.read(|c| unplayable::get(c, &id(ID), repo::now_ms())).unwrap().is_none());
}

#[tokio::test]
async fn the_playing_broadcast_gets_a_live_source_even_before_the_prefetch_names_it() {
    let rig = Rig::new(&[Answer::Live(ON)]).await;
    // The player's order: it asks for the new current track, then tells what plays. Nothing
    // here holds the download back (as after a track that is on disk), so the resolver has
    // answered before the name arrives.
    let rx = rig.open(ID);
    sleep(Duration::from_millis(100)).await;
    rig.playing(ID);
    let src = answer(rx).await.expect("a source");
    assert!(src.is_live());
    assert!(rig.marked(ID));
    let l = rig.live(ID).expect("a live slot");
    until("three segments", || l.buffer.can_open()).await;
    assert_eq!(rig.server.count("/on/"), 1);
}

#[tokio::test]
async fn a_broadcast_is_never_lined_up_from_the_look_ahead() {
    let rig = Rig::new(&[Answer::Live(ON)]).await;
    rig.playing(ID);
    answer(rig.open(ID)).await.expect("a source");
    // The next one is a broadcast too: looked at, never followed.
    rig.streams.prefetch(Some(&id(ID)), &[id(OTHER)]);
    until("the look-ahead resolved it", || rig.marked(OTHER)).await;
    sleep(Duration::from_millis(200)).await;
    assert!(rig.live(OTHER).is_none());
    assert!(!lock(&rig.streams.active).contains_key(&id(OTHER)));
    assert!(rig.live(ID).is_some(), "the playing one goes on");
}

#[tokio::test]
async fn a_live_current_track_does_not_hold_back_the_next_download() {
    let rig = Rig::new(&[Answer::Live(ON)]).await;
    rig.playing(ID);
    let track = id(ID);
    let slot = lock(&rig.streams.active).entry(track.clone()).or_default().clone();
    assert!(!rig.streams.may_download(&id(OTHER)), "still resolving: the others wait");
    slot.get_or_try_init(|| rig.streams.begin(&track, Want::Now)).await.map(|_| ()).unwrap();
    assert!(rig.streams.may_download(&id(OTHER)));
}

#[tokio::test]
async fn a_file_answer_clears_the_mark_and_gives_an_ordinary_source() {
    let rig = Rig::new(&[Answer::File(FILE)]).await;
    rig.db.write(|t| live::set_live(t, &id(ID), true, 1)).unwrap();
    rig.playing(ID);
    let src = answer(rig.open(ID)).await.expect("a source");
    assert!(!src.is_live());
    assert!(!rig.marked(ID));
}

#[tokio::test]
async fn an_expired_size_request_that_resolves_to_a_broadcast_joins_it() {
    // No `clen`: the size is asked for, the server says 403, and the video is on air by now.
    let rig = Rig::new(&[Answer::File("/gone"), Answer::Live(ON)]).await;
    rig.playing(ID);
    let src = answer(rig.open(ID)).await.expect("a source");
    assert!(src.is_live());
    assert!(rig.marked(ID));
    assert_eq!(lock(&rig.resolver.invalidated).as_slice(), [id(ID)]);
}

#[tokio::test]
async fn an_expired_link_is_followed_at_the_fresh_one() {
    let rig = Rig::new(&[Answer::Live(DEAD), Answer::Live(ON)]).await;
    rig.playing(ID);
    let _src = answer(rig.open(ID)).await.expect("a source");
    let l = rig.live(ID).expect("a live slot");
    until("the fresh playlist fills the buffer", || l.buffer.can_open()).await;
    assert_eq!((rig.server.count("/dead/"), rig.server.count("/on/")), (1, 1));
    assert_eq!(lock(&rig.resolver.invalidated).as_slice(), [id(ID)], "the dead link is dropped");
    assert_eq!(l.buffer.state(), LiveState::Open);
    assert!(rig.marked(ID));
    assert!(rig.ended().is_empty());
}

#[tokio::test]
async fn an_expired_link_that_is_a_file_now_ends_the_broadcast() {
    let rig = Rig::new(&[Answer::Live(DEAD), Answer::File(FILE)]).await;
    rig.playing(ID);
    let _src = answer(rig.open(ID)).await.expect("a source");
    let l = rig.live(ID).expect("a live slot");
    until("the ended event", || !rig.ended().is_empty()).await;
    assert_eq!(rig.ended(), [id(ID)]);
    assert_eq!(l.buffer.state(), LiveState::Ended);
    assert!(rig.live(ID).is_none(), "the slot is free");
    assert!(!rig.marked(ID));
}

#[tokio::test]
async fn a_failed_refresh_is_tried_again() {
    let rig = Rig::new(&[Answer::Live(DEAD), Answer::Fail, Answer::Live(ON)]).await;
    rig.playing(ID);
    let _src = answer(rig.open(ID)).await.expect("a source");
    let l = rig.live(ID).expect("a live slot");
    let started = std::time::Instant::now();
    until("the second attempt fills the buffer", || l.buffer.can_open()).await;
    assert!(started.elapsed() >= LIVE_REFRESH_RETRY - Duration::from_secs(1), "after a pause");
    assert_eq!(rig.resolver.resolved.load(Ordering::SeqCst), 3);
    assert_eq!(l.buffer.state(), LiveState::Open);
}

#[tokio::test]
async fn an_ended_broadcast_frees_its_slot_and_the_next_open_joins_anew() {
    let rig = Rig::new(&[Answer::Live(OVER)]).await;
    rig.playing(ID);
    let _src = answer(rig.open(ID)).await.expect("a source");
    until("the ended event", || !rig.ended().is_empty()).await;
    assert_eq!(rig.ended(), [id(ID)]);
    assert!(rig.live(ID).is_none());
    assert_eq!(lock(&rig.resolver.invalidated).as_slice(), [id(ID)], "asked anew next time");
    let _again = answer(rig.open(ID)).await.expect("a source");
    until("the second playlist request", || rig.server.count("/over/") == 2).await;
    until("the second ended event", || rig.ended().len() == 2).await;
}

#[tokio::test]
async fn an_ended_fill_still_in_its_slot_is_not_handed_out_again() {
    let rig = Rig::new(&[Answer::Live(ON)]).await;
    rig.playing(ID);
    let _src = answer(rig.open(ID)).await.expect("a source");
    let first = rig.live(ID).expect("a live slot");
    first.fill.cancel();
    until("the fill is done and its slot gone", || first.fill.done() && rig.live(ID).is_none()).await;
    // Put back, as if its watcher had not run yet.
    let slot: Slot = Arc::default();
    let _ = slot.set(Active::Live(first.clone()));
    lock(&rig.streams.active).insert(id(ID), slot);
    let _again = answer(rig.open(ID)).await.expect("a source");
    assert!(!Arc::ptr_eq(&rig.live(ID).expect("a live slot"), &first));
}

#[tokio::test]
async fn a_running_broadcast_is_shared_until_it_has_had_no_listener_for_too_long() {
    let rig = Rig::new(&[Answer::Live(ON)]).await;
    rig.playing(ID);
    let _src = answer(rig.open(ID)).await.expect("a source");
    let first = rig.live(ID).expect("a live slot");
    until("three segments", || first.buffer.can_open()).await;
    // Pause and Play again: the listener left a moment ago, the fill goes on.
    drop(first.buffer.reader());
    let _again = answer(rig.open(ID)).await.expect("a source");
    assert!(Arc::ptr_eq(&rig.live(ID).expect("a live slot"), &first));
    assert_eq!(rig.resolver.resolved.load(Ordering::SeqCst), 1);
    // Nearly long enough for the fill to stop by itself: not to be counted on any more.
    sleep(LIVE_REUSE_LIMIT + Duration::from_millis(200)).await;
    assert!(!first.fill.done(), "the fill itself still runs");
    let _late = answer(rig.open(ID)).await.expect("a source");
    assert!(!Arc::ptr_eq(&rig.live(ID).expect("a live slot"), &first));
    until("the old fill stops", || first.fill.done()).await;
    assert!(rig.ended().is_empty(), "the broadcast itself did not end");
}

#[tokio::test]
async fn a_track_that_is_left_stops_its_broadcast() {
    let rig = Rig::new(&[Answer::Live(ON)]).await;
    rig.playing(ID);
    let _src = answer(rig.open(ID)).await.expect("a source");
    let l = rig.live(ID).expect("a live slot");
    rig.playing(OTHER);
    until("the fill stops", || l.fill.done()).await;
    assert!(rig.live(ID).is_none());
    assert!(rig.ended().is_empty());
}

#[tokio::test]
async fn a_track_dropped_while_it_is_being_joined_leaves_no_fill_behind() {
    let gate = Arc::new(tokio::sync::Semaphore::new(0));
    let rig = Rig::gated(&[Answer::Live(ON)], Some(gate.clone())).await;
    rig.playing(ID);
    let rx = rig.open(ID);
    until("resolving", || rig.resolver.resolved.load(Ordering::SeqCst) == 1).await;
    rig.streams.drop_unwanted(&HashSet::new());
    gate.add_permits(1);
    let err = answer(rx).await.map(|_| ()).unwrap_err();
    assert_eq!(err.message, LIVE_NOT_AHEAD);
    assert!(rig.live(ID).is_none());
    sleep(Duration::from_millis(1500)).await;
    let seen = rig.server.requests();
    sleep(Duration::from_secs(4)).await;
    assert_eq!(rig.server.requests(), seen, "nothing follows the playlist any more");
}

#[tokio::test]
async fn a_refused_look_ahead_leaves_the_slot_to_the_open_that_waits_on_it() {
    let rig = Rig::new(&[Answer::Live(ON)]).await;
    let track = id(ID);
    let (ahead, asked, ()) = tokio::join!(
        rig.streams.start(&track, Want::Ahead),
        rig.streams.start(&track, Want::Now),
        async {
            sleep(Duration::from_millis(100)).await;
            rig.playing(ID);
        }
    );
    assert!(ahead.is_err());
    assert!(asked.is_ok(), "{:?}", asked.err().map(|e| e.message));
    assert!(rig.live(ID).is_some());
}

#[tokio::test]
async fn a_source_given_up_before_it_was_opened_stops_the_fill_and_a_held_one_does_not() {
    let given_up = Rig::new(&[Answer::Live(ON)]).await;
    let held = Rig::new(&[Answer::Live(ON)]).await;
    given_up.playing(ID);
    held.playing(ID);
    drop(answer(given_up.open(ID)).await.expect("a source"));
    let _src = answer(held.open(ID)).await.expect("a source");
    let (a, b) = (given_up.live(ID).unwrap(), held.live(ID).unwrap());
    sleep(LIVE_IDLE_STOP - Duration::from_secs(2)).await;
    assert!(!a.fill.done(), "not before the idle time");
    until("the unwanted fill stops", || a.fill.done()).await;
    assert!(given_up.live(ID).is_none());
    sleep(Duration::from_secs(2)).await;
    assert!(!b.fill.done(), "somebody still holds its source");
    assert!(given_up.ended().is_empty());
}
