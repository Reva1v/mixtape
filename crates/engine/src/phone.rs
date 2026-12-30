//! What «Играть на телефоне» takes from the engine's player (`api phoneNow`): the current
//! track, its position and the queue after it.

use serde::Serialize;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PhoneNow {
    /// Where the current track is, in milliseconds (moved on to this moment while it plays).
    pub position_ms: u64,
    pub playing: bool,
    /// The current track's id, then the ids of the queue after it, in the queue's order.
    pub ids: Vec<String>,
    /// The current track's title and its artists joined by «, ».
    pub title: String,
    pub artist: String,
}

/// The ids of the queue after the current track. `current_index` is the queue's own index of it; the
/// queue shown may have lost rows that have no track in the library, so the index is trusted only
/// while it points at the current track's id, otherwise the first row with that id stands for it.
/// A current track that is not in the queue has nothing after it.
pub fn ids_after(queue: &[&str], current_index: Option<usize>, current: &str) -> Vec<String> {
    let at = current_index
        .filter(|&i| queue.get(i) == Some(&current))
        .or_else(|| queue.iter().position(|id| *id == current));
    at.map_or_else(Vec::new, |i| {
        queue[i + 1..].iter().map(|id| (*id).to_owned()).collect()
    })
}

/// The position now: the sampled one plus the time since it was taken while the track plays.
pub fn position_now(sampled_ms: u64, at_ms: u64, now: u64, playing: bool) -> u64 {
    if playing {
        sampled_ms.saturating_add(now.saturating_sub(at_ms))
    } else {
        sampled_ms
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_queue_after_the_current_track() {
        let q = ["a", "b", "c", "d"];
        assert_eq!(ids_after(&q, Some(1), "b"), ["c", "d"]);
        assert_eq!(ids_after(&q, Some(3), "d"), Vec::<String>::new());
        assert_eq!(ids_after(&q, Some(0), "a"), ["b", "c", "d"]);
    }

    #[test]
    fn a_wrong_index_falls_back_to_the_id() {
        let q = ["a", "b", "c", "d"];
        // The index points at another track (rows without a library entry were left out).
        assert_eq!(ids_after(&q, Some(0), "c"), ["d"]);
        assert_eq!(ids_after(&q, Some(9), "b"), ["c", "d"]);
        assert_eq!(ids_after(&q, None, "b"), ["c", "d"]);
    }

    #[test]
    fn a_current_track_outside_the_queue_has_nothing_after_it() {
        let q = ["a", "b"];
        assert!(ids_after(&q, Some(0), "x").is_empty());
        assert!(ids_after(&q, None, "x").is_empty());
        assert!(ids_after(&[], None, "x").is_empty());
    }

    #[test]
    fn history_is_not_taken() {
        let q = ["old1", "old2", "now", "next"];
        assert_eq!(ids_after(&q, Some(2), "now"), ["next"]);
    }

    #[test]
    fn the_position_moves_on_only_while_playing() {
        assert_eq!(position_now(10_000, 1_000, 3_500, true), 12_500);
        assert_eq!(position_now(10_000, 1_000, 3_500, false), 10_000);
        assert_eq!(position_now(0, 5_000, 5_000, true), 0);
        // A clock that went back never takes time off.
        assert_eq!(position_now(10_000, 5_000, 1_000, true), 10_000);
        assert_eq!(position_now(u64::MAX, 0, 10, true), u64::MAX);
    }
}
