//! Streaming hooks: tracks without audio on disk play through a [`StreamProvider`] the
//! shell implements (URL resolution, the sparse cache file, the HTTP filler), and the
//! player tells it which remote tracks come next so it can get them ready.

use crate::queue::Queue;
use mixtape_audio::Source;
use mixtape_core::{TrackId, Unplayable};
use std::fmt;

/// Why a stream could not be opened: a message for people, and, when YouTube refuses the track
/// for good (copyright, removed, private, region, age, members, Premium), which refusal.
/// Providers fill `unplayable` only for a permanent refusal; every other failure (network, rate
/// limit, bot check, a tool that crashed) leaves it `None` and is retried or skipped as before.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenError {
    pub message: String,
    pub unplayable: Option<Unplayable>,
}

impl OpenError {
    /// A permanent refusal; the message is the kind's short label.
    pub fn unplayable(u: Unplayable) -> Self {
        Self { message: u.kind.label().to_owned(), unplayable: Some(u) }
    }
}

impl From<String> for OpenError {
    fn from(message: String) -> Self {
        Self { message, unplayable: None }
    }
}

impl From<&str> for OpenError {
    fn from(message: &str) -> Self {
        Self { message: message.to_owned(), unplayable: None }
    }
}

impl fmt::Display for OpenError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

/// Called once with a source that can be opened, or the reason it cannot.
pub type Opened = Box<dyn FnOnce(Result<Source, OpenError>) + Send>;

/// URLs are resolved this many tracks ahead (yt-dlp takes seconds, batching helps).
pub const RESOLVE_AHEAD: usize = 5;
/// The window is resolved again (in one yt-dlp run) only once fewer than this many
/// upcoming tracks have a URL, so a run covers several tracks instead of one per change.
pub const RESOLVE_LOW_WATER: usize = 2;
/// This many upcoming tracks are downloaded into the cache ahead of time, once the current
/// track no longer needs the network.
pub const CACHE_AHEAD: usize = 1;

pub trait StreamProvider: Send + Sync {
    /// Starts streaming `id` and calls `done` once its source can be opened. Asking twice
    /// for the same track shares one download. A track other than the current one may wait
    /// until the current track's download has ended.
    ///
    /// A provider may refuse (an ordinary error) to open a live broadcast that is not the
    /// current track: a successor is never a live stream. The player ignores the errors of a
    /// successor, drops a live source handed to it as one, and opens the broadcast again once
    /// it is current.
    fn open(&self, id: &TrackId, done: Opened);
    /// The remote tracks after the current one, nearest first (at most [`RESOLVE_AHEAD`]):
    /// resolve their URLs, cache the first [`CACHE_AHEAD`] after the current track's
    /// download, and drop work for anything outside `current` and `upcoming`.
    fn prefetch(&self, current: Option<&TrackId>, upcoming: &[TrackId]);
}

/// The tracks within [`RESOLVE_AHEAD`] after the current one, in play order.
pub fn window(queue: &Queue) -> Vec<TrackId> {
    queue.upcoming(RESOLVE_AHEAD).map(|i| i.track_id.clone()).collect()
}

/// The tracks of `window` that have no audio on disk and that `skip` does not name (the ones
/// YouTube is known to refuse: no point resolving them), without repeats.
pub fn upcoming_remote(
    window: Vec<TrackId>,
    has_audio: impl Fn(&TrackId) -> bool,
    skip: impl Fn(&TrackId) -> bool,
) -> Vec<TrackId> {
    let mut out: Vec<TrackId> = Vec::new();
    for id in window {
        if !has_audio(&id) && !skip(&id) && !out.contains(&id) {
            out.push(id);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::queue::QueueContext;
    use mixtape_core::UnplayableKind;

    fn queue(n: usize) -> Queue {
        let ids: Vec<TrackId> = (0..n).map(|i| TrackId(format!("t{i}"))).collect();
        let mut q = Queue::new();
        q.set(ids, 0, QueueContext::None);
        q
    }

    fn names(ids: &[TrackId]) -> Vec<&str> {
        ids.iter().map(|t| t.as_str()).collect()
    }

    #[test]
    fn skips_tracks_on_disk_and_stops_at_the_window() {
        let got = upcoming_remote(window(&queue(10)), |id| id.as_str() == "t2", |_| false);
        assert_eq!(names(&got), ["t1", "t3", "t4", "t5"]);
    }

    #[test]
    fn marked_tracks_are_left_out_in_order() {
        let got = upcoming_remote(window(&queue(10)), |_| false, |id| matches!(id.as_str(), "t2" | "t4"));
        assert_eq!(names(&got), ["t1", "t3", "t5"]);
    }

    #[test]
    fn a_track_with_audio_stays_out_whether_marked_or_not() {
        let got = upcoming_remote(window(&queue(10)), |id| id.as_str() == "t3", |id| id.as_str() == "t3");
        assert_eq!(names(&got), ["t1", "t2", "t4", "t5"]);
    }

    #[test]
    fn everything_marked_leaves_nothing_and_a_repeat_is_listed_once() {
        assert!(upcoming_remote(window(&queue(10)), |_| false, |_| true).is_empty());
        let w = vec![TrackId::from("a"), TrackId::from("b"), TrackId::from("a")];
        assert_eq!(names(&upcoming_remote(w, |_| false, |_| false)), ["a", "b"]);
    }

    #[test]
    fn open_error_from_text_carries_no_refusal() {
        let from_string = OpenError::from(String::from("no network"));
        let from_str = OpenError::from("no network");
        assert_eq!(from_string, from_str);
        assert_eq!(from_str.message, "no network");
        assert!(from_str.unplayable.is_none());
        assert_eq!(from_str.to_string(), "no network");
    }

    #[test]
    fn open_error_for_a_refusal_keeps_the_kind_and_says_its_label() {
        let u = Unplayable { kind: UnplayableKind::Copyright, reason: "Believe".into() };
        let e = OpenError::unplayable(u.clone());
        assert_eq!(e.unplayable, Some(u));
        assert_eq!(e.message, UnplayableKind::Copyright.label());
    }
}
