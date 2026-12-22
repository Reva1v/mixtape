//! A live broadcast's audio as it arrives: ADTS frames appended segment by segment into one
//! in-memory buffer, read without blocking by the engine's decoder.
//!
//! Unlike [`crate::SparseCacheFile`] a broadcast has no length and no replay value, so the buffer
//! keeps only the newest [`LIVE_START_SEGMENTS`] segments (where a new reader starts, so playback
//! joins close to the live edge) plus whatever a reader has not read yet, and never more than
//! [`LIVE_MAX_BUFFER`] bytes. Segments are appended whole, so the buffer only ever holds whole
//! ADTS frames at segment starts; a reader that falls behind the cap jumps to the oldest kept
//! segment.
//!
//! Reads never block: a drained open buffer answers `WouldBlock`, which the decoder maps to
//! [`crate::Error::Buffering`].

use std::collections::VecDeque;
use std::io::{self, Read, Seek, SeekFrom};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use symphonia::core::io::MediaSource;

/// Segments a new reader starts behind the live edge, and the least that is kept for it.
pub const LIVE_START_SEGMENTS: usize = 3;
/// Unread bytes before the decoder takes a step: more than one largest ADTS frame (8 KiB), so
/// symphonia never stops in the middle of a frame.
pub const LIVE_READ_AHEAD: u64 = 16 * 1024;
/// Hard cap on the buffered bytes; the oldest segments are dropped past it, even unread.
pub const LIVE_MAX_BUFFER: usize = 4 * 1024 * 1024;

/// Where a broadcast stands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LiveState {
    Open,
    /// The broadcast ended (or the link is gone for good): readers get EOF once drained.
    Ended,
    /// The fill gave up; readers get the reason as an error at once.
    Failed(String),
}

/// The error a reader of a failed broadcast gets, wrapped in an [`io::Error`] (symphonia passes
/// it on as `IoError`); the decoder turns it into [`crate::Error::Live`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiveFailed(pub String);

impl std::fmt::Display for LiveFailed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for LiveFailed {}

/// Where a new reader starts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Join {
    /// Behind the live edge: the `LIVE_START_SEGMENTS`-th newest segment.
    Start,
    /// At the newest segment (a decoder that ran dry).
    Edge,
    /// At the oldest byte still buffered (tests that decode a whole run).
    #[cfg_attr(not(feature = "no-device"), allow(dead_code))]
    Oldest,
}

/// The bytes of a broadcast, shared by the fill that writes them and the readers.
pub struct LiveBuffer {
    state: Mutex<State>,
}

struct State {
    /// Buffered bytes; `data[0]` sits at absolute offset `base`.
    data: Vec<u8>,
    base: u64,
    /// Absolute start offsets of the segments still (partly) buffered, oldest first.
    segments: VecDeque<u64>,
    live: LiveState,
    /// Absolute read position of every open reader.
    readers: Vec<(u64, u64)>,
    next_reader: u64,
    /// When the last reader went away, once some reader existed.
    idle_since: Option<Instant>,
    had_reader: bool,
}

impl State {
    fn end(&self) -> u64 {
        self.base + self.data.len() as u64
    }

    /// Where a new reader starts: the start of the `LIVE_START_SEGMENTS`-th newest segment.
    fn start_offset(&self) -> u64 {
        let n = self.segments.len();
        match n.checked_sub(LIVE_START_SEGMENTS) {
            Some(i) => self.segments[i],
            None => self.segments.front().copied().unwrap_or(self.end()),
        }
    }

    /// Drops what nobody needs: older than the newest start segments and than every reader,
    /// then, past the hard cap, the oldest whole segments whatever the readers say.
    fn trim(&mut self) {
        let mut floor = self.start_offset();
        for &(_, pos) in &self.readers {
            floor = floor.min(pos);
        }
        self.drop_before(floor);
        while self.data.len() > LIVE_MAX_BUFFER && self.segments.len() > 1 {
            let next = self.segments[1];
            self.drop_before(next);
        }
    }

    fn drop_before(&mut self, offset: u64) {
        let offset = offset.min(self.end());
        if offset > self.base {
            self.data.drain(..(offset - self.base) as usize);
            self.base = offset;
        }
        while self.segments.front().is_some_and(|&s| s < self.base) {
            self.segments.pop_front();
        }
    }
}

impl LiveBuffer {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::new(State {
                data: Vec::new(),
                base: 0,
                segments: VecDeque::new(),
                live: LiveState::Open,
                readers: Vec::new(),
                next_reader: 0,
                idle_since: None,
                had_reader: false,
            }),
        })
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Appends one segment's ADTS frames (whole frames only, see `mixtape_sync::ts::to_adts`).
    /// Ignored once the broadcast ended or failed, and for an empty segment.
    pub fn push_segment(&self, adts: &[u8]) {
        let mut st = self.lock();
        if st.live != LiveState::Open || adts.is_empty() {
            return;
        }
        let start = st.end();
        st.segments.push_back(start);
        st.data.extend_from_slice(adts);
        st.trim();
    }

    /// The broadcast ended: readers get EOF after draining.
    pub fn finish(&self) {
        let mut st = self.lock();
        if st.live == LiveState::Open {
            st.live = LiveState::Ended;
        }
    }

    /// The broadcast failed: readers get `reason` as an error at once.
    pub fn fail(&self, reason: impl Into<String>) {
        let mut st = self.lock();
        if st.live == LiveState::Open {
            st.live = LiveState::Failed(reason.into());
        }
    }

    pub fn state(&self) -> LiveState {
        self.lock().live.clone()
    }

    /// A non-blocking reader at the start of the `LIVE_START_SEGMENTS`-th newest segment.
    pub fn reader(self: &Arc<Self>) -> LiveReader {
        self.reader_at(Join::Start)
    }

    pub(crate) fn reader_at(self: &Arc<Self>, join: Join) -> LiveReader {
        let mut st = self.lock();
        let pos = match join {
            Join::Start => st.start_offset(),
            Join::Edge => st.segments.back().copied().unwrap_or(st.end()),
            Join::Oldest => st.base,
        };
        let id = st.next_reader;
        st.next_reader += 1;
        st.readers.push((id, pos));
        st.had_reader = true;
        st.idle_since = None;
        LiveReader {
            buffer: self.clone(),
            id,
            pos,
        }
    }

    /// Unread bytes of reader `id` (0 once it is gone).
    pub(crate) fn unread_of(&self, id: u64) -> u64 {
        let st = self.lock();
        match st.readers.iter().find(|r| r.0 == id) {
            Some(&(_, pos)) => st.end().saturating_sub(pos.max(st.base)),
            None => 0,
        }
    }

    /// Bytes of the newest segment: what a reader that jumps to the live edge finds unread.
    pub(crate) fn edge_unread(&self) -> u64 {
        let st = self.lock();
        st.segments.back().map_or(0, |&s| st.end() - s)
    }

    /// Whether the broadcast can still grow.
    pub(crate) fn is_open(&self) -> bool {
        self.lock().live == LiveState::Open
    }

    /// Whether the broadcast is open and every reader has less unread than a decode step needs:
    /// playback is (about to be) stuck waiting for the next segment. A fill that has been
    /// offline uses it to rejoin at the live edge instead of continuing from the old position.
    pub fn starved(&self) -> bool {
        let st = self.lock();
        st.live == LiveState::Open
            && !st.readers.is_empty()
            && st.readers.iter().all(|&(_, pos)| {
                st.end().saturating_sub(pos.max(st.base)) < LIVE_READ_AHEAD
            })
    }

    /// Open readers.
    pub fn readers(&self) -> usize {
        self.lock().readers.len()
    }

    /// Whether any reader was ever opened.
    pub fn had_reader(&self) -> bool {
        self.lock().had_reader
    }

    /// Time since the last reader went away; `None` while one exists or before the first one.
    pub fn idle_for(&self) -> Option<Duration> {
        self.lock().idle_since.map(|t| t.elapsed())
    }

    /// Whether a reader can start without waiting: enough segments to join behind the edge, or
    /// nothing more will come (ended, failed), so opening answers at once.
    pub fn can_open(&self) -> bool {
        let st = self.lock();
        st.live != LiveState::Open || st.segments.len() >= LIVE_START_SEGMENTS
    }

    /// Bytes buffered now.
    pub fn len(&self) -> usize {
        self.lock().data.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Segments buffered now.
    pub fn segments(&self) -> usize {
        self.lock().segments.len()
    }
}

/// Reads a [`LiveBuffer`] from one position on; never blocks.
pub struct LiveReader {
    buffer: Arc<LiveBuffer>,
    id: u64,
    pos: u64,
}

impl LiveReader {
    pub(crate) fn id(&self) -> u64 {
        self.id
    }

    /// Bytes buffered after the position.
    pub fn unread(&self) -> u64 {
        let st = self.buffer.lock();
        st.end().saturating_sub(self.pos.max(st.base))
    }

    /// Whether the decoder can take a step: a read-ahead of unread bytes, or nothing more will
    /// arrive and a read answers at once.
    pub fn ready(&self, ahead: u64) -> bool {
        let st = self.buffer.lock();
        st.live != LiveState::Open || st.end().saturating_sub(self.pos.max(st.base)) >= ahead
    }

    /// Skips to the start of the newest segment: what lies between is dropped for this reader.
    pub fn jump_to_newest(&mut self) {
        let mut st = self.buffer.lock();
        self.pos = st.segments.back().copied().unwrap_or(st.end());
        let id = self.id;
        if let Some(r) = st.readers.iter_mut().find(|r| r.0 == id) {
            r.1 = self.pos;
        }
        st.trim();
    }
}

impl Read for LiveReader {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        let mut st = self.buffer.lock();
        if let LiveState::Failed(reason) = &st.live {
            return Err(io::Error::other(LiveFailed(reason.clone())));
        }
        if out.is_empty() {
            return Ok(0);
        }
        // The cap dropped what this reader had not read: continue at the oldest kept segment.
        if self.pos < st.base {
            self.pos = st.base;
        }
        let end = st.end();
        if self.pos >= end {
            return match st.live {
                LiveState::Open => Err(io::ErrorKind::WouldBlock.into()),
                _ => Ok(0),
            };
        }
        let from = (self.pos - st.base) as usize;
        let n = out.len().min(st.data.len() - from);
        out[..n].copy_from_slice(&st.data[from..from + n]);
        self.pos += n as u64;
        let (id, pos) = (self.id, self.pos);
        if let Some(r) = st.readers.iter_mut().find(|r| r.0 == id) {
            r.1 = pos;
        }
        Ok(n)
    }
}

impl Seek for LiveReader {
    fn seek(&mut self, _: SeekFrom) -> io::Result<u64> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "a live broadcast cannot be sought",
        ))
    }
}

impl MediaSource for LiveReader {
    fn is_seekable(&self) -> bool {
        false
    }

    fn byte_len(&self) -> Option<u64> {
        None
    }
}

impl Drop for LiveReader {
    fn drop(&mut self) {
        let mut st = self.buffer.lock();
        let id = self.id;
        st.readers.retain(|r| r.0 != id);
        if st.readers.is_empty() {
            st.idle_since = Some(Instant::now());
        }
        st.trim();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A segment of `n` bytes all equal to `tag`.
    fn seg(tag: u8, n: usize) -> Vec<u8> {
        vec![tag; n]
    }

    fn read_all(r: &mut LiveReader) -> Vec<u8> {
        let mut out = Vec::new();
        let mut buf = [0u8; 64];
        loop {
            match r.read(&mut buf) {
                Ok(0) => return out,
                Ok(n) => out.extend_from_slice(&buf[..n]),
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => return out,
                Err(e) => panic!("{e}"),
            }
        }
    }

    #[test]
    fn can_open_needs_the_start_segments() {
        let b = LiveBuffer::new();
        assert!(!b.can_open());
        b.push_segment(&seg(1, 10));
        b.push_segment(&seg(2, 10));
        assert!(!b.can_open(), "two segments are not enough");
        b.push_segment(&seg(3, 10));
        assert!(b.can_open());
    }

    #[test]
    fn can_open_once_ended_or_failed() {
        let ended = LiveBuffer::new();
        ended.push_segment(&seg(1, 10));
        assert!(!ended.can_open());
        ended.finish();
        assert!(ended.can_open(), "ended with bytes");

        let empty = LiveBuffer::new();
        empty.finish();
        assert!(empty.can_open(), "ended without bytes still answers");

        let failed = LiveBuffer::new();
        failed.fail("gone");
        assert!(failed.can_open(), "the reason must reach the decoder");
    }

    #[test]
    fn drained_open_buffer_would_block() {
        let b = LiveBuffer::new();
        b.push_segment(&seg(7, 4));
        let mut r = b.reader();
        let mut buf = [0u8; 16];
        assert_eq!(r.read(&mut buf).unwrap(), 4);
        let e = r.read(&mut buf).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::WouldBlock);
        // New data wakes it up.
        b.push_segment(&seg(8, 3));
        assert_eq!(r.read(&mut buf).unwrap(), 3);
        assert_eq!(&buf[..3], &[8, 8, 8]);
    }

    #[test]
    fn ended_and_drained_is_eof_but_data_is_delivered_first() {
        let b = LiveBuffer::new();
        b.push_segment(&seg(7, 4));
        let mut r = b.reader();
        b.finish();
        assert_eq!(b.state(), LiveState::Ended);
        let mut buf = [0u8; 16];
        assert_eq!(r.read(&mut buf).unwrap(), 4);
        assert_eq!(r.read(&mut buf).unwrap(), 0);
        assert_eq!(r.read(&mut buf).unwrap(), 0, "EOF stays");
        b.push_segment(&seg(9, 4));
        assert_eq!(
            r.read(&mut buf).unwrap(),
            0,
            "nothing is appended after the end"
        );
    }

    #[test]
    fn failed_gives_the_reason() {
        let b = LiveBuffer::new();
        b.push_segment(&seg(7, 4));
        let mut r = b.reader();
        b.fail("no network");
        b.fail("second reason is ignored");
        b.finish();
        assert_eq!(b.state(), LiveState::Failed("no network".into()));
        let e = r.read(&mut [0u8; 8]).unwrap_err();
        let got = e.get_ref().and_then(|i| i.downcast_ref::<LiveFailed>());
        assert_eq!(got, Some(&LiveFailed("no network".into())));
        assert_eq!(e.to_string(), "no network");
    }

    #[test]
    fn keeps_the_newest_start_segments_without_readers() {
        let b = LiveBuffer::new();
        for i in 1..=6u8 {
            b.push_segment(&seg(i, 10));
        }
        assert_eq!(b.segments(), LIVE_START_SEGMENTS);
        assert_eq!(b.len(), 30);
        let mut r = b.reader();
        assert_eq!(
            read_all(&mut r),
            [seg(4, 10), seg(5, 10), seg(6, 10)].concat()
        );
    }

    #[test]
    fn keeps_what_a_reader_has_not_read() {
        let b = LiveBuffer::new();
        for i in 1..=3u8 {
            b.push_segment(&seg(i, 10));
        }
        let mut slow = b.reader();
        let mut buf = [0u8; 5];
        slow.read_exact(&mut buf).unwrap();
        for i in 4..=8u8 {
            b.push_segment(&seg(i, 10));
        }
        // Everything from the slow reader's position on is still there.
        assert_eq!(b.len(), 80 - 5);
        assert_eq!(slow.unread(), 75);
        let rest = read_all(&mut slow);
        assert_eq!(rest.len(), 75);
        assert_eq!(rest[0], 1);
        assert_eq!(*rest.last().unwrap(), 8);
        // Once it is read and the reader is gone, only the newest segments stay.
        drop(slow);
        assert_eq!(b.len(), 30);
        assert_eq!(b.segments(), LIVE_START_SEGMENTS);
    }

    #[test]
    fn a_reader_trimmed_to_newest_after_it_catches_up() {
        let b = LiveBuffer::new();
        for i in 1..=3u8 {
            b.push_segment(&seg(i, 10));
        }
        let mut r = b.reader();
        assert_eq!(read_all(&mut r).len(), 30);
        for i in 4..=9u8 {
            b.push_segment(&seg(i, 10));
        }
        // The reader is drained up to 30, so the buffer follows the start segments plus nothing
        // older than the reader's own position: it holds 40..: segments 4.. are unread.
        assert_eq!(r.unread(), 60);
        assert_eq!(
            read_all(&mut r),
            (4..=9u8).flat_map(|i| seg(i, 10)).collect::<Vec<_>>()
        );
    }

    #[test]
    fn the_hard_cap_drops_the_oldest_even_unread() {
        let b = LiveBuffer::new();
        let mut r = None;
        let big = LIVE_MAX_BUFFER / 4;
        b.push_segment(&seg(1, big));
        r.get_or_insert_with(|| b.reader());
        for i in 2..=7u8 {
            b.push_segment(&seg(i, big));
        }
        assert!(b.len() <= LIVE_MAX_BUFFER, "{} bytes", b.len());
        assert_eq!(b.segments(), 4);
        // The slow reader continues at the oldest kept segment, not in the middle of nowhere.
        let mut r = r.unwrap();
        let mut one = [0u8; 1];
        r.read_exact(&mut one).unwrap();
        assert_eq!(one[0], 4);
        assert_eq!(r.unread() as usize, 4 * big - 1);
    }

    #[test]
    fn the_cap_always_keeps_the_newest_segment() {
        let b = LiveBuffer::new();
        b.push_segment(&seg(1, LIVE_MAX_BUFFER + 10));
        assert_eq!(b.segments(), 1);
        assert_eq!(b.len(), LIVE_MAX_BUFFER + 10);
    }

    #[test]
    fn a_new_reader_starts_three_segments_from_the_end() {
        let b = LiveBuffer::new();
        let mut early = b.reader();
        b.push_segment(&seg(1, 10));
        b.push_segment(&seg(2, 10));
        // Fewer segments than the start count: from the oldest.
        let mut r = b.reader();
        assert_eq!(read_all(&mut r).len(), 20);
        for i in 3..=6u8 {
            b.push_segment(&seg(i, 10));
        }
        let mut late = b.reader();
        assert_eq!(
            read_all(&mut late),
            [seg(4, 10), seg(5, 10), seg(6, 10)].concat()
        );
        // The first reader never read: it still sees everything pushed since it began.
        assert_eq!(read_all(&mut early).len(), 60);
    }

    #[test]
    fn readers_and_idle_time_follow_the_reader_lifetime() {
        let b = LiveBuffer::new();
        assert_eq!(
            (b.readers(), b.idle_for(), b.had_reader()),
            (0, None, false)
        );
        let r1 = b.reader();
        let r2 = b.reader();
        assert_eq!((b.readers(), b.idle_for(), b.had_reader()), (2, None, true));
        drop(r1);
        assert_eq!((b.readers(), b.idle_for()), (1, None));
        drop(r2);
        assert_eq!(b.readers(), 0);
        std::thread::sleep(Duration::from_millis(5));
        assert!(b.idle_for().unwrap() >= Duration::from_millis(5));
        let _r3 = b.reader();
        assert_eq!(b.idle_for(), None, "a new reader resets the idle clock");
    }

    #[test]
    fn jump_to_newest_skips_to_the_last_segment() {
        let b = LiveBuffer::new();
        for i in 1..=5u8 {
            b.push_segment(&seg(i, 10));
        }
        let mut r = b.reader();
        let mut buf = [0u8; 4];
        r.read_exact(&mut buf).unwrap();
        r.jump_to_newest();
        assert_eq!(read_all(&mut r), seg(5, 10));
        // Empty buffer: nothing to jump over.
        let empty = LiveBuffer::new();
        let mut r = empty.reader();
        r.jump_to_newest();
        empty.push_segment(&seg(1, 3));
        assert_eq!(read_all(&mut r), seg(1, 3));
    }

    #[test]
    fn the_reader_is_not_seekable() {
        let b = LiveBuffer::new();
        let mut r = b.reader();
        assert!(!r.is_seekable());
        assert_eq!(r.byte_len(), None);
        assert_eq!(
            r.seek(SeekFrom::Start(0)).unwrap_err().kind(),
            io::ErrorKind::Unsupported
        );
    }

    #[test]
    fn ready_asks_for_the_read_ahead_unless_nothing_more_comes() {
        let b = LiveBuffer::new();
        b.push_segment(&seg(1, 100));
        let r = b.reader();
        assert!(!r.ready(101));
        assert!(r.ready(100));
        b.finish();
        assert!(
            r.ready(10_000),
            "an ended broadcast answers whatever is left"
        );
    }

    #[test]
    fn starved_means_every_reader_is_short_of_a_decode_step() {
        let b = LiveBuffer::new();
        assert!(!b.starved(), "nobody is waiting");
        b.push_segment(&seg(1, 40_000));
        let mut r = b.reader();
        assert!(!b.starved());
        let mut buf = vec![0u8; 30_000];
        r.read_exact(&mut buf).unwrap();
        assert!(b.starved(), "10 000 bytes left");
        let other = b.reader();
        assert!(!b.starved(), "a reader with plenty keeps it going");
        drop(other);
        assert!(b.starved());
        b.finish();
        assert!(!b.starved(), "an ended broadcast answers whatever is left");
    }

    #[test]
    fn empty_segments_and_empty_reads_are_harmless() {
        let b = LiveBuffer::new();
        b.push_segment(&[]);
        assert_eq!(b.segments(), 0);
        let mut r = b.reader();
        assert_eq!(r.read(&mut []).unwrap(), 0);
    }
}
