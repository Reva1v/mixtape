//! «Поиск новых интересов»: which songs to offer, in what order, and where to start a fragment.
//!
//! Pure logic, no database and no network (specs/012-discovery-game, plan D1–D3): the caller
//! gathers [`Candidate`]s from YouTube Music, [`discover_store::taste`](crate::discover_store::taste)
//! reads what the owner has heard, liked and judged, and this module
//!
//! 1. [`merge_hits`] — joins the same song seen twice (two shelves, a clip and its audio);
//! 2. [`filter`] — drops what is not new to the owner and says why ([`Drop`] report);
//! 3. [`rank`] — scores what is left, with a seeded jitter so a round is reproducible;
//! 4. [`round`] — takes the round's cards and a reserve, one track per artist.
//!
//! Whether two uploads are the same song is never decided here: that is `twins::same_song`
//! and `twins::same_artist`'s key, the rule the likes and the audio pairing already use.

use crate::likes::is_youtube_track;
use crate::twins::{PAIR_TOLERANCE_MS, SongKey, artist_key, same_song};
use mixtape_core::TrackId;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

/// Round sizes offered on the start card.
pub const ROUND_SIZES: [usize; 3] = [10, 15, 20];
/// Fewer passing candidates than this (after widening) is an empty state, not a round.
pub const MIN_ROUND: usize = 5;
/// Extra cards behind a round, taken when a card turns out unplayable.
pub const RESERVE: usize = 5;
/// A skip keeps a song out for this long (180 days, Unix ms); a find keeps it out forever.
pub const SKIP_TTL_MS: i64 = 180 * 24 * 60 * 60 * 1000;
/// Length of a fragment.
pub const PREVIEW_MS: u64 = 30_000;

/// Tracks shorter than this play whole in the preview.
const WHOLE_BELOW_MS: u64 = 75_000;
/// A fragment never starts before this (the intro) …
const MIN_START_MS: u64 = 25_000;
/// … nor later than this before the end (so the fragment and a little more fit).
const END_MARGIN_MS: u64 = 40_000;

/// A candidate's affinity, popularity and novelty weights live here and only here (plan D2);
/// tests assert orderings, not these numbers.
const W_AFFINITY: f32 = 0.55;
const W_POPULARITY: f32 = 0.45;
const JITTER: f32 = 0.05;
const AFFINITY_RADIO_PER_ARTIST: f32 = 0.5;
const AFFINITY_LIKED_RADIO: f32 = 0.4;
const AFFINITY_HOME: f32 = 0.6;
const AFFINITY_MOOD: f32 = 0.3;
const AFFINITY_NEW_RELEASE: f32 = 0.2;
const AFFINITY_CHART: f32 = 0.15;
const POPULARITY_NEW_RELEASE: f32 = 0.7;
const POPULARITY_HOME: f32 = 0.4;
const POPULARITY_RADIO: f32 = 0.2;
const POPULARITY_CHART_FLOOR: f32 = 0.2;
/// Lightly known artist (some plays or likes, below the «heard a lot» line).
const NOVELTY_LIGHT: f32 = 0.6;
/// Only reachable with widened rules: an artist at or above the default «heard a lot» line.
const NOVELTY_HEAVY: f32 = 0.3;
/// The default `Rules::heard_plays`; the novelty bands are cut at the same line.
const HEARD_PLAYS: u32 = 8;
const HEARD_LIKES: u32 = 3;
/// Mixes, live sets and compilations make poor 30-second cards.
const LONG_MS: u64 = 8 * 60_000;
const VERY_LONG_MS: u64 = 15 * 60_000;
const LONG_PENALTY: f32 = 0.75;
const VERY_LONG_PENALTY: f32 = 0.4;

/// Where a candidate came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum SourceKind {
    /// The radio of one of the owner's top artists.
    ArtistRadio,
    /// The radio of a liked track.
    LikedRadio,
    /// A «for you» shelf of the home feed.
    HomeForYou,
    /// A mood / genre feed.
    Mood,
    NewRelease,
    Chart,
}

/// One appearance of a candidate in a source.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceHit {
    pub kind: SourceKind,
    /// Position in the source, 1-based (charts: the chart place).
    pub rank: u16,
    /// The artist whose radio it was (`ArtistRadio`, `LikedRadio`), as shown on the card.
    pub seed_artist: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Candidate {
    pub id: TrackId,
    pub title: String,
    pub artists: Vec<String>,
    pub duration_ms: u64,
    /// A clip rather than the audio version; the audio is preferred when both are found.
    pub is_video: bool,
    /// The cover URL the source gave; `None` when it gave none (the card then falls back to the
    /// video's own still).
    pub thumbnail: Option<String>,
    pub hits: Vec<SourceHit>,
}

impl Candidate {
    fn song_key(&self) -> SongKey {
        SongKey {
            title: self.title.clone(),
            first_artist: self.artists.first().cloned().unwrap_or_default(),
            duration_ms: self.duration_ms,
        }
    }

    /// Comparison key of the first artist; empty when there is none.
    fn artist_key(&self) -> String {
        self.artists
            .first()
            .map_or_else(String::new, |a| artist_key(a))
    }
}

/// What the owner has heard, liked and judged. Built by `discover_store::taste`; artist keys are
/// `twins::artist_key` of the first artist, so map lookups agree with `twins::same_artist`.
#[derive(Debug, Clone, Default)]
pub struct Taste {
    /// Tracks with a logged play on any device (and the audio version of a played clip).
    pub played_ids: HashSet<String>,
    pub played_keys: Vec<SongKey>,
    pub liked_ids: HashSet<String>,
    pub liked_keys: Vec<SongKey>,
    /// Finds, and skips younger than [`SKIP_TTL_MS`].
    pub verdict_ids: HashSet<String>,
    pub verdict_keys: Vec<SongKey>,
    pub artist_plays: HashMap<String, u32>,
    pub artist_likes: HashMap<String, u32>,
    /// Most played artists of the last 90 days, most played first.
    pub top_artists: Vec<String>,
}

impl Taste {
    /// Nothing played and nothing liked: the game offers what is popular instead.
    pub fn is_empty_history(&self) -> bool {
        self.played_ids.is_empty() && self.liked_ids.is_empty()
    }
}

/// How strictly «already known» is read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rules {
    /// An artist with this many logged plays is already known.
    pub heard_plays: u32,
    /// … or with this many liked tracks.
    pub heard_likes: u32,
    /// Tracks of one artist per round.
    pub per_artist: usize,
}

impl Default for Rules {
    fn default() -> Self {
        Self {
            heard_plays: HEARD_PLAYS,
            heard_likes: HEARD_LIKES,
            per_artist: 1,
        }
    }
}

impl Rules {
    /// The second try when too few candidates pass: artists heard 8–15 times are allowed.
    pub fn widened() -> Self {
        Self {
            heard_plays: 2 * HEARD_PLAYS,
            ..Self::default()
        }
    }
}

/// Why a candidate was left out.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Drop {
    /// Played on any device (by id, audio id or song key).
    Played,
    Liked,
    /// Already a find, or a skip younger than 180 days.
    Judged,
    /// The artist is known (many plays or likes).
    HeardArtist,
    /// The same song twice in the pool.
    Duplicate,
    /// Not a YouTube id (a local file or another service): the game cannot stream it.
    NotYouTube,
}

/// An index of song keys by artist, so a candidate is compared with that artist's songs only.
struct KeyIndex<'a> {
    by_artist: HashMap<String, Vec<&'a SongKey>>,
}

impl<'a> KeyIndex<'a> {
    fn new(keys: &'a [SongKey]) -> Self {
        let mut by_artist: HashMap<String, Vec<&SongKey>> = HashMap::new();
        // A history holds a few hundred artists in tens of thousands of plays: normalise each
        // spelling once.
        let mut known: HashMap<&str, String> = HashMap::new();
        for k in keys {
            let a = known
                .entry(k.first_artist.as_str())
                .or_insert_with(|| artist_key(&k.first_artist));
            if !a.is_empty() {
                by_artist.entry(a.clone()).or_default().push(k);
            }
        }
        Self { by_artist }
    }

    fn has_same_song(&self, artist: &str, key: &SongKey) -> bool {
        self.by_artist
            .get(artist)
            .is_some_and(|ks| ks.iter().any(|k| same_song(k, key, PAIR_TOLERANCE_MS)))
    }
}

/// Joins the same song seen twice into one candidate: the same id, or the same song by
/// `twins::same_song` (a clip and its audio). The audio version is kept when there is one, else
/// the first seen; every source hit is kept. Order is that of first appearance.
pub fn merge_hits(cands: Vec<Candidate>) -> Vec<Candidate> {
    struct Group {
        best: Candidate,
        keys: Vec<SongKey>,
    }
    let mut groups: Vec<Group> = Vec::new();
    let mut by_id: HashMap<String, usize> = HashMap::new();
    let mut by_artist: HashMap<String, Vec<usize>> = HashMap::new();

    for c in cands {
        let artist = c.artist_key();
        let key = c.song_key();
        let found = by_id.get(c.id.as_str()).copied().or_else(|| {
            by_artist.get(&artist).and_then(|gs| {
                gs.iter().copied().find(|&g| {
                    groups[g]
                        .keys
                        .iter()
                        .any(|k| same_song(k, &key, PAIR_TOLERANCE_MS))
                })
            })
        });
        let Some(g) = found else {
            by_id.insert(c.id.as_str().to_owned(), groups.len());
            if !artist.is_empty() {
                by_artist.entry(artist).or_default().push(groups.len());
            }
            groups.push(Group {
                best: c,
                keys: vec![key],
            });
            continue;
        };
        by_id.insert(c.id.as_str().to_owned(), g);
        let group = &mut groups[g];
        group.keys.push(key);
        let mut hits = std::mem::take(&mut group.best.hits);
        for h in &c.hits {
            if !hits.contains(h) {
                hits.push(h.clone());
            }
        }
        // A cover found on either twin is kept, so the audio version does not lose it.
        let thumbnail = group.best.thumbnail.take().or_else(|| c.thumbnail.clone());
        if group.best.is_video && !c.is_video {
            group.best = c;
        }
        group.best.hits = hits;
        if group.best.thumbnail.is_none() {
            group.best.thumbnail = thumbnail;
        }
    }
    groups.into_iter().map(|g| g.best).collect()
}

/// Keeps what is new to the owner; the map counts what was dropped and why (the empty state
/// shows it). The first reason that applies is the one counted, in the order of [`Drop`]'s doc.
pub fn filter(
    cands: Vec<Candidate>,
    taste: &Taste,
    rules: &Rules,
) -> (Vec<Candidate>, BTreeMap<Drop, u32>) {
    let played = KeyIndex::new(&taste.played_keys);
    let liked = KeyIndex::new(&taste.liked_keys);
    let judged = KeyIndex::new(&taste.verdict_keys);
    let mut kept: Vec<Candidate> = Vec::with_capacity(cands.len());
    let mut kept_ids: HashSet<String> = HashSet::new();
    let mut kept_keys: Vec<SongKey> = Vec::new();
    let mut report: BTreeMap<Drop, u32> = BTreeMap::new();

    for c in cands {
        let artist = c.artist_key();
        let key = c.song_key();
        let id = c.id.as_str();
        let reason = if !is_youtube_track(&c.id) {
            Some(Drop::NotYouTube)
        } else if taste.played_ids.contains(id) || played.has_same_song(&artist, &key) {
            Some(Drop::Played)
        } else if taste.liked_ids.contains(id) || liked.has_same_song(&artist, &key) {
            Some(Drop::Liked)
        } else if taste.verdict_ids.contains(id) || judged.has_same_song(&artist, &key) {
            Some(Drop::Judged)
        } else if !artist.is_empty()
            && (taste
                .artist_plays
                .get(&artist)
                .is_some_and(|&n| n >= rules.heard_plays)
                || taste
                    .artist_likes
                    .get(&artist)
                    .is_some_and(|&n| n >= rules.heard_likes))
        {
            Some(Drop::HeardArtist)
        } else if kept_ids.contains(id)
            || (!artist.is_empty()
                && kept_keys.iter().any(|k| {
                    artist_key(&k.first_artist) == artist && same_song(k, &key, PAIR_TOLERANCE_MS)
                }))
        {
            Some(Drop::Duplicate)
        } else {
            None
        };
        match reason {
            Some(r) => *report.entry(r).or_default() += 1,
            None => {
                kept_ids.insert(id.to_owned());
                kept_keys.push(key);
                kept.push(c);
            }
        }
    }
    (kept, report)
}

/// The one-line reason shown on a card.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reason {
    /// «Похоже на …»: from the radio of this artist.
    LikeArtist(String),
    NewRelease,
    /// «В чартах: #N».
    Chart(u16),
    /// From the home feed's «for you».
    ForYou,
    Popular,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Ranked {
    pub candidate: Candidate,
    pub score: f32,
    pub reason: Reason,
}

fn affinity(hits: &[SourceHit]) -> f32 {
    let mut radio_seeds: BTreeSet<String> = BTreeSet::new();
    let (mut liked, mut home, mut mood, mut new, mut chart) = (false, false, false, false, false);
    for h in hits {
        match h.kind {
            SourceKind::ArtistRadio => {
                radio_seeds.insert(h.seed_artist.as_deref().map(artist_key).unwrap_or_default());
            }
            SourceKind::LikedRadio => liked = true,
            SourceKind::HomeForYou => home = true,
            SourceKind::Mood => mood = true,
            SourceKind::NewRelease => new = true,
            SourceKind::Chart => chart = true,
        }
    }
    let mut sum = (radio_seeds.len() as f32 * AFFINITY_RADIO_PER_ARTIST).min(1.0);
    for (on, w) in [
        (liked, AFFINITY_LIKED_RADIO),
        (home, AFFINITY_HOME),
        (mood, AFFINITY_MOOD),
        (new, AFFINITY_NEW_RELEASE),
        (chart, AFFINITY_CHART),
    ] {
        if on {
            sum += w;
        }
    }
    sum.min(1.0)
}

fn popularity(hits: &[SourceHit]) -> f32 {
    hits.iter()
        .map(|h| match h.kind {
            SourceKind::Chart => {
                (1.0 - f32::from(h.rank.saturating_sub(1)) / 100.0).max(POPULARITY_CHART_FLOOR)
            }
            SourceKind::NewRelease => POPULARITY_NEW_RELEASE,
            SourceKind::HomeForYou => POPULARITY_HOME,
            SourceKind::ArtistRadio | SourceKind::LikedRadio | SourceKind::Mood => POPULARITY_RADIO,
        })
        .fold(0.0, f32::max)
}

fn novelty(artist: &str, taste: &Taste, rules: &Rules) -> f32 {
    let plays = taste.artist_plays.get(artist).copied().unwrap_or(0);
    let likes = taste.artist_likes.get(artist).copied().unwrap_or(0);
    if plays >= HEARD_PLAYS.min(rules.heard_plays) {
        NOVELTY_HEAVY
    } else if plays > 0 || likes > 0 {
        NOVELTY_LIGHT
    } else {
        1.0
    }
}

fn long_penalty(duration_ms: u64) -> f32 {
    if duration_ms > VERY_LONG_MS {
        VERY_LONG_PENALTY
    } else if duration_ms > LONG_MS {
        LONG_PENALTY
    } else {
        1.0
    }
}

/// FNV-1a: stable across Rust versions (std's hasher is not promised to be), so a stored seed
/// gives the same jitter in every build.
fn fnv(s: &str) -> u64 {
    s.bytes().fold(0xcbf2_9ce4_8422_2325, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
    })
}

/// A small per-track nudge in `[0, JITTER)`. It depends on the seed and the id only, never on
/// the order of the pool, so the same seed always gives the same round.
fn jitter(seed: u64, id: &str) -> f32 {
    fastrand::Rng::with_seed(seed ^ fnv(id)).f32() * JITTER
}

fn reason(hits: &[SourceHit]) -> Reason {
    let seed = |k| {
        hits.iter()
            .find(|h| h.kind == k)
            .and_then(|h| h.seed_artist.clone())
    };
    if let Some(a) = seed(SourceKind::ArtistRadio).or_else(|| seed(SourceKind::LikedRadio)) {
        return Reason::LikeArtist(a);
    }
    if hits.iter().any(|h| h.kind == SourceKind::NewRelease) {
        return Reason::NewRelease;
    }
    if let Some(best) = hits
        .iter()
        .filter(|h| h.kind == SourceKind::Chart)
        .map(|h| h.rank)
        .min()
    {
        return Reason::Chart(best);
    }
    if hits.iter().any(|h| h.kind == SourceKind::HomeForYou) {
        return Reason::ForYou;
    }
    Reason::Popular
}

/// Scores every candidate, best first (equal scores by id, so the order is total). Nothing is
/// dropped here: filtering is [`filter`]'s job.
pub fn rank(cands: Vec<Candidate>, taste: &Taste, rules: &Rules, seed: u64) -> Vec<Ranked> {
    let mut out: Vec<Ranked> = cands
        .into_iter()
        .map(|c| {
            let base = W_AFFINITY * affinity(&c.hits) + W_POPULARITY * popularity(&c.hits);
            let score = base * novelty(&c.artist_key(), taste, rules) * long_penalty(c.duration_ms)
                + jitter(seed, c.id.as_str());
            Ranked {
                reason: reason(&c.hits),
                score,
                candidate: c,
            }
        })
        .collect();
    out.sort_by(|a, b| {
        b.score
            .total_cmp(&a.score)
            .then_with(|| a.candidate.id.as_str().cmp(b.candidate.id.as_str()))
    });
    out
}

/// The round's `n` cards and the `reserve` behind them, from a ranked pool: best first, at most
/// `per_artist` tracks (at least 1) of one artist. Only when that leaves fewer than
/// `n + reserve` is the limit raised by one for the rest, so an artist comes up twice just
/// because the pool is short, and never before every artist had its turn. A card without a
/// known artist is never held back.
pub fn round(
    ranked: &[Ranked],
    n: usize,
    reserve: usize,
    per_artist: usize,
) -> (Vec<Ranked>, Vec<Ranked>) {
    let want = n + reserve;
    let cap = per_artist.max(1);
    let mut taken = vec![false; ranked.len()];
    let mut per: HashMap<String, usize> = HashMap::new();
    let mut picked: Vec<usize> = Vec::with_capacity(want.min(ranked.len()));
    for limit in [cap, cap + 1] {
        for (i, r) in ranked.iter().enumerate() {
            if picked.len() == want {
                break;
            }
            if taken[i] {
                continue;
            }
            let artist = r.candidate.artist_key();
            let count = per.entry(artist.clone()).or_default();
            if artist.is_empty() || *count < limit {
                *count += 1;
                taken[i] = true;
                picked.push(i);
            }
        }
    }
    let mut cards: Vec<Ranked> = picked.into_iter().map(|i| ranked[i].clone()).collect();
    let spare = cards.split_off(n.min(cards.len()));
    (cards, spare)
}

/// Where a fragment of a `duration_ms` track starts and how long it is: `(start_ms, len_ms)`.
///
/// A track under 75 s plays whole from 0. A longer one starts at 30 % of its length, rounded
/// down to a whole second and kept within [25 s, length − 40 s] (past the intro, with room to
/// spare at the end), and plays for [`PREVIEW_MS`]. Most songs reach their first chorus about a
/// quarter to a third in (plan D3).
pub fn preview_window(duration_ms: u64) -> (u64, u64) {
    if duration_ms < WHOLE_BELOW_MS {
        return (0, duration_ms);
    }
    // u128: 30 % of a length near u64::MAX must not overflow.
    let thirty_percent = (u128::from(duration_ms) * 3 / 10) as u64;
    let start = (thirty_percent / 1000 * 1000).clamp(MIN_START_MS, duration_ms - END_MARGIN_MS);
    (start, PREVIEW_MS)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An 11-character id from a short name.
    fn yt(name: &str) -> TrackId {
        TrackId(format!("{name:x<11}"))
    }

    fn hit(kind: SourceKind, rank: u16, seed: Option<&str>) -> SourceHit {
        SourceHit {
            kind,
            rank,
            seed_artist: seed.map(str::to_owned),
        }
    }

    fn cand(id: &str, title: &str, artist: &str, hits: Vec<SourceHit>) -> Candidate {
        Candidate {
            id: yt(id),
            title: title.into(),
            artists: vec![artist.into()],
            duration_ms: 200_000,
            is_video: false,
            thumbnail: None,
            hits,
        }
    }

    #[test]
    fn merge_keeps_a_cover_from_either_twin() {
        let hit = |kind| vec![SourceHit { kind, rank: 1, seed_artist: None }];
        let mut clip = cand("clip", "Song", "Artist", hit(SourceKind::HomeForYou));
        clip.is_video = true;
        clip.thumbnail = Some("https://img/clip.jpg".into());
        let audio = cand("audio", "Song", "Artist", hit(SourceKind::Chart));
        // The audio twin replaces the clip but has no cover of its own: the clip's stays.
        let merged = merge_hits(vec![clip.clone(), audio.clone()]);
        assert_eq!(merged.len(), 1);
        assert_eq!(merged[0].id, audio.id);
        assert_eq!(merged[0].thumbnail.as_deref(), Some("https://img/clip.jpg"));
        // Both have one: the kept (audio) version's wins.
        let mut audio2 = audio;
        audio2.thumbnail = Some("https://img/audio.jpg".into());
        let merged = merge_hits(vec![clip, audio2]);
        assert_eq!(merged[0].thumbnail.as_deref(), Some("https://img/audio.jpg"));
    }

    fn key(title: &str, artist: &str, ms: u64) -> SongKey {
        SongKey {
            title: title.into(),
            first_artist: artist.into(),
            duration_ms: ms,
        }
    }

    fn ids(v: &[Candidate]) -> Vec<String> {
        v.iter()
            .map(|c| c.id.as_str().trim_end_matches('x').to_owned())
            .collect()
    }

    fn ranked_ids(v: &[Ranked]) -> Vec<String> {
        v.iter()
            .map(|r| r.candidate.id.as_str().trim_end_matches('x').to_owned())
            .collect()
    }

    fn chart(rank: u16) -> Vec<SourceHit> {
        vec![hit(SourceKind::Chart, rank, None)]
    }

    // ---------- preview_window ----------

    #[test]
    fn preview_of_nothing_is_nothing() {
        assert_eq!(preview_window(0), (0, 0));
    }

    #[test]
    fn a_short_track_plays_whole_from_zero() {
        assert_eq!(preview_window(30_000), (0, 30_000));
        assert_eq!(preview_window(74_000), (0, 74_000));
        assert_eq!(preview_window(74_999), (0, 74_999));
    }

    #[test]
    fn at_75_seconds_the_fragment_starts_at_the_floor() {
        // 30 % of 75 s is 22.5 s, below the 25 s floor; the end margin leaves room (35 s).
        assert_eq!(preview_window(75_000), (25_000, 30_000));
    }

    #[test]
    fn a_normal_song_starts_at_thirty_percent_in_whole_seconds() {
        assert_eq!(preview_window(210_000), (63_000, 30_000));
        // 30 % of 200.5 s is 60.15 s: rounded down.
        assert_eq!(preview_window(200_500), (60_000, 30_000));
        assert_eq!(preview_window(1_200_000), (360_000, 30_000));
    }

    #[test]
    fn the_fragment_never_reaches_the_end_margin() {
        // 80 s: 30 % is 24 s -> floor 25 s; 120 s keeps 36 s.
        assert_eq!(preview_window(80_000), (25_000, 30_000));
        for d in (75_000..2_000_000).step_by(997) {
            let (start, len) = preview_window(d);
            assert_eq!(len, PREVIEW_MS, "{d}");
            assert!(
                (MIN_START_MS..=d - END_MARGIN_MS).contains(&start),
                "{d}: {start}"
            );
            assert_eq!(start % 1000, 0, "{d}");
            assert!(start + len <= d - 10_000, "{d}");
        }
    }

    #[test]
    fn a_huge_length_does_not_overflow() {
        let (start, len) = preview_window(u64::MAX);
        assert_eq!(len, PREVIEW_MS);
        assert!(start.checked_add(len).is_some());
        assert!((MIN_START_MS..=u64::MAX - END_MARGIN_MS).contains(&start));
    }

    // ---------- merge_hits ----------

    #[test]
    fn the_same_id_twice_is_one_candidate_with_both_hits() {
        let a = cand("a", "Song", "Band", vec![hit(SourceKind::Chart, 3, None)]);
        let b = cand(
            "a",
            "Song",
            "Band",
            vec![hit(SourceKind::NewRelease, 1, None)],
        );
        let merged = merge_hits(vec![a, b]);
        assert_eq!(merged.len(), 1);
        assert_eq!(merged[0].hits.len(), 2);
    }

    #[test]
    fn an_identical_hit_is_not_counted_twice() {
        let h = hit(SourceKind::HomeForYou, 2, None);
        let merged = merge_hits(vec![
            cand("a", "Song", "Band", vec![h.clone()]),
            cand("a", "Song", "Band", vec![h.clone()]),
        ]);
        assert_eq!(merged[0].hits, vec![h]);
    }

    #[test]
    fn a_clip_and_its_audio_are_one_candidate_and_the_audio_is_kept() {
        let mut clip = cand(
            "clip",
            "Song (Official Video)",
            "Band VEVO",
            vec![hit(SourceKind::Chart, 5, None)],
        );
        clip.is_video = true;
        clip.duration_ms = 215_000;
        let audio = cand(
            "audio",
            "Song",
            "Band",
            vec![hit(SourceKind::ArtistRadio, 1, Some("Band"))],
        );
        // The audio found first or second: the same answer.
        for pool in [
            vec![clip.clone(), audio.clone()],
            vec![audio.clone(), clip.clone()],
        ] {
            let merged = merge_hits(pool);
            assert_eq!(merged.len(), 1);
            assert_eq!(merged[0].id, yt("audio"));
            assert!(!merged[0].is_video);
            assert_eq!(merged[0].duration_ms, 200_000);
            let kinds: BTreeSet<SourceKind> = merged[0].hits.iter().map(|h| h.kind).collect();
            assert_eq!(
                kinds,
                BTreeSet::from([SourceKind::Chart, SourceKind::ArtistRadio])
            );
        }
    }

    #[test]
    fn two_clips_keep_the_first_one() {
        let mut a = cand(
            "one",
            "Song (Lyric Video)",
            "Band",
            vec![hit(SourceKind::Chart, 1, None)],
        );
        let mut b = cand(
            "two",
            "Song (Official Video)",
            "Band",
            vec![hit(SourceKind::Mood, 1, None)],
        );
        a.is_video = true;
        b.is_video = true;
        let merged = merge_hits(vec![a, b]);
        assert_eq!(ids(&merged), ["one"]);
        assert_eq!(merged[0].hits.len(), 2);
    }

    #[test]
    fn different_songs_are_untouched_and_keep_their_order() {
        let pool = vec![
            cand("a", "Song", "Band", vec![]),
            cand("b", "Another Song", "Band", vec![]),
            cand("c", "Song", "Other Band", vec![]),
            // The same title and artist but a remix and a different length: another recording.
            cand("d", "Song (Remix)", "Band", vec![]),
        ];
        let merged = merge_hits(pool.clone());
        assert_eq!(merged, pool);
    }

    #[test]
    fn a_candidate_without_an_artist_only_merges_by_id() {
        let mut a = cand("a", "Song", "", vec![]);
        let mut b = cand("b", "Song", "", vec![]);
        a.artists.clear();
        b.artists.clear();
        assert_eq!(merge_hits(vec![a, b]).len(), 2);
    }

    #[test]
    fn merging_nothing_gives_nothing() {
        assert!(merge_hits(Vec::new()).is_empty());
    }

    // ---------- filter ----------

    fn one(c: Candidate, taste: &Taste, rules: &Rules) -> (usize, BTreeMap<Drop, u32>) {
        let (kept, report) = filter(vec![c], taste, rules);
        (kept.len(), report)
    }

    fn only(reason: Drop) -> BTreeMap<Drop, u32> {
        BTreeMap::from([(reason, 1)])
    }

    #[test]
    fn a_new_song_by_an_unknown_artist_passes() {
        let c = cand("new", "Fresh", "Nobody", vec![]);
        let (n, report) = one(c, &Taste::default(), &Rules::default());
        assert_eq!(n, 1);
        assert!(report.is_empty());
    }

    #[test]
    fn a_played_id_is_dropped() {
        let mut t = Taste::default();
        t.played_ids.insert(yt("p").as_str().to_owned());
        assert_eq!(
            one(cand("p", "Fresh", "Nobody", vec![]), &t, &Rules::default()),
            (0, only(Drop::Played))
        );
    }

    #[test]
    fn the_audio_id_of_a_played_clip_is_dropped() {
        // The store puts a played clip's audio id next to its own id.
        let mut t = Taste::default();
        t.played_ids.extend([
            yt("clip").as_str().to_owned(),
            yt("audio").as_str().to_owned(),
        ]);
        assert_eq!(
            one(
                cand("audio", "Other title", "Nobody", vec![]),
                &t,
                &Rules::default()
            )
            .1,
            only(Drop::Played)
        );
    }

    #[test]
    fn a_song_played_as_a_clip_is_dropped_when_it_shows_up_as_audio() {
        let mut t = Taste::default();
        t.played_keys
            .push(key("Song (Official Video)", "Band VEVO", 214_000));
        let c = cand("audio", "Song", "Band", vec![]);
        assert_eq!(one(c, &t, &Rules::default()), (0, only(Drop::Played)));
    }

    #[test]
    fn the_played_song_key_respects_the_version() {
        // A played live version does not make the studio version old.
        let mut t = Taste::default();
        t.played_keys.push(key("Song (Live)", "Band", 200_000));
        assert_eq!(
            one(
                cand("studio", "Song", "Band", vec![]),
                &t,
                &Rules::default()
            )
            .0,
            1
        );
    }

    #[test]
    fn a_liked_id_and_a_liked_twin_are_dropped() {
        let mut t = Taste::default();
        t.liked_ids.insert(yt("l").as_str().to_owned());
        t.liked_keys.push(key("Loser", "Tame Impala", 200_000));
        assert_eq!(
            one(
                cand("l", "Whatever", "Whoever", vec![]),
                &t,
                &Rules::default()
            )
            .1,
            only(Drop::Liked)
        );
        // The same song under another id (the single and the album track).
        assert_eq!(
            one(
                cand("twin", "loser", "Tame Impala", vec![]),
                &t,
                &Rules::default()
            )
            .1,
            only(Drop::Liked)
        );
    }

    #[test]
    fn a_judged_id_and_a_judged_song_key_are_dropped() {
        let mut t = Taste::default();
        t.verdict_ids.insert(yt("j").as_str().to_owned());
        t.verdict_keys.push(key("Found It", "Band", 200_000));
        assert_eq!(
            one(cand("j", "x", "y", vec![]), &t, &Rules::default()).1,
            only(Drop::Judged)
        );
        let mut clip = cand("clip", "Found It (Official Video)", "Band", vec![]);
        clip.is_video = true;
        assert_eq!(one(clip, &t, &Rules::default()).1, only(Drop::Judged));
    }

    #[test]
    fn an_artist_with_8_plays_is_known_7_is_not() {
        let mut t = Taste::default();
        t.artist_plays.insert(artist_key("Band"), 7);
        assert_eq!(
            one(cand("a", "Fresh", "Band", vec![]), &t, &Rules::default()).0,
            1
        );
        t.artist_plays.insert(artist_key("Band"), 8);
        assert_eq!(
            one(cand("a", "Fresh", "Band", vec![]), &t, &Rules::default()),
            (0, only(Drop::HeardArtist))
        );
    }

    #[test]
    fn an_artist_with_3_likes_is_known_2_is_not() {
        let mut t = Taste::default();
        t.artist_likes.insert(artist_key("Band"), 2);
        assert_eq!(
            one(cand("a", "Fresh", "Band", vec![]), &t, &Rules::default()).0,
            1
        );
        t.artist_likes.insert(artist_key("Band"), 3);
        assert_eq!(
            one(cand("a", "Fresh", "Band", vec![]), &t, &Rules::default()).1,
            only(Drop::HeardArtist)
        );
    }

    #[test]
    fn widened_rules_allow_15_plays_but_not_16() {
        let mut t = Taste::default();
        t.artist_plays.insert(artist_key("Band"), 15);
        assert_eq!(
            one(cand("a", "Fresh", "Band", vec![]), &t, &Rules::widened()).0,
            1
        );
        assert_eq!(
            one(cand("a", "Fresh", "Band", vec![]), &t, &Rules::default()).0,
            0
        );
        t.artist_plays.insert(artist_key("Band"), 16);
        assert_eq!(
            one(cand("a", "Fresh", "Band", vec![]), &t, &Rules::widened()).1,
            only(Drop::HeardArtist)
        );
    }

    #[test]
    fn the_artist_is_known_by_the_same_key_as_same_artist() {
        // «Band - Topic» and «BandVEVO» are the artist «Band».
        let mut t = Taste::default();
        t.artist_plays.insert(artist_key("Band - Topic"), 30);
        assert_eq!(
            one(
                cand("a", "Fresh", "BandVEVO", vec![]),
                &t,
                &Rules::default()
            )
            .1,
            only(Drop::HeardArtist)
        );
    }

    #[test]
    fn a_non_youtube_id_is_dropped() {
        let mut c = cand("a", "Fresh", "Nobody", vec![]);
        c.id = TrackId::from("local0123456789a");
        assert_eq!(
            one(c.clone(), &Taste::default(), &Rules::default()),
            (0, only(Drop::NotYouTube))
        );
        c.id = TrackId::from("sc0123456789abcdefg");
        assert_eq!(
            one(c, &Taste::default(), &Rules::default()).1,
            only(Drop::NotYouTube)
        );
    }

    #[test]
    fn the_same_id_or_song_twice_in_a_pool_keeps_one() {
        let pool = vec![
            cand("a", "Fresh", "Nobody", vec![]),
            cand("a", "Fresh", "Nobody", vec![]),
            cand("b", "Fresh (Lyric Video)", "Nobody", vec![]),
            cand("c", "Other", "Nobody", vec![]),
        ];
        let (kept, report) = filter(pool, &Taste::default(), &Rules::default());
        assert_eq!(ids(&kept), ["a", "c"]);
        assert_eq!(report, BTreeMap::from([(Drop::Duplicate, 2)]));
    }

    #[test]
    fn a_played_song_counts_as_played_not_as_a_duplicate() {
        let mut t = Taste::default();
        t.played_ids.insert(yt("a").as_str().to_owned());
        let pool = vec![
            cand("a", "Fresh", "Nobody", vec![]),
            cand("a", "Fresh", "Nobody", vec![]),
        ];
        assert_eq!(
            filter(pool, &t, &Rules::default()).1,
            BTreeMap::from([(Drop::Played, 2)])
        );
    }

    #[test]
    fn an_empty_pool_gives_an_empty_answer() {
        let (kept, report) = filter(Vec::new(), &Taste::default(), &Rules::default());
        assert!(kept.is_empty() && report.is_empty());
    }

    #[test]
    fn when_everything_is_filtered_the_report_says_why() {
        let mut t = Taste::default();
        t.played_ids.insert(yt("p1").as_str().to_owned());
        t.played_ids.insert(yt("p2").as_str().to_owned());
        t.liked_ids.insert(yt("l1").as_str().to_owned());
        t.verdict_ids.insert(yt("j1").as_str().to_owned());
        t.artist_plays.insert(artist_key("Fan"), 40);
        let mut local = cand("loc", "x", "y", vec![]);
        local.id = TrackId::from("local0123456789a");
        let pool = vec![
            cand("p1", "a", "A", vec![]),
            cand("p2", "b", "B", vec![]),
            cand("l1", "c", "C", vec![]),
            cand("j1", "d", "D", vec![]),
            cand("h1", "e", "Fan", vec![]),
            local,
        ];
        let (kept, report) = filter(pool, &t, &Rules::default());
        assert!(kept.is_empty());
        assert_eq!(
            report,
            BTreeMap::from([
                (Drop::Played, 2),
                (Drop::Liked, 1),
                (Drop::Judged, 1),
                (Drop::HeardArtist, 1),
                (Drop::NotYouTube, 1),
            ])
        );
    }

    #[test]
    fn a_candidate_with_no_artist_is_never_held_back_by_artist_rules() {
        let mut t = Taste::default();
        t.artist_plays.insert(String::new(), 100);
        let mut c = cand("a", "Fresh", "", vec![]);
        c.artists.clear();
        assert_eq!(one(c, &t, &Rules::default()).0, 1);
    }

    // ---------- rank ----------

    fn ranked_order(cands: Vec<Candidate>, taste: &Taste, seed: u64) -> Vec<String> {
        ranked_ids(&rank(cands, taste, &Rules::default(), seed))
    }

    /// Orderings must hold for any seed: jitter is at most 0.05.
    fn for_seeds(f: impl Fn(u64)) {
        for seed in [0, 1, 7, 42, 1234, u64::MAX] {
            f(seed);
        }
    }

    #[test]
    fn two_sources_rank_above_one() {
        for_seeds(|seed| {
            let both = cand(
                "both",
                "S1",
                "A",
                vec![
                    hit(SourceKind::ArtistRadio, 1, Some("X")),
                    hit(SourceKind::HomeForYou, 1, None),
                ],
            );
            let single = cand(
                "single",
                "S2",
                "B",
                vec![hit(SourceKind::ArtistRadio, 1, Some("X"))],
            );
            assert_eq!(
                ranked_order(vec![single, both], &Taste::default(), seed),
                ["both", "single"]
            );
        });
    }

    #[test]
    fn two_radios_of_different_artists_beat_two_radios_of_one() {
        for_seeds(|seed| {
            let two = cand(
                "two",
                "S1",
                "A",
                vec![
                    hit(SourceKind::ArtistRadio, 1, Some("X")),
                    hit(SourceKind::ArtistRadio, 1, Some("Y")),
                ],
            );
            let same = cand(
                "same",
                "S2",
                "B",
                vec![
                    hit(SourceKind::ArtistRadio, 1, Some("X")),
                    hit(SourceKind::ArtistRadio, 4, Some("X")),
                ],
            );
            assert_eq!(
                ranked_order(vec![same, two], &Taste::default(), seed),
                ["two", "same"]
            );
        });
    }

    #[test]
    fn a_top_artist_radio_beats_chart_filler() {
        for_seeds(|seed| {
            let radio = cand(
                "radio",
                "S1",
                "A",
                vec![hit(SourceKind::ArtistRadio, 3, Some("X"))],
            );
            let filler = cand("filler", "S2", "B", chart(60));
            assert_eq!(
                ranked_order(vec![filler, radio], &Taste::default(), seed),
                ["radio", "filler"]
            );
        });
    }

    #[test]
    fn chart_place_1_beats_place_90() {
        for_seeds(|seed| {
            let top = cand("top", "S1", "A", chart(1));
            let low = cand("low", "S2", "B", chart(90));
            assert_eq!(
                ranked_order(vec![low, top], &Taste::default(), seed),
                ["top", "low"]
            );
        });
    }

    #[test]
    fn a_new_release_beats_plain_radio_filler() {
        for_seeds(|seed| {
            let new = cand("new", "S1", "A", vec![hit(SourceKind::NewRelease, 2, None)]);
            let filler = cand(
                "filler",
                "S2",
                "B",
                vec![hit(SourceKind::LikedRadio, 9, Some("Z"))],
            );
            assert_eq!(
                ranked_order(vec![filler, new], &Taste::default(), seed),
                ["new", "filler"]
            );
        });
    }

    #[test]
    fn a_lightly_known_artist_ranks_below_an_unknown_one() {
        for_seeds(|seed| {
            let mut t = Taste::default();
            t.artist_plays.insert(artist_key("Known"), 3);
            let hits = vec![hit(SourceKind::HomeForYou, 1, None)];
            let known = cand("known", "S1", "Known", hits.clone());
            let unknown = cand("unknown", "S2", "Stranger", hits);
            assert_eq!(
                ranked_order(vec![known, unknown], &t, seed),
                ["unknown", "known"]
            );
        });
    }

    #[test]
    fn an_artist_with_a_liked_track_counts_as_lightly_known() {
        for_seeds(|seed| {
            let mut t = Taste::default();
            t.artist_likes.insert(artist_key("Liked"), 1);
            let hits = vec![hit(SourceKind::HomeForYou, 1, None)];
            let a = cand("a", "S1", "Liked", hits.clone());
            let b = cand("b", "S2", "Stranger", hits);
            assert_eq!(ranked_order(vec![a, b], &t, seed), ["b", "a"]);
        });
    }

    #[test]
    fn a_long_track_ranks_below_a_normal_one() {
        for_seeds(|seed| {
            let hits = vec![hit(SourceKind::HomeForYou, 1, None)];
            let mut long = cand("long", "S1", "A", hits.clone());
            long.duration_ms = 600_000;
            let mut huge = cand("huge", "S3", "C", hits.clone());
            huge.duration_ms = 3_600_000;
            let normal = cand("normal", "S2", "B", hits);
            assert_eq!(
                ranked_order(vec![huge, long, normal], &Taste::default(), seed),
                ["normal", "long", "huge"]
            );
        });
    }

    #[test]
    fn the_same_seed_gives_the_same_order_whatever_the_input_order() {
        let pool: Vec<Candidate> = (0..12)
            .map(|i| {
                cand(
                    &format!("t{i}"),
                    &format!("S{i}"),
                    &format!("A{i}"),
                    chart(10),
                )
            })
            .collect();
        let mut reversed = pool.clone();
        reversed.reverse();
        let a = ranked_order(pool.clone(), &Taste::default(), 99);
        assert_eq!(a, ranked_order(pool, &Taste::default(), 99));
        assert_eq!(a, ranked_order(reversed, &Taste::default(), 99));
    }

    #[test]
    fn another_seed_reorders_near_ties() {
        let pool: Vec<Candidate> = (0..12)
            .map(|i| {
                cand(
                    &format!("t{i}"),
                    &format!("S{i}"),
                    &format!("A{i}"),
                    chart(10),
                )
            })
            .collect();
        let orders: BTreeSet<Vec<String>> = (0..8)
            .map(|seed| ranked_order(pool.clone(), &Taste::default(), seed))
            .collect();
        assert!(orders.len() > 1, "eight seeds gave one order");
    }

    #[test]
    fn rank_keeps_every_candidate() {
        let mut t = Taste::default();
        t.artist_plays.insert(artist_key("Heavy"), 500);
        let pool = vec![
            cand("a", "S1", "Heavy", vec![]),
            cand("b", "S2", "B", vec![]),
            cand("c", "S3", "C", chart(1)),
        ];
        for seed in 0..5 {
            assert_eq!(rank(pool.clone(), &t, &Rules::default(), seed).len(), 3);
        }
        assert!(rank(Vec::new(), &t, &Rules::default(), 1).is_empty());
    }

    #[test]
    fn the_jitter_stays_below_its_cap_and_scores_are_finite() {
        let pool: Vec<Candidate> = (0..50)
            .map(|i| cand(&format!("t{i}"), "S", &format!("A{i}"), vec![]))
            .collect();
        for r in rank(pool, &Taste::default(), &Rules::default(), 5) {
            assert!(
                r.score.is_finite() && (0.0..JITTER).contains(&r.score),
                "{}",
                r.score
            );
        }
    }

    #[test]
    fn reasons_say_where_the_song_came_from() {
        let order = |hits| {
            rank(
                vec![cand("a", "S", "A", hits)],
                &Taste::default(),
                &Rules::default(),
                1,
            )
            .remove(0)
            .reason
        };
        assert_eq!(
            order(vec![
                hit(SourceKind::ArtistRadio, 1, Some("Arctic Monkeys")),
                hit(SourceKind::Chart, 3, None)
            ]),
            Reason::LikeArtist("Arctic Monkeys".into())
        );
        assert_eq!(
            order(vec![hit(SourceKind::LikedRadio, 1, Some("Liked Band"))]),
            Reason::LikeArtist("Liked Band".into())
        );
        assert_eq!(
            order(vec![
                hit(SourceKind::NewRelease, 1, None),
                hit(SourceKind::HomeForYou, 1, None)
            ]),
            Reason::NewRelease
        );
        assert_eq!(
            order(vec![
                hit(SourceKind::Chart, 40, None),
                hit(SourceKind::Chart, 12, None)
            ]),
            Reason::Chart(12)
        );
        assert_eq!(
            order(vec![hit(SourceKind::HomeForYou, 1, None)]),
            Reason::ForYou
        );
        assert_eq!(order(vec![hit(SourceKind::Mood, 1, None)]), Reason::Popular);
        assert_eq!(order(Vec::new()), Reason::Popular);
    }

    // ---------- round ----------

    fn ranked_pool(spec: &[(&str, &str)]) -> Vec<Ranked> {
        spec.iter()
            .enumerate()
            .map(|(i, (id, artist))| Ranked {
                candidate: cand(id, id, artist, vec![]),
                score: 1.0 - i as f32 / 100.0,
                reason: Reason::Popular,
            })
            .collect()
    }

    #[test]
    fn a_round_takes_the_best_with_one_track_per_artist() {
        let pool = ranked_pool(&[
            ("a1", "A"),
            ("a2", "A"),
            ("b1", "B"),
            ("c1", "C"),
            ("a3", "A"),
            ("d1", "D"),
            ("e1", "E"),
            ("f1", "F"),
        ]);
        let (cards, reserve) = round(&pool, 3, 2, 1);
        assert_eq!(ranked_ids(&cards), ["a1", "b1", "c1"]);
        assert_eq!(ranked_ids(&reserve), ["d1", "e1"]);
    }

    #[test]
    fn the_reserve_comes_after_the_round() {
        let pool = ranked_pool(&[("a", "A"), ("b", "B"), ("c", "C"), ("d", "D"), ("e", "E")]);
        let (cards, reserve) = round(&pool, 2, 2, 1);
        assert_eq!(ranked_ids(&cards), ["a", "b"]);
        assert_eq!(ranked_ids(&reserve), ["c", "d"]);
    }

    #[test]
    fn a_short_pool_relaxes_to_two_per_artist_only_to_fill_the_round() {
        // Only two artists: one per artist would give 2 cards of the 4 wanted.
        let pool = ranked_pool(&[
            ("a1", "A"),
            ("a2", "A"),
            ("a3", "A"),
            ("b1", "B"),
            ("b2", "B"),
        ]);
        let (cards, reserve) = round(&pool, 4, 0, 1);
        assert_eq!(
            ranked_ids(&cards),
            ["a1", "b1", "a2", "b2"],
            "second tracks join in rank order, after every artist had a turn"
        );
        assert!(reserve.is_empty());
        // Never three of one artist.
        let (cards, reserve) = round(&pool, 5, 0, 1);
        assert_eq!(cards.len(), 4);
        assert!(reserve.is_empty());
    }

    #[test]
    fn a_pool_long_enough_is_not_relaxed() {
        let pool = ranked_pool(&[
            ("a1", "A"),
            ("a2", "A"),
            ("b1", "B"),
            ("c1", "C"),
            ("d1", "D"),
        ]);
        let (cards, _) = round(&pool, 4, 0, 1);
        assert_eq!(ranked_ids(&cards), ["a1", "b1", "c1", "d1"]);
    }

    #[test]
    fn artists_are_compared_by_the_same_key_as_same_artist() {
        let pool = ranked_pool(&[
            ("a1", "Band"),
            ("a2", "Band - Topic"),
            ("a3", "BandVEVO"),
            ("b1", "Other"),
        ]);
        let (cards, _) = round(&pool, 2, 0, 1);
        assert_eq!(ranked_ids(&cards), ["a1", "b1"]);
    }

    #[test]
    fn a_round_larger_than_the_pool_gives_what_there_is() {
        let pool = ranked_pool(&[("a", "A"), ("b", "B"), ("c", "C")]);
        let (cards, reserve) = round(&pool, 15, 5, 1);
        assert_eq!(cards.len(), 3);
        assert!(reserve.is_empty());
    }

    #[test]
    fn an_empty_pool_and_a_zero_round_give_nothing() {
        let (cards, reserve) = round(&[], 15, 5, 1);
        assert!(cards.is_empty() && reserve.is_empty());
        let pool = ranked_pool(&[("a", "A"), ("b", "B")]);
        let (cards, reserve) = round(&pool, 0, 0, 1);
        assert!(cards.is_empty() && reserve.is_empty());
        let (cards, reserve) = round(&pool, 0, 2, 1);
        assert!(cards.is_empty());
        assert_eq!(ranked_ids(&reserve), ["a", "b"]);
    }

    #[test]
    fn a_zero_per_artist_limit_still_gives_each_artist_a_turn() {
        let pool = ranked_pool(&[("a1", "A"), ("a2", "A"), ("b1", "B")]);
        let (cards, _) = round(&pool, 2, 0, 0);
        assert_eq!(ranked_ids(&cards), ["a1", "b1"]);
    }

    #[test]
    fn cards_without_an_artist_are_not_capped() {
        let mut pool = ranked_pool(&[("x1", "A"), ("x2", "A"), ("x3", "A")]);
        for r in &mut pool {
            r.candidate.artists.clear();
        }
        let (cards, _) = round(&pool, 3, 0, 1);
        assert_eq!(cards.len(), 3);
    }

    /// The plan's budget is 50 ms for 300 candidates against 20 000 plays in a release build; a
    /// debug build is several times slower, so this only guards against a quadratic blow-up.
    #[test]
    fn a_big_history_filters_in_reasonable_time() {
        let mut taste = Taste::default();
        for i in 0..20_000u64 {
            taste.played_keys.push(key(
                &format!("Song number {i}"),
                &format!("Artist {}", i % 800),
                180_000 + i,
            ));
        }
        let pool: Vec<Candidate> = (0..300)
            .map(|i| {
                cand(
                    &format!("n{i}"),
                    &format!("Fresh {i}"),
                    &format!("Artist {}", i * 3),
                    vec![],
                )
            })
            .collect();
        let started = std::time::Instant::now();
        let (kept, _) = filter(pool, &taste, &Rules::default());
        let elapsed = started.elapsed();
        eprintln!("filter of 300 against 20000 keys: {elapsed:?}");
        assert_eq!(kept.len(), 300);
        assert!(elapsed < std::time::Duration::from_secs(3), "{elapsed:?}");
    }

    #[test]
    fn the_default_sizes_are_sane() {
        assert_eq!(ROUND_SIZES, [10, 15, 20]);
        const { assert!(MIN_ROUND < ROUND_SIZES[0]) };
        assert_eq!(SKIP_TTL_MS, 15_552_000_000);
    }
}
