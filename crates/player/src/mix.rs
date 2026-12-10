//! A running mix ("Включить микс"): which YouTube Music radios feed the queue, their chips,
//! the continuation tokens and the tracks already handed out, so a page never repeats one.
//!
//! A mix is one or more radio feeds: «Включить микс» on one track is one feed, a mix from
//! several selected tracks (a blend) is one feed per seed. The session only keeps state;
//! fetching pages is the shell's job. It asks [`MixSession::begin_more`] when the queue runs
//! low (one cursor per feed that still continues) and hands the blended page back to
//! [`MixSession::accept_more`].

use crate::state::Chip;
use mixtape_core::TrackId;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::sync::atomic::{AtomicU64, Ordering};

/// Generations are unique across sessions: a page fetched for an old mix never matches a
/// newer one, even though each new session starts over.
static GENERATIONS: AtomicU64 = AtomicU64::new(0);

pub(crate) fn next_generation() -> u64 {
    GENERATIONS.fetch_add(1, Ordering::SeqCst) + 1
}

/// Load the next page when this many tracks or fewer are left after the current one.
pub const LOW_WATER: usize = 5;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MixChip {
    pub id: String,
    pub title: String,
    pub playlist_id: Option<String>,
    pub params: Option<String>,
    pub selected: bool,
}

/// One radio of a mix: the seed it was made from and where to continue it. Feed 0 of a
/// session lives in [`MixSession`]'s own fields (see there); this is the shape of the others.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Feed {
    pub seed: TrackId,
    #[serde(default)]
    pub playlist_id: Option<String>,
    #[serde(default)]
    pub continuation: Option<String>,
}

/// One page of a mix, already stored in the library as tracks.
#[derive(Debug, Clone, Default)]
pub struct MixPage {
    pub tracks: Vec<TrackId>,
    pub chips: Vec<MixChip>,
    pub continuation: Option<String>,
    pub playlist_id: Option<String>,
    /// The radios of the other seeds of a blend, in seed order (the first radio is in the
    /// fields above). Empty for a one-seed mix.
    pub more_feeds: Vec<Feed>,
}

/// Where one feed continues from. `feed` counts like [`MixSession::seeds`]: 0 is the first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cursor {
    pub feed: usize,
    pub playlist_id: String,
    pub continuation: String,
}

/// What to ask YouTube Music for next: every feed that still continues.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MoreRequest {
    /// Bumped by a chip switch; a page fetched for an older generation is dropped.
    pub generation: u64,
    pub cursors: Vec<Cursor>,
}

/// The new place of one feed after its page came back. `continuation: None` ends the feed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CursorUpdate {
    pub feed: usize,
    pub playlist_id: Option<String>,
    pub continuation: Option<String>,
}

/// The blended answer to a [`MoreRequest`]. A feed whose fetch failed has no update, so its
/// cursor stays and the next low-water check asks for it again.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MorePage {
    pub tracks: Vec<TrackId>,
    pub updates: Vec<CursorUpdate>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MixSession {
    /// The seed of feed 0. Feed 0 stays in `seed` / `playlist_id` / `continuation` so a saved
    /// queue, an older app or a peer that does not know blends reads a blend as the one-radio
    /// mix of its first seed.
    pub seed: TrackId,
    playlist_id: Option<String>,
    chips: Vec<MixChip>,
    continuation: Option<String>,
    /// Feeds 1.. of a blend; absent in every mix saved before blends existed.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    more_feeds: Vec<Feed>,
    seen: HashSet<TrackId>,
    generation: u64,
    /// What started the mix (a Home mix card's playlist id); `None` for «Включить микс».
    /// Absent in queues saved before it existed.
    #[serde(default)]
    source: Option<String>,
    #[serde(skip)]
    loading: bool,
}

impl MixSession {
    /// Starts a session from the first page; returns the tracks to queue, seed first.
    pub fn start(seed: TrackId, page: MixPage) -> (Self, Vec<TrackId>) {
        Self::start_from(seed, page, None)
    }

    /// Like [`MixSession::start`], remembering what started the mix.
    pub fn start_from(
        seed: TrackId,
        page: MixPage,
        source: Option<String>,
    ) -> (Self, Vec<TrackId>) {
        Self::begin(vec![seed], page, source)
    }

    /// A blend of `seeds`: the tracks to queue are the seeds, then the page. The page's first
    /// radio belongs to `seeds[0]`. `None` without seeds.
    pub fn start_seeds(
        seeds: Vec<TrackId>,
        page: MixPage,
        source: Option<String>,
    ) -> Option<(Self, Vec<TrackId>)> {
        (!seeds.is_empty()).then(|| Self::begin(seeds, page, source))
    }

    /// A radio that continues a queue that is not a mix (autoplay, spec 013): `seed` is the
    /// queue's last track, `queued` every track the queue already holds. Neither comes back,
    /// now or in a later page; the rest of `page` is returned in its order, empty when the page
    /// holds nothing new.
    pub fn continue_from(seed: TrackId, page: MixPage, queued: &[TrackId]) -> (Self, Vec<TrackId>) {
        let (mut s, mut tracks) = Self::begin(vec![seed], page, None);
        // `begin` queues the seed first; it is already in the queue.
        tracks.remove(0);
        s.seen.extend(queued.iter().cloned());
        tracks.retain(|t| !queued.contains(t));
        (s, tracks)
    }

    /// `lead` is what goes to the queue before the page: the seed, or all seeds of a blend.
    fn begin(lead: Vec<TrackId>, page: MixPage, source: Option<String>) -> (Self, Vec<TrackId>) {
        let MixPage {
            tracks,
            chips,
            continuation,
            playlist_id,
            more_feeds,
        } = page;
        let mut s = Self {
            seed: lead[0].clone(),
            playlist_id,
            // A radio's chips filter that one radio; a blend has none to offer.
            chips: if more_feeds.is_empty() {
                chips
            } else {
                Vec::new()
            },
            continuation,
            more_feeds,
            seen: HashSet::new(),
            generation: next_generation(),
            source,
            loading: false,
        };
        let mut queued = lead;
        queued.extend(tracks);
        let queued = s.fresh(queued);
        (s, queued)
    }

    /// Keeps the tracks not handed out yet, in order, and remembers them.
    fn fresh(&mut self, tracks: Vec<TrackId>) -> Vec<TrackId> {
        tracks
            .into_iter()
            .filter(|t| self.seen.insert(t.clone()))
            .collect()
    }

    pub fn chips(&self) -> Vec<Chip> {
        self.chips
            .iter()
            .map(|c| Chip {
                id: c.id.clone(),
                title: c.title.clone(),
                selected: c.selected,
            })
            .collect()
    }

    pub fn chip(&self, id: &str) -> Option<&MixChip> {
        self.chips.iter().find(|c| c.id == id)
    }

    /// The pages to fetch when `remaining` tracks are left (every feed that still continues),
    /// unless a fetch is already on its way. `None` when all feeds have ended.
    pub fn begin_more(&mut self, remaining: usize) -> Option<MoreRequest> {
        if self.loading || remaining > LOW_WATER {
            return None;
        }
        let cursors: Vec<Cursor> = (0..=self.more_feeds.len())
            .filter_map(|feed| {
                let (playlist_id, continuation) = self.cursor_of(feed)?;
                Some(Cursor {
                    feed,
                    playlist_id: playlist_id.clone()?,
                    continuation: continuation.clone()?,
                })
            })
            .collect();
        if cursors.is_empty() {
            return None;
        }
        self.loading = true;
        Some(MoreRequest {
            generation: self.generation,
            cursors,
        })
    }

    /// Feed `i`'s playlist id and continuation; feed 0 is the session's own.
    fn cursor_of(&self, i: usize) -> Option<(&Option<String>, &Option<String>)> {
        match i.checked_sub(1) {
            None => Some((&self.playlist_id, &self.continuation)),
            Some(j) => self
                .more_feeds
                .get(j)
                .map(|f| (&f.playlist_id, &f.continuation)),
        }
    }

    fn cursor_mut(&mut self, i: usize) -> Option<(&mut Option<String>, &mut Option<String>)> {
        match i.checked_sub(1) {
            None => Some((&mut self.playlist_id, &mut self.continuation)),
            Some(j) => self
                .more_feeds
                .get_mut(j)
                .map(|f| (&mut f.playlist_id, &mut f.continuation)),
        }
    }

    /// Takes a fetched page; returns the tracks to append (empty for a stale page). Each
    /// update moves its feed's cursor; a feed without one keeps its cursor.
    pub fn accept_more(&mut self, generation: u64, page: MorePage) -> Vec<TrackId> {
        if generation != self.generation {
            return Vec::new();
        }
        self.loading = false;
        for u in page.updates {
            if let Some((playlist_id, continuation)) = self.cursor_mut(u.feed) {
                *continuation = u.continuation;
                if u.playlist_id.is_some() {
                    *playlist_id = u.playlist_id;
                }
            }
        }
        self.fresh(page.tracks)
    }

    /// The fetch failed; the next low-water check may try again.
    pub fn more_failed(&mut self, generation: u64) {
        if generation == self.generation {
            self.loading = false;
        }
    }

    /// Starts a chip switch: marks the chip selected and invalidates pages in flight.
    /// Returns the generation the chip's page must be accepted with. `None` for an unknown
    /// chip, and always for a blend: its radios have no chips.
    pub fn select_chip(&mut self, id: &str) -> Option<u64> {
        if self.is_blend() {
            return None;
        }
        self.chip(id)?;
        for c in &mut self.chips {
            c.selected = c.id == id;
        }
        self.generation = next_generation();
        self.loading = false;
        Some(self.generation)
    }

    /// Takes the chip's first page. `kept` are the queue items that stay (played ones and
    /// the current track); everything else may come back. Chips stay as they were.
    pub fn accept_chip(
        &mut self,
        generation: u64,
        kept: &[TrackId],
        page: MixPage,
    ) -> Vec<TrackId> {
        if generation != self.generation || self.is_blend() {
            return Vec::new();
        }
        self.seen = kept.iter().cloned().collect();
        self.continuation = page.continuation;
        if page.playlist_id.is_some() {
            self.playlist_id = page.playlist_id;
        }
        self.fresh(page.tracks)
    }

    pub fn source(&self) -> Option<&str> {
        self.source.as_deref()
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// A session restored from the saved queue: later generations are numbered past its own.
    pub fn restored(self) -> Self {
        GENERATIONS.fetch_max(self.generation, Ordering::SeqCst);
        self
    }

    /// Some feed has another page.
    pub fn can_continue(&self) -> bool {
        self.continuation.is_some() || self.more_feeds.iter().any(|f| f.continuation.is_some())
    }

    /// The seeds of every feed, feed 0 first.
    pub fn seeds(&self) -> Vec<TrackId> {
        std::iter::once(&self.seed)
            .chain(self.more_feeds.iter().map(|f| &f.seed))
            .cloned()
            .collect()
    }

    /// Made from more than one seed.
    pub fn is_blend(&self) -> bool {
        !self.more_feeds.is_empty()
    }

    /// The session without the feeds whose seed `keep` rejects, for a device that can only
    /// play some of the tracks (the peer carry). The first kept feed becomes feed 0 with its
    /// own cursor; `None` when no feed is kept.
    pub fn retain_feeds(&self, keep: &dyn Fn(&TrackId) -> bool) -> Option<Self> {
        let own = Feed {
            seed: self.seed.clone(),
            playlist_id: self.playlist_id.clone(),
            continuation: self.continuation.clone(),
        };
        let mut feeds = std::iter::once(own)
            .chain(self.more_feeds.iter().cloned())
            .filter(|f| keep(&f.seed));
        let first = feeds.next()?;
        let mut kept = self.clone();
        kept.seed = first.seed;
        kept.playlist_id = first.playlist_id;
        kept.continuation = first.continuation;
        kept.more_feeds = feeds.collect();
        kept.loading = false;
        Some(kept)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids(v: &[&str]) -> Vec<TrackId> {
        v.iter().map(|s| TrackId((*s).into())).collect()
    }

    fn tid(s: &str) -> TrackId {
        TrackId(s.into())
    }

    fn chip(id: &str, selected: bool) -> MixChip {
        MixChip {
            id: id.into(),
            title: id.into(),
            playlist_id: Some(format!("RD{id}")),
            params: None,
            selected,
        }
    }

    fn page(tracks: &[&str], cont: Option<&str>) -> MixPage {
        MixPage {
            tracks: ids(tracks),
            chips: vec![chip("all", true), chip("familiar", false)],
            continuation: cont.map(Into::into),
            playlist_id: Some("RDAMVMs".into()),
            more_feeds: Vec::new(),
        }
    }

    fn feed(seed: &str, cont: Option<&str>) -> Feed {
        Feed {
            seed: tid(seed),
            playlist_id: Some(format!("RD{seed}")),
            continuation: cont.map(Into::into),
        }
    }

    /// Three seeds a, b, c; every radio continues; the page carries chips (a blend drops them).
    fn blend_page(tracks: &[&str]) -> MixPage {
        MixPage {
            more_feeds: vec![feed("b", Some("cb1")), feed("c", Some("cc1"))],
            ..page(tracks, Some("ca1"))
        }
    }

    fn blend() -> MixSession {
        MixSession::start_seeds(ids(&["a", "b", "c"]), blend_page(&["x1", "x2"]), None)
            .unwrap()
            .0
    }

    fn update(feed: usize, cont: Option<&str>) -> CursorUpdate {
        CursorUpdate {
            feed,
            playlist_id: None,
            continuation: cont.map(Into::into),
        }
    }

    fn more(tracks: &[&str], updates: Vec<CursorUpdate>) -> MorePage {
        MorePage {
            tracks: ids(tracks),
            updates,
        }
    }

    fn conts(req: &MoreRequest) -> Vec<(usize, &str)> {
        req.cursors
            .iter()
            .map(|c| (c.feed, c.continuation.as_str()))
            .collect()
    }

    #[test]
    fn start_puts_seed_first_and_drops_its_echo() {
        let (s, tracks) =
            MixSession::start(TrackId("s".into()), page(&["s", "a", "b", "a"], Some("c1")));
        assert_eq!(tracks, ids(&["s", "a", "b"]));
        assert_eq!(s.chips().len(), 2);
        assert!(s.chips()[0].selected);
    }

    #[test]
    fn more_only_when_low_and_once() {
        let (mut s, _) = MixSession::start(TrackId("s".into()), page(&["a"], Some("c1")));
        assert!(s.begin_more(LOW_WATER + 1).is_none());
        let req = s.begin_more(LOW_WATER).unwrap();
        assert_eq!(conts(&req), [(0, "c1")]);
        assert_eq!(req.cursors[0].playlist_id, "RDAMVMs");
        assert!(s.begin_more(0).is_none(), "one fetch at a time");
        let added = s.accept_more(
            req.generation,
            more(&["a", "c", "d"], vec![update(0, None)]),
        );
        assert_eq!(added, ids(&["c", "d"]));
        assert!(s.begin_more(0).is_none(), "no continuation left");
        assert!(!s.can_continue());
    }

    #[test]
    fn failed_fetch_can_retry() {
        let (mut s, _) = MixSession::start(TrackId("s".into()), page(&[], Some("c1")));
        let req = s.begin_more(0).unwrap();
        s.more_failed(req.generation);
        assert!(s.begin_more(0).is_some());
    }

    #[test]
    fn a_page_of_an_old_mix_does_not_join_a_new_one() {
        let (mut old, _) = MixSession::start(TrackId("s".into()), page(&["a"], Some("c1")));
        let stale = old.begin_more(0).unwrap();
        let (mut new, _) = MixSession::start(TrackId("t".into()), page(&["b"], Some("c2")));
        assert!(
            new.accept_more(stale.generation, more(&["x"], vec![update(0, None)]))
                .is_empty()
        );
        new.more_failed(stale.generation);
        assert!(new.begin_more(0).is_some());
        // Restored from disk with a high number: new sessions are numbered past it.
        let mut saved = old.clone();
        saved.generation = u64::MAX / 2;
        let saved = saved.restored();
        let (fresh, _) = MixSession::start(TrackId("u".into()), page(&[], None));
        assert!(fresh.generation() > saved.generation());
    }

    #[test]
    fn chip_switch_drops_stale_pages_and_resets_seen() {
        let (mut s, _) = MixSession::start(TrackId("s".into()), page(&["a", "b", "c"], Some("c1")));
        let stale = s.begin_more(0).unwrap();
        let generation = s.select_chip("familiar").unwrap();
        assert!(s.chips()[1].selected && !s.chips()[0].selected);
        assert!(
            s.accept_more(stale.generation, more(&["x"], vec![update(0, Some("old"))]))
                .is_empty()
        );
        // "s" and "a" were played; "b" and "c" were dropped from the queue and may return.
        let added = s.accept_chip(
            generation,
            &ids(&["s", "a"]),
            page(&["a", "c", "e"], Some("c2")),
        );
        assert_eq!(added, ids(&["c", "e"]));
        assert_eq!(conts(&s.begin_more(0).unwrap()), [(0, "c2")]);
        assert!(s.select_chip("nope").is_none());
    }

    #[test]
    fn source_is_none_for_start_and_kept_through_pages_and_chips() {
        let (plain, _) = MixSession::start(TrackId("s".into()), page(&["a"], Some("c1")));
        assert_eq!(plain.source(), None);
        let (mut s, _) = MixSession::start_from(
            TrackId("s".into()),
            page(&["a"], Some("c1")),
            Some("RDX".into()),
        );
        assert_eq!(s.source(), Some("RDX"));
        let req = s.begin_more(0).unwrap();
        s.accept_more(req.generation, more(&["b"], vec![update(0, Some("c2"))]));
        assert_eq!(s.source(), Some("RDX"));
        let g = s.select_chip("familiar").unwrap();
        s.accept_chip(g, &ids(&["s"]), page(&["c"], Some("c3")));
        assert_eq!(s.source(), Some("RDX"));
    }

    #[test]
    fn source_survives_a_serde_round_trip_and_old_snapshots_load() {
        let (s, _) =
            MixSession::start_from(TrackId("s".into()), page(&["a"], None), Some("RDX".into()));
        let back: MixSession = serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
        assert_eq!(back.source(), Some("RDX"));
        let mut v = serde_json::to_value(&s).unwrap();
        v.as_object_mut().unwrap().remove("source");
        let old: MixSession = serde_json::from_value(v).unwrap();
        assert_eq!(old.source(), None);
    }

    // ---------- blends ----------

    #[test]
    fn a_one_radio_session_saved_before_blends_loads_as_one_feed() {
        // Exactly what an older build wrote: no `more_feeds`, no `source`.
        let json = r#"{"seed":"s","playlist_id":"RDAMVMs","chips":[],"continuation":"c1",
            "seen":["s","a"],"generation":7}"#;
        let mut s: MixSession = serde_json::from_str(json).unwrap();
        assert!(!s.is_blend());
        assert_eq!(s.seeds(), ids(&["s"]));
        assert!(s.can_continue());
        let req = s.begin_more(0).unwrap();
        assert_eq!(req.generation, 7);
        assert_eq!(conts(&req), [(0, "c1")]);
        // And a one-feed session still writes the old shape: nothing for an older reader to trip on.
        let v = serde_json::to_value(&s).unwrap();
        assert!(v.get("more_feeds").is_none(), "{v}");
    }

    #[test]
    fn a_blend_survives_a_serde_round_trip() {
        let mut s = blend();
        let req = s.begin_more(0).unwrap();
        s.accept_more(
            req.generation,
            more(&["y"], vec![update(1, Some("cb2")), update(2, None)]),
        );
        let json = serde_json::to_string(&s).unwrap();
        assert!(json.contains("more_feeds"), "{json}");
        let back: MixSession = serde_json::from_str(&json).unwrap();
        assert_eq!(back, s);
        assert_eq!(back.seeds(), ids(&["a", "b", "c"]));
        assert!(back.is_blend());
    }

    #[test]
    fn an_older_reader_takes_a_blend_for_the_radio_of_its_first_seed() {
        /// The struct as it was before blends: it does not know `more_feeds`, and nothing
        /// denies unknown fields.
        #[derive(Debug, Deserialize)]
        #[allow(dead_code)]
        struct OldSession {
            seed: TrackId,
            playlist_id: Option<String>,
            chips: Vec<MixChip>,
            continuation: Option<String>,
            seen: HashSet<TrackId>,
            generation: u64,
            #[serde(default)]
            source: Option<String>,
        }
        let json = serde_json::to_string(&blend()).unwrap();
        let old: OldSession = serde_json::from_str(&json).unwrap();
        assert_eq!(old.seed, tid("a"));
        assert_eq!(old.playlist_id.as_deref(), Some("RDAMVMs"));
        assert_eq!(old.continuation.as_deref(), Some("ca1"));
        assert!(old.seen.contains(&tid("c")), "every seed is handed out");
    }

    #[test]
    fn a_blend_queues_its_seeds_first_and_has_no_chips() {
        let (s, queued) =
            MixSession::start_seeds(ids(&["a", "b", "c"]), blend_page(&["x1", "b", "x2"]), None)
                .unwrap();
        assert_eq!(
            queued,
            ids(&["a", "b", "c", "x1", "x2"]),
            "seeds first, the echo of a seed dropped"
        );
        assert_eq!(s.seeds(), ids(&["a", "b", "c"]));
        assert!(s.is_blend());
        assert!(
            s.chips().is_empty(),
            "the chips of the first radio are not offered for a blend"
        );
        assert!(MixSession::start_seeds(vec![], blend_page(&[]), None).is_none());
    }

    #[test]
    fn begin_more_lists_only_the_feeds_that_continue() {
        let mut s = blend();
        let req = s.begin_more(0).unwrap();
        assert_eq!(conts(&req), [(0, "ca1"), (1, "cb1"), (2, "cc1")]);
        assert_eq!(req.cursors[1].playlist_id, "RDb");
        assert!(s.begin_more(0).is_none(), "while loading");
        s.accept_more(req.generation, more(&[], vec![update(1, None)]));
        assert_eq!(
            conts(&s.begin_more(0).unwrap()),
            [(0, "ca1"), (2, "cc1")],
            "feed 1 has ended"
        );
    }

    #[test]
    fn begin_more_is_none_when_every_feed_ended_or_has_no_playlist() {
        let mut s = blend();
        let req = s.begin_more(0).unwrap();
        s.accept_more(
            req.generation,
            more(&[], vec![update(0, None), update(1, None), update(2, None)]),
        );
        assert!(s.begin_more(0).is_none());
        assert!(!s.can_continue());
        // A feed with a token but no playlist cannot be asked for.
        let mut lone = MixSession::start_seeds(
            ids(&["a", "b"]),
            MixPage {
                more_feeds: vec![Feed {
                    seed: tid("b"),
                    playlist_id: None,
                    continuation: Some("c".into()),
                }],
                ..page(&[], None)
            },
            None,
        )
        .unwrap()
        .0;
        assert!(lone.begin_more(0).is_none());
        assert!(lone.can_continue(), "it still has a token");
    }

    #[test]
    fn accept_more_updates_the_named_cursors_and_keeps_the_others() {
        let mut s = blend();
        let req = s.begin_more(0).unwrap();
        // Feeds 0 and 2 answered; feed 1's fetch failed, so it has no update and keeps "cb1".
        let updates = vec![
            update(0, Some("ca2")),
            CursorUpdate {
                feed: 2,
                playlist_id: Some("RDc2".into()),
                continuation: Some("cc2".into()),
            },
        ];
        let added = s.accept_more(req.generation, more(&["p", "q", "x1", "p"], updates));
        assert_eq!(
            added,
            ids(&["p", "q"]),
            "ids already handed out and repeats are filtered"
        );
        let next = s.begin_more(0).unwrap();
        assert_eq!(conts(&next), [(0, "ca2"), (1, "cb1"), (2, "cc2")]);
        assert_eq!(next.cursors[2].playlist_id, "RDc2");
        assert_eq!(
            next.cursors[0].playlist_id, "RDAMVMs",
            "an update without a playlist id keeps the old one"
        );
    }

    #[test]
    fn accept_more_drops_a_stale_generation_and_keeps_waiting() {
        let mut s = blend();
        let req = s.begin_more(0).unwrap();
        assert!(
            s.accept_more(req.generation + 1000, more(&["p"], vec![update(0, None)]))
                .is_empty()
        );
        assert!(
            s.begin_more(0).is_none(),
            "the real fetch is still in flight"
        );
        assert!(s.can_continue(), "the stale update changed nothing");
        // A stale failure does not unlock either.
        s.more_failed(req.generation + 1000);
        assert!(s.begin_more(0).is_none());
        s.more_failed(req.generation);
        assert_eq!(s.begin_more(0).unwrap().cursors.len(), 3);
    }

    #[test]
    fn accept_more_ignores_an_update_for_a_feed_that_is_not_there() {
        let mut s = blend();
        let req = s.begin_more(0).unwrap();
        let added = s.accept_more(req.generation, more(&["p"], vec![update(9, None)]));
        assert_eq!(added, ids(&["p"]));
        assert_eq!(s.begin_more(0).unwrap().cursors.len(), 3);
    }

    #[test]
    fn a_feed_that_ends_does_not_end_the_mix_and_the_seed_stays_counted() {
        let mut s = blend();
        let req = s.begin_more(0).unwrap();
        // Feed 0 ends, feed 1 ends, feed 2 goes on.
        s.accept_more(
            req.generation,
            more(
                &["p"],
                vec![update(0, None), update(1, None), update(2, Some("cc2"))],
            ),
        );
        assert!(s.can_continue(), "feed 2 is alive although feed 0 is done");
        assert_eq!(
            s.seeds().len(),
            3,
            "an ended feed is still a seed of the mix"
        );
        assert_eq!(conts(&s.begin_more(0).unwrap()), [(2, "cc2")]);
    }

    #[test]
    fn a_blend_has_no_chips_to_select() {
        let mut s = blend();
        let before = s.generation();
        assert_eq!(s.select_chip("all"), None);
        assert_eq!(s.generation(), before, "nothing was invalidated");
        // A stale chip page cannot reach a blend either.
        assert!(
            s.accept_chip(before, &ids(&["a"]), page(&["z"], Some("c")))
                .is_empty()
        );
        assert_eq!(s.begin_more(0).unwrap().cursors.len(), 3);
    }

    #[test]
    fn chips_stay_for_one_seed_started_through_start_seeds() {
        let (mut s, queued) =
            MixSession::start_seeds(ids(&["s"]), page(&["a"], Some("c1")), None).unwrap();
        assert_eq!(queued, ids(&["s", "a"]));
        assert!(!s.is_blend());
        assert_eq!(s.chips().len(), 2);
        assert!(s.select_chip("familiar").is_some());
    }

    #[test]
    fn retain_feeds_drops_a_middle_feed() {
        let s = blend();
        let kept = s.retain_feeds(&|id| id.as_str() != "b").unwrap();
        assert_eq!(kept.seeds(), ids(&["a", "c"]));
        assert!(kept.is_blend());
        let mut kept = kept;
        assert_eq!(
            conts(&kept.begin_more(0).unwrap()),
            [(0, "ca1"), (1, "cc1")]
        );
    }

    #[test]
    fn retain_feeds_promotes_the_next_feed_with_its_own_cursor() {
        let s = blend();
        let mut kept = s.retain_feeds(&|id| id.as_str() != "a").unwrap();
        assert_eq!(kept.seed, tid("b"));
        assert_eq!(kept.seeds(), ids(&["b", "c"]));
        let req = kept.begin_more(0).unwrap();
        assert_eq!(conts(&req), [(0, "cb1"), (1, "cc1")]);
        assert_eq!(
            req.cursors[0].playlist_id, "RDb",
            "feed 0 now carries feed 1's playlist"
        );
        // Down to one feed: no longer a blend, and a serialized copy has no `more_feeds`.
        let one = s.retain_feeds(&|id| id.as_str() == "c").unwrap();
        assert!(!one.is_blend());
        assert_eq!(one.seed, tid("c"));
        assert!(
            serde_json::to_value(&one)
                .unwrap()
                .get("more_feeds")
                .is_none()
        );
    }

    #[test]
    fn retain_feeds_with_nothing_kept_is_no_mix() {
        assert!(blend().retain_feeds(&|_| false).is_none());
        let (one, _) = MixSession::start(tid("s"), page(&[], Some("c")));
        assert!(one.retain_feeds(&|_| false).is_none());
        assert_eq!(one.retain_feeds(&|_| true).unwrap().seeds(), ids(&["s"]));
    }

    #[test]
    fn retain_feeds_unblocks_a_fetch_that_was_in_flight_and_keeps_the_rest() {
        let mut s = blend();
        s.begin_more(0).unwrap();
        let kept = s.retain_feeds(&|_| true).unwrap();
        assert_eq!(kept.generation(), s.generation());
        let mut kept = kept;
        assert!(
            kept.begin_more(0).is_some(),
            "a copy for another device is not loading"
        );
    }

    // ----- continue_from (autoplay, spec 013) -----

    #[test]
    fn continue_from_skips_queued_ids_and_the_seed_and_keeps_the_page_order() {
        let (s, tracks) = MixSession::continue_from(
            tid("a5"),
            page(&["x1", "a1", "a5", "x2", "a3", "x3"], Some("c1")),
            &ids(&["a1", "a2", "a3", "a4", "a5"]),
        );
        assert_eq!(tracks, ids(&["x1", "x2", "x3"]));
        assert_eq!(s.seed, tid("a5"));
        assert_eq!(s.seeds(), ids(&["a5"]));
        assert!(!s.is_blend());
        assert!(s.can_continue());
        assert_eq!(s.chips().len(), 2, "a one-radio session keeps the chips");
    }

    #[test]
    fn continue_from_with_a_page_of_only_queued_tracks_gives_nothing() {
        let (_, tracks) =
            MixSession::continue_from(tid("a2"), page(&["a1", "a2"], None), &ids(&["a1", "a2"]));
        assert!(tracks.is_empty());
        let (_, tracks) = MixSession::continue_from(tid("a2"), page(&[], None), &ids(&["a2"]));
        assert!(tracks.is_empty());
    }

    #[test]
    fn continue_from_skips_the_seed_even_when_the_caller_forgot_it_in_queued() {
        let (_, tracks) =
            MixSession::continue_from(tid("a2"), page(&["a2", "x1"], None), &ids(&["a1"]));
        assert_eq!(tracks, ids(&["x1"]));
    }

    #[test]
    fn a_later_page_of_a_continued_session_still_skips_the_queue() {
        let (mut s, first) =
            MixSession::continue_from(tid("a2"), page(&["x1"], Some("c1")), &ids(&["a1", "a2"]));
        assert_eq!(first, ids(&["x1"]));
        let req = s.begin_more(0).expect("the radio continues");
        let got = s.accept_more(
            req.generation,
            more(&["a1", "x2", "a2", "x1", "x3"], vec![update(0, Some("c2"))]),
        );
        assert_eq!(got, ids(&["x2", "x3"]));
    }

    #[test]
    fn continue_from_makes_its_own_generation_and_has_no_source() {
        let (a, _) = MixSession::continue_from(tid("a"), page(&[], None), &[]);
        let (b, _) = MixSession::continue_from(tid("a"), page(&[], None), &[]);
        assert_ne!(a.generation(), b.generation());
        assert_eq!(a.source(), None);
    }
}
