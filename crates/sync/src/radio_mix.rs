//! The one radio path (specs 011 and 013): a mix over `1..=MAX_SEEDS` seeds.
//!
//! YouTube Music has a radio for one track only, so a mix from several tracks is built here: one
//! radio per seed, blended round-robin, with the seeds, their audio versions and same-song twins
//! kept out. This file holds the pure parts (`spread`, `interleave`, [`Avoid`]), seed preparation
//! and [`page_of`], the single converter from a YouTube radio page into the player's [`MixPage`].
//! The PC session and the phone both call it, so a mix behaves the same on both.

use crate::sources;
use mixtape_artwork::CoverStore;
use mixtape_core::{AppError, Track, TrackId};
use mixtape_library::likes::is_youtube_track;
use mixtape_library::twins::{PAIR_TOLERANCE_MS, SongKey, same_song};
use mixtape_library::{Db, repo};
use mixtape_player::{MixChip, MixPage};
use mixtape_yt::YtError;
use mixtape_yt::api::YtTrack;
use mixtape_yt::innertube::InnerTube;
use mixtape_yt::radio::RadioPage;
use std::collections::{HashMap, HashSet};
use std::future::Future;

/// Most seeds one mix is built from. Each seed costs a `next` call to start and one per top-up,
/// and past five a seed's share of the blend is too thin to hear (011 plan D1).
pub const MAX_SEEDS: usize = 5;

/// Radio requests running at once: enough to start five seeds in about three round trips
/// without bursting at YouTube.
pub const IN_FLIGHT: usize = 2;

// ---------- the source of radios ----------

/// What the blend asks YouTube Music; [`InnerTube`] answers it, tests fake it.
///
/// The futures are `Send` (written out, not `async fn`) because the shells spawn the fetch on
/// the async runtime (011 plan D12).
pub trait RadioSource {
    /// First page of the radio of `seed`.
    fn radio(&self, seed: &TrackId)
    -> impl Future<Output = Result<RadioPage, YtError>> + Send;

    /// The page after `continuation` of a running radio.
    fn radio_more(
        &self,
        playlist_id: &str,
        continuation: &str,
    ) -> impl Future<Output = Result<RadioPage, YtError>> + Send;
}

impl RadioSource for InnerTube {
    async fn radio(&self, seed: &TrackId) -> Result<RadioPage, YtError> {
        InnerTube::radio(self, seed).await
    }

    async fn radio_more(
        &self,
        playlist_id: &str,
        continuation: &str,
    ) -> Result<RadioPage, YtError> {
        InnerTube::radio_more(self, playlist_id, continuation).await
    }
}

// ---------- pure parts ----------

/// `k` items spread evenly over `items`, in order, the first and the last always among them:
/// index `round(i * (n - 1) / (k - 1))`. At most `k` items already fit, so they all stay; `k == 1`
/// keeps the first (the formula would divide by zero, and the first is the one the owner listed
/// first); `k == 0` keeps nothing.
///
/// With `n > k` the step between indices is above 1, so rounding never lands two picks on the
/// same index.
pub fn spread<T: Clone>(items: &[T], k: usize) -> Vec<T> {
    let n = items.len();
    if k == 0 {
        return Vec::new();
    }
    if n <= k {
        return items.to_vec();
    }
    if k == 1 {
        return vec![items[0].clone()];
    }
    // Integer `round(i * (n - 1) / (k - 1))`, halves up.
    let (num, den) = (n - 1, k - 1);
    (0..k)
        .map(|i| items[(2 * i * num + den) / (2 * den)].clone())
        .collect()
}

/// Round-robin over the feeds: turn `t` takes item `t` of every feed, in feed order, skipping a
/// feed that has run out. No weights: every seed gets the same share while it lasts (011 plan D4).
pub fn interleave<T>(feeds: Vec<Vec<T>>) -> Vec<T> {
    let mut feeds: Vec<_> = feeds.into_iter().map(Vec::into_iter).collect();
    let mut out = Vec::new();
    loop {
        let before = out.len();
        for feed in &mut feeds {
            out.extend(feed.next());
        }
        if out.len() == before {
            return out;
        }
    }
}

/// The comparison key of a catalog track for the same-song rule.
pub fn key_of_yt(t: &YtTrack) -> SongKey {
    SongKey {
        title: t.title.clone(),
        first_artist: t.artists.first().map(|a| a.name.clone()).unwrap_or_default(),
        duration_ms: t.duration_ms,
    }
}

/// The comparison key of a library track.
pub fn key_of_track(t: &Track) -> SongKey {
    SongKey {
        title: t.title.clone(),
        first_artist: t.artists.first().map(|a| a.name.clone()).unwrap_or_default(),
        duration_ms: t.duration_ms,
    }
}

/// What a blend must not contain: the seeds, what is already queued, and everything the same
/// song as one of them. Pre-load it with [`add`](Self::add) / [`add_sourced`](Self::add_sourced);
/// [`admit`](Self::admit) then filters a candidate list and remembers what it let through, so the
/// first occurrence of a song wins and later ones (another radio, a twin) drop (011 plan D5).
///
/// A candidate is refused when (a) its id, (b) the video it streams as (`source_of`), or (c) its
/// [`SongKey`] is the same song as something in the set, by the library's `same_song` rule at
/// `PAIR_TOLERANCE_MS`.
#[derive(Debug, Clone, Default)]
pub struct Avoid {
    ids: HashSet<TrackId>,
    keys: Vec<SongKey>,
}

impl Avoid {
    /// Adds an id and, when known, its song key. Leave the key out for something that must match
    /// by id only (a local import: its twin on YouTube is a different, playable file).
    pub fn add(&mut self, id: TrackId, key: Option<SongKey>) {
        self.ids.insert(id);
        self.keys.extend(key);
    }

    /// [`add`](Self::add) plus the video `id` streams as, so a clip also blocks its audio version
    /// by id even when the title or length differ too much for the twin rule.
    pub fn add_sourced(
        &mut self,
        id: TrackId,
        key: Option<SongKey>,
        source_of: &dyn Fn(&TrackId) -> TrackId,
    ) {
        self.ids.insert(source_of(&id));
        self.add(id, key);
    }

    /// Whether something already in the set is `id`, its source, or the same song as `key`.
    pub fn contains(
        &self,
        id: &TrackId,
        key: Option<&SongKey>,
        source_of: &dyn Fn(&TrackId) -> TrackId,
    ) -> bool {
        self.ids.contains(id)
            || self.ids.contains(&source_of(id))
            || key.is_some_and(|cand| {
                // `same_song` reads «clip → candidate» and is not symmetric (the clip's title is
                // the one that may carry a «by Artist -» prefix), so ask both ways.
                self.keys.iter().any(|have| {
                    same_song(have, cand, PAIR_TOLERANCE_MS)
                        || same_song(cand, have, PAIR_TOLERANCE_MS)
                })
            })
    }

    /// `true` when `t` is new; it is then remembered so a later duplicate is refused.
    pub fn admit(&mut self, t: &YtTrack, source_of: &dyn Fn(&TrackId) -> TrackId) -> bool {
        let key = key_of_yt(t);
        if self.contains(&t.id, Some(&key), source_of) {
            return false;
        }
        self.add_sourced(t.id.clone(), Some(key), source_of);
        true
    }
}

// ---------- seeds ----------

/// A selection turned into what a mix starts from.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Seeds {
    /// YouTube tracks that get a radio, at most `MAX_SEEDS`, in list order.
    pub picked: Vec<TrackId>,
    /// What the player queues at once, in list order: `picked` plus every non-YouTube track
    /// (those play but seed no radio). Seeds `spread` away are not queued.
    pub queue_seeds: Vec<TrackId>,
    /// How many ids were passed in (the owner's own count, duplicates included).
    pub selected: usize,
    /// Non-YouTube tracks among the kept ones.
    pub local: usize,
    /// Ids dropped as the same id, source or song as an earlier one.
    pub duplicates: usize,
}

/// Dedupes a selection and picks the radio seeds. The first of any group of the same id, source
/// or song (the twin rule, with library metadata) stays. Non-YouTube ids are kept for the queue,
/// dedupe by id only and take no part in `spread`: they cannot seed a radio, so they must not
/// crowd out one that can. A track the library does not know keeps its id and dedupes by id
/// (and source) only.
pub fn prepare_seeds(
    db: &Db,
    ids: &[TrackId],
    source_of: &dyn Fn(&TrackId) -> TrackId,
) -> mixtape_library::Result<Seeds> {
    let known: HashMap<TrackId, Track> = db
        .read(|c| repo::tracks_by_ids(c, ids))?
        .into_iter()
        .map(|t| (t.id.clone(), t))
        .collect();
    let mut avoid = Avoid::default();
    let mut kept: Vec<TrackId> = Vec::with_capacity(ids.len());
    for id in ids {
        let youtube = is_youtube_track(id);
        let key = youtube
            .then(|| known.get(id).map(key_of_track))
            .flatten();
        if avoid.contains(id, key.as_ref(), source_of) {
            continue;
        }
        avoid.add_sourced(id.clone(), key, source_of);
        kept.push(id.clone());
    }
    let (youtube, other): (Vec<_>, Vec<_>) = kept.iter().cloned().partition(is_youtube_track);
    let picked = spread(&youtube, MAX_SEEDS);
    let queue_seeds = if picked.len() == youtube.len() {
        kept.clone()
    } else {
        let keep: HashSet<&TrackId> = picked.iter().chain(&other).collect();
        kept.iter().filter(|id| keep.contains(id)).cloned().collect()
    };
    Ok(Seeds {
        picked,
        queue_seeds,
        selected: ids.len(),
        local: other.len(),
        duplicates: ids.len() - kept.len(),
    })
}

// ---------- pages ----------

/// Stores the page's tracks (they stay `remote`) and turns it into the player's shape. The one
/// converter: home mixes, chip switches and the blend all come through here.
pub async fn page_of(
    http: &reqwest::Client,
    db: &Db,
    covers: &CoverStore,
    radio: RadioPage,
) -> Result<MixPage, AppError> {
    let tracks = sources::store_tracks(http, db, covers, radio.tracks).await?;
    Ok(MixPage {
        tracks,
        chips: radio
            .chips
            .into_iter()
            .map(|c| MixChip {
                id: c.id,
                title: c.title,
                playlist_id: c.playlist_id,
                params: c.params,
                selected: c.selected,
            })
            .collect(),
        continuation: radio.continuation,
        playlist_id: radio.playlist_id,
        more_feeds: Vec::new(),
    })
}

#[cfg(test)]
#[path = "radio_mix_tests.rs"]
mod tests;
