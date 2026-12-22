//! Tests of [`LiveFill`]: a scripted broadcast answers in place of the network, on tokio's
//! paused clock, so minutes of outage run in no time. One test goes over real sockets.

use std::collections::HashMap;
use std::io::Read;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use mixtape_audio::{LiveReader, LiveState, decode_live_to_end};
use tokio::sync::mpsc;

use super::*;

const FIXTURE: &[u8] = include_bytes!("../../audio/tests/fixtures/live_sine.aac");
/// ADTS frames per test segment, and AAC frames in the fixture.
const PER_SEGMENT: usize = 4;
const SEG: Duration = Duration::from_secs(5);

/// The fixture's ADTS frames.
fn frames() -> Vec<&'static [u8]> {
    let mut out = Vec::new();
    let mut at = 0;
    while at + 7 <= FIXTURE.len() {
        let b = &FIXTURE[at..];
        let len = (usize::from(b[3] & 3) << 11) | (usize::from(b[4]) << 3) | usize::from(b[5] >> 5);
        out.push(&FIXTURE[at..at + len]);
        at += len;
    }
    assert_eq!(at, FIXTURE.len());
    out
}

/// Segment `seq`: four fixture frames, different for 20 consecutive numbers.
fn body(seq: u64) -> Vec<u8> {
    let f = frames();
    let from = (seq % 20) as usize * PER_SEGMENT;
    f[from..from + PER_SEGMENT].concat()
}

fn bodies(seqs: impl IntoIterator<Item = u64>) -> Vec<u8> {
    seqs.into_iter().flat_map(body).collect()
}

/// A segment of 96 frames (~18 KB, more than a decode step's read-ahead), for tests where a
/// listener must not look starved.
fn big_body(seq: u64) -> Vec<u8> {
    body(seq).repeat(24)
}

fn big_bodies(seqs: impl IntoIterator<Item = u64>) -> Vec<u8> {
    seqs.into_iter().flat_map(big_body).collect()
}

#[derive(Clone, Copy)]
enum Fail {
    Status(u16),
    Network,
}

struct Inner {
    base_newest: u64,
    window: u64,
    last_seq: Option<u64>,
    down: Vec<(Duration, Duration)>,
    dead_after: HashMap<u32, Duration>,
    /// The status a dead link answers with.
    dead_status: u16,
    fail_seg: HashMap<u64, Fail>,
    junk_from: Option<u64>,
    big: bool,
    freeze_at: Option<Duration>,
    hang_from: Option<Duration>,
    log: Vec<String>,
}

/// A broadcast that publishes a segment every 5 s from the moment it is built.
struct World {
    t0: Instant,
    inner: Mutex<Inner>,
}

const HOST: &str = "http://live.test";

impl World {
    fn new(base_newest: u64, window: u64) -> Arc<Self> {
        Arc::new(Self {
            t0: Instant::now(),
            inner: Mutex::new(Inner {
                base_newest,
                window,
                last_seq: None,
                down: Vec::new(),
                dead_after: HashMap::new(),
                dead_status: 403,
                fail_seg: HashMap::new(),
                junk_from: None,
                big: false,
                freeze_at: None,
                hang_from: None,
                log: Vec::new(),
            }),
        })
    }

    fn with(self: &Arc<Self>, f: impl FnOnce(&mut Inner)) -> Arc<Self> {
        f(&mut self.inner.lock().unwrap());
        self.clone()
    }

    fn master(ver: u32) -> String {
        format!("{HOST}/m{ver}/master.m3u8")
    }

    fn media(ver: u32) -> String {
        format!("{HOST}/g{ver}/itag/234/index.m3u8")
    }

    fn elapsed(&self) -> Duration {
        self.t0.elapsed()
    }

    fn newest(&self, g: &Inner) -> u64 {
        let mut el = self.elapsed();
        if let Some(f) = g.freeze_at {
            el = el.min(f);
        }
        let n = g.base_newest + el.as_secs() / SEG.as_secs();
        g.last_seq.map_or(n, |l| n.min(l))
    }

    fn requests(&self) -> Vec<String> {
        self.inner.lock().unwrap().log.clone()
    }

    /// Sequence numbers of the segment requests, in order.
    fn seg_requests(&self) -> Vec<u64> {
        self.requests()
            .iter()
            .filter_map(|p| p.strip_prefix("/seg/")?.strip_suffix(".aac")?.parse().ok())
            .collect()
    }

    fn count(&self, needle: &str) -> usize {
        self.requests().iter().filter(|p| p.contains(needle)).count()
    }

    fn answer(&self, url: &str) -> Option<Result<Vec<u8>, GetError>> {
        let path = url.strip_prefix(HOST).expect("a test URL").to_string();
        let mut g = self.inner.lock().unwrap();
        g.log.push(path.clone());
        let el = self.elapsed();
        if g.hang_from.is_some_and(|h| el >= h) {
            return None;
        }
        if g.down.iter().any(|&(a, b)| el >= a && el < b) {
            return Some(Err(GetError::Network("the connection broke off".into())));
        }
        if let Some(seq) = path.strip_prefix("/seg/").and_then(|p| p.strip_suffix(".aac")) {
            let seq: u64 = seq.parse().unwrap();
            if let Some(f) = g.fail_seg.get(&seq) {
                return Some(Err(match *f {
                    Fail::Status(c) => GetError::Status(c),
                    Fail::Network => GetError::Network("reset".into()),
                }));
            }
            if g.junk_from.is_some_and(|j| seq >= j) {
                return Some(Ok(b"<html>not audio</html>".to_vec()));
            }
            return Some(Ok(if g.big { big_body(seq) } else { body(seq) }));
        }
        // A playlist of generation `n`: /g<n>/… or /m<n>/…, maybe behind /expire/<ts>/.
        let seg = path
            .split('/')
            .find(|s| s.len() > 1 && (s.starts_with('g') || s.starts_with('m')) && s[1..].bytes().all(|b| b.is_ascii_digit()))
            .expect("a generation in the path");
        let ver: u32 = seg[1..].parse().unwrap();
        if g.dead_after.get(&ver).is_some_and(|d| el >= *d) {
            return Some(Err(GetError::Status(g.dead_status)));
        }
        if seg.starts_with('m') {
            return Some(Ok(format!(
                "#EXTM3U\n\
                 #EXT-X-STREAM-INF:BANDWIDTH=300000,CODECS=\"avc1.4d400c,mp4a.40.2\",RESOLUTION=256x144\n\
                 {HOST}/g{ver}/itag/91/index.m3u8\n\
                 #EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID=\"a\",NAME=\"low\",URI=\"{HOST}/g{ver}/itag/233/index.m3u8\"\n\
                 #EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID=\"a\",NAME=\"high\",URI=\"{HOST}/g{ver}/itag/234/index.m3u8\"\n"
            )
            .into_bytes()));
        }
        let newest = self.newest(&g);
        let first = (newest + 1).saturating_sub(g.window);
        let mut text = format!(
            "#EXTM3U\n#EXT-X-VERSION:3\n#EXT-X-TARGETDURATION:5\n#EXT-X-MEDIA-SEQUENCE:{first}\n"
        );
        for seq in first..=newest {
            text += &format!("#EXTINF:5.000,\n{HOST}/seg/{seq}.aac\n");
        }
        if g.last_seq == Some(newest) {
            text += "#EXT-X-ENDLIST\n";
        }
        Some(Ok(text.into_bytes()))
    }
}

impl Http for World {
    fn get<'a>(&'a self, url: &'a str) -> BoxFuture<'a, Result<Vec<u8>, GetError>> {
        let answer = self.answer(url);
        Box::pin(async move {
            match answer {
                Some(r) => r,
                None => std::future::pending().await,
            }
        })
    }
}

struct Run {
    fill: LiveFill,
    buffer: Arc<LiveBuffer>,
    expired: Arc<AtomicUsize>,
    asked: mpsc::UnboundedReceiver<()>,
}

fn start(world: &Arc<World>, url: &str, buffer: &Arc<LiveBuffer>) -> Run {
    let expired = Arc::new(AtomicUsize::new(0));
    let (tx, asked) = mpsc::unbounded_channel();
    let count = expired.clone();
    let fill = LiveFill::start_with(
        world.clone(),
        url.into(),
        buffer.clone(),
        Box::new(move || {
            count.fetch_add(1, Ordering::SeqCst);
            let _ = tx.send(());
        }),
    );
    Run {
        fill,
        buffer: buffer.clone(),
        expired,
        asked,
    }
}

fn read_all(r: &mut LiveReader) -> Vec<u8> {
    let mut out = Vec::new();
    let mut buf = [0u8; 4096];
    loop {
        match r.read(&mut buf) {
            Ok(0) => return out,
            Ok(n) => out.extend_from_slice(&buf[..n]),
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => return out,
            Err(e) => panic!("{e}"),
        }
    }
}

async fn secs(n: u64) {
    tokio::time::sleep(Duration::from_secs(n)).await;
}

#[tokio::test(start_paused = true)]
async fn twenty_segments_come_through_in_order_none_twice_across_an_expired_link() {
    // 100..=119 in all; the first link dies at 37 s and is replaced by a fresh master.
    let world = World::new(102, 6).with(|w| {
        w.last_seq = Some(119);
        w.dead_after.insert(0, Duration::from_secs(37));
    });
    let buffer = LiveBuffer::new();
    let mut early = buffer.reader();
    let mut run = start(&world, &World::master(0), &buffer);
    run.asked.recv().await.unwrap();
    run.fill.retarget(World::master(1));
    assert_eq!(run.fill.ended().await, LiveEnd::Ended);

    assert_eq!(run.buffer.state(), LiveState::Ended);
    assert_eq!(run.expired.load(Ordering::SeqCst), 1);
    let seqs = world.seg_requests();
    assert_eq!(seqs, (100..=119).collect::<Vec<_>>(), "each once, in order");
    assert_eq!(read_all(&mut early), bodies(100..=119));
    // Decoded through the engine's live source: exactly the frames of the 20 segments.
    let frames = decode_live_to_end(&buffer).unwrap();
    assert_eq!(frames, 20 * PER_SEGMENT as u64 * 1024);
}

#[tokio::test(start_paused = true)]
async fn reloads_use_the_media_playlist_not_the_master() {
    let world = World::new(102, 6).with(|w| w.last_seq = Some(112));
    let buffer = LiveBuffer::new();
    let run = start(&world, &World::master(0), &buffer);
    assert_eq!(run.fill.ended().await, LiveEnd::Ended);
    assert_eq!(world.count("/m0/master.m3u8"), 1);
    assert!(world.count("/g0/itag/234/index.m3u8") >= 3, "the chosen rendition reloads");
    assert_eq!(world.count("/itag/91/"), 0);
    assert_eq!(world.count("/itag/233/"), 0);
}

#[tokio::test(start_paused = true)]
async fn a_media_playlist_url_works_without_a_master() {
    let world = World::new(102, 6).with(|w| w.last_seq = Some(106));
    let buffer = LiveBuffer::new();
    let mut early = buffer.reader();
    let run = start(&world, &World::media(0), &buffer);
    assert_eq!(run.fill.ended().await, LiveEnd::Ended);
    assert_eq!(read_all(&mut early), bodies(100..=106));
}

#[tokio::test(start_paused = true)]
async fn endlist_ends_the_fill_and_finishes_the_buffer() {
    // Already over when the fill arrives: the newest three are taken, then the end.
    let world = World::new(110, 8).with(|w| w.last_seq = Some(110));
    let buffer = LiveBuffer::new();
    let mut early = buffer.reader();
    let run = start(&world, &World::media(0), &buffer);
    assert_eq!(run.fill.ended().await, LiveEnd::Ended);
    assert!(run.fill.done());
    assert_eq!(run.buffer.state(), LiveState::Ended);
    assert_eq!(read_all(&mut early), bodies(108..=110));
    assert_eq!(decode_live_to_end(&buffer).unwrap(), 3 * PER_SEGMENT as u64 * 1024);
}

#[tokio::test(start_paused = true)]
async fn an_expired_playlist_asks_once_and_continues_after_the_retarget() {
    let world = World::new(102, 12).with(|w| {
        w.big = true;
        w.dead_after.insert(0, Duration::from_secs(12));
    });
    let buffer = LiveBuffer::new();
    let mut early = buffer.reader();
    let mut run = start(&world, &World::media(0), &buffer);
    run.asked.recv().await.unwrap();
    // Waiting for the link: no repeated asking, no failure.
    secs(30).await;
    assert_eq!(run.expired.load(Ordering::SeqCst), 1);
    assert!(!run.fill.done());
    let before = world.seg_requests();
    run.fill.retarget(World::media(1));
    secs(12).await;
    let all = world.seg_requests();
    // The window still reaches back to where the fill stopped: it carries on from the next
    // sequence number, without gaps or repeats.
    assert!(all.len() > before.len());
    assert_eq!(all, (all[0]..all[0] + all.len() as u64).collect::<Vec<_>>(), "{all:?}");
    assert_eq!(read_all(&mut early), big_bodies(all.iter().copied()));
    run.fill.cancel();
    assert_eq!(run.fill.ended().await, LiveEnd::Cancelled);
}

#[tokio::test(start_paused = true)]
async fn a_playlist_that_is_gone_is_a_dead_link_too() {
    for status in [404, 410] {
        let world = World::new(102, 12).with(|w| {
            w.dead_status = status;
            w.dead_after.insert(0, Duration::from_secs(12));
        });
        let run = start(&world, &World::media(0), &LiveBuffer::new());
        secs(20).await;
        assert_eq!(run.expired.load(Ordering::SeqCst), 1, "{status}: a fresh link is asked for");
        run.fill.retarget(World::media(1));
        secs(12).await;
        assert!(world.count("/g1/") >= 2, "{status}: and followed");
        run.fill.cancel();
    }
}

#[tokio::test(start_paused = true)]
async fn a_fresh_playlist_that_does_not_overlap_rejoins_at_the_newest_three() {
    // A 4-segment window: after 40 s of waiting nothing of the old window is left.
    let world = World::new(102, 4).with(|w| {
        w.dead_after.insert(0, Duration::from_secs(12));
    });
    let buffer = LiveBuffer::new();
    let mut early = buffer.reader();
    let mut run = start(&world, &World::media(0), &buffer);
    run.asked.recv().await.unwrap();
    secs(40).await;
    let before = world.seg_requests();
    let newest_then = world.newest(&world.inner.lock().unwrap());
    run.fill.retarget(World::media(1));
    secs(1).await;
    let after: Vec<u64> = world.seg_requests()[before.len()..].to_vec();
    assert_eq!(after, [newest_then - 2, newest_then - 1, newest_then], "the newest three");
    assert!(!run.fill.done(), "no failure");
    let got = read_all(&mut early);
    assert!(got.ends_with(&bodies(after.iter().copied())));
    run.fill.cancel();
}

#[tokio::test(start_paused = true)]
async fn a_segment_failing_three_times_is_skipped() {
    let world = World::new(102, 6).with(|w| {
        w.last_seq = Some(110);
        w.fail_seg.insert(105, Fail::Status(500));
        w.fail_seg.insert(107, Fail::Network);
    });
    let buffer = LiveBuffer::new();
    let mut early = buffer.reader();
    let run = start(&world, &World::media(0), &buffer);
    assert_eq!(run.fill.ended().await, LiveEnd::Ended);
    let reqs = world.seg_requests();
    assert_eq!(reqs.iter().filter(|s| **s == 105).count(), 3, "three attempts: {reqs:?}");
    assert_eq!(reqs.iter().filter(|s| **s == 107).count(), 3, "network errors too: {reqs:?}");
    assert_eq!(read_all(&mut early), bodies((100..=110).filter(|s| *s != 105 && *s != 107)));
}

#[tokio::test(start_paused = true)]
async fn a_segment_that_is_gone_is_skipped_without_retries() {
    let world = World::new(102, 6).with(|w| {
        w.last_seq = Some(108);
        w.fail_seg.insert(104, Fail::Status(404));
        w.fail_seg.insert(106, Fail::Status(410));
    });
    let buffer = LiveBuffer::new();
    let mut early = buffer.reader();
    let run = start(&world, &World::media(0), &buffer);
    assert_eq!(run.fill.ended().await, LiveEnd::Ended);
    let reqs = world.seg_requests();
    assert_eq!(reqs.iter().filter(|s| **s == 104 || **s == 106).count(), 2, "{reqs:?}");
    assert_eq!(read_all(&mut early), bodies([100, 101, 102, 103, 105, 107, 108]));
}

#[tokio::test(start_paused = true)]
async fn a_segment_with_an_expired_link_waits_for_the_retarget() {
    let world = World::new(102, 12).with(|w| {
        w.fail_seg.insert(104, Fail::Status(403));
    });
    let buffer = LiveBuffer::new();
    let mut run = start(&world, &World::media(0), &buffer);
    run.asked.recv().await.unwrap();
    assert!(!run.fill.done());
    // The fresh link: the segment is fine again, and it is taken first.
    world.with(|w| {
        w.fail_seg.remove(&104);
    });
    run.fill.retarget(World::media(1));
    secs(6).await;
    let reqs = world.seg_requests();
    assert!(reqs.iter().filter(|s| **s == 104).count() >= 2, "{reqs:?}");
    run.fill.cancel();
    assert_eq!(run.expired.load(Ordering::SeqCst), 1);
}

#[tokio::test(start_paused = true)]
async fn a_server_that_stays_down_fails_the_broadcast_as_unreachable() {
    let world = World::new(102, 6).with(|w| w.down.push((Duration::from_secs(12), Duration::MAX)));
    let buffer = LiveBuffer::new();
    let run = start(&world, &World::media(0), &buffer);
    let end = run.fill.ended().await;
    assert_eq!(end, LiveEnd::Failed(unreachable_text()));
    assert_eq!(run.buffer.state(), LiveState::Failed(unreachable_text()));
    // Sixty seconds after the last segment (at 10 s), a little more for the retry pace.
    let el = world.elapsed();
    assert!(el >= Duration::from_secs(70) && el < Duration::from_secs(76), "{el:?}");
}

#[tokio::test(start_paused = true)]
async fn a_server_that_never_answers_fails_by_the_request_timeout() {
    let world = World::new(102, 6).with(|w| w.hang_from = Some(Duration::from_secs(12)));
    let buffer = LiveBuffer::new();
    let run = start(&world, &World::media(0), &buffer);
    assert_eq!(run.fill.ended().await, LiveEnd::Failed(unreachable_text()));
    // Each request gave up after 20 s.
    assert!(world.elapsed() >= Duration::from_secs(70));
}

#[tokio::test(start_paused = true)]
async fn a_short_outage_continues_without_a_gap_when_the_buffer_did_not_run_dry() {
    // Nobody has drained the buffer: the next segment after the outage follows the last one.
    let world = World::new(102, 12).with(|w| {
        w.big = true;
        w.last_seq = Some(125);
        w.down.push((Duration::from_secs(15), Duration::from_secs(45)));
    });
    let buffer = LiveBuffer::new();
    let mut early = buffer.reader();
    let run = start(&world, &World::media(0), &buffer);
    assert_eq!(run.fill.ended().await, LiveEnd::Ended);
    assert_eq!(world.seg_requests(), (100..=125).collect::<Vec<_>>());
    assert_eq!(read_all(&mut early), big_bodies(100..=125));
}

#[tokio::test(start_paused = true)]
async fn after_an_outage_that_drained_the_buffer_playback_rejoins_the_live_edge() {
    let world = World::new(102, 20).with(|w| w.down.push((Duration::from_secs(16), Duration::from_secs(46))));
    let buffer = LiveBuffer::new();
    let mut listener = buffer.reader();
    let run = start(&world, &World::media(0), &buffer);
    tokio::time::sleep(Duration::from_millis(15_500)).await;
    // The listener has heard everything there was; the network drops for 30 s.
    let heard = read_all(&mut listener);
    assert!(heard.len() > 16 * 1024 || !heard.is_empty());
    let before = world.seg_requests().len();
    secs(40).await;
    let newest_now = world.newest(&world.inner.lock().unwrap());
    let after: Vec<u64> = world.seg_requests()[before..].to_vec();
    // The first segment after the outage is not the one that followed the last heard, but
    // one of the newest three at the time the network came back (46 s: newest 102 + 9 = 111).
    assert_eq!(after[..3], [109, 110, 111], "{after:?}");
    assert!(!run.fill.done(), "no failure: the outage was shorter than the give-up");
    assert!(newest_now >= 111);
    run.fill.cancel();
}

#[tokio::test(start_paused = true)]
async fn a_rejoin_never_repeats_what_was_already_pushed() {
    // A short outage (down 11..21 s) after which the newest three overlap what was pushed:
    // the listener has drained everything, but the audio it heard is not played again.
    let world = World::new(102, 20).with(|w| {
        w.last_seq = Some(112);
        w.down.push((Duration::from_secs(11), Duration::from_secs(21)));
    });
    let buffer = LiveBuffer::new();
    let mut listener = buffer.reader();
    let run = start(&world, &World::media(0), &buffer);
    secs(10).await;
    read_all(&mut listener);
    assert_eq!(run.fill.ended().await, LiveEnd::Ended);
    let seqs = world.seg_requests();
    assert!(seqs.windows(2).all(|w| w[0] < w[1]), "no segment twice: {seqs:?}");
    assert_eq!(seqs.last(), Some(&112));
}

#[tokio::test(start_paused = true)]
async fn a_stalled_sequence_asks_for_a_fresh_link_once_then_gives_up() {
    // The playlist answers but nothing new appears after 10 s.
    let world = World::new(102, 6).with(|w| w.freeze_at = Some(Duration::from_secs(10)));
    let buffer = LiveBuffer::new();
    let mut run = start(&world, &World::media(0), &buffer);
    run.asked.recv().await.unwrap();
    let el = world.elapsed();
    // Six target durations (30 s) after the sequence stopped.
    assert!(el >= Duration::from_secs(38) && el < Duration::from_secs(46), "{el:?}");
    secs(10).await;
    assert!(!run.fill.done());
    assert_eq!(run.fill.ended().await, LiveEnd::Failed(unreachable_text()));
    assert_eq!(run.expired.load(Ordering::SeqCst), 1, "once");
}

#[tokio::test(start_paused = true)]
async fn a_stalled_sequence_recovers_with_a_fresh_link() {
    let world = World::new(102, 6).with(|w| w.freeze_at = Some(Duration::from_secs(10)));
    let buffer = LiveBuffer::new();
    let mut run = start(&world, &World::media(0), &buffer);
    run.asked.recv().await.unwrap();
    // The fresh link (generation 1) shows a moving broadcast again.
    world.with(|w| w.freeze_at = None);
    run.fill.retarget(World::media(1));
    secs(30).await;
    assert!(!run.fill.done());
    assert!(world.count("/g1/") >= 4);
    run.fill.cancel();
}

#[tokio::test(start_paused = true)]
async fn a_link_about_to_expire_is_refreshed_while_it_still_plays() {
    let soon = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs() + 120;
    let url = format!("{HOST}/expire/{soon}/g0/itag/234/index.m3u8");
    let world = World::new(102, 6);
    let buffer = LiveBuffer::new();
    let mut run = start(&world, &url, &buffer);
    run.asked.recv().await.unwrap();
    assert!(world.elapsed() < Duration::from_secs(1), "asked ahead of the expiry, at the first look");
    secs(20).await;
    assert_eq!(run.expired.load(Ordering::SeqCst), 1, "asked once, not at every reload");
    // Still playing on the old link: segments keep coming.
    assert!(world.seg_requests().len() >= 6);
    assert!(!run.fill.done());
    // A far-off expiry does not ask.
    let later = soon + 3600;
    let world2 = World::new(102, 6);
    let buffer2 = LiveBuffer::new();
    let run2 = start(&world2, &format!("{HOST}/expire/{later}/g0/itag/234/index.m3u8"), &buffer2);
    secs(20).await;
    assert_eq!(run2.expired.load(Ordering::SeqCst), 0);
}

#[tokio::test(start_paused = true)]
async fn a_junk_segment_fails_the_broadcast_as_an_unsupported_format() {
    let world = World::new(102, 6).with(|w| w.junk_from = Some(104));
    let buffer = LiveBuffer::new();
    let mut early = buffer.reader();
    let run = start(&world, &World::media(0), &buffer);
    assert_eq!(run.fill.ended().await, LiveEnd::Failed(format_text()));
    assert_eq!(run.buffer.state(), LiveState::Failed(format_text()));
    // What came before is not thrown away, but the reader is told at once.
    assert!(early.read(&mut [0u8; 8]).is_err());
}

#[tokio::test(start_paused = true)]
async fn nobody_listening_for_ten_seconds_ends_the_fill() {
    let world = World::new(102, 6);
    let buffer = LiveBuffer::new();
    let reader = buffer.reader();
    let run = start(&world, &World::media(0), &buffer);
    secs(7).await;
    drop(reader);
    let dropped_at = world.elapsed();
    assert_eq!(run.fill.ended().await, LiveEnd::Idle);
    let waited = world.elapsed() - dropped_at;
    assert!(waited >= LIVE_IDLE_STOP && waited < LIVE_IDLE_STOP + Duration::from_secs(3), "{waited:?}");
    assert_eq!(run.buffer.state(), LiveState::Open, "the buffer is left alone");
}

#[tokio::test(start_paused = true)]
async fn a_listener_who_comes_back_in_time_keeps_the_fill_alive() {
    let world = World::new(102, 6);
    let buffer = LiveBuffer::new();
    let first = buffer.reader();
    let run = start(&world, &World::media(0), &buffer);
    secs(7).await;
    drop(first);
    secs(6).await;
    let second = buffer.reader();
    secs(30).await;
    assert!(!run.fill.done());
    drop(second);
    secs(12).await;
    assert!(run.fill.done());
}

#[tokio::test(start_paused = true)]
async fn a_fill_nobody_has_read_yet_keeps_going() {
    // The player may take a while to open the source: no reader yet is not "idle".
    let world = World::new(102, 6);
    let buffer = LiveBuffer::new();
    let run = start(&world, &World::media(0), &buffer);
    secs(60).await;
    assert!(!run.fill.done());
    assert!(buffer.can_open());
}

#[tokio::test(start_paused = true)]
async fn cancel_ends_the_fill_even_in_a_hanging_request() {
    let world = World::new(102, 6).with(|w| w.hang_from = Some(Duration::ZERO));
    let buffer = LiveBuffer::new();
    let run = start(&world, &World::media(0), &buffer);
    secs(3).await;
    assert!(!run.fill.done());
    run.fill.cancel();
    assert_eq!(run.fill.ended().await, LiveEnd::Cancelled);
    assert!(run.fill.done());
    assert_eq!(run.buffer.state(), LiveState::Open);
}

#[tokio::test(start_paused = true)]
async fn dropping_the_fill_stops_it() {
    let world = World::new(102, 6);
    let buffer = LiveBuffer::new();
    let run = start(&world, &World::media(0), &buffer);
    secs(12).await;
    let Run { fill, .. } = run;
    drop(fill);
    secs(1).await;
    let n = world.requests().len();
    secs(30).await;
    assert_eq!(world.requests().len(), n, "no more requests");
}

#[tokio::test(start_paused = true)]
async fn the_first_join_waits_for_three_segments_to_open() {
    let world = World::new(102, 6);
    let buffer = LiveBuffer::new();
    let run = start(&world, &World::media(0), &buffer);
    secs(1).await;
    assert_eq!(run.buffer.segments(), 3);
    assert!(run.buffer.can_open());
    run.fill.cancel();
}

#[test]
fn real_youtube_segments_decode_to_every_frame() {
    // Two consecutive segments of the broadcast, as captured: ID3 tag, then ADTS.
    let read = |n: &str| std::fs::read(format!("{}/tests/fixtures/{n}", env!("CARGO_MANIFEST_DIR"))).unwrap();
    let (a, b) = (to_adts(&read("live_seg_234_0.aac")).unwrap(), to_adts(&read("live_seg_234_1.aac")).unwrap());
    let buffer = LiveBuffer::new();
    let _early = buffer.reader();
    buffer.push_segment(&a);
    buffer.push_segment(&b);
    buffer.finish();
    // 215 + 216 AAC frames of 1024 samples (~5 s each).
    assert_eq!(decode_live_to_end(&buffer).unwrap(), 431 * 1024);
}

/// One request over a real socket: the status handling of the reqwest client.
mod sockets {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    async fn serve(routes: fn(&str) -> (u16, Vec<u8>)) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            loop {
                let Ok((mut sock, _)) = listener.accept().await else {
                    return;
                };
                tokio::spawn(async move {
                    let mut buf = Vec::new();
                    let mut tmp = [0u8; 1024];
                    while !buf.windows(4).any(|w| w == b"\r\n\r\n") {
                        match sock.read(&mut tmp).await {
                            Ok(0) | Err(_) => return,
                            Ok(n) => buf.extend_from_slice(&tmp[..n]),
                        }
                    }
                    let head = String::from_utf8_lossy(&buf);
                    let path = head.split_whitespace().nth(1).unwrap_or("/").to_string();
                    let (status, payload) = routes(&path);
                    let mut out = format!(
                        "HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        payload.len()
                    )
                    .into_bytes();
                    out.extend_from_slice(&payload);
                    let _ = sock.write_all(&out).await;
                    let _ = sock.shutdown().await;
                });
            }
        });
        format!("http://{addr}")
    }

    fn routes(path: &str) -> (u16, Vec<u8>) {
        match path {
            "/live.m3u8" => (
                200,
                b"#EXTM3U\n#EXT-X-TARGETDURATION:5\n#EXT-X-MEDIA-SEQUENCE:7\n#EXTINF:5,\ns/7.aac\n#EXTINF:5,\ns/8.aac\n#EXT-X-ENDLIST\n"
                    .to_vec(),
            ),
            "/s/7.aac" => (200, body(7)),
            "/s/8.aac" => (200, body(8)),
            "/dead.m3u8" => (403, Vec::new()),
            _ => (404, Vec::new()),
        }
    }

    #[tokio::test]
    async fn a_real_client_fetches_resolves_relative_urls_and_ends() {
        let base = serve(routes).await;
        let buffer = LiveBuffer::new();
        let mut early = buffer.reader();
        let fill = LiveFill::start(
            reqwest::Client::new(),
            format!("{base}/live.m3u8"),
            buffer.clone(),
            || {},
        );
        let end = timeout(Duration::from_secs(20), fill.ended()).await.expect("hangs");
        assert_eq!(end, LiveEnd::Ended);
        assert_eq!(read_all(&mut early), bodies([7, 8]));
    }

    #[tokio::test]
    async fn a_real_403_asks_for_a_fresh_link_and_the_retarget_works() {
        let base = serve(routes).await;
        let buffer = LiveBuffer::new();
        let (tx, mut asked) = mpsc::unbounded_channel();
        let fill = LiveFill::start(
            reqwest::Client::new(),
            format!("{base}/dead.m3u8"),
            buffer.clone(),
            move || {
                let _ = tx.send(());
            },
        );
        timeout(Duration::from_secs(20), asked.recv()).await.expect("hangs").unwrap();
        assert!(!fill.done());
        fill.retarget(format!("{base}/live.m3u8"));
        let end = timeout(Duration::from_secs(20), fill.ended()).await.expect("hangs");
        assert_eq!(end, LiveEnd::Ended);
    }

    #[tokio::test]
    async fn an_unreachable_host_is_an_outage_not_a_crash() {
        // Nothing listens on the port: connection refused, retried until cancelled.
        let free = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = free.local_addr().unwrap().port();
        drop(free);
        let buffer = LiveBuffer::new();
        let fill = LiveFill::start(
            reqwest::Client::new(),
            format!("http://127.0.0.1:{port}/live.m3u8"),
            buffer,
            || {},
        );
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert!(!fill.done());
        fill.cancel();
        assert_eq!(fill.ended().await, LiveEnd::Cancelled);
    }
}
