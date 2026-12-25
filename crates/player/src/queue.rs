//! The play queue: what is playing, what comes next, repeat and shuffle.
//!
//! Items have a stable `uid`, so the same track can appear twice and the UI can address
//! a specific entry. Shuffle only reorders what is still ahead and remembers the
//! original order, so turning it off restores the album or playlist order.

use mixtape_core::{AlbumId, ArtistId, PlaylistId, TrackId};
use serde::{Deserialize, Serialize};
use ts_rs::TS;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum Repeat {
    #[default]
    Off,
    All,
    One,
}

/// How an item got into the queue.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum Origin {
    /// From the album, playlist or list the user started.
    Context,
    /// "Play next" / "Add to queue".
    User,
    /// Added by a running mix.
    Mix,
}

/// What the queue was started from; shown in the UI and used by mixes.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", tag = "kind", content = "id")]
#[ts(export)]
pub enum QueueContext {
    #[default]
    None,
    Album(AlbumId),
    Artist(ArtistId),
    Playlist(PlaylistId),
    Library,
    Liked,
    Search,
    Mix(TrackId),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct QueueItem {
    #[ts(type = "number")]
    pub uid: u64,
    pub track_id: TrackId,
    pub origin: Origin,
}

/// A step the queue takes over items that cannot play: where it lands and what it passed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pass {
    /// The item that plays next.
    pub uid: u64,
    pub track_id: TrackId,
    /// The items passed over to reach it, in the order met. Never the current item.
    pub skipped: Vec<TrackId>,
}

/// A queue without its local identity: ids instead of uids, positions instead of uid lists.
/// This is what travels to the other device ([`Queue::to_parts`] / [`Queue::from_parts`]).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct QueueParts {
    pub items: Vec<(TrackId, Origin)>,
    pub current: Option<usize>,
    pub repeat: Repeat,
    pub shuffle: bool,
    /// Indices into `items` in the order before shuffle was turned on; a permutation.
    pub original_order: Option<Vec<usize>>,
    pub context: QueueContext,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Queue {
    items: Vec<QueueItem>,
    current: Option<usize>,
    repeat: Repeat,
    shuffle: bool,
    /// Order of uids before shuffle was turned on.
    original_order: Option<Vec<u64>>,
    context: QueueContext,
    next_uid: u64,
}

impl Queue {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn items(&self) -> &[QueueItem] {
        &self.items
    }
    pub fn current_index(&self) -> Option<usize> {
        self.current
    }
    pub fn current(&self) -> Option<&QueueItem> {
        self.current.and_then(|i| self.items.get(i))
    }
    pub fn repeat(&self) -> Repeat {
        self.repeat
    }
    pub fn shuffle(&self) -> bool {
        self.shuffle
    }
    pub fn context(&self) -> &QueueContext {
        &self.context
    }
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// The queue as plain data. The pre-shuffle order is rebuilt as indices; uids it still
    /// names but the queue no longer holds are left out, and items it forgot go last (which
    /// is where restoring the order puts them anyway).
    pub fn to_parts(&self) -> QueueParts {
        let original_order = self.original_order.as_ref().map(|order| {
            let mut seen = vec![false; self.items.len()];
            let mut out = Vec::with_capacity(self.items.len());
            for uid in order {
                if let Some(i) = self.index_of(*uid).filter(|i| !seen[*i]) {
                    seen[i] = true;
                    out.push(i);
                }
            }
            out.extend((0..self.items.len()).filter(|i| !seen[*i]));
            out
        });
        QueueParts {
            items: self
                .items
                .iter()
                .map(|i| (i.track_id.clone(), i.origin))
                .collect(),
            current: self.current,
            repeat: self.repeat,
            shuffle: self.shuffle,
            original_order,
            context: self.context.clone(),
        }
    }

    /// A queue from [`QueueParts`], with fresh uids. `None` when `current` is out of range,
    /// or `original_order` isn't a permutation of the item indices.
    pub fn from_parts(parts: QueueParts) -> Option<Queue> {
        let n = parts.items.len();
        if parts.current.is_some_and(|c| c >= n) {
            return None;
        }
        if let Some(order) = &parts.original_order {
            let mut seen = vec![false; n];
            if order.len() != n
                || order
                    .iter()
                    .any(|&i| i >= n || std::mem::replace(&mut seen[i], true))
            {
                return None;
            }
        }
        let mut q = Queue::new();
        q.items = parts.items.into_iter().map(|(t, o)| q.make(t, o)).collect();
        q.original_order = parts
            .original_order
            .map(|o| o.into_iter().map(|i| q.items[i].uid).collect());
        q.current = parts.current;
        q.repeat = parts.repeat;
        q.shuffle = parts.shuffle;
        q.context = parts.context;
        Some(q)
    }

    /// A room's queue: the items keep the host's uids; `current` is where this member is.
    pub fn guided(items: Vec<QueueItem>, current: Option<u64>) -> Queue {
        let current = current.and_then(|uid| items.iter().position(|i| i.uid == uid));
        let next_uid = items.iter().map(|i| i.uid).max().unwrap_or(0);
        Queue { items, current, next_uid, ..Queue::default() }
    }

    fn make(&mut self, track_id: TrackId, origin: Origin) -> QueueItem {
        self.next_uid += 1;
        QueueItem {
            uid: self.next_uid,
            track_id,
            origin,
        }
    }

    fn index_of(&self, uid: u64) -> Option<usize> {
        self.items.iter().position(|i| i.uid == uid)
    }

    /// Replaces the queue with `tracks`, starting at `start`.
    pub fn set(&mut self, tracks: Vec<TrackId>, start: usize, context: QueueContext) {
        let origin = if matches!(context, QueueContext::Mix(_)) {
            Origin::Mix
        } else {
            Origin::Context
        };
        self.items = tracks
            .into_iter()
            .map(|t| self.make(t, origin))
            .collect::<Vec<_>>();
        self.current = (!self.items.is_empty()).then(|| start.min(self.items.len() - 1));
        self.context = context;
        self.original_order = None;
        if self.shuffle {
            self.shuffle_upcoming();
        }
    }

    /// Inserts right after the current item ("Play next").
    pub fn play_next(&mut self, tracks: Vec<TrackId>) {
        let at = self.current.map_or(0, |c| c + 1);
        self.insert_at(at, tracks, Origin::User);
    }

    /// Inserts after the items the user already queued, before the rest of the context.
    pub fn add_to_queue(&mut self, tracks: Vec<TrackId>) {
        let mut at = self.current.map_or(0, |c| c + 1);
        while self.items.get(at).is_some_and(|i| i.origin == Origin::User) {
            at += 1;
        }
        self.insert_at(at, tracks, Origin::User);
    }

    /// Appends tracks fetched by a mix.
    pub fn append_mix(&mut self, tracks: Vec<TrackId>) {
        let at = self.items.len();
        self.insert_at(at, tracks, Origin::Mix);
    }

    /// Drops every upcoming mix item and appends `tracks` instead (a mix chip was picked).
    /// The current item and user-queued items stay.
    pub fn replace_upcoming_mix(&mut self, tracks: Vec<TrackId>) {
        let cur = self.current.unwrap_or(0);
        let mut i = 0;
        self.items.retain(|item| {
            let keep = i <= cur || item.origin != Origin::Mix;
            i += 1;
            keep
        });
        self.append_mix(tracks);
    }

    fn insert_at(&mut self, at: usize, tracks: Vec<TrackId>, origin: Origin) {
        let new: Vec<QueueItem> = tracks.into_iter().map(|t| self.make(t, origin)).collect();
        if let Some(order) = &mut self.original_order {
            order.extend(new.iter().map(|i| i.uid));
        }
        let at = at.min(self.items.len());
        self.items.splice(at..at, new);
        if self.current.is_none() && !self.items.is_empty() {
            self.current = Some(0);
        }
    }

    pub fn remove(&mut self, uid: u64) -> bool {
        let Some(idx) = self.index_of(uid) else {
            return false;
        };
        self.items.remove(idx);
        if let Some(order) = &mut self.original_order {
            order.retain(|u| *u != uid);
        }
        self.current = match self.current {
            _ if self.items.is_empty() => None,
            Some(c) if idx < c => Some(c - 1),
            Some(c) => Some(c.min(self.items.len() - 1)),
            None => None,
        };
        true
    }

    /// Moves an item to `to` (index in the list after the move).
    pub fn move_item(&mut self, uid: u64, to: usize) -> bool {
        let Some(from) = self.index_of(uid) else {
            return false;
        };
        let current_uid = self.current().map(|i| i.uid);
        let item = self.items.remove(from);
        let to = to.min(self.items.len());
        self.items.insert(to, item);
        self.current = current_uid.and_then(|u| self.index_of(u));
        true
    }

    /// Keeps only the current item.
    pub fn clear_upcoming(&mut self) {
        if let Some(c) = self.current {
            self.items.truncate(c + 1);
            self.items.drain(..c);
            self.current = Some(0);
        } else {
            self.items.clear();
        }
        self.original_order = None;
    }

    pub fn jump(&mut self, uid: u64) -> Option<&QueueItem> {
        self.current = Some(self.index_of(uid)?);
        self.current()
    }

    /// The item that plays after the current one. `auto` is true when the current track
    /// ended by itself: only then does "repeat one" replay it.
    pub fn peek_next(&self, auto: bool) -> Option<&QueueItem> {
        let c = self.current?;
        if auto && self.repeat == Repeat::One {
            return self.items.get(c);
        }
        match self.items.get(c + 1) {
            Some(i) => Some(i),
            None if self.repeat != Repeat::Off => self.items.first(),
            None => None,
        }
    }

    pub fn advance(&mut self, auto: bool) -> Option<&QueueItem> {
        let uid = self.peek_next(auto)?.uid;
        self.jump(uid)
    }

    /// [`Queue::peek_next`] that passes over items `skip` names (tracks YouTube refuses). One
    /// pass over the queue at most: with repeat on it wraps and meets the current item last, and
    /// when nothing in it can play the answer is `None` (the queue ends; no endless loop).
    /// «Repeat one» on an automatic move replays the current item unless `skip` names it.
    pub fn next_where(&self, auto: bool, skip: impl Fn(&TrackId) -> bool) -> Option<Pass> {
        let c = self.current?;
        let n = self.items.len();
        if auto && self.repeat == Repeat::One {
            let cur = self.items.get(c)?;
            if !skip(&cur.track_id) {
                return Some(Pass { uid: cur.uid, track_id: cur.track_id.clone(), skipped: Vec::new() });
            }
        }
        let wrap = if self.repeat == Repeat::Off { 0..0 } else { 0..(c + 1).min(n) };
        self.first_playable((c + 1..n).chain(wrap), c, skip)
    }

    /// [`Queue::back`] that passes over items `skip` names; wraps to the end only with repeat on.
    /// `None` when nothing before the current item can play (the player stays where it is).
    pub fn back_where(&self, skip: impl Fn(&TrackId) -> bool) -> Option<Pass> {
        let c = self.current?;
        let n = self.items.len();
        let wrap = if self.repeat == Repeat::Off { 0..0 } else { c..n };
        self.first_playable((0..c.min(n)).rev().chain(wrap.rev()), c, skip)
    }

    fn first_playable(
        &self,
        order: impl Iterator<Item = usize>,
        current: usize,
        skip: impl Fn(&TrackId) -> bool,
    ) -> Option<Pass> {
        let mut skipped = Vec::new();
        for i in order {
            let item = self.items.get(i)?;
            if !skip(&item.track_id) {
                return Some(Pass { uid: item.uid, track_id: item.track_id.clone(), skipped });
            }
            if i != current {
                skipped.push(item.track_id.clone());
            }
        }
        None
    }

    /// Previous item; wraps to the end only with repeat on.
    pub fn back(&mut self) -> Option<&QueueItem> {
        let c = self.current?;
        let idx = match c.checked_sub(1) {
            Some(i) => i,
            None if self.repeat != Repeat::Off => self.items.len().checked_sub(1)?,
            None => return None,
        };
        self.current = Some(idx);
        self.current()
    }

    /// Up to `n` items after the current one, for prefetching.
    pub fn upcoming(&self, n: usize) -> impl Iterator<Item = &QueueItem> {
        let start = self.current.map_or(0, |c| c + 1);
        self.items.iter().skip(start).take(n)
    }

    pub fn remaining(&self) -> usize {
        self.current
            .map_or(self.items.len(), |c| self.items.len() - c - 1)
    }

    pub fn set_repeat(&mut self, repeat: Repeat) {
        self.repeat = repeat;
    }

    pub fn set_shuffle(&mut self, on: bool) {
        if on == self.shuffle {
            return;
        }
        self.shuffle = on;
        if on {
            self.original_order = Some(self.items.iter().map(|i| i.uid).collect());
            self.shuffle_upcoming();
        } else if let Some(order) = self.original_order.take() {
            self.restore_order(&order);
        }
    }

    /// Shuffles what is ahead. In a queue that is not a mix, the mix part appended after it
    /// (autoplay, spec 013) is not shuffled into the album: only the items before the first
    /// upcoming `Origin::Mix` item move. A mix item that is playing already makes the rest a
    /// mix in all but name, and a `Mix` context is all mix: both shuffle everything ahead.
    fn shuffle_upcoming(&mut self) {
        let start = self.current.map_or(0, |c| c + 1);
        let mix_playing = self.current().is_some_and(|i| i.origin == Origin::Mix);
        let end = if mix_playing || matches!(self.context, QueueContext::Mix(_)) {
            self.items.len()
        } else {
            self.items[start.min(self.items.len())..]
                .iter()
                .position(|i| i.origin == Origin::Mix)
                .map_or(self.items.len(), |p| start + p)
        };
        if start < end {
            fastrand::shuffle(&mut self.items[start..end]);
        }
    }

    /// Upcoming items a mix added.
    pub fn mix_items_ahead(&self) -> usize {
        let start = self.current.map_or(0, |c| c + 1);
        self.items
            .iter()
            .skip(start)
            .filter(|i| i.origin == Origin::Mix)
            .count()
    }

    /// Puts items back in their pre-shuffle order; the current item keeps playing.
    fn restore_order(&mut self, order: &[u64]) {
        let rank = |uid: u64| order.iter().position(|u| *u == uid).unwrap_or(usize::MAX);
        let current_uid = self.current().map(|i| i.uid);
        self.items.sort_by_key(|i| rank(i.uid));
        self.current = current_uid.and_then(|u| self.index_of(u));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids(names: &[&str]) -> Vec<TrackId> {
        names.iter().map(|n| TrackId::from(*n)).collect()
    }

    fn order(q: &Queue) -> Vec<&str> {
        q.items().iter().map(|i| i.track_id.as_str()).collect()
    }

    fn cur(q: &Queue) -> &str {
        q.current().unwrap().track_id.as_str()
    }

    #[test]
    fn plays_through_and_repeats() {
        let mut q = Queue::new();
        q.set(ids(&["a", "b", "c"]), 1, QueueContext::Library);
        assert_eq!(cur(&q), "b");
        assert_eq!(q.advance(true).unwrap().track_id.as_str(), "c");
        assert!(q.advance(true).is_none());
        q.set_repeat(Repeat::All);
        assert_eq!(q.advance(true).unwrap().track_id.as_str(), "a");
        q.set_repeat(Repeat::One);
        assert_eq!(q.advance(true).unwrap().track_id.as_str(), "a");
        // A manual "next" skips even with repeat one.
        assert_eq!(q.advance(false).unwrap().track_id.as_str(), "b");
        assert_eq!(q.back().unwrap().track_id.as_str(), "a");
        assert_eq!(q.back().unwrap().track_id.as_str(), "c"); // wraps with repeat on
    }

    fn blocked<'a>(names: &'a [&'a str]) -> impl Fn(&TrackId) -> bool + 'a {
        move |t| names.contains(&t.as_str())
    }

    fn skipped(p: &Pass) -> Vec<&str> {
        p.skipped.iter().map(|t| t.as_str()).collect()
    }

    #[test]
    fn next_where_without_marks_is_peek_next() {
        for repeat in [Repeat::Off, Repeat::All, Repeat::One] {
            for start in 0..3 {
                for auto in [true, false] {
                    let mut q = Queue::new();
                    q.set(ids(&["a", "b", "c"]), start, QueueContext::Library);
                    q.set_repeat(repeat);
                    let p = q.next_where(auto, |_| false);
                    assert_eq!(p.as_ref().map(|p| p.uid), q.peek_next(auto).map(|i| i.uid), "{repeat:?} {start} {auto}");
                    assert!(p.is_none_or(|p| p.skipped.is_empty()));
                }
            }
        }
    }

    #[test]
    fn next_where_passes_over_marked_items_in_order() {
        let mut q = Queue::new();
        q.set(ids(&["a", "x", "y", "b", "z"]), 0, QueueContext::Library);
        let p = q.next_where(true, blocked(&["x", "y", "z"])).unwrap();
        assert_eq!((p.track_id.as_str(), skipped(&p)), ("b", vec!["x", "y"]));
        assert_eq!(q.jump(p.uid).unwrap().track_id.as_str(), "b");
        // Only marked items remain ahead and repeat is off: the queue ends.
        assert_eq!(q.next_where(true, blocked(&["z"])), None);
    }

    #[test]
    fn next_where_makes_one_pass_with_repeat_all() {
        let mut q = Queue::new();
        q.set(ids(&["a", "b", "c"]), 1, QueueContext::Library);
        q.set_repeat(Repeat::All);
        // Wraps around to the first playable one, current item excluded from what was passed.
        let p = q.next_where(true, blocked(&["c", "a"])).unwrap();
        assert_eq!((p.track_id.as_str(), skipped(&p)), ("b", vec!["c", "a"]));
        // Everything marked, the current item included: one pass, then nothing.
        assert_eq!(q.next_where(true, |_| true), None);
        assert_eq!(q.next_where(false, |_| true), None);
        // A single marked item with repeat all: nothing to move to.
        let mut one = Queue::new();
        one.set(ids(&["a"]), 0, QueueContext::Library);
        one.set_repeat(Repeat::All);
        assert_eq!(one.next_where(true, |_| true), None);
        assert_eq!(one.next_where(true, |_| false).unwrap().track_id.as_str(), "a");
    }

    #[test]
    fn next_where_repeat_one_replays_unless_marked() {
        let mut q = Queue::new();
        q.set(ids(&["a", "b", "c"]), 0, QueueContext::Library);
        q.set_repeat(Repeat::One);
        assert_eq!(q.next_where(true, blocked(&["b"])).unwrap().track_id.as_str(), "a");
        // A manual move ignores repeat-one but still passes marked items.
        assert_eq!(q.next_where(false, blocked(&["b"])).unwrap().track_id.as_str(), "c");
        // The current item is marked: move on to the next playable one, nothing else playable: none.
        assert_eq!(q.next_where(true, blocked(&["a"])).unwrap().track_id.as_str(), "b");
        assert_eq!(q.next_where(true, |_| true), None);
    }

    #[test]
    fn back_where_passes_over_marked_items_and_wraps_only_with_repeat() {
        let mut q = Queue::new();
        q.set(ids(&["a", "x", "y", "b"]), 3, QueueContext::Library);
        let p = q.back_where(blocked(&["x", "y"])).unwrap();
        assert_eq!((p.track_id.as_str(), skipped(&p)), ("a", vec!["y", "x"]));
        // Nothing playable before the current item and repeat off: stays.
        assert_eq!(q.back_where(blocked(&["a", "x", "y"])), None);
        let mut start = Queue::new();
        start.set(ids(&["a", "b", "c"]), 0, QueueContext::Library);
        assert_eq!(start.back_where(|_| false), None);
        start.set_repeat(Repeat::All);
        let p = start.back_where(blocked(&["c"])).unwrap();
        assert_eq!((p.track_id.as_str(), skipped(&p)), ("b", vec!["c"]));
        assert_eq!(start.back_where(|_| true), None);
    }

    #[test]
    fn next_where_on_an_empty_queue_or_without_a_current_item_is_none() {
        let q = Queue::new();
        assert_eq!(q.next_where(true, |_| false), None);
        assert_eq!(q.back_where(|_| false), None);
    }

    #[test]
    fn play_next_and_add_to_queue_order() {
        let mut q = Queue::new();
        q.set(ids(&["a", "b", "c"]), 0, QueueContext::Library);
        q.add_to_queue(ids(&["x"]));
        q.add_to_queue(ids(&["y"]));
        q.play_next(ids(&["n"]));
        assert_eq!(order(&q), ["a", "n", "x", "y", "b", "c"]);
        assert_eq!(q.items()[1].origin, Origin::User);
    }

    #[test]
    fn remove_and_move_keep_current() {
        let mut q = Queue::new();
        q.set(ids(&["a", "b", "c", "d"]), 2, QueueContext::Library);
        let a = q.items()[0].uid;
        assert!(q.remove(a));
        assert_eq!(cur(&q), "c");
        let d = q.items()[2].uid;
        assert!(q.move_item(d, 0));
        assert_eq!(order(&q), ["d", "b", "c"]);
        assert_eq!(cur(&q), "c");
        let c = q.current().unwrap().uid;
        q.remove(c);
        assert_eq!(cur(&q), "b"); // index clamped to the last item
    }

    #[test]
    fn shuffle_only_touches_upcoming_and_restores() {
        let names: Vec<String> = (0..30).map(|i| format!("t{i}")).collect();
        let tracks: Vec<TrackId> = names.iter().map(|n| TrackId::from(n.as_str())).collect();
        let mut q = Queue::new();
        q.set(tracks.clone(), 5, QueueContext::Library);
        q.set_shuffle(true);
        assert_eq!(
            &order(&q)[..6],
            &names[..6].iter().map(String::as_str).collect::<Vec<_>>()[..]
        );
        assert_eq!(cur(&q), "t5");
        assert_ne!(
            order(&q),
            names.iter().map(String::as_str).collect::<Vec<_>>()
        );
        q.advance(false);
        let playing = cur(&q).to_owned();
        q.set_shuffle(false);
        assert_eq!(
            order(&q),
            names.iter().map(String::as_str).collect::<Vec<_>>()
        );
        assert_eq!(cur(&q), playing);
    }

    #[test]
    fn mix_items_are_replaced_by_chip() {
        let mut q = Queue::new();
        q.set(ids(&["seed"]), 0, QueueContext::Mix(TrackId::from("seed")));
        q.append_mix(ids(&["m1", "m2", "m3"]));
        q.advance(false);
        q.add_to_queue(ids(&["u"]));
        q.replace_upcoming_mix(ids(&["c1", "c2"]));
        assert_eq!(order(&q), ["seed", "m1", "u", "c1", "c2"]);
        assert_eq!(cur(&q), "m1");
        assert_eq!(q.remaining(), 3);
    }

    #[test]
    fn clear_keeps_current() {
        let mut q = Queue::new();
        q.set(ids(&["a", "b", "c"]), 1, QueueContext::Library);
        q.clear_upcoming();
        assert_eq!(order(&q), ["b"]);
        assert_eq!(cur(&q), "b");
    }

    fn parts(items: &[&str], current: Option<usize>, order: Option<Vec<usize>>) -> QueueParts {
        QueueParts {
            items: items
                .iter()
                .map(|n| (TrackId::from(*n), Origin::Context))
                .collect(),
            current,
            repeat: Repeat::Off,
            shuffle: order.is_some(),
            original_order: order,
            context: QueueContext::Library,
        }
    }

    #[test]
    fn parts_round_trip_with_shuffle_off() {
        let mut q = Queue::new();
        q.set(
            ids(&["a", "b", "c", "d"]),
            2,
            QueueContext::Album(AlbumId::from("MPREx")),
        );
        q.play_next(ids(&["n"]));
        q.set_repeat(Repeat::All);
        let p = q.to_parts();
        assert_eq!(p.original_order, None);
        assert_eq!(
            (p.current, p.repeat, p.shuffle),
            (Some(2), Repeat::All, false)
        );
        assert_eq!(p.items[3], (TrackId::from("n"), Origin::User));
        let back = Queue::from_parts(p.clone()).unwrap();
        assert_eq!(order(&back), order(&q));
        assert_eq!(back.to_parts(), p);
        assert_eq!(cur(&back), "c");
        assert_eq!(back.context(), q.context());
        // New uids, but unique.
        let mut uids: Vec<u64> = back.items().iter().map(|i| i.uid).collect();
        uids.sort_unstable();
        uids.dedup();
        assert_eq!(uids.len(), 5);
    }

    #[test]
    fn parts_round_trip_with_shuffle_on_and_off_restores_the_order() {
        let names: Vec<String> = (0..40).map(|i| format!("t{i}")).collect();
        let tracks: Vec<TrackId> = names.iter().map(|n| TrackId::from(n.as_str())).collect();
        let mut q = Queue::new();
        q.set(tracks, 7, QueueContext::Library);
        q.set_shuffle(true);
        q.advance(false);
        let p = q.to_parts();
        assert!(p.shuffle);
        let mut sorted = p.original_order.clone().unwrap();
        sorted.sort_unstable();
        assert_eq!(sorted, (0..40).collect::<Vec<_>>());
        let mut back = Queue::from_parts(p.clone()).unwrap();
        assert_eq!(back.to_parts(), p);
        assert!(back.shuffle());
        let playing = cur(&back).to_owned();
        back.set_shuffle(false);
        assert_eq!(
            order(&back),
            names.iter().map(String::as_str).collect::<Vec<_>>()
        );
        assert_eq!(cur(&back), playing);
    }

    #[test]
    fn parts_keep_duplicates_of_one_track_apart() {
        let mut q = Queue::new();
        q.set(ids(&["a", "x", "b", "x", "x"]), 3, QueueContext::Library);
        q.set_shuffle(true);
        let p = q.to_parts();
        let mut back = Queue::from_parts(p.clone()).unwrap();
        assert_eq!(
            back.items()
                .iter()
                .filter(|i| i.track_id.as_str() == "x")
                .count(),
            3
        );
        assert_eq!(back.current_index(), q.current_index());
        assert_eq!(back.to_parts(), p);
        back.set_shuffle(false);
        assert_eq!(order(&back), ["a", "x", "b", "x", "x"]);
        assert_eq!(cur(&back), "x");
    }

    #[test]
    fn parts_of_an_empty_queue_and_of_one_without_current() {
        let q = Queue::new();
        let p = q.to_parts();
        assert_eq!(p, QueueParts::default());
        let back = Queue::from_parts(p).unwrap();
        assert!(back.is_empty() && back.current().is_none());

        let back = Queue::from_parts(parts(&["a", "b"], None, None)).unwrap();
        assert_eq!(order(&back), ["a", "b"]);
        assert!(back.current().is_none());
        // Shuffle on with no order (the queue was set while shuffling).
        let mut p = parts(&["a", "b"], Some(0), None);
        p.shuffle = true;
        assert_eq!(
            Queue::from_parts(p).unwrap().to_parts().original_order,
            None
        );
    }

    #[test]
    fn bad_parts_are_refused() {
        assert!(
            Queue::from_parts(parts(&["a", "b"], Some(2), None)).is_none(),
            "current past the end"
        );
        assert!(
            Queue::from_parts(parts(&[], Some(0), None)).is_none(),
            "current in an empty queue"
        );
        assert!(
            Queue::from_parts(parts(&["a", "b", "c"], Some(0), Some(vec![0, 1, 1]))).is_none(),
            "repeat"
        );
        assert!(
            Queue::from_parts(parts(&["a", "b", "c"], Some(0), Some(vec![0, 1, 3]))).is_none(),
            "out of range"
        );
        assert!(
            Queue::from_parts(parts(&["a", "b", "c"], Some(0), Some(vec![0, 1]))).is_none(),
            "missing index"
        );
        assert!(
            Queue::from_parts(parts(&["a"], Some(0), Some(vec![0, 0]))).is_none(),
            "too long"
        );
        assert!(Queue::from_parts(parts(&["a", "b", "c"], Some(0), Some(vec![2, 0, 1]))).is_some());
    }

    #[test]
    fn to_parts_copes_with_an_order_that_went_stale() {
        // A replaced mix leaves uids in the order that the queue no longer holds.
        let mut q = Queue::new();
        q.set(ids(&["seed"]), 0, QueueContext::Mix(TrackId::from("seed")));
        q.set_shuffle(true);
        q.append_mix(ids(&["m1", "m2"]));
        q.replace_upcoming_mix(ids(&["c1"]));
        let p = q.to_parts();
        let mut sorted = p.original_order.clone().unwrap();
        sorted.sort_unstable();
        assert_eq!(sorted, (0..p.items.len()).collect::<Vec<_>>());
        assert!(Queue::from_parts(p).is_some());
    }

    #[test]
    fn snapshot_roundtrip() {
        let mut q = Queue::new();
        q.set(
            ids(&["a", "b"]),
            1,
            QueueContext::Album(AlbumId::from("MPREx")),
        );
        q.set_shuffle(true);
        let json = serde_json::to_string(&q).unwrap();
        let back: Queue = serde_json::from_str(&json).unwrap();
        assert_eq!(back.items(), q.items());
        assert_eq!(back.current_index(), Some(1));
        assert!(back.shuffle());
    }

    // ----- autoplay: the mix part after an album (spec 013) -----

    fn album_names() -> Vec<String> {
        (1..=8).map(|i| format!("a{i}")).collect()
    }

    fn album_ctx() -> QueueContext {
        QueueContext::Album(AlbumId::from("MPREx"))
    }

    /// An album of 8 with 5 mix items after it, current at `at`.
    fn album_then_mix(at: usize) -> Queue {
        let names = album_names();
        let mut q = Queue::new();
        q.set(
            names.iter().map(|n| TrackId::from(n.as_str())).collect(),
            at,
            album_ctx(),
        );
        q.append_mix(ids(&["m1", "m2", "m3", "m4", "m5"]));
        q
    }

    #[test]
    fn shuffle_keeps_the_mix_after_the_album_last_and_in_order() {
        let mut shuffled_somewhere = false;
        for _ in 0..100 {
            let mut q = album_then_mix(0);
            q.set_shuffle(true);
            let got = order(&q);
            assert_eq!(got[0], "a1");
            assert_eq!(&got[8..], ["m1", "m2", "m3", "m4", "m5"], "{got:?}");
            let mut album: Vec<_> = got[..8].to_vec();
            shuffled_somewhere |= album != album_names();
            album.sort_unstable();
            assert_eq!(album, album_names(), "the album part holds the same tracks");
        }
        assert!(shuffled_somewhere, "the album part is shuffled");
    }

    #[test]
    fn shuffle_off_restores_the_album_order_then_the_mix() {
        for _ in 0..30 {
            let mut q = album_then_mix(2);
            q.set_shuffle(true);
            q.set_shuffle(false);
            let mut want = album_names();
            want.extend(["m1", "m2", "m3", "m4", "m5"].map(String::from));
            assert_eq!(order(&q), want);
            assert_eq!(cur(&q), "a3");
        }
    }

    #[test]
    fn a_mix_appended_while_shuffled_lands_last_and_survives_shuffle_off() {
        for _ in 0..30 {
            let names = album_names();
            let mut q = Queue::new();
            q.set(
                names.iter().map(|n| TrackId::from(n.as_str())).collect(),
                0,
                album_ctx(),
            );
            q.set_shuffle(true);
            q.append_mix(ids(&["m1", "m2"]));
            assert_eq!(&order(&q)[8..], ["m1", "m2"]);
            // A later shuffle pass (a new queue under shuffle) still keeps them behind.
            q.set_shuffle(false);
            let mut want = album_names();
            want.extend(["m1", "m2"].map(String::from));
            assert_eq!(order(&q), want);
        }
    }

    #[test]
    fn a_mix_context_still_shuffles_everything_ahead() {
        let mut moved = false;
        for _ in 0..100 {
            let mut q = Queue::new();
            let tracks: Vec<TrackId> = (0..20).map(|i| TrackId::from(format!("m{i}").as_str())).collect();
            q.set(tracks, 0, QueueContext::Mix(TrackId::from("m0")));
            q.set_shuffle(true);
            let got = order(&q);
            let mut sorted = got.clone();
            sorted.sort_by_key(|s| s[1..].parse::<u32>().unwrap());
            moved |= got != sorted;
        }
        assert!(moved, "mix items ahead are shuffled among themselves");
    }

    #[test]
    fn a_playing_mix_item_makes_the_rest_shuffle_as_before() {
        // The album is over; the mix plays. Shuffle then moves the mix items ahead.
        let mut moved = false;
        for _ in 0..100 {
            let mut q = album_then_mix(0);
            q.jump(q.items()[8].uid); // m1 plays
            assert_eq!(q.current().unwrap().origin, Origin::Mix);
            q.set_shuffle(true);
            assert_eq!(cur(&q), "m1");
            assert_eq!(
                order(&q)[..9],
                album_names()
                    .iter()
                    .map(String::as_str)
                    .chain(["m1"])
                    .collect::<Vec<_>>()[..]
            );
            moved |= order(&q)[9..] != ["m2", "m3", "m4", "m5"];
        }
        assert!(moved);
    }

    #[test]
    fn set_with_shuffle_on_in_an_album_context_shuffles_all_of_it() {
        // A fresh queue has no mix items yet, so the whole rest moves.
        let names: Vec<String> = (0..30).map(|i| format!("t{i}")).collect();
        let tracks: Vec<TrackId> = names.iter().map(|n| TrackId::from(n.as_str())).collect();
        let mut q = Queue::new();
        q.set_shuffle(true);
        let mut moved = false;
        for _ in 0..20 {
            q.set(tracks.clone(), 0, album_ctx());
            moved |= order(&q) != names.iter().map(String::as_str).collect::<Vec<_>>();
        }
        assert!(moved);
    }

    #[test]
    fn user_items_before_the_mix_shuffle_with_the_album() {
        let mut q = album_then_mix(0);
        q.play_next(ids(&["u1"]));
        for _ in 0..30 {
            q.set_shuffle(true);
            let got = order(&q);
            assert_eq!(&got[got.len() - 5..], ["m1", "m2", "m3", "m4", "m5"]);
            q.set_shuffle(false);
        }
    }

    #[test]
    fn mix_items_ahead_counts_only_upcoming_mix_items() {
        let mut q = album_then_mix(0);
        assert_eq!(q.mix_items_ahead(), 5);
        q.jump(q.items()[8].uid); // m1 plays: 4 more ahead, the played one is not counted
        assert_eq!(q.mix_items_ahead(), 4);
        q.jump(q.items()[12].uid); // m5 plays: none ahead
        assert_eq!(q.mix_items_ahead(), 0);
        let mut plain = Queue::new();
        plain.set(ids(&["a", "b"]), 0, album_ctx());
        assert_eq!(plain.mix_items_ahead(), 0);
        assert_eq!(Queue::new().mix_items_ahead(), 0);
    }
}
