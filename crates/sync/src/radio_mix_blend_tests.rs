//! `start`, `more`, `Blend::queue_order` and `report` over a fake `RadioSource`: recorded radio
//! pages where a fixture exists, built pages where the case needs a shape no recording has.
//! No network (thumbnails are stripped so the cover fetch has nothing to ask), no sound.

use super::*;
use mixtape_core::{ArtistRef, ErrorKind};
use mixtape_library::repo::TrackMeta;
use mixtape_player::MixSession;
use mixtape_yt::api::VideoKind;
use mixtape_yt::radio::{RadioChip, parse_page};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

// ---------- helpers ----------

fn yt(n: u32) -> TrackId {
    TrackId::new(format!("vid{n:08}"))
}

fn local(n: u32) -> TrackId {
    TrackId::new(format!("local{n:011}"))
}

fn no_map(id: &TrackId) -> TrackId {
    id.clone()
}

fn yt_track(id: TrackId, title: &str, by: &str, secs: u64) -> YtTrack {
    YtTrack {
        id,
        title: title.into(),
        artists: vec![ArtistRef {
            id: None,
            name: by.into(),
        }],
        album: None,
        duration_ms: secs * 1000,
        thumbnail: None,
        kind: VideoKind::Unknown,
        track_no: None,
        plays: None,
    }
}

/// A song no other helper song pairs with.
fn song(n: u32) -> YtTrack {
    yt_track(
        yt(n),
        &format!("Song number {n}"),
        &format!("Artist {n}"),
        200,
    )
}

fn seed_track(n: u32) -> YtTrack {
    yt_track(
        yt(n),
        &format!("Seed {n}"),
        &format!("Seed artist {n}"),
        200,
    )
}

fn chip(id: &str, selected: bool) -> RadioChip {
    RadioChip {
        id: id.into(),
        title: id.into(),
        playlist_id: Some(format!("RD{id}")),
        params: None,
        selected,
    }
}

/// The first page of the radio of seed `seed`: the seed itself, then `own` songs, as YouTube
/// answers. Continues as `C<seed>`.
fn radio_of(seed: u32, own: &[u32]) -> RadioPage {
    RadioPage {
        tracks: std::iter::once(seed_track(seed))
            .chain(own.iter().map(|n| song(*n)))
            .collect(),
        chips: vec![chip("all", true), chip("popular", false)],
        continuation: Some(format!("C{seed}")),
        playlist_id: Some(format!("RDAMVM{}", yt(seed))),
    }
}

fn ids_of(v: &[u32]) -> Vec<TrackId> {
    v.iter().map(|n| yt(*n)).collect()
}

#[derive(Clone)]
enum Plan {
    Page(RadioPage),
    Net,
    Auth,
    Unavailable,
}

/// A `RadioSource` answering from tables, counting how many requests run at once.
#[derive(Default)]
struct Fake {
    first: HashMap<TrackId, Plan>,
    next: HashMap<String, Plan>,
    live: AtomicUsize,
    peak: AtomicUsize,
    calls: Mutex<Vec<String>>,
}

impl Fake {
    fn with(mut self, seed: u32, plan: Plan) -> Self {
        self.first.insert(yt(seed), plan);
        self
    }

    fn page(self, seed: u32, own: &[u32]) -> Self {
        self.with(seed, Plan::Page(radio_of(seed, own)))
    }

    fn after(mut self, continuation: &str, plan: Plan) -> Self {
        self.next.insert(continuation.into(), plan);
        self
    }

    fn peak(&self) -> usize {
        self.peak.load(Ordering::SeqCst)
    }

    fn calls(&self) -> Vec<String> {
        self.calls.lock().unwrap().clone()
    }

    /// One request: counts itself in flight for a while so overlapping ones show.
    async fn answer(&self, label: String, plan: Option<Plan>) -> Result<RadioPage, YtError> {
        let now = self.live.fetch_add(1, Ordering::SeqCst) + 1;
        self.peak.fetch_max(now, Ordering::SeqCst);
        self.calls.lock().unwrap().push(label);
        tokio::time::sleep(Duration::from_millis(10)).await;
        self.live.fetch_sub(1, Ordering::SeqCst);
        match plan {
            Some(Plan::Page(p)) => Ok(p),
            Some(Plan::Net) => Err(YtError::Network("down".into())),
            Some(Plan::Auth) => Err(YtError::Auth),
            Some(Plan::Unavailable) | None => Err(YtError::Unavailable("no mix".into())),
        }
    }
}

impl RadioSource for Fake {
    async fn radio(&self, seed: &TrackId) -> Result<RadioPage, YtError> {
        self.answer(format!("radio {seed}"), self.first.get(seed).cloned())
            .await
    }

    async fn radio_more(
        &self,
        _playlist_id: &str,
        continuation: &str,
    ) -> Result<RadioPage, YtError> {
        self.answer(
            format!("more {continuation}"),
            self.next.get(continuation).cloned(),
        )
        .await
    }
}

struct Lab {
    _dir: tempfile::TempDir,
    db: Db,
    covers: CoverStore,
    http: reqwest::Client,
}

fn lab() -> Lab {
    let dir = tempfile::tempdir().unwrap();
    let db = Db::open(&dir.path().join("t.db")).unwrap();
    let covers = CoverStore::new(dir.path().join("covers"));
    Lab {
        _dir: dir,
        db,
        covers,
        http: reqwest::Client::new(),
    }
}

impl Lab {
    fn library(&self, t: &YtTrack) {
        let meta = TrackMeta {
            id: t.id.clone(),
            title: t.title.clone(),
            artists: t.artists.clone(),
            album: None,
            track_no: None,
            duration_ms: t.duration_ms,
            cover_key: None,
        };
        self.db
            .write(move |c| repo::upsert_track(c, &meta))
            .unwrap();
    }

    /// The seeds `1..=n` as library rows, like a selection made in the app.
    fn seeds(&self, n: u32) -> Vec<TrackId> {
        (1..=n)
            .map(|i| {
                self.library(&seed_track(i));
                yt(i)
            })
            .collect()
    }

    async fn start(&self, fake: &Fake, seeds: &[TrackId]) -> Result<Blend, BlendError> {
        start(fake, &self.http, &self.db, &self.covers, seeds, &no_map).await
    }

    async fn more(
        &self,
        fake: &Fake,
        req: &MoreRequest,
        queued: &[TrackId],
    ) -> Result<MorePage, AppError> {
        more(
            fake,
            &self.http,
            &self.db,
            &self.covers,
            req,
            queued,
            &no_map,
        )
        .await
    }

    fn stored(&self, ids: &[TrackId]) -> usize {
        self.db.read(|c| repo::tracks_by_ids(c, ids)).unwrap().len()
    }
}

fn fixture(name: &str) -> RadioPage {
    let path = format!("{}/../yt/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"));
    let raw = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    let mut page = parse_page(&raw).unwrap();
    for t in &mut page.tracks {
        t.thumbnail = None;
    }
    page
}

fn fail(blend: Result<Blend, BlendError>) -> BlendError {
    blend.expect_err("every radio should have failed")
}

// ---------- start: one seed ----------

#[tokio::test(start_paused = true)]
async fn one_seed_gives_its_radio_without_the_seed_row() {
    let lab = lab();
    let seeds = lab.seeds(1);
    let fake = Fake::default().page(1, &[101, 102, 103]);
    let blend = lab.start(&fake, &seeds).await.unwrap();
    assert_eq!(blend.page.tracks, ids_of(&[101, 102, 103]));
    assert_eq!(blend.page.continuation.as_deref(), Some("C1"));
    assert_eq!(blend.page.playlist_id.as_deref(), Some("RDAMVMvid00000001"));
    assert!(blend.page.more_feeds.is_empty());
    assert_eq!(blend.seeds, seeds);
    assert!(blend.failed.is_empty());
    // A lone radio keeps its chips, as today's mix does.
    let titles: Vec<_> = blend.page.chips.iter().map(|c| c.title.as_str()).collect();
    assert_eq!(titles, ["all", "popular"]);
    assert!(blend.page.chips[0].selected);
    // The tracks went into the library.
    assert_eq!(lab.stored(&blend.page.tracks), 3);
}

#[tokio::test(start_paused = true)]
async fn one_seed_over_a_recorded_radio_keeps_chips_continuation_and_every_other_track() {
    let lab = lab();
    let recorded = fixture("next_radio.json");
    let seed = recorded.tracks[0].id.clone();
    lab.library(&recorded.tracks[0]);
    let fake = Fake {
        first: HashMap::from([(seed.clone(), Plan::Page(recorded.clone()))]),
        ..Fake::default()
    };
    let blend = lab.start(&fake, std::slice::from_ref(&seed)).await.unwrap();
    let got = &blend.page;
    assert!(!got.tracks.contains(&seed), "the seed row is not repeated");
    // Same order as the radio, nothing but the seed (and at most same-song twins) missing.
    let wanted: Vec<_> = recorded
        .tracks
        .iter()
        .skip(1)
        .map(|t| t.id.clone())
        .collect();
    let mut rest = wanted.iter();
    assert!(
        got.tracks.iter().all(|t| rest.any(|w| w == t)),
        "the order of the radio is kept"
    );
    assert!(
        got.tracks.len() >= wanted.len() - 3,
        "{} of {}",
        got.tracks.len(),
        wanted.len()
    );
    assert_eq!(got.continuation, recorded.continuation);
    assert_eq!(got.playlist_id, recorded.playlist_id);
    let chip_ids: Vec<_> = got.chips.iter().map(|c| c.id.clone()).collect();
    let wanted_chips: Vec<_> = recorded.chips.iter().map(|c| c.id.clone()).collect();
    assert_eq!(chip_ids, wanted_chips);
    assert_eq!(lab.stored(&got.tracks), got.tracks.len());
}

#[tokio::test(start_paused = true)]
async fn a_clip_seed_whose_radio_opens_with_its_audio_twin_loses_the_twin_by_the_map() {
    let lab = lab();
    let recorded = fixture("next_clip_paired.json");
    let clip = TrackId::new("dQw4w9WgXcQ");
    let audio = recorded.tracks[0].id.clone();
    assert_eq!(
        audio.as_str(),
        "lYBUbBu4W08",
        "the fixture starts with the audio version"
    );
    // The clip is not in the library: only the clip -> audio map can tell.
    let fake = Fake {
        first: HashMap::from([(clip.clone(), Plan::Page(recorded.clone()))]),
        ..Fake::default()
    };
    let map = |id: &TrackId| {
        if *id == clip {
            audio.clone()
        } else {
            id.clone()
        }
    };
    let blend = start(
        &fake,
        &lab.http,
        &lab.db,
        &lab.covers,
        std::slice::from_ref(&clip),
        &map,
    )
    .await
    .unwrap();
    assert!(!blend.page.tracks.contains(&audio));
    assert!(!blend.page.tracks.is_empty());
}

#[tokio::test(start_paused = true)]
async fn a_clip_seed_loses_its_audio_twin_by_title_artist_and_length_without_a_map() {
    let lab = lab();
    let recorded = fixture("next_clip_paired.json");
    let clip = TrackId::new("dQw4w9WgXcQ");
    let audio = recorded.tracks[0].clone();
    // The library row of the clip: «… (Official Music Video)», 8 s off the audio's length.
    lab.library(&yt_track(
        clip.clone(),
        &format!("{} (Official Music Video)", audio.title),
        &audio.artists[0].name,
        audio.duration_ms / 1000 + 8,
    ));
    let fake = Fake {
        first: HashMap::from([(clip.clone(), Plan::Page(recorded))]),
        ..Fake::default()
    };
    let blend = lab.start(&fake, std::slice::from_ref(&clip)).await.unwrap();
    assert!(!blend.page.tracks.contains(&audio.id));
}

// ---------- start: several seeds ----------

#[tokio::test(start_paused = true)]
async fn three_seeds_blend_round_robin_and_the_seed_rows_stay_out() {
    let lab = lab();
    let seeds = lab.seeds(3);
    let fake = Fake::default()
        .page(1, &[101, 102, 103])
        .page(2, &[201, 202, 203])
        .page(3, &[301, 302, 303]);
    let blend = lab.start(&fake, &seeds).await.unwrap();
    assert_eq!(
        blend.page.tracks,
        ids_of(&[101, 201, 301, 102, 202, 302, 103, 203, 303])
    );
    // Feed 0 in the old fields, the others in seed order with their own cursors.
    assert_eq!(blend.page.continuation.as_deref(), Some("C1"));
    let feeds: Vec<_> = blend
        .page
        .more_feeds
        .iter()
        .map(|f| (f.seed.clone(), f.continuation.clone().unwrap()))
        .collect();
    assert_eq!(
        feeds,
        [(yt(2), "C2".to_string()), (yt(3), "C3".to_string())]
    );
    assert_eq!(
        blend.page.more_feeds[1].playlist_id.as_deref(),
        Some("RDAMVMvid00000003")
    );
    assert_eq!(blend.seeds, seeds);
    // A blend has no chips even though every radio brought some.
    assert!(blend.page.chips.is_empty());
}

#[tokio::test(start_paused = true)]
async fn a_seed_listed_twice_asks_for_one_radio() {
    let lab = lab();
    let seeds = lab.seeds(2);
    let fake = Fake::default().page(1, &[101]).page(2, &[201]);
    let blend = lab
        .start(
            &fake,
            &[seeds[0].clone(), seeds[0].clone(), seeds[1].clone()],
        )
        .await
        .unwrap();
    let asked = fake
        .calls()
        .iter()
        .filter(|c| c.ends_with("vid00000001"))
        .count();
    assert_eq!(asked, 1);
    assert_eq!(blend.seeds, seeds);
    assert_eq!(blend.page.tracks, ids_of(&[101, 201]));
}

#[tokio::test(start_paused = true)]
async fn a_seed_that_is_in_another_seeds_radio_is_not_repeated() {
    let lab = lab();
    let seeds = lab.seeds(2);
    // Radio 1 suggests seed 2; seed 2 plays anyway.
    let mut r1 = radio_of(1, &[101]);
    r1.tracks.insert(1, seed_track(2));
    let fake = Fake::default().with(1, Plan::Page(r1)).page(2, &[201]);
    let blend = lab.start(&fake, &seeds).await.unwrap();
    // Round one is the two seed rows; round two is seed 2 again (refused) and 201; then 101.
    assert_eq!(blend.page.tracks, ids_of(&[201, 101]));
}

#[tokio::test(start_paused = true)]
async fn a_seed_without_a_radio_is_listed_as_failed_and_the_rest_blend() {
    let lab = lab();
    let seeds = lab.seeds(3);
    let fake = Fake::default()
        .with(1, Plan::Unavailable)
        .page(2, &[201, 202])
        .page(3, &[301, 302]);
    let blend = lab.start(&fake, &seeds).await.unwrap();
    assert_eq!(blend.failed, ids_of(&[1]));
    assert_eq!(blend.seeds, ids_of(&[2, 3]));
    assert_eq!(blend.page.tracks, ids_of(&[201, 301, 202, 302]));
    // Feed 0 is the first seed that has a radio.
    assert_eq!(blend.page.continuation.as_deref(), Some("C2"));
    assert_eq!(blend.page.more_feeds[0].seed, yt(3));
}

#[tokio::test(start_paused = true)]
async fn a_seed_whose_answer_has_no_queue_panel_counts_as_failed() {
    // `InnerTube::radio` turns «no panel» into Unavailable; a panel with nothing in it and no way
    // to continue is the same to the owner.
    let lab = lab();
    let seeds = lab.seeds(2);
    let empty = RadioPage {
        playlist_id: Some("RDAMVMvid00000001".into()),
        ..RadioPage::default()
    };
    let fake = Fake::default().with(1, Plan::Page(empty)).page(2, &[201]);
    let blend = lab.start(&fake, &seeds).await.unwrap();
    assert_eq!(blend.failed, ids_of(&[1]));
    assert_eq!(blend.seeds, ids_of(&[2]));
    assert_eq!(blend.page.tracks, ids_of(&[201]));
}

#[tokio::test(start_paused = true)]
async fn a_radio_with_nothing_new_but_a_continuation_is_still_a_feed() {
    let lab = lab();
    let seeds = lab.seeds(2);
    // Radio 2 holds only its seed row now, but it goes on.
    let fake = Fake::default().page(1, &[101]).page(2, &[]);
    let blend = lab.start(&fake, &seeds).await.unwrap();
    assert!(blend.failed.is_empty());
    assert_eq!(blend.page.tracks, ids_of(&[101]));
    assert_eq!(blend.page.more_feeds.len(), 1);
    assert_eq!(blend.page.more_feeds[0].seed, yt(2));
    assert_eq!(blend.page.more_feeds[0].continuation.as_deref(), Some("C2"));
}

#[tokio::test(start_paused = true)]
async fn identical_radios_give_each_track_once_and_stay_three_feeds() {
    let lab = lab();
    let seeds = lab.seeds(3);
    let same = [101, 102, 103, 104];
    let fake = Fake::default().page(1, &same).page(2, &same).page(3, &same);
    let blend = lab.start(&fake, &seeds).await.unwrap();
    assert_eq!(blend.page.tracks, ids_of(&same));
    assert_eq!(
        blend.page.more_feeds.len(),
        2,
        "their continuations may still differ"
    );
    assert!(blend.failed.is_empty());
}

#[tokio::test(start_paused = true)]
async fn two_of_three_overlapping_radios_never_repeat_a_track() {
    let lab = lab();
    let seeds = lab.seeds(3);
    let fake = Fake::default()
        .page(1, &[101, 102, 103])
        .page(2, &[101, 102, 103])
        .page(3, &[301, 302, 103]);
    let blend = lab.start(&fake, &seeds).await.unwrap();
    let mut seen = HashSet::new();
    assert!(
        blend.page.tracks.iter().all(|t| seen.insert(t.clone())),
        "{:?}",
        blend.page.tracks
    );
    // The first radio keeps its turn; the later duplicates are what drops.
    assert_eq!(blend.page.tracks, ids_of(&[101, 301, 102, 302, 103]));
}

#[tokio::test(start_paused = true)]
async fn a_same_song_twin_in_another_radio_is_dropped() {
    let lab = lab();
    let seeds = lab.seeds(2);
    let mut r2 = radio_of(2, &[]);
    r2.tracks.push(yt_track(
        yt(900),
        "Song number 101 (Official Video)",
        "Artist 101",
        206,
    ));
    let fake = Fake::default().page(1, &[101]).with(2, Plan::Page(r2));
    let blend = lab.start(&fake, &seeds).await.unwrap();
    assert_eq!(blend.page.tracks, ids_of(&[101]));
}

#[tokio::test(start_paused = true)]
async fn more_than_five_seeds_are_spread_and_only_those_are_fetched() {
    let lab = lab();
    let seeds = lab.seeds(7);
    let mut fake = Fake::default();
    for n in 1..=7 {
        fake = fake.page(n, &[100 + n]);
    }
    let blend = lab.start(&fake, &seeds).await.unwrap();
    // spread(7, 5) picks indices 0, 2, 3, 5, 6.
    let wanted = ids_of(&[1, 3, 4, 6, 7]);
    assert_eq!(blend.seeds, wanted);
    let mut asked = fake.calls();
    asked.sort();
    let mut expect: Vec<String> = wanted.iter().map(|s| format!("radio {s}")).collect();
    expect.sort();
    assert_eq!(asked, expect);
}

#[tokio::test(start_paused = true)]
async fn at_most_two_radios_run_at_once() {
    let lab = lab();
    let seeds = lab.seeds(5);
    let mut fake = Fake::default();
    for n in 1..=5 {
        fake = fake.page(n, &[100 + n]);
    }
    let blend = lab.start(&fake, &seeds).await.unwrap();
    assert_eq!(blend.seeds.len(), 5);
    assert_eq!(
        fake.peak(),
        IN_FLIGHT,
        "they do overlap, but never more than IN_FLIGHT"
    );
    // The answers still come back in seed order.
    assert_eq!(blend.page.tracks, ids_of(&[101, 102, 103, 104, 105]));
}

#[tokio::test(start_paused = true)]
async fn the_futures_can_be_spawned_on_the_runtime() {
    fn is_send<T: Send>(_: &T) {}
    let lab = lab();
    let seeds = lab.seeds(1);
    let fake = Fake::default().page(1, &[101]);
    let f = start(&fake, &lab.http, &lab.db, &lab.covers, &seeds, &no_map);
    is_send(&f);
    drop(f);
    let req = MoreRequest {
        generation: 1,
        cursors: vec![],
    };
    let g = more(&fake, &lab.http, &lab.db, &lab.covers, &req, &[], &no_map);
    is_send(&g);
}

#[tokio::test(start_paused = true)]
async fn a_blend_that_dwindles_to_one_radio_keeps_that_radios_chips() {
    let lab = lab();
    let seeds = lab.seeds(3);
    let fake = Fake::default()
        .with(1, Plan::Net)
        .page(2, &[201])
        .with(3, Plan::Unavailable);
    let blend = lab.start(&fake, &seeds).await.unwrap();
    assert_eq!(blend.failed, ids_of(&[1, 3]));
    assert_eq!(blend.page.chips.len(), 2);
    assert!(blend.page.more_feeds.is_empty());
}

// ---------- start: failures ----------

#[tokio::test(start_paused = true)]
async fn all_radios_failing_for_the_network_is_offline() {
    let lab = lab();
    let seeds = lab.seeds(3);
    let fake = Fake::default()
        .with(1, Plan::Net)
        .with(2, Plan::Net)
        .with(3, Plan::Net);
    let err = fail(lab.start(&fake, &seeds).await);
    assert_eq!(err.kind, BlendErrorKind::Offline);
    assert_eq!(err.failed, seeds);
}

#[tokio::test(start_paused = true)]
async fn one_auth_failure_makes_the_whole_failure_auth() {
    let lab = lab();
    let seeds = lab.seeds(3);
    let fake = Fake::default()
        .with(1, Plan::Net)
        .with(2, Plan::Auth)
        .with(3, Plan::Unavailable);
    let err = fail(lab.start(&fake, &seeds).await);
    assert_eq!(err.kind, BlendErrorKind::Auth);
    assert_eq!(err.failed, seeds);
}

#[tokio::test(start_paused = true)]
async fn mixed_or_unavailable_failures_are_no_radio() {
    let lab = lab();
    let seeds = lab.seeds(2);
    let both_dead = Fake::default()
        .with(1, Plan::Unavailable)
        .with(2, Plan::Unavailable);
    assert_eq!(
        fail(lab.start(&both_dead, &seeds).await).kind,
        BlendErrorKind::NoRadio
    );
    // One offline and one unavailable is not «offline»: a radio does not exist for one of them.
    let mixed = Fake::default()
        .with(1, Plan::Net)
        .with(2, Plan::Unavailable);
    assert_eq!(
        fail(lab.start(&mixed, &seeds).await).kind,
        BlendErrorKind::NoRadio
    );
}

#[tokio::test(start_paused = true)]
async fn no_seeds_is_an_error_and_asks_nothing() {
    let lab = lab();
    let fake = Fake::default();
    let err = fail(lab.start(&fake, &[]).await);
    assert_eq!(err.kind, BlendErrorKind::NoRadio);
    assert!(err.failed.is_empty());
    assert!(fake.calls().is_empty());
}

// ---------- queue order: the mix is named after a seed it holds ----------

#[tokio::test(start_paused = true)]
async fn the_queue_order_is_unchanged_when_the_first_seed_has_a_radio() {
    let lab = lab();
    let seeds = lab.seeds(3);
    let fake = Fake::default()
        .page(1, &[101])
        .with(2, Plan::Unavailable)
        .page(3, &[301]);
    let blend = lab.start(&fake, &seeds).await.unwrap();
    assert_eq!(blend.queue_order(&seeds), seeds);
}

#[tokio::test(start_paused = true)]
async fn a_first_seed_without_a_radio_hands_the_lead_to_the_first_that_has_one() {
    let lab = lab();
    let seeds = lab.seeds(3);
    let fake = Fake::default()
        .with(1, Plan::Unavailable)
        .page(2, &[201])
        .page(3, &[301]);
    let blend = lab.start(&fake, &seeds).await.unwrap();
    let order = blend.queue_order(&seeds);
    // Seed 1 stays in the queue, behind the seed whose radio is feed 0.
    assert_eq!(order, ids_of(&[2, 1, 3]));
    let (session, queued) = MixSession::start_seeds(order, blend.page, None).unwrap();
    assert_eq!(
        session.seed,
        yt(2),
        "feed 0's seed is the seed of the first radio"
    );
    assert_eq!(session.seeds(), blend.seeds);
    assert_eq!(&queued[..3], ids_of(&[2, 1, 3]).as_slice());
}

#[tokio::test(start_paused = true)]
async fn a_local_first_seed_does_not_name_the_mix() {
    let lab = lab();
    let mut seeds = vec![local(1)];
    seeds.extend(lab.seeds(2));
    let radio_seeds = &seeds[1..];
    let fake = Fake::default().page(1, &[101]).page(2, &[201]);
    // `Seeds::picked` holds only the YouTube seeds; the queue also holds the local file.
    let blend = lab.start(&fake, radio_seeds).await.unwrap();
    let order = blend.queue_order(&seeds);
    assert_eq!(order, vec![yt(1), local(1), yt(2)]);
    let (session, _) = MixSession::start_seeds(order, blend.page, None).unwrap();
    assert_eq!(session.seeds(), ids_of(&[1, 2]));
}

#[test]
fn queue_order_of_a_blend_without_seeds_leaves_the_queue_alone() {
    let blend = Blend {
        page: MixPage::default(),
        seeds: vec![],
        failed: vec![],
    };
    assert_eq!(blend.queue_order(&ids_of(&[4, 5])), ids_of(&[4, 5]));
}

// ---------- more ----------

fn cursor(feed: usize, continuation: &str) -> mixtape_player::Cursor {
    mixtape_player::Cursor {
        feed,
        playlist_id: format!("RDAMVM{feed}"),
        continuation: continuation.into(),
    }
}

fn request(cursors: Vec<mixtape_player::Cursor>) -> MoreRequest {
    MoreRequest {
        generation: 1,
        cursors,
    }
}

fn next_page(own: &[u32], continuation: Option<&str>) -> RadioPage {
    RadioPage {
        tracks: own.iter().map(|n| song(*n)).collect(),
        chips: Vec::new(),
        continuation: continuation.map(str::to_owned),
        playlist_id: Some("RDnext".into()),
    }
}

#[tokio::test(start_paused = true)]
async fn more_blends_the_next_page_of_every_cursor_and_updates_each_feed() {
    let lab = lab();
    let fake = Fake::default()
        .after("A", Plan::Page(next_page(&[11, 12], Some("A2"))))
        .after("B", Plan::Page(next_page(&[21, 22], Some("B2"))))
        .after("C", Plan::Page(next_page(&[31], None)));
    let req = request(vec![cursor(0, "A"), cursor(1, "B"), cursor(2, "C")]);
    let page = lab.more(&fake, &req, &[]).await.unwrap();
    assert_eq!(page.tracks, ids_of(&[11, 21, 31, 12, 22]));
    let updates: Vec<_> = page
        .updates
        .iter()
        .map(|u| (u.feed, u.continuation.clone()))
        .collect();
    assert_eq!(
        updates,
        [
            (0, Some("A2".to_string())),
            (1, Some("B2".to_string())),
            (2, None)
        ],
        "a feed whose page has no continuation is ended"
    );
    assert_eq!(lab.stored(&page.tracks), 5);
}

#[tokio::test(start_paused = true)]
async fn more_with_one_failing_feed_gives_it_no_update_so_it_is_retried() {
    let lab = lab();
    let fake = Fake::default()
        .after("A", Plan::Page(next_page(&[11], Some("A2"))))
        .after("B", Plan::Net)
        .after("C", Plan::Page(next_page(&[31], Some("C2"))));
    let req = request(vec![cursor(0, "A"), cursor(1, "B"), cursor(2, "C")]);
    let page = lab.more(&fake, &req, &[]).await.unwrap();
    assert_eq!(page.tracks, ids_of(&[11, 31]));
    let fed: Vec<usize> = page.updates.iter().map(|u| u.feed).collect();
    assert_eq!(fed, [0, 2]);
}

#[tokio::test(start_paused = true)]
async fn more_with_every_feed_failing_returns_the_first_error() {
    let lab = lab();
    let fake = Fake::default()
        .after("A", Plan::Net)
        .after("B", Plan::Auth)
        .after("C", Plan::Net);
    let req = request(vec![cursor(0, "A"), cursor(1, "B"), cursor(2, "C")]);
    let err = lab.more(&fake, &req, &[]).await.unwrap_err();
    assert_eq!(
        err.kind,
        ErrorKind::Network,
        "the first one in cursor order"
    );
}

#[tokio::test(start_paused = true)]
async fn more_leaves_out_what_is_queued_and_its_twins() {
    let lab = lab();
    // In the queue: a library song (the radio brings it back under another id as a video) and
    // a clip whose audio version the radio brings.
    let queued_song = song(11);
    lab.library(&queued_song);
    let clip = yt_track(yt(50), "Clip of fifty", "Artist 50", 190);
    lab.library(&clip);
    let page = RadioPage {
        tracks: vec![
            yt_track(yt(11), "x", "y", 1),
            yt_track(yt(60), "Song number 11 (Official Video)", "Artist 11", 207),
            yt_track(yt(51), "Whatever", "Other", 90),
            song(12),
        ],
        continuation: Some("A2".into()),
        playlist_id: Some("RDnext".into()),
        chips: Vec::new(),
    };
    let fake = Fake::default().after("A", Plan::Page(page));
    let map = |id: &TrackId| if *id == yt(50) { yt(51) } else { id.clone() };
    let got = more(
        &fake,
        &lab.http,
        &lab.db,
        &lab.covers,
        &request(vec![cursor(0, "A")]),
        &[yt(11), yt(50)],
        &map,
    )
    .await
    .unwrap();
    assert_eq!(got.tracks, ids_of(&[12]));
}

#[tokio::test(start_paused = true)]
async fn more_with_an_empty_last_page_ends_that_feed_and_gives_the_others_tracks() {
    let lab = lab();
    let fake = Fake::default()
        .after("A", Plan::Page(next_page(&[], None)))
        .after("B", Plan::Page(next_page(&[21], Some("B2"))));
    let req = request(vec![cursor(0, "A"), cursor(1, "B")]);
    let page = lab.more(&fake, &req, &[]).await.unwrap();
    assert_eq!(page.tracks, ids_of(&[21]));
    assert_eq!(page.updates[0].feed, 0);
    assert_eq!(page.updates[0].continuation, None);
}

#[tokio::test(start_paused = true)]
async fn more_with_no_cursors_asks_nothing() {
    let lab = lab();
    let fake = Fake::default();
    let page = lab.more(&fake, &request(vec![]), &[]).await.unwrap();
    assert_eq!(page, MorePage::default());
    assert!(fake.calls().is_empty());
}

#[tokio::test(start_paused = true)]
async fn more_never_runs_more_than_two_requests_at_once() {
    let lab = lab();
    let mut fake = Fake::default();
    let mut cursors = Vec::new();
    for i in 0..5usize {
        let c = format!("K{i}");
        fake = fake.after(&c, Plan::Page(next_page(&[(i as u32 + 1) * 10], Some("n"))));
        cursors.push(cursor(i, &c));
    }
    let page = lab.more(&fake, &request(cursors), &[]).await.unwrap();
    assert_eq!(page.tracks.len(), 5);
    assert_eq!(fake.peak(), IN_FLIGHT);
}

// ---------- start and more through a session ----------

#[tokio::test(start_paused = true)]
async fn a_blend_continues_through_the_session_with_one_feed_ended() {
    let lab = lab();
    let seeds = lab.seeds(2);
    // Feed 0 has no continuation at all; feed 1 goes on.
    let mut r1 = radio_of(1, &[101, 102]);
    r1.continuation = None;
    let fake = Fake::default()
        .with(1, Plan::Page(r1))
        .page(2, &[201, 202])
        .after("C2", Plan::Page(next_page(&[203, 204], Some("C2b"))));
    let blend = lab.start(&fake, &seeds).await.unwrap();
    let (mut session, queued) =
        MixSession::start_seeds(blend.queue_order(&seeds), blend.page, None).unwrap();
    let req = session.begin_more(0).expect("feed 1 still continues");
    assert_eq!(req.cursors.len(), 1, "the ended feed is not asked");
    assert_eq!(req.cursors[0].feed, 1);
    let page = lab.more(&fake, &req, &queued).await.unwrap();
    assert_eq!(page.tracks, ids_of(&[203, 204]));
    assert_eq!(
        session.accept_more(req.generation, page),
        ids_of(&[203, 204])
    );
    // Asking again follows the moved cursor.
    let again = session.begin_more(0).unwrap();
    assert_eq!(again.cursors[0].continuation, "C2b");
}

#[tokio::test(start_paused = true)]
async fn a_stale_generation_page_is_dropped_and_leaves_the_cursors_alone() {
    let lab = lab();
    let seeds = lab.seeds(2);
    let fake = Fake::default()
        .page(1, &[101])
        .page(2, &[201])
        .after("C1", Plan::Page(next_page(&[102], Some("C1b"))))
        .after("C2", Plan::Page(next_page(&[202], Some("C2b"))));
    let blend = lab.start(&fake, &seeds).await.unwrap();
    let (mut session, queued) =
        MixSession::start_seeds(blend.queue_order(&seeds), blend.page, None).unwrap();
    let req = session.begin_more(0).unwrap();
    assert_eq!(req.cursors.len(), 2);
    let page = lab.more(&fake, &req, &queued).await.unwrap();
    assert!(session.accept_more(req.generation + 1, page).is_empty());
    // The fetch was not accepted, so the session still waits on it: the failure path frees it.
    session.more_failed(req.generation);
    let retry = session.begin_more(0).unwrap();
    assert_eq!(
        retry
            .cursors
            .iter()
            .map(|c| c.continuation.as_str())
            .collect::<Vec<_>>(),
        ["C1", "C2"]
    );
}

// ---------- the report ----------

fn seeds_of(picked: &[u32], local: usize, selected: usize) -> Seeds {
    Seeds {
        picked: ids_of(picked),
        queue_seeds: ids_of(picked),
        selected,
        local,
        duplicates: 0,
    }
}

fn blend_of(seeds: &[u32], failed: &[u32]) -> Blend {
    Blend {
        page: MixPage::default(),
        seeds: ids_of(seeds),
        failed: ids_of(failed),
    }
}

fn error_of(kind: BlendErrorKind, failed: &[u32]) -> BlendError {
    BlendError {
        kind,
        failed: ids_of(failed),
        cause: None,
    }
}

#[test]
fn a_blend_with_one_failed_seed_reports_the_blend_and_the_loss() {
    let r = report(
        &seeds_of(&[1, 2, 3], 0, 3),
        Attempt::Blend(&blend_of(&[2, 3], &[1])),
    );
    assert_eq!(
        r,
        MixStartReport {
            seeds: 3,
            selected: 3,
            failed: 1,
            local_only: false,
            outcome: Outcome::Blend,
            reason: None,
        }
    );
}

#[test]
fn a_failed_start_reports_the_reason_by_kind() {
    let s = seeds_of(&[1, 2], 0, 2);
    for (kind, reason) in [
        (BlendErrorKind::Offline, SeedsOnlyReason::Offline),
        (BlendErrorKind::Auth, SeedsOnlyReason::NoAccount),
        (BlendErrorKind::NoRadio, SeedsOnlyReason::NoRadio),
        (BlendErrorKind::Library, SeedsOnlyReason::NoRadio),
    ] {
        let r = report(&s, Attempt::Failed(&error_of(kind, &[1, 2])));
        assert_eq!(r.outcome, Outcome::SeedsOnly, "{kind:?}");
        assert_eq!(r.reason, Some(reason), "{kind:?}");
        assert_eq!((r.seeds, r.failed, r.local_only), (2, 2, false), "{kind:?}");
    }
}

#[test]
fn a_skipped_request_reports_its_reason_and_no_failures() {
    let s = seeds_of(&[1], 0, 1);
    for why in [SeedsOnlyReason::Offline, SeedsOnlyReason::NoAccount] {
        let r = report(&s, Attempt::Skipped(why));
        assert_eq!(
            (r.outcome, r.reason, r.failed),
            (Outcome::SeedsOnly, Some(why), 0)
        );
    }
}

#[test]
fn local_files_only_is_reported_as_local_only_whatever_else_was_true() {
    let s = seeds_of(&[], 2, 2);
    for attempt in [
        Attempt::Skipped(SeedsOnlyReason::Offline),
        Attempt::Skipped(SeedsOnlyReason::NoAccount),
    ] {
        let r = report(&s, attempt);
        assert!(r.local_only);
        assert_eq!(r.reason, Some(SeedsOnlyReason::LocalOnly));
        assert_eq!((r.seeds, r.selected, r.outcome), (0, 2, Outcome::SeedsOnly));
    }
}

#[test]
fn seven_selected_five_seeded_reports_both_counts() {
    let r = report(
        &seeds_of(&[1, 3, 4, 6, 7], 0, 7),
        Attempt::Blend(&blend_of(&[1, 3, 4, 6, 7], &[])),
    );
    assert_eq!((r.seeds, r.selected, r.failed), (5, 7, 0));
    assert_eq!(r.outcome, Outcome::Blend);
}

#[test]
fn the_report_goes_over_the_wire_in_camel_case_without_an_empty_reason() {
    let blend = report(
        &seeds_of(&[1, 2], 0, 2),
        Attempt::Blend(&blend_of(&[1, 2], &[])),
    );
    assert_eq!(
        serde_json::to_value(&blend).unwrap(),
        serde_json::json!({"seeds": 2, "selected": 2, "failed": 0, "localOnly": false, "outcome": "blend"})
    );
    let only = report(
        &seeds_of(&[1], 0, 1),
        Attempt::Skipped(SeedsOnlyReason::NoAccount),
    );
    assert_eq!(
        serde_json::to_value(&only).unwrap(),
        serde_json::json!({"seeds": 1, "selected": 1, "failed": 0, "localOnly": false, "outcome": "seedsOnly", "reason": "noAccount"})
    );
}

#[tokio::test(start_paused = true)]
async fn a_selection_of_seven_runs_from_prepare_seeds_to_the_report() {
    let lab = lab();
    let selection = lab.seeds(7);
    let prepared = prepare_seeds(&lab.db, &selection, &no_map).unwrap();
    let mut fake = Fake::default();
    for n in 1..=7 {
        fake = fake.page(n, &[100 + n]);
    }
    let blend = lab.start(&fake, &prepared.picked).await.unwrap();
    let r = report(&prepared, Attempt::Blend(&blend));
    assert_eq!(
        (r.seeds, r.selected, r.failed, r.outcome),
        (5, 7, 0, Outcome::Blend)
    );
}

// ---------- after_queue (spec 013) ----------

impl Lab {
    async fn after_queue(
        &self,
        fake: &Fake,
        seed: &TrackId,
        queued: &[TrackId],
    ) -> Result<MixPage, BlendError> {
        after_queue(
            fake,
            &self.http,
            &self.db,
            &self.covers,
            seed,
            queued,
            &no_map,
        )
        .await
    }
}

/// A radio page whose tracks are `own`, continuing as `cont`.
fn page_after(own: &[u32], cont: Option<&str>) -> Plan {
    Plan::Page(next_page(own, cont))
}

#[tokio::test(start_paused = true)]
async fn after_queue_drops_the_queue_and_the_seed_and_keeps_the_rest_in_order() {
    let lab = lab();
    lab.seeds(1);
    let fake = Fake::default().page(1, &[11, 12, 13, 14]);
    let page = lab
        .after_queue(&fake, &yt(1), &ids_of(&[1, 11, 12]))
        .await
        .unwrap();
    assert_eq!(page.tracks, ids_of(&[13, 14]));
    assert_eq!(page.continuation.as_deref(), Some("C1"));
    assert_eq!(page.playlist_id.as_deref(), Some("RDAMVMvid00000001"));
    // A lone radio keeps its chips: they switch the mix part later.
    assert_eq!(page.chips.len(), 2);
    assert_eq!(fake.calls(), ["radio vid00000001"]);
    // The tracks went into the library.
    assert_eq!(lab.stored(&page.tracks), 2);
}

#[tokio::test(start_paused = true)]
async fn after_queue_keeps_the_seed_out_even_when_the_caller_left_it_off_the_queue_list() {
    let lab = lab();
    let fake = Fake::default().page(1, &[11]);
    let page = lab.after_queue(&fake, &yt(1), &[]).await.unwrap();
    assert_eq!(
        page.tracks,
        ids_of(&[11]),
        "the radio's own opening row of the seed is dropped"
    );
}

#[tokio::test(start_paused = true)]
async fn after_queue_drops_the_audio_version_of_a_queued_clip_by_the_map() {
    let lab = lab();
    lab.seeds(1);
    let clip = yt_track(yt(50), "Clip of fifty", "Artist 50", 190);
    lab.library(&clip);
    // The radio brings the clip's audio version under id 51 and a fresh song.
    let fake = Fake::default().with(
        1,
        Plan::Page(RadioPage {
            tracks: vec![yt_track(yt(51), "Whatever", "Other", 90), song(12)],
            ..radio_of(1, &[])
        }),
    );
    let map = |id: &TrackId| if *id == yt(50) { yt(51) } else { id.clone() };
    let page = after_queue(
        &fake,
        &lab.http,
        &lab.db,
        &lab.covers,
        &yt(1),
        &[yt(1), yt(50)],
        &map,
    )
    .await
    .unwrap();
    assert_eq!(page.tracks, ids_of(&[12]));
}

#[tokio::test(start_paused = true)]
async fn after_queue_drops_an_official_video_twin_of_a_queue_track_but_keeps_a_live_version() {
    let lab = lab();
    lab.seeds(1);
    lab.library(&song(11));
    let fake = Fake::default().with(
        1,
        Plan::Page(RadioPage {
            tracks: vec![
                yt_track(yt(60), "Song number 11 (Official Video)", "Artist 11", 207),
                yt_track(yt(61), "Song number 11 (Live)", "Artist 11", 207),
                song(12),
            ],
            ..radio_of(1, &[])
        }),
    );
    let page = lab
        .after_queue(&fake, &yt(1), &ids_of(&[1, 11]))
        .await
        .unwrap();
    assert_eq!(page.tracks, ids_of(&[61, 12]));
}

#[tokio::test(start_paused = true)]
async fn after_queue_reads_the_next_page_when_the_first_is_all_queue_tracks() {
    let lab = lab();
    lab.seeds(1);
    let fake = Fake::default()
        .page(1, &[11, 12])
        .after("C1", page_after(&[13, 14], Some("C1b")));
    let page = lab
        .after_queue(&fake, &yt(1), &ids_of(&[1, 11, 12]))
        .await
        .unwrap();
    assert_eq!(page.tracks, ids_of(&[13, 14]));
    // The cursor moved on to the page that was used, and the first page's chips stay.
    assert_eq!(page.continuation.as_deref(), Some("C1b"));
    assert_eq!(page.playlist_id.as_deref(), Some("RDnext"));
    assert_eq!(page.chips.len(), 2);
    assert_eq!(fake.calls(), ["radio vid00000001", "more C1"]);
    assert_eq!(lab.stored(&page.tracks), 2);
}

#[tokio::test(start_paused = true)]
async fn after_queue_uses_the_third_page_and_stops_there() {
    let lab = lab();
    lab.seeds(1);
    let fake = Fake::default()
        .page(1, &[11])
        .after("C1", page_after(&[12], Some("C1b")))
        .after("C1b", page_after(&[15], Some("C1c")))
        .after("C1c", page_after(&[16], Some("C1d")));
    let page = lab
        .after_queue(&fake, &yt(1), &ids_of(&[1, 11, 12]))
        .await
        .unwrap();
    assert_eq!(page.tracks, ids_of(&[15]));
    assert_eq!(fake.calls().len(), 3, "never a fourth read");
}

#[tokio::test(start_paused = true)]
async fn after_queue_with_three_pages_of_queue_tracks_is_no_radio_after_exactly_three_calls() {
    let lab = lab();
    lab.seeds(1);
    let fake = Fake::default()
        .page(1, &[11])
        .after("C1", page_after(&[12], Some("C1b")))
        .after("C1b", page_after(&[13], Some("C1c")))
        .after("C1c", page_after(&[14], Some("C1d")));
    let err = lab
        .after_queue(&fake, &yt(1), &ids_of(&[1, 11, 12, 13, 14]))
        .await
        .unwrap_err();
    assert_eq!(err.kind, BlendErrorKind::NoRadio);
    assert_eq!(
        fake.calls(),
        ["radio vid00000001", "more C1", "more C1b"],
        "the first page and two more, not the fourth"
    );
}

#[tokio::test(start_paused = true)]
async fn after_queue_stops_reading_when_the_radio_has_no_continuation() {
    let lab = lab();
    lab.seeds(1);
    let fake = Fake::default()
        .page(1, &[11])
        .after("C1", page_after(&[12], None));
    let err = lab
        .after_queue(&fake, &yt(1), &ids_of(&[1, 11, 12]))
        .await
        .unwrap_err();
    assert_eq!(err.kind, BlendErrorKind::NoRadio);
    assert_eq!(fake.calls(), ["radio vid00000001", "more C1"]);
}

#[tokio::test(start_paused = true)]
async fn after_queue_with_an_empty_first_page_and_no_continuation_is_no_radio_after_one_call() {
    let lab = lab();
    lab.seeds(1);
    let empty = RadioPage {
        tracks: Vec::new(),
        chips: Vec::new(),
        continuation: None,
        playlist_id: None,
    };
    let fake = Fake::default().with(1, Plan::Page(empty));
    let err = lab
        .after_queue(&fake, &yt(1), &ids_of(&[1]))
        .await
        .unwrap_err();
    assert_eq!(err.kind, BlendErrorKind::NoRadio);
    assert_eq!(fake.calls().len(), 1);
}

#[tokio::test(start_paused = true)]
async fn after_queue_with_a_first_page_of_queue_tracks_and_no_continuation_asks_once() {
    let lab = lab();
    lab.seeds(1);
    let only = RadioPage {
        continuation: None,
        ..radio_of(1, &[11])
    };
    let fake = Fake::default().with(1, Plan::Page(only));
    let err = lab
        .after_queue(&fake, &yt(1), &ids_of(&[1, 11]))
        .await
        .unwrap_err();
    assert_eq!(err.kind, BlendErrorKind::NoRadio);
    assert_eq!(fake.calls().len(), 1);
}

#[tokio::test(start_paused = true)]
async fn after_queue_reads_nothing_more_when_the_first_page_has_new_tracks() {
    let lab = lab();
    lab.seeds(1);
    let fake = Fake::default().page(1, &[11, 12]);
    lab.after_queue(&fake, &yt(1), &ids_of(&[1, 11]))
        .await
        .unwrap();
    assert_eq!(fake.calls().len(), 1);
}

#[tokio::test(start_paused = true)]
async fn after_queue_maps_a_missing_connection_to_offline_and_a_refused_sign_in_to_auth() {
    let lab = lab();
    lab.seeds(1);
    let net = Fake::default().with(1, Plan::Net);
    let e = lab
        .after_queue(&net, &yt(1), &ids_of(&[1]))
        .await
        .unwrap_err();
    assert_eq!(e.kind, BlendErrorKind::Offline);
    let auth = Fake::default().with(1, Plan::Auth);
    let e = lab
        .after_queue(&auth, &yt(1), &ids_of(&[1]))
        .await
        .unwrap_err();
    assert_eq!(e.kind, BlendErrorKind::Auth);
    let none = Fake::default().with(1, Plan::Unavailable);
    let e = lab
        .after_queue(&none, &yt(1), &ids_of(&[1]))
        .await
        .unwrap_err();
    assert_eq!(e.kind, BlendErrorKind::NoRadio);
}

#[tokio::test(start_paused = true)]
async fn after_queue_maps_a_failure_on_a_later_page_like_one_on_the_first() {
    let lab = lab();
    lab.seeds(1);
    let queued = ids_of(&[1, 11]);
    let net = Fake::default().page(1, &[11]).after("C1", Plan::Net);
    let e = lab.after_queue(&net, &yt(1), &queued).await.unwrap_err();
    assert_eq!(e.kind, BlendErrorKind::Offline);
    let auth = Fake::default().page(1, &[11]).after("C1", Plan::Auth);
    let e = lab.after_queue(&auth, &yt(1), &queued).await.unwrap_err();
    assert_eq!(e.kind, BlendErrorKind::Auth);
    let gone = Fake::default()
        .page(1, &[11])
        .after("C1", Plan::Unavailable);
    let e = lab.after_queue(&gone, &yt(1), &queued).await.unwrap_err();
    assert_eq!(e.kind, BlendErrorKind::NoRadio);
}

/// The shells spawn the fetch on the async runtime (011 plan D12): the future must be `Send`.
#[tokio::test(start_paused = true)]
async fn the_after_queue_future_is_send() {
    fn is_send<T: Send>(_: &T) {}
    let lab = lab();
    let fake = Fake::default();
    let seed = yt(1);
    let fut = after_queue(&fake, &lab.http, &lab.db, &lab.covers, &seed, &[], &no_map);
    is_send(&fut);
    drop(fut);
}
