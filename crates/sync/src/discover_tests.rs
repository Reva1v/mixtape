use super::*;
use mixtape_core::ArtistRef;
use mixtape_library::repo::{self, TrackMeta, upsert_track};
use mixtape_library::stats;
use mixtape_library::twins::artist_key;
use mixtape_yt::home::{Category, parse_page};
use std::collections::HashMap;

// ---------- a fake YouTube ----------

/// Answers from fixed pages, records every call and how many ran at once, and fails the calls
/// it is told to. A call yields twice so the second lane really overlaps the first.
#[derive(Default)]
struct Fake {
    home: Vec<HomeShelf>,
    charts: Vec<HomeShelf>,
    new: Vec<HomeShelf>,
    radios: HashMap<String, RadioPage>,
    moods: Vec<CategoryGroup>,
    mood_feeds: HashMap<String, Vec<HomeShelf>>,
    /// Calls that fail with a network error, by name (`home`, `charts`, `new`, `moods`,
    /// `mood:<params>`, `radio:<id>`).
    fail: HashSet<String>,
    /// Calls that fail with a rate limit.
    limited: HashSet<String>,
    fail_everything: bool,
    calls: Mutex<Vec<String>>,
    running: AtomicUsize,
    peak: AtomicUsize,
}

impl Fake {
    async fn step(&self, name: String) -> Result<(), YtError> {
        self.calls.lock().unwrap().push(name.clone());
        let now = self.running.fetch_add(1, Ordering::SeqCst) + 1;
        self.peak.fetch_max(now, Ordering::SeqCst);
        tokio::task::yield_now().await;
        tokio::task::yield_now().await;
        self.running.fetch_sub(1, Ordering::SeqCst);
        if self.limited.contains(&name) {
            Err(YtError::RateLimited)
        } else if self.fail_everything || self.fail.contains(&name) {
            Err(YtError::Network("down".into()))
        } else {
            Ok(())
        }
    }

    fn calls(&self) -> Vec<String> {
        self.calls.lock().unwrap().clone()
    }

    fn sorted_calls(&self) -> Vec<String> {
        let mut c = self.calls();
        c.sort();
        c
    }

    fn peak(&self) -> usize {
        self.peak.load(Ordering::SeqCst)
    }

    fn radio_calls(&self) -> Vec<String> {
        self.sorted_calls()
            .into_iter()
            .filter_map(|c| c.strip_prefix("radio:").map(str::to_owned))
            .collect()
    }
}

impl RadioSource for Fake {
    async fn radio(&self, seed: &TrackId) -> Result<RadioPage, YtError> {
        self.step(format!("radio:{seed}")).await?;
        Ok(self.radios.get(seed.as_str()).cloned().unwrap_or_default())
    }

    async fn radio_more(&self, _: &str, _: &str) -> Result<RadioPage, YtError> {
        unreachable!("the pool never pages a radio")
    }
}

impl DiscoverSource for Fake {
    async fn home(&self) -> Result<Vec<HomeShelf>, YtError> {
        self.step("home".into()).await?;
        Ok(self.home.clone())
    }

    async fn shelves(&self, browse_id: &str) -> Result<Vec<HomeShelf>, YtError> {
        match browse_id {
            NEW_RELEASES => {
                self.step("new".into()).await?;
                Ok(self.new.clone())
            }
            CHARTS => {
                self.step("charts".into()).await?;
                Ok(self.charts.clone())
            }
            other => panic!("unexpected browse page {other}"),
        }
    }

    async fn moods(&self) -> Result<Vec<CategoryGroup>, YtError> {
        self.step("moods".into()).await?;
        Ok(self.moods.clone())
    }

    async fn mood(&self, params: &str) -> Result<Vec<HomeShelf>, YtError> {
        self.step(format!("mood:{params}")).await?;
        Ok(self.mood_feeds.get(params).cloned().unwrap_or_default())
    }
}

// ---------- builders ----------

/// An 11-character YouTube-shaped id from a number.
fn id(n: u32) -> TrackId {
    TrackId::new(format!("vid{n:08}"))
}

fn song(n: u32, artist: &str) -> YtTrack {
    YtTrack {
        id: id(n),
        title: format!("Song {n}"),
        artists: vec![ArtistRef {
            id: None,
            name: artist.into(),
        }],
        album: None,
        duration_ms: 200_000,
        thumbnail: None,
        kind: VideoKind::Audio,
        track_no: None,
        plays: None,
    }
}

/// `count` songs by as many artists, ids from `first`.
fn songs(first: u32, count: u32) -> Vec<YtTrack> {
    (first..first + count)
        .map(|n| song(n, &format!("Artist {n}")))
        .collect()
}

fn shelf_of(tracks: Vec<YtTrack>) -> Vec<HomeShelf> {
    vec![HomeShelf {
        title: "shelf".into(),
        items: tracks.into_iter().map(HomeItem::Track).collect(),
    }]
}

fn page_of(tracks: Vec<YtTrack>) -> RadioPage {
    RadioPage {
        tracks,
        ..Default::default()
    }
}

/// Plenty of different songs on every page: nothing short, nothing to widen.
fn abundant() -> Fake {
    Fake {
        home: shelf_of(songs(100, 6)),
        charts: shelf_of(songs(200, 6)),
        new: shelf_of(songs(300, 6)),
        ..Default::default()
    }
}

/// Two songs in all: any round is short.
fn thin() -> Fake {
    Fake {
        home: shelf_of(songs(100, 1)),
        charts: shelf_of(songs(200, 1)),
        ..Default::default()
    }
}

fn tiles(n: u32) -> Vec<CategoryGroup> {
    vec![CategoryGroup {
        title: "Moods".into(),
        items: (0..n)
            .map(|i| Category {
                title: format!("Mood {i}"),
                params: format!("m{i}"),
                color: None,
            })
            .collect(),
    }]
}

fn seeds(artists: u32, liked: u32) -> Seeds {
    Seeds {
        top_artist_tracks: (0..artists)
            .map(|i| (format!("Top {i}"), id(5_000 + i)))
            .collect(),
        liked: (0..liked).map(|i| id(6_000 + i)).collect(),
    }
}

/// A taste that has heard something (so the history is not empty).
fn taste() -> Taste {
    let mut t = Taste::default();
    t.played_ids.insert("heardbefore".into());
    t
}

/// Gives every seed's radio a page of `per` songs by new artists.
fn with_radios(fake: &mut Fake, s: &Seeds, per: u32) {
    let ids = s.top_artist_tracks.iter().map(|(_, i)| i).chain(&s.liked);
    for (k, seed) in ids.enumerate() {
        fake.radios.insert(
            seed.as_str().to_owned(),
            page_of(songs(10_000 + 100 * k as u32, per)),
        );
    }
}

const NOW: i64 = 1_800_000_000_000;

async fn pool(fake: &Fake, taste: &Taste, seeds: &Seeds, n: usize) -> Pool {
    build_pool_from(fake, taste, seeds, NOW, 7, n)
        .await
        .unwrap()
}

// ---------- pages become candidates ----------

fn fixture(name: &str) -> serde_json::Value {
    let path = format!(
        "{}/tests/fixtures/discover/{name}",
        env!("CARGO_MANIFEST_DIR")
    );
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

fn ids_of(c: &[Candidate]) -> Vec<&str> {
    c.iter().map(|c| c.id.as_str()).collect()
}

#[test]
fn a_home_page_gives_its_songs_only_and_a_clip_is_marked() {
    let shelves = parse_page(&fixture("home.json")).shelves;
    assert_eq!(
        shelves.len(),
        3,
        "one song shelf and two of artists and playlists"
    );
    let got = shelf_candidates(&shelves, SourceKind::HomeForYou);
    // The six songs of the first shelf; the playlists and the artist are not songs.
    assert_eq!(
        ids_of(&got),
        [
            "v0000000001",
            "v0000000002",
            "v0000000003",
            "v0000000004",
            "v0000000005",
            "v0000000006"
        ]
    );
    let ranks: Vec<u16> = got.iter().map(|c| c.hits[0].rank).collect();
    assert_eq!(ranks, [1, 2, 3, 4, 5, 6]);
    assert!(
        got.iter()
            .all(|c| c.hits[0].kind == SourceKind::HomeForYou && c.hits[0].seed_artist.is_none())
    );
    assert_eq!(
        got.iter()
            .filter(|c| c.is_video)
            .map(|c| c.id.as_str())
            .collect::<Vec<_>>(),
        ["v0000000004"]
    );
    // A home card has no length; it stays 0 rather than a guess.
    assert!(got.iter().all(|c| c.duration_ms == 0));
}

#[test]
fn chart_places_are_the_places_in_their_own_shelf() {
    let shelves = parse_page(&fixture("charts.json")).shelves;
    let got = shelf_candidates(&shelves, SourceKind::Chart);
    assert_eq!(
        got.len(),
        10,
        "two song shelves of five; the playlists and albums are skipped"
    );
    // Both shelves start again at 1.
    let ranks: Vec<u16> = got.iter().map(|c| c.hits[0].rank).collect();
    assert_eq!(ranks, [1, 2, 3, 4, 5, 1, 2, 3, 4, 5]);
    assert_eq!(got[0].id.as_str(), "v0000000040");
    assert_eq!(got[5].id.as_str(), "v0000000050");
    assert!(got[..5].iter().all(|c| c.is_video) && got[5..].iter().all(|c| !c.is_video));
}

#[test]
fn a_radio_page_leaves_out_its_seed_and_names_the_artist() {
    let page = mixtape_yt::radio::parse_page(&fixture("radio.json")).expect("a queue");
    assert_eq!(page.tracks.len(), 8);
    let seed = page.tracks[0].id.clone();
    // An artist radio says whose it is, whatever the page says.
    let got = radio_candidates(&page, &seed, SourceKind::ArtistRadio, Some("Rick Astley"));
    assert_eq!(got.len(), 7);
    assert!(!ids_of(&got).contains(&seed.as_str()));
    assert_eq!(got[0].hits[0].rank, 1, "the seed takes no place");
    assert_eq!(got[6].hits[0].rank, 7);
    assert!(
        got.iter()
            .all(|c| c.hits[0].seed_artist.as_deref() == Some("Rick Astley"))
    );
    assert_eq!(got[0].duration_ms, 206_000);
    // A liked seed has no artist given: the page's row for the seed names it.
    let liked = radio_candidates(&page, &seed, SourceKind::LikedRadio, None);
    assert!(
        liked
            .iter()
            .all(|c| c.hits[0].seed_artist.as_deref() == Some("Rick Astley"))
    );
    // A seed the page does not hold leaves the artist unnamed, and nothing is left out.
    let other = radio_candidates(
        &page,
        &TrackId::new("notinthepage"),
        SourceKind::LikedRadio,
        None,
    );
    assert_eq!(other.len(), 8);
    assert!(other.iter().all(|c| c.hits[0].seed_artist.is_none()));
}

#[test]
fn a_row_without_a_title_is_not_a_candidate() {
    let mut t = song(1, "A");
    assert!(yt_to_candidate(&t, SourceKind::Chart, 1, None).is_some());
    t.title = "  ".into();
    assert!(yt_to_candidate(&t, SourceKind::Chart, 1, None).is_none());
    // A place beyond u16 saturates instead of wrapping to a good one.
    let c = yt_to_candidate(&song(2, "A"), SourceKind::Chart, 70_000, None).unwrap();
    assert_eq!(c.hits[0].rank, u16::MAX);
}

#[test]
fn a_candidate_keeps_the_cover_of_its_row() {
    let mut t = song(1, "A");
    assert_eq!(yt_to_candidate(&t, SourceKind::Chart, 1, None).unwrap().thumbnail, None);
    t.thumbnail = Some("https://img/1.jpg".into());
    let c = yt_to_candidate(&t, SourceKind::Chart, 1, None).unwrap();
    assert_eq!(c.thumbnail.as_deref(), Some("https://img/1.jpg"));
    // A blank URL is no cover: the card falls back to the video's still.
    t.thumbnail = Some("  ".into());
    assert_eq!(yt_to_candidate(&t, SourceKind::Chart, 1, None).unwrap().thumbnail, None);
}

// ---------- the pool ----------

#[tokio::test]
async fn an_empty_history_asks_only_home_charts_and_new_releases() {
    let fake = abundant();
    let p = pool(&fake, &Taste::default(), &Seeds::default(), 5).await;
    assert_eq!(fake.sorted_calls(), ["charts", "home", "new"]);
    assert!(p.empty_history && !p.widened);
    assert_eq!(p.ranked.len(), 18);
    let kinds: HashSet<SourceKind> = p
        .ranked
        .iter()
        .flat_map(|r| r.candidate.hits.iter().map(|h| h.kind))
        .collect();
    assert_eq!(
        kinds,
        HashSet::from([
            SourceKind::HomeForYou,
            SourceKind::Chart,
            SourceKind::NewRelease
        ])
    );
    // A chart song is shown as a chart song.
    assert!(
        p.ranked
            .iter()
            .any(|r| r.reason == mixtape_library::discover::Reason::Chart(1))
    );
}

#[tokio::test]
async fn a_history_seeds_one_radio_per_top_artist_and_three_liked_tracks() {
    let s = seeds(7, 10);
    let mut fake = abundant();
    with_radios(&mut fake, &s, 4);
    let p = pool(&fake, &taste(), &s, 5).await;
    assert!(!p.empty_history && !p.widened);
    let radios = fake.radio_calls();
    // The five top artists (not the two extra ones) and three of the ten liked tracks.
    let artist_seeds: Vec<String> = (0..5).map(|i| id(5_000 + i).as_str().to_owned()).collect();
    let mut want_artists = artist_seeds.clone();
    want_artists.sort();
    assert_eq!(
        radios
            .iter()
            .filter(|r| artist_seeds.contains(r))
            .cloned()
            .collect::<Vec<_>>(),
        want_artists
    );
    let liked: Vec<&String> = radios
        .iter()
        .filter(|r| !artist_seeds.contains(r))
        .collect();
    assert_eq!(liked.len(), 3);
    assert!(
        liked
            .iter()
            .all(|r| s.liked.iter().any(|l| l.as_str() == r.as_str()))
    );
    assert_eq!(
        liked.iter().collect::<HashSet<_>>().len(),
        3,
        "three different tracks"
    );
    assert_eq!(fake.calls().len(), 3 + 5 + 3);
    // An artist radio's songs carry the artist it was seeded from.
    let like = p.ranked.iter().find_map(|r| match &r.reason {
        mixtape_library::discover::Reason::LikeArtist(a) => Some(a.clone()),
        _ => None,
    });
    assert!(like.is_some_and(|a| a.starts_with("Top ")));
}

#[tokio::test]
async fn the_liked_seeds_follow_the_seed_and_skip_the_artist_seeds() {
    let mut s = seeds(2, 6);
    // A liked track that is also an artist's top track must not get a second radio.
    s.liked.push(s.top_artist_tracks[0].1.clone());
    let artist_seed = s.top_artist_tracks[0].1.as_str().to_owned();
    let pick = |seed: u64| {
        let (fake, s) = (abundant(), s.clone());
        async move {
            Gatherer::new(&fake, &s, seed).first_round().await;
            fake.radio_calls()
        }
    };
    assert_eq!(pick(1).await, pick(1).await, "the same seed asks the same radios");
    let mut all: HashSet<Vec<String>> = HashSet::new();
    for seed in 0..16 {
        all.insert(pick(seed).await);
    }
    assert!(all.len() > 1, "other seeds pick other liked tracks");
    for radios in all {
        assert_eq!(radios.iter().filter(|r| **r == artist_seed).count(), 1);
        assert_eq!(radios.len(), 2 + 3);
    }
}

#[tokio::test]
async fn at_most_two_requests_run_at_once() {
    let s = seeds(5, 3);
    let mut fake = abundant();
    with_radios(&mut fake, &s, 3);
    pool(&fake, &taste(), &s, 5).await;
    assert_eq!(
        fake.peak(),
        IN_FLIGHT,
        "both lanes are used and no third one is"
    );
}

#[tokio::test]
async fn the_call_budget_is_never_exceeded() {
    // Every radio gives one song, so every round is short and widens.
    for (artists, liked) in [
        (0, 0),
        (1, 0),
        (5, 0),
        (5, 3),
        (9, 0),
        (9, 3),
        (9, 10),
        (3, 10),
    ] {
        for seed in 0..4 {
            let s = seeds(artists, liked);
            let mut fake = thin();
            fake.moods = tiles(6);
            with_radios(&mut fake, &s, 1);
            let p = build_pool_from(&fake, &taste(), &s, NOW, seed, 10)
                .await
                .unwrap();
            let calls = fake.calls();
            assert!(calls.len() <= CALL_BUDGET, "{artists}/{liked}: {calls:?}");
            assert!(fake.peak() <= IN_FLIGHT, "{artists}/{liked}");
            assert!(p.widened);
            assert_eq!(p.stats.calls, calls.len());
        }
    }
    // The heaviest history uses all of it: 3 + 5 + 3 first, then the list and two feeds.
    let s = seeds(9, 10);
    let mut fake = thin();
    fake.moods = tiles(6);
    with_radios(&mut fake, &s, 1);
    pool(&fake, &taste(), &s, 10).await;
    assert_eq!(fake.calls().len(), CALL_BUDGET);
    // With fewer artists the spare calls go to extra artist radios, the moods keep their room.
    let s = seeds(9, 0);
    let mut fake = thin();
    fake.moods = tiles(6);
    with_radios(&mut fake, &s, 1);
    pool(&fake, &taste(), &s, 10).await;
    let calls = fake.calls();
    assert_eq!(calls.len(), CALL_BUDGET);
    assert_eq!(
        calls.iter().filter(|c| c.starts_with("mood:")).count(),
        MOOD_FEEDS
    );
    assert_eq!(
        fake.radio_calls().len(),
        8,
        "the five first ones and three extra"
    );
}

#[tokio::test]
async fn nothing_is_widened_when_enough_pass() {
    let fake = abundant();
    let p = pool(&fake, &Taste::default(), &Seeds::default(), 5).await;
    assert!(!p.widened);
    assert!(!fake.calls().iter().any(|c| c.starts_with("mood")));
    assert_eq!(p.rules, Rules::default());
}

#[tokio::test]
async fn a_short_pool_widens_once_with_moods_and_reads_the_rules_loosely() {
    let mut fake = thin();
    fake.moods = tiles(5);
    for i in 0..5 {
        fake.mood_feeds
            .insert(format!("m{i}"), shelf_of(songs(400 + 10 * i, 3)));
    }
    let p = pool(&fake, &Taste::default(), &Seeds::default(), 5).await;
    assert!(p.widened);
    let calls = fake.sorted_calls();
    assert_eq!(
        calls.iter().filter(|c| *c == "moods").count(),
        1,
        "the list once"
    );
    assert_eq!(
        calls.iter().filter(|c| c.starts_with("mood:")).count(),
        MOOD_FEEDS,
        "{calls:?}"
    );
    assert_eq!(
        calls.iter().filter(|c| *c == "home").count(),
        1,
        "the first round is not asked again"
    );
    assert_eq!(p.rules, Rules::widened());
    let from_moods = p
        .ranked
        .iter()
        .filter(|r| r.candidate.hits.iter().any(|h| h.kind == SourceKind::Mood))
        .count();
    assert_eq!(from_moods, 2 * 3);
    // Still short after widening: it is not tried a third time, the caller calls it empty.
    assert_eq!(p.ranked.len(), 2 + 6);
}

#[tokio::test]
async fn widening_lets_in_an_artist_heard_a_little_too_often() {
    let mut taste = taste();
    taste.artist_plays.insert(artist_key("Heavy"), 10);
    let mut tracks = songs(100, 6);
    tracks.push(song(900, "Heavy"));
    // Enough for the round without widening: «Heavy» (10 plays, line is 8) stays out.
    let mut fake = Fake {
        home: shelf_of(tracks.clone()),
        charts: shelf_of(songs(200, 6)),
        ..Default::default()
    };
    let p = pool(&fake, &taste, &Seeds::default(), 5).await;
    assert!(!p.widened);
    assert_eq!(p.report.get(&Drop::HeardArtist), Some(&1));
    assert!(
        !ids_of(
            &p.ranked
                .iter()
                .map(|r| r.candidate.clone())
                .collect::<Vec<_>>()
        )
        .contains(&id(900).as_str())
    );
    // Too few for the round: widened rules (16) let him in.
    fake.charts = Vec::new();
    fake.moods = tiles(3);
    let p = pool(&fake, &taste, &Seeds::default(), 5).await;
    assert!(p.widened);
    assert!(!p.report.contains_key(&Drop::HeardArtist));
    assert!(p.ranked.iter().any(|r| r.candidate.id == id(900)));
}

#[tokio::test]
async fn a_failing_radio_and_a_failing_home_still_give_a_pool() {
    let s = seeds(3, 0);
    let mut fake = abundant();
    with_radios(&mut fake, &s, 4);
    fake.fail.insert("home".into());
    fake.fail.insert(format!("radio:{}", id(5_001)));
    let p = pool(&fake, &taste(), &s, 5).await;
    assert_eq!(
        p.stats,
        CallStats {
            calls: 3 + 3,
            failed: 2
        }
    );
    // Charts, new releases and two radios still gave songs; none came from the dead sources.
    let got: HashSet<SourceKind> = p
        .ranked
        .iter()
        .flat_map(|r| r.candidate.hits.iter().map(|h| h.kind))
        .collect();
    assert!(got.contains(&SourceKind::Chart) && got.contains(&SourceKind::ArtistRadio));
    assert!(!got.contains(&SourceKind::HomeForYou));
    assert!(p.ranked.len() >= 10);
}

#[tokio::test]
async fn when_every_source_fails_the_pool_is_an_error() {
    let s = seeds(2, 1);
    let fake = Fake {
        fail_everything: true,
        ..abundant()
    };
    let e = build_pool_from(&fake, &taste(), &s, NOW, 1, 5)
        .await
        .unwrap_err();
    assert_eq!(e.message, YtError::Network("down".into()).to_string());
    assert!(fake.calls().len() <= CALL_BUDGET);
}

#[tokio::test]
async fn a_rate_limit_stops_the_asking() {
    let s = seeds(5, 3);
    let mut fake = abundant();
    with_radios(&mut fake, &s, 3);
    fake.limited.insert("home".into());
    fake.limited.insert("charts".into());
    let e = build_pool_from(&fake, &taste(), &s, NOW, 1, 5)
        .await
        .unwrap_err();
    assert_eq!(e.message, YtError::RateLimited.to_string());
    // Only what was already on its way; nothing was hammered afterwards, widening included.
    assert_eq!(fake.calls(), ["home", "charts"]);
}

#[tokio::test]
async fn one_rate_limited_call_keeps_what_the_others_found() {
    let fake = Fake {
        limited: HashSet::from(["new".to_owned()]),
        ..abundant()
    };
    // Home and charts ran before it and gave 12 songs; the pool is built from them.
    let p = pool(&fake, &Taste::default(), &Seeds::default(), 1).await;
    assert_eq!(p.stats.failed, 1);
    assert_eq!(p.ranked.len(), 12);
}

#[tokio::test]
async fn everything_filtered_is_an_empty_pool_with_the_report() {
    let fake = abundant();
    let mut taste = Taste::default();
    // Every song the sources have is already played, liked or a verdict.
    for (k, n) in (100..106).chain(200..206).chain(300..306).enumerate() {
        let set = match k % 3 {
            0 => &mut taste.played_ids,
            1 => &mut taste.liked_ids,
            _ => &mut taste.verdict_ids,
        };
        set.insert(id(n).as_str().to_owned());
    }
    let p = pool(&fake, &taste, &Seeds::default(), 5).await;
    assert!(p.ranked.is_empty());
    assert_eq!(
        p.report,
        BTreeMap::from([(Drop::Played, 6), (Drop::Liked, 6), (Drop::Judged, 6)])
    );
    assert!(p.widened, "too few passed, so the moods were tried too");
}

#[tokio::test]
async fn a_clip_and_its_audio_from_two_shelves_are_one_candidate() {
    let clip = YtTrack { title: "Song 2".into(), duration_ms: 201_000, kind: VideoKind::Video, ..song(1, "Band") };
    let audio = song(2, "Band");
    let mut fake = thin();
    fake.home = shelf_of(vec![clip]);
    fake.charts = shelf_of(vec![audio]);
    let p = pool(&fake, &Taste::default(), &Seeds::default(), 0).await;
    assert_eq!(p.ranked.len(), 1);
    let c = &p.ranked[0].candidate;
    assert_eq!(c.id, id(2), "the audio version is kept");
    assert!(!c.is_video);
    let kinds: HashSet<SourceKind> = c.hits.iter().map(|h| h.kind).collect();
    assert_eq!(kinds, HashSet::from([SourceKind::HomeForYou, SourceKind::Chart]));
}

#[tokio::test]
async fn the_recorded_pages_make_a_pool() {
    let radio = mixtape_yt::radio::parse_page(&fixture("radio.json")).unwrap();
    let seed = TrackId::new("rickroll001");
    let mut fake = Fake {
        home: parse_page(&fixture("home.json")).shelves,
        charts: parse_page(&fixture("charts.json")).shelves,
        ..Default::default()
    };
    fake.radios.insert(seed.as_str().to_owned(), radio);
    let s = Seeds {
        top_artist_tracks: vec![("Rick Astley".into(), seed)],
        liked: Vec::new(),
    };
    let p = pool(&fake, &taste(), &s, 5).await;
    // 6 home songs, 10 chart songs, 8 radio songs, none of them the same.
    assert_eq!(p.ranked.len(), 24);
    assert!(!p.widened);
    // The radio songs have a length and the artist radio's reason; the chart ones their place.
    let by_reason = |f: &dyn Fn(&mixtape_library::discover::Reason) -> bool| {
        p.ranked.iter().filter(|r| f(&r.reason)).count()
    };
    assert_eq!(
        by_reason(
            &|r| matches!(r, mixtape_library::discover::Reason::LikeArtist(a) if a == "Rick Astley")
        ),
        8
    );
    assert_eq!(
        by_reason(&|r| matches!(r, mixtape_library::discover::Reason::Chart(_))),
        10
    );
    // The best of them lead: ranked is sorted by score.
    assert!(p.ranked.windows(2).all(|w| w[0].score >= w[1].score));
}

#[tokio::test]
async fn the_same_seed_builds_the_same_pool() {
    let s = seeds(4, 8);
    let build = |seed: u64| {
        let (s, mut fake) = (s.clone(), thin());
        fake.moods = tiles(9);
        with_radios(&mut fake, &s, 2);
        async move {
            let p = build_pool_from(&fake, &taste(), &s, NOW, seed, 10)
                .await
                .unwrap();
            (
                fake.calls(),
                p.ranked
                    .iter()
                    .map(|r| r.candidate.id.clone())
                    .collect::<Vec<_>>(),
            )
        }
    };
    assert_eq!(build(3).await, build(3).await);
}

// ---------- from the library ----------

fn open_db() -> (tempfile::TempDir, Db) {
    let dir = tempfile::tempdir().unwrap();
    let db = Db::open(&dir.path().join("t.db")).unwrap();
    (dir, db)
}

fn add(t: &rusqlite::Connection, id: &str, artist: &str, plays: usize, now: i64) {
    upsert_track(
        t,
        &TrackMeta {
            id: TrackId::new(id),
            title: format!("Title of {id}"),
            artists: vec![ArtistRef {
                id: None,
                name: artist.into(),
            }],
            album: None,
            track_no: None,
            duration_ms: 200_000,
            cover_key: None,
        },
    )
    .unwrap();
    for i in 0..plays {
        stats::record(t, &TrackId::new(id), now - 1_000 * (i as i64 + 1), 60_000).unwrap();
    }
}

#[tokio::test]
async fn the_radios_start_from_youtube_tracks_only() {
    let (_dir, db) = open_db();
    let now = repo::now_ms();
    db.write(move |t| {
        // Alpha: a local file played most, a YouTube track played less: the seed is the latter.
        add(t, "local-alpha-1", "Alpha", 9, now);
        add(t, "vidAlpha001", "Alpha", 3, now);
        // Beta: local files only, so no radio can start from them.
        add(t, "local-beta-1", "Beta", 5, now);
        // A liked YouTube track and a liked local one.
        add(t, "vidLiked001", "Gamma", 0, now);
        add(t, "local-liked-1", "Delta", 0, now);
        repo::set_liked(t, &TrackId::new("vidLiked001"), true)?;
        repo::set_liked(t, &TrackId::new("local-liked-1"), true)?;
        Ok(())
    })
    .unwrap();
    let fake = abundant();
    let p = build_pool(&fake, &db, now, 1, 5).await.unwrap();
    assert!(!p.empty_history);
    assert_eq!(fake.radio_calls(), ["vidAlpha001", "vidLiked001"]);
}

#[tokio::test]
async fn an_empty_library_is_an_empty_history_not_an_error() {
    let (_dir, db) = open_db();
    let fake = abundant();
    let p = build_pool(&fake, &db, repo::now_ms(), 1, 5).await.unwrap();
    assert!(p.empty_history);
    assert_eq!(fake.sorted_calls(), ["charts", "home", "new"]);
}

#[test]
fn the_finds_playlist_has_a_title_in_every_language() {
    assert!(!finds_title().is_empty());
}

// ---------- live broadcasts ----------

#[test]
fn a_live_card_of_a_shelf_is_not_a_candidate() {
    let shelves = vec![HomeShelf {
        title: "Listen together".into(),
        items: vec![
            HomeItem::Live(song(1, "Radio")),
            HomeItem::Track(song(2, "Band")),
        ],
    }];
    let got = shelf_candidates(&shelves, SourceKind::HomeForYou);
    assert_eq!(ids_of(&got), [id(2).as_str()]);
}

#[tokio::test]
async fn a_track_known_to_be_on_air_stays_out_of_the_pool() {
    let (_dir, db) = open_db();
    let fake = abundant();
    let before = build_pool(&fake, &db, NOW, 7, 5).await.unwrap();
    let on_air = before.ranked[0].candidate.id.clone();
    let marked = on_air.clone();
    db.write(move |t| mixtape_library::live::set_live(t, &marked, true, NOW))
        .unwrap();
    let after = build_pool(&fake, &db, NOW, 7, 5).await.unwrap();
    assert_eq!(after.ranked.len(), before.ranked.len() - 1);
    assert!(after.ranked.iter().all(|r| r.candidate.id != on_air));
}
