//! The pool of songs «Поиск новых интересов» draws its round from (specs/012-discovery-game).
//!
//! `mixtape_library::discover` ranks and filters, this module only *gathers*: it asks YouTube
//! Music for candidates, turns them into [`Candidate`]s and hands the lot to the library's
//! `merge_hits` → `filter` → `rank`. Everything YouTube is behind [`DiscoverSource`] (radios come
//! from [`RadioSource`], the one radio client, not a second one), so the tests run with a fake
//! and recorded pages and the phone uses the same code.
//!
//! The pool costs YouTube requests the owner never asked for one by one, so it is deliberately
//! small: at most [`CALL_BUDGET`] source calls for the whole pool (both rounds below), at most
//! [`IN_FLIGHT`] of them running at once, and nothing at all until the owner presses «Начать».
//! A failing call costs its candidates, never the pool.
//!
//! The first round asks for the home feed, charts, new releases, the radio of each of the top
//! [`TOP_ARTISTS`] artists (on their most played YouTube track) and of [`LIKED_SEEDS`] random
//! liked tracks. When fewer than a round plus its reserve pass the filter, one widening round adds
//! two mood feeds and the radios of the next [`EXTRA_ARTISTS`] artists, and the filter is read
//! more loosely (`Rules::widened`). More than that is an empty state, not a third round.

use crate::radio_mix::{IN_FLIGHT, RadioSource};
use mixtape_core::{AppError, TrackId, tr};
use mixtape_library::Db;
use mixtape_library::discover::{
    Candidate, Drop, Ranked, Rules, RESERVE, SourceHit, SourceKind, Taste, filter, merge_hits, rank,
};
use mixtape_library::discover_store;
use mixtape_library::likes::is_youtube_track;
use mixtape_library::live;
use mixtape_yt::YtError;
use mixtape_yt::api::{VideoKind, YtTrack};
use mixtape_yt::home::{CategoryGroup, HomeItem, HomeShelf};
use mixtape_yt::innertube::InnerTube;
use mixtape_yt::radio::RadioPage;
use std::collections::{BTreeMap, HashSet};
use std::future::Future;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

/// Source calls for the whole pool, widening included.
pub const CALL_BUDGET: usize = 14;
/// Artists whose radios the first round asks for.
pub const TOP_ARTISTS: usize = 5;
/// Liked tracks whose radios the first round asks for.
pub const LIKED_SEEDS: usize = 3;
/// More artists the widening round may add (budget allowing).
pub const EXTRA_ARTISTS: usize = 4;
/// Mood feeds the widening round adds.
pub const MOOD_FEEDS: usize = 2;

/// Shelves read from the home feed and from each browse page: enough songs for a pool, few
/// enough pages (each continuation is a request of its own).
const HOME_SHELVES: usize = 8;
const BROWSE_SHELVES: usize = 6;

const NEW_RELEASES: &str = "FEmusic_new_releases";
const CHARTS: &str = "FEmusic_charts";
const MOOD_CATEGORY: &str = "FEmusic_moods_and_genres_category";

// The lanes of `run` are written out, one per allowed request.
const _: () = assert!(IN_FLIGHT == 2);

/// The title of the «Находки» playlist when a synced find has to create it.
pub fn finds_title() -> &'static str {
    tr("Finds", "Знахідки", "Находки")
}

// ---------- the source ----------

/// What the pool asks YouTube Music besides radios; [`InnerTube`] answers it, tests fake it.
pub trait DiscoverSource: RadioSource {
    /// The home feed's shelves.
    fn home(&self) -> impl Future<Output = Result<Vec<HomeShelf>, YtError>> + Send;

    /// The shelves of a browse page built like the home feed (`FEmusic_charts`, new releases).
    fn shelves(&self, browse_id: &str) -> impl Future<Output = Result<Vec<HomeShelf>, YtError>> + Send;

    /// The mood and genre tiles.
    fn moods(&self) -> impl Future<Output = Result<Vec<CategoryGroup>, YtError>> + Send;

    /// The feed of one tile (`params` as `moods` gave it).
    fn mood(&self, params: &str) -> impl Future<Output = Result<Vec<HomeShelf>, YtError>> + Send;
}

impl DiscoverSource for InnerTube {
    async fn home(&self) -> Result<Vec<HomeShelf>, YtError> {
        Ok(self.home_feed(None, HOME_SHELVES).await?.shelves)
    }

    async fn shelves(&self, browse_id: &str) -> Result<Vec<HomeShelf>, YtError> {
        self.browse_shelves(browse_id, None, BROWSE_SHELVES).await
    }

    async fn moods(&self) -> Result<Vec<CategoryGroup>, YtError> {
        self.mood_categories().await
    }

    async fn mood(&self, params: &str) -> Result<Vec<HomeShelf>, YtError> {
        self.browse_shelves(MOOD_CATEGORY, Some(params), BROWSE_SHELVES).await
    }
}

// ---------- converting pages ----------

/// A catalog track as a candidate with one source hit; `None` for a row with no title. A clip is
/// marked `is_video` so the library prefers its audio twin when both turn up. A duration of 0
/// stays 0: home cards carry none, and the library never matches an unknown length as the same
/// song, so such a card is judged by its id only.
pub fn yt_to_candidate(t: &YtTrack, kind: SourceKind, rank: usize, seed_artist: Option<&str>) -> Option<Candidate> {
    if t.title.trim().is_empty() || t.id.as_str().is_empty() {
        return None;
    }
    Some(Candidate {
        id: t.id.clone(),
        title: t.title.clone(),
        artists: t.artists.iter().map(|a| a.name.clone()).filter(|n| !n.trim().is_empty()).collect(),
        duration_ms: t.duration_ms,
        is_video: t.kind == VideoKind::Video,
        thumbnail: t.thumbnail.clone().filter(|u| !u.trim().is_empty()),
        hits: vec![SourceHit {
            kind,
            rank: u16::try_from(rank).unwrap_or(u16::MAX),
            seed_artist: seed_artist.map(str::to_owned),
        }],
    })
}

/// The songs of a feed's shelves, every shelf ranked on its own (a chart's place is the place in
/// its list). Albums, playlists, artists and mixes are not songs and are left out: opening them
/// would cost a request each.
pub fn shelf_candidates(shelves: &[HomeShelf], kind: SourceKind) -> Vec<Candidate> {
    let mut out = Vec::new();
    for shelf in shelves {
        let songs = shelf.items.iter().filter_map(|i| match i {
            HomeItem::Track(t) => Some(t),
            _ => None,
        });
        out.extend(songs.enumerate().filter_map(|(i, t)| yt_to_candidate(t, kind, i + 1, None)));
    }
    out
}

/// The songs of a radio page except its seed (a radio starts with the song it is made from),
/// each ranked by its place. `seed_artist` is the artist the card will say it is «like»; a liked
/// seed has none of its own, so the seed's row on the page supplies it.
pub fn radio_candidates(page: &RadioPage, seed: &TrackId, kind: SourceKind, seed_artist: Option<&str>) -> Vec<Candidate> {
    let from_page = || {
        page.tracks
            .iter()
            .find(|t| &t.id == seed)
            .and_then(|t| t.artists.first())
            .map(|a| a.name.as_str())
    };
    let artist = seed_artist.or_else(from_page);
    page.tracks
        .iter()
        .filter(|t| &t.id != seed)
        .enumerate()
        .filter_map(|(i, t)| yt_to_candidate(t, kind, i + 1, artist))
        .collect()
}

// ---------- seeds ----------

/// What the radios start from.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Seeds {
    /// The owner's most played artists with their most played YouTube track, most played first;
    /// [`TOP_ARTISTS`] + [`EXTRA_ARTISTS`] of them are read.
    pub top_artist_tracks: Vec<(String, TrackId)>,
    /// Liked YouTube tracks, in a stable order (a random few seed radios).
    pub liked: Vec<TrackId>,
}

impl Seeds {
    /// From the library: `discover_store::top_artist_tracks` (a local file is never a seed: it has
    /// no radio) and the liked ids of `taste`, sorted so a seed gives the same pick again.
    pub fn from_library(conn: &rusqlite::Connection, now: i64, taste: &Taste) -> mixtape_library::Result<Self> {
        let mut liked: Vec<TrackId> = taste.liked_ids.iter().map(|s| TrackId::new(s.as_str())).filter(is_youtube_track).collect();
        liked.sort_by(|a, b| a.as_str().cmp(b.as_str()));
        Ok(Self {
            top_artist_tracks: discover_store::top_artist_tracks(conn, now, TOP_ARTISTS + EXTRA_ARTISTS)?,
            liked,
        })
    }
}

// ---------- gathering ----------

/// One request of the pool.
#[derive(Debug, Clone)]
enum Job {
    Home,
    NewReleases,
    Charts,
    ArtistRadio { artist: String, seed: TrackId },
    LikedRadio { seed: TrackId },
    MoodList,
    Mood { params: String },
}

enum Fetched {
    Candidates(Vec<Candidate>),
    Moods(Vec<CategoryGroup>),
}

/// The calls left, shared by the two lanes.
struct Budget {
    left: AtomicUsize,
    /// Set when YouTube says stop (rate limit, sign-in): the rest of the pool is not worth asking.
    stopped: AtomicBool,
}

impl Budget {
    fn take(&self) -> bool {
        if self.stopped.load(Ordering::SeqCst) {
            return false;
        }
        // A compare-and-swap loop: `fetch_update` is deprecated on current toolchains and its
        // replacement is newer than this crate's minimum Rust version.
        let mut left = self.left.load(Ordering::SeqCst);
        while left > 0 {
            match self.left.compare_exchange_weak(left, left - 1, Ordering::SeqCst, Ordering::SeqCst) {
                Ok(_) => return true,
                Err(now) => left = now,
            }
        }
        false
    }

    fn left(&self) -> usize {
        self.left.load(Ordering::SeqCst)
    }
}

/// How a gather went, for the report and for deciding whether the pool failed.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CallStats {
    /// Source calls made.
    pub calls: usize,
    /// … of which failed.
    pub failed: usize,
}

/// Builds the candidate list over one budget; [`build_pool`] runs it twice at most.
pub struct Gatherer<'a, S> {
    src: &'a S,
    seeds: &'a Seeds,
    rng: fastrand::Rng,
    budget: Budget,
    stats: CallStats,
    first_error: Option<YtError>,
}

impl<'a, S: DiscoverSource> Gatherer<'a, S> {
    /// `seed` picks the liked tracks and the moods, so a seed gives the same requests again.
    pub fn new(src: &'a S, seeds: &'a Seeds, seed: u64) -> Self {
        Self {
            src,
            seeds,
            rng: fastrand::Rng::with_seed(seed),
            budget: Budget { left: AtomicUsize::new(CALL_BUDGET), stopped: AtomicBool::new(false) },
            stats: CallStats::default(),
            first_error: None,
        }
    }

    pub fn stats(&self) -> CallStats {
        self.stats
    }

    /// The first error a call returned, for the case where all of them failed.
    pub fn take_error(&mut self) -> Option<YtError> {
        self.first_error.take()
    }

    /// The first round. With no history there are no seeds and it is just home, charts and new
    /// releases.
    pub async fn first_round(&mut self) -> Vec<Candidate> {
        let mut jobs = vec![Job::Home, Job::Charts, Job::NewReleases];
        let artists = &self.seeds.top_artist_tracks;
        jobs.extend(artists.iter().take(TOP_ARTISTS).map(|(artist, seed)| Job::ArtistRadio { artist: artist.clone(), seed: seed.clone() }));
        let used: HashSet<&TrackId> = artists.iter().take(TOP_ARTISTS).map(|(_, id)| id).collect();
        let mut liked: Vec<&TrackId> = self.seeds.liked.iter().filter(|id| !used.contains(id)).collect();
        self.rng.shuffle(&mut liked);
        jobs.extend(liked.into_iter().take(LIKED_SEEDS).map(|id| Job::LikedRadio { seed: id.clone() }));
        self.fetch(jobs).await
    }

    /// The widening round: two mood feeds, then as many more artist radios as the budget leaves.
    /// The moods come first because they are the only source that is not about the owner's own
    /// plays; the budget keeps room for the list and both feeds before any extra radio.
    pub async fn widening_round(&mut self) -> Vec<Candidate> {
        let reserved = 1 + MOOD_FEEDS;
        let radios = self.budget.left().saturating_sub(reserved).min(EXTRA_ARTISTS);
        let mut jobs = vec![Job::MoodList];
        jobs.extend(
            self.seeds.top_artist_tracks.iter().skip(TOP_ARTISTS).take(radios).map(|(artist, seed)| Job::ArtistRadio { artist: artist.clone(), seed: seed.clone() }),
        );
        let (mut cands, moods) = self.fetch_split(jobs).await;
        let mut tiles: Vec<String> = moods.iter().flat_map(|g| g.items.iter().map(|c| c.params.clone())).collect();
        self.rng.shuffle(&mut tiles);
        let feeds = tiles.into_iter().take(MOOD_FEEDS).map(|params| Job::Mood { params }).collect();
        cands.extend(self.fetch(feeds).await);
        cands
    }

    async fn fetch(&mut self, jobs: Vec<Job>) -> Vec<Candidate> {
        self.fetch_split(jobs).await.0
    }

    /// Runs `jobs`, two at a time while the budget lasts; returns the candidates in job order and
    /// the mood tiles a `MoodList` job found.
    async fn fetch_split(&mut self, jobs: Vec<Job>) -> (Vec<Candidate>, Vec<CategoryGroup>) {
        let outcomes = run(self.src, &jobs, &self.budget).await;
        let (mut cands, mut moods) = (Vec::new(), Vec::new());
        for outcome in outcomes.into_iter().flatten() {
            self.stats.calls += 1;
            match outcome {
                Ok(Fetched::Candidates(c)) => cands.extend(c),
                Ok(Fetched::Moods(m)) => moods.extend(m),
                Err(e) => {
                    self.stats.failed += 1;
                    tracing::debug!("discover source call failed: {e}");
                    self.first_error.get_or_insert(e);
                }
            }
        }
        (cands, moods)
    }
}

/// Runs the jobs on two lanes that take the next job when they are free. Each job takes one call
/// from the budget first; a job the budget cannot pay for, or that comes after a stop, is not run
/// (`None`). Results keep the order of `jobs`.
async fn run<S: DiscoverSource>(src: &S, jobs: &[Job], budget: &Budget) -> Vec<Option<Result<Fetched, YtError>>> {
    let next = AtomicUsize::new(0);
    let results: Mutex<Vec<Option<Result<Fetched, YtError>>>> = Mutex::new(jobs.iter().map(|_| None).collect());
    let lane = || async {
        loop {
            let i = next.fetch_add(1, Ordering::SeqCst);
            let Some(job) = jobs.get(i) else { return };
            if !budget.take() {
                return;
            }
            let outcome = fetch_one(src, job).await;
            if matches!(outcome, Err(YtError::RateLimited | YtError::Auth)) {
                budget.stopped.store(true, Ordering::SeqCst);
            }
            results.lock().expect("a lane panicked")[i] = Some(outcome);
        }
    };
    tokio::join!(lane(), lane());
    results.into_inner().expect("a lane panicked")
}

async fn fetch_one<S: DiscoverSource>(src: &S, job: &Job) -> Result<Fetched, YtError> {
    let found = |c| Ok(Fetched::Candidates(c));
    match job {
        Job::Home => found(shelf_candidates(&src.home().await?, SourceKind::HomeForYou)),
        Job::NewReleases => found(shelf_candidates(&src.shelves(NEW_RELEASES).await?, SourceKind::NewRelease)),
        Job::Charts => found(shelf_candidates(&src.shelves(CHARTS).await?, SourceKind::Chart)),
        Job::Mood { params } => found(shelf_candidates(&src.mood(params).await?, SourceKind::Mood)),
        Job::ArtistRadio { artist, seed } => {
            let page = RadioSource::radio(src, seed).await?;
            found(radio_candidates(&page, seed, SourceKind::ArtistRadio, Some(artist)))
        }
        Job::LikedRadio { seed } => {
            let page = RadioSource::radio(src, seed).await?;
            found(radio_candidates(&page, seed, SourceKind::LikedRadio, None))
        }
        Job::MoodList => Ok(Fetched::Moods(src.moods().await?)),
    }
}

// ---------- the pool ----------

/// The ranked songs of one build, ready for `discover::round`.
#[derive(Debug, Clone)]
pub struct Pool {
    /// Unix ms; the session reuses a pool for 30 minutes.
    pub built_at: i64,
    pub ranked: Vec<Ranked>,
    /// The widening round ran: the filter was read loosely and the cards may include artists the
    /// owner knows a little.
    pub widened: bool,
    /// Nothing played and nothing liked: the pool is what is popular, and the screen says so.
    pub empty_history: bool,
    /// Why candidates were left out (the empty state shows it).
    pub report: BTreeMap<Drop, u32>,
    /// The rules the ranking and the filter used; `round` needs `per_artist`.
    pub rules: Rules,
    pub stats: CallStats,
}

/// Builds the pool for a round of `n` cards: reads the taste and the seeds from `db`, gathers,
/// and ranks (`seed` makes it reproducible). An error only when every source call failed; a
/// pool of nothing but filtered-out songs is an `Ok` with an empty `ranked` and the report.
pub async fn build_pool<S: DiscoverSource>(src: &S, db: &Db, now: i64, seed: u64, n: usize) -> Result<Pool, AppError> {
    let reader = db.clone();
    let (taste, seeds) = tokio::task::spawn_blocking(move || {
        reader.read(|c| {
            let taste = discover_store::taste(c, now)?;
            let seeds = Seeds::from_library(c, now, &taste)?;
            Ok((taste, seeds))
        })
    })
    .await
    .map_err(|e| AppError::from(mixtape_library::Error::Other(e.to_string())))??;
    let mut pool = build_pool_from(src, &taste, &seeds, now, seed, n).await?;
    // A broadcast has no fragment to judge: what is known to be on air stays out of the game.
    let ids: Vec<TrackId> = pool.ranked.iter().map(|r| r.candidate.id.clone()).collect();
    let reader = db.clone();
    let on_air = tokio::task::spawn_blocking(move || reader.read(|c| live::live_among(c, &ids)))
        .await
        .map_err(|e| AppError::from(mixtape_library::Error::Other(e.to_string())))??;
    pool.ranked.retain(|r| !on_air.contains(&r.candidate.id));
    Ok(pool)
}

/// [`build_pool`] with the taste and seeds already read.
pub async fn build_pool_from<S: DiscoverSource>(src: &S, taste: &Taste, seeds: &Seeds, now: i64, seed: u64, n: usize) -> Result<Pool, AppError> {
    let mut gatherer = Gatherer::new(src, seeds, seed);
    let mut raw = gatherer.first_round().await;
    let empty_history = taste.is_empty_history();
    let mut rules = Rules::default();
    let (mut kept, mut report) = pass(&raw, taste, &rules);
    let mut widened = false;
    if kept.len() < n + RESERVE {
        widened = true;
        raw.extend(gatherer.widening_round().await);
        rules = Rules::widened();
        (kept, report) = pass(&raw, taste, &rules);
    }
    let stats = gatherer.stats();
    if stats.calls > 0 && stats.failed == stats.calls {
        let e = gatherer.take_error().unwrap_or_else(|| YtError::Network("no answer".into()));
        return Err(e.into());
    }
    Ok(Pool { built_at: now, ranked: rank(kept, taste, &rules, seed), widened, empty_history, report, rules, stats })
}

/// merge → filter, on a copy: the first round's candidates are read again under the wider rules.
fn pass(raw: &[Candidate], taste: &Taste, rules: &Rules) -> (Vec<Candidate>, BTreeMap<Drop, u32>) {
    filter(merge_hits(raw.to_vec()), taste, rules)
}

#[cfg(test)]
#[path = "discover_tests.rs"]
mod tests;
