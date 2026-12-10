//! The mix flows over a fake `RadioSource` and a fake player: no network (thumbnails are
//! stripped, so no cover is fetched), no audio device, no window (spec 011 T022).

use super::*;
use mixtape_artwork::CoverStore;
use mixtape_core::ArtistRef;
use mixtape_library::Db;
use mixtape_library::repo::TrackMeta;
use mixtape_player::MixSession;
use mixtape_sync::radio_mix::Outcome;
use mixtape_yt::api::{VideoKind, YtTrack};
use mixtape_yt::radio::RadioPage;
use std::collections::HashMap;
use std::sync::Mutex;

fn run<F: Future>(f: F) -> F::Output {
    tauri::async_runtime::block_on(f)
}

fn yt(n: u32) -> TrackId {
    TrackId::new(format!("vid{n:08}"))
}

fn local(n: u32) -> TrackId {
    TrackId::new(format!("local{n:011}"))
}

fn yt_track(id: TrackId, title: &str, by: &str) -> YtTrack {
    YtTrack {
        id,
        title: title.into(),
        artists: vec![ArtistRef {
            id: None,
            name: by.into(),
        }],
        album: None,
        duration_ms: 200_000,
        thumbnail: None,
        kind: VideoKind::Unknown,
        track_no: None,
    }
}

/// A song no other helper song pairs with (different title and artist).
fn song(n: u32) -> YtTrack {
    yt_track(yt(n), &format!("Song number {n}"), &format!("Artist {n}"))
}

fn seed_track(n: u32) -> YtTrack {
    yt_track(yt(n), &format!("Seed {n}"), &format!("Seed artist {n}"))
}

/// The first page of the radio of seed `seed`: the seed itself, then `own` songs, as YouTube
/// answers. Continues as `C<seed>`.
fn radio_of(seed: u32, own: &[u32]) -> RadioPage {
    RadioPage {
        tracks: std::iter::once(seed_track(seed))
            .chain(own.iter().map(|n| song(*n)))
            .collect(),
        chips: Vec::new(),
        continuation: Some(format!("C{seed}")),
        playlist_id: Some(format!("RDAMVM{}", yt(seed))),
    }
}

/// A continuation page: songs only, and the feed ends.
fn tail_of(own: &[u32]) -> RadioPage {
    RadioPage {
        tracks: own.iter().map(|n| song(*n)).collect(),
        chips: Vec::new(),
        continuation: None,
        playlist_id: None,
    }
}

#[derive(Clone)]
enum Plan {
    Page(RadioPage),
    Net,
    Auth,
}

/// Answers from tables and counts every request; `on_radio` runs inside a first-page request
/// (a way to supersede the start while it is in flight).
#[derive(Default)]
struct Fake {
    first: HashMap<TrackId, Plan>,
    next: HashMap<String, Plan>,
    calls: Mutex<Vec<String>>,
    on_radio: Option<Box<dyn Fn() + Send + Sync>>,
}

impl Fake {
    fn page(mut self, seed: u32, own: &[u32]) -> Self {
        self.first.insert(yt(seed), Plan::Page(radio_of(seed, own)));
        self
    }

    fn plan(mut self, seed: u32, plan: Plan) -> Self {
        self.first.insert(yt(seed), plan);
        self
    }

    fn after(mut self, continuation: &str, plan: Plan) -> Self {
        self.next.insert(continuation.into(), plan);
        self
    }

    fn calls(&self) -> Vec<String> {
        self.calls.lock().unwrap().clone()
    }

    fn answer(&self, label: String, plan: Option<Plan>) -> Result<RadioPage, YtError> {
        self.calls.lock().unwrap().push(label);
        match plan {
            Some(Plan::Page(p)) => Ok(p),
            Some(Plan::Net) => Err(YtError::Network("down".into())),
            Some(Plan::Auth) => Err(YtError::Auth),
            None => Err(YtError::Unavailable("no mix".into())),
        }
    }
}

impl RadioSource for Fake {
    async fn radio(&self, seed: &TrackId) -> Result<RadioPage, YtError> {
        if let Some(hook) = &self.on_radio {
            hook();
        }
        self.answer(format!("radio {seed}"), self.first.get(seed).cloned())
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
    }
}

/// A queue plus the `MixSession` the real player would keep, and a log of what was asked.
#[derive(Default)]
struct FakePlayer {
    queue: Mutex<Vec<TrackId>>,
    mix: Mutex<Option<MixSession>>,
    log: Mutex<Vec<String>>,
}

impl FakePlayer {
    fn queue(&self) -> Vec<TrackId> {
        self.queue.lock().unwrap().clone()
    }

    fn log(&self) -> Vec<String> {
        self.log.lock().unwrap().clone()
    }

    fn begin_more(&self, remaining: usize) -> Option<MoreRequest> {
        self.mix.lock().unwrap().as_mut()?.begin_more(remaining)
    }
}

impl MixPlayer for FakePlayer {
    async fn play_seeds(&self, seeds: Vec<TrackId>) -> CmdResult<()> {
        self.log.lock().unwrap().push("play_seeds".into());
        *self.queue.lock().unwrap() = seeds;
        *self.mix.lock().unwrap() = None;
        Ok(())
    }

    async fn start_blend(&self, seeds: Vec<TrackId>, page: MixPage) -> CmdResult<()> {
        self.log.lock().unwrap().push("start_blend".into());
        let (session, tracks) = MixSession::start_seeds(seeds, page, None).expect("seeds");
        *self.queue.lock().unwrap() = tracks;
        *self.mix.lock().unwrap() = Some(session);
        Ok(())
    }

    async fn accept_more(&self, generation: u64, page: MorePage) -> CmdResult<()> {
        self.log.lock().unwrap().push("accept_more".into());
        let added = match self.mix.lock().unwrap().as_mut() {
            Some(mix) => mix.accept_more(generation, page),
            None => Vec::new(),
        };
        self.queue.lock().unwrap().extend(added);
        Ok(())
    }

    fn more_failed(&self, generation: u64) {
        self.log.lock().unwrap().push("more_failed".into());
        if let Some(mix) = self.mix.lock().unwrap().as_mut() {
            mix.more_failed(generation);
        }
    }

    fn queued_ids(&self) -> Vec<TrackId> {
        self.queue()
    }
}

struct Lab {
    _dir: tempfile::TempDir,
    db: Db,
    covers: CoverStore,
    http: reqwest::Client,
    requests: Arc<PlayRequests>,
    player: FakePlayer,
    auth_seen: AtomicBool,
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
        requests: Arc::new(PlayRequests::new()),
        player: FakePlayer::default(),
        auth_seen: AtomicBool::new(false),
    }
}

const ONLINE: Ready = Ready {
    online: true,
    account: true,
};

impl Lab {
    /// The seeds `1..=n` as library rows, like a selection made in the app.
    fn seeds(&self, n: u32) -> Vec<TrackId> {
        (1..=n)
            .map(|i| {
                let t = seed_track(i);
                let meta = TrackMeta {
                    id: t.id.clone(),
                    title: t.title,
                    artists: t.artists,
                    album: None,
                    track_no: None,
                    duration_ms: t.duration_ms,
                    cover_key: None,
                };
                self.db
                    .write(move |c| repo::upsert_track(c, &meta))
                    .unwrap();
                yt(i)
            })
            .collect()
    }

    fn start_seeds(
        &self,
        fake: &Fake,
        ready: Ready,
        ids: Vec<TrackId>,
    ) -> CmdResult<MixStartReport> {
        let source_of = |id: &TrackId| id.clone();
        let on_auth = || self.auth_seen.store(true, Ordering::SeqCst);
        let env = Env {
            src: fake,
            player: &self.player,
            http: &self.http,
            db: &self.db,
            covers: &self.covers,
            requests: &self.requests,
            source_of: &source_of,
            on_auth: &on_auth,
        };
        run(start_seeds(&env, ready, ids))
    }

    fn start_one(&self, fake: &Fake, id: TrackId) -> CmdResult<()> {
        let source_of = |id: &TrackId| id.clone();
        let on_auth = || self.auth_seen.store(true, Ordering::SeqCst);
        let env = Env {
            src: fake,
            player: &self.player,
            http: &self.http,
            db: &self.db,
            covers: &self.covers,
            requests: &self.requests,
            source_of: &source_of,
            on_auth: &on_auth,
        };
        run(start_one(&env, id))
    }

    fn top_up(&self, fake: &Fake, req: MoreRequest) -> Option<AppError> {
        let source_of = |id: &TrackId| id.clone();
        let on_auth = || self.auth_seen.store(true, Ordering::SeqCst);
        let env = Env {
            src: fake,
            player: &self.player,
            http: &self.http,
            db: &self.db,
            covers: &self.covers,
            requests: &self.requests,
            source_of: &source_of,
            on_auth: &on_auth,
        };
        run(top_up_run(&env, req))
    }
}

fn ids_of(v: &[u32]) -> Vec<TrackId> {
    v.iter().map(|n| yt(*n)).collect()
}

// ---------- mix_start_seeds ----------

#[test]
fn a_blend_replaces_the_seeds_and_reports_it() {
    let lab = lab();
    let seeds = lab.seeds(2);
    let fake = Fake::default().page(1, &[11, 12]).page(2, &[21, 22]);
    let report = lab.start_seeds(&fake, ONLINE, seeds).unwrap();
    assert_eq!(report.outcome, Outcome::Blend);
    assert_eq!((report.seeds, report.selected, report.failed), (2, 2, 0));
    assert!(!report.local_only && report.reason.is_none());
    // Seeds first, then the radios round-robin (each radio's own seed row is dropped).
    assert_eq!(lab.player.queue(), ids_of(&[1, 2, 11, 21, 12, 22]));
    assert_eq!(lab.player.log(), ["play_seeds", "start_blend"]);
}

#[test]
fn one_failed_radio_is_counted_and_the_rest_blend() {
    let lab = lab();
    let seeds = lab.seeds(3);
    let fake = Fake::default().page(1, &[11]).page(3, &[31]);
    let report = lab.start_seeds(&fake, ONLINE, seeds).unwrap();
    assert_eq!(report.outcome, Outcome::Blend);
    assert_eq!((report.seeds, report.failed), (3, 1));
    assert!(lab.player.queue().contains(&yt(11)) && lab.player.queue().contains(&yt(31)));
}

#[test]
fn when_every_radio_fails_the_seeds_keep_playing() {
    let lab = lab();
    let seeds = lab.seeds(2);
    let report = lab.start_seeds(&Fake::default(), ONLINE, seeds).unwrap();
    assert_eq!(report.outcome, Outcome::SeedsOnly);
    assert_eq!(report.reason, Some(SeedsOnlyReason::NoRadio));
    assert_eq!(report.failed, 2);
    assert_eq!(lab.player.queue(), ids_of(&[1, 2]));
    assert_eq!(lab.player.log(), ["play_seeds"]);
}

#[test]
fn an_expired_sign_in_is_reported_and_announced() {
    let lab = lab();
    let seeds = lab.seeds(2);
    let fake = Fake::default().plan(1, Plan::Auth).plan(2, Plan::Net);
    let report = lab.start_seeds(&fake, ONLINE, seeds).unwrap();
    assert_eq!(report.reason, Some(SeedsOnlyReason::NoAccount));
    assert!(
        lab.auth_seen.load(Ordering::SeqCst),
        "account::auth_failed must run"
    );
}

#[test]
fn the_network_failing_everywhere_reads_as_offline() {
    let lab = lab();
    let seeds = lab.seeds(2);
    let fake = Fake::default().plan(1, Plan::Net).plan(2, Plan::Net);
    let report = lab.start_seeds(&fake, ONLINE, seeds).unwrap();
    assert_eq!(report.reason, Some(SeedsOnlyReason::Offline));
    assert_eq!(lab.player.queue(), ids_of(&[1, 2]));
}

#[test]
fn offline_sends_no_request() {
    let lab = lab();
    let seeds = lab.seeds(2);
    let fake = Fake::default().page(1, &[11]).page(2, &[21]);
    let ready = Ready {
        online: false,
        account: true,
    };
    let report = lab.start_seeds(&fake, ready, seeds).unwrap();
    assert_eq!(report.outcome, Outcome::SeedsOnly);
    assert_eq!(report.reason, Some(SeedsOnlyReason::Offline));
    assert!(fake.calls().is_empty());
    assert_eq!(lab.player.queue(), ids_of(&[1, 2]));
}

#[test]
fn no_account_sends_no_request_and_the_seeds_are_queued() {
    let lab = lab();
    let seeds = lab.seeds(2);
    let fake = Fake::default().page(1, &[11]).page(2, &[21]);
    let ready = Ready {
        online: true,
        account: false,
    };
    let report = lab.start_seeds(&fake, ready, seeds).unwrap();
    assert_eq!(report.reason, Some(SeedsOnlyReason::NoAccount));
    assert!(fake.calls().is_empty());
    assert_eq!(lab.player.queue(), ids_of(&[1, 2]));
}

#[test]
fn a_selection_of_local_files_plays_without_a_request() {
    let lab = lab();
    let fake = Fake::default();
    let report = lab
        .start_seeds(&fake, ONLINE, vec![local(1), local(2)])
        .unwrap();
    assert!(report.local_only);
    assert_eq!(report.reason, Some(SeedsOnlyReason::LocalOnly));
    assert_eq!(report.seeds, 0);
    assert!(fake.calls().is_empty());
    assert_eq!(lab.player.queue(), vec![local(1), local(2)]);
}

#[test]
fn seven_selected_five_seed_the_mix_and_the_report_says_so() {
    let lab = lab();
    let seeds = lab.seeds(7);
    let mut fake = Fake::default();
    for n in 1..=7 {
        fake = fake.page(n, &[n * 10]);
    }
    let report = lab.start_seeds(&fake, ONLINE, seeds).unwrap();
    assert_eq!((report.selected, report.seeds), (7, 5));
    assert_eq!(report.outcome, Outcome::Blend);
    // Spread evenly, first and last kept: indices 0, 2, 3, 5, 6 -> seeds 1, 3, 4, 6, 7 (the
    // rounding of 0.0, 1.5, 3.0, 4.5, 6.0 is the radio_mix tests' business; five is the point).
    assert_eq!(fake.calls().len(), 5);
    assert!(lab.player.queue().starts_with(&[yt(1)]) && lab.player.queue().contains(&yt(7)));
}

#[test]
fn an_empty_selection_is_an_error_and_touches_nothing() {
    let lab = lab();
    assert!(
        lab.start_seeds(&Fake::default(), ONLINE, Vec::new())
            .is_err()
    );
    assert!(lab.player.log().is_empty());
}

#[test]
fn the_same_track_twice_is_one_seed() {
    let lab = lab();
    let seeds = lab.seeds(1);
    let fake = Fake::default().page(1, &[11]);
    let report = lab
        .start_seeds(&fake, ONLINE, vec![seeds[0].clone(), seeds[0].clone()])
        .unwrap();
    assert_eq!((report.selected, report.seeds), (2, 1));
    assert_eq!(lab.player.queue(), ids_of(&[1, 11]));
}

#[test]
fn a_newer_play_request_keeps_its_queue_and_the_blend_is_dropped() {
    let lab = lab();
    let seeds = lab.seeds(2);
    let requests = lab.requests.clone();
    let mut fake = Fake::default().page(1, &[11]).page(2, &[21]);
    // The user plays something else while the radios are on their way.
    fake.on_radio = Some(Box::new(move || {
        requests.begin();
    }));
    let report = lab.start_seeds(&fake, ONLINE, seeds).unwrap();
    assert_eq!(lab.player.log(), ["play_seeds"], "start_blend must not run");
    assert_eq!(lab.player.queue(), ids_of(&[1, 2]));
    assert_eq!(
        report.outcome,
        Outcome::Blend,
        "the report still describes what was fetched"
    );
}

// ---------- mix_start (one seed) ----------

#[test]
fn a_one_track_mix_queues_the_seed_and_its_radio_without_a_double() {
    let lab = lab();
    let seeds = lab.seeds(1);
    let fake = Fake::default().page(1, &[11, 12]);
    lab.start_one(&fake, seeds[0].clone()).unwrap();
    // The radio's own row for the seed is dropped, the seed leads once: today's queue.
    assert_eq!(lab.player.queue(), ids_of(&[1, 11, 12]));
    assert_eq!(
        lab.player.log(),
        ["start_blend"],
        "no play_seeds step: the owner waits for the radio"
    );
}

#[test]
fn a_failing_one_track_mix_leaves_the_queue_alone() {
    let lab = lab();
    let seeds = lab.seeds(1);
    *lab.player.queue.lock().unwrap() = ids_of(&[40, 41]);
    let err = lab
        .start_one(&Fake::default().plan(1, Plan::Net), seeds[0].clone())
        .unwrap_err();
    assert_eq!(err.kind, ErrorKind::Network);
    let err = lab
        .start_one(&Fake::default(), seeds[0].clone())
        .unwrap_err();
    assert_eq!(err.kind, ErrorKind::NotFound);
    assert_eq!(lab.player.queue(), ids_of(&[40, 41]));
    assert!(lab.player.log().is_empty());
}

#[test]
fn a_one_track_mix_superseded_meanwhile_does_not_replace_the_queue() {
    let lab = lab();
    let seeds = lab.seeds(1);
    let requests = lab.requests.clone();
    let mut fake = Fake::default().page(1, &[11]);
    fake.on_radio = Some(Box::new(move || {
        requests.begin();
    }));
    lab.start_one(&fake, seeds[0].clone()).unwrap();
    assert!(lab.player.log().is_empty());
}

// ---------- top_up ----------

/// A running two-seed mix: queue `1 2 11 21`, feeds continuing as `C1` and `C2`.
fn running(lab: &Lab) -> Fake {
    let seeds = lab.seeds(2);
    let fake = Fake::default()
        .page(1, &[11])
        .page(2, &[21])
        .after("C1", Plan::Page(tail_of(&[12, 13])))
        .after("C2", Plan::Page(tail_of(&[22, 23])));
    lab.start_seeds(&fake, ONLINE, seeds).unwrap();
    assert_eq!(lab.player.queue(), ids_of(&[1, 2, 11, 21]));
    fake
}

#[test]
fn top_up_appends_the_tracks_of_every_feed() {
    let lab = lab();
    let fake = running(&lab);
    let req = lab.player.begin_more(0).expect("both feeds continue");
    assert_eq!(req.cursors.len(), 2);
    assert!(lab.top_up(&fake, req).is_none());
    assert_eq!(lab.player.queue(), ids_of(&[1, 2, 11, 21, 12, 22, 13, 23]));
    // Both feeds ended: nothing more to ask.
    assert!(lab.player.begin_more(0).is_none());
}

#[test]
fn top_up_with_one_failing_feed_keeps_its_cursor() {
    let lab = lab();
    let fake = running(&lab);
    let fake = Fake {
        next: HashMap::new(),
        ..fake
    }
    .after("C1", Plan::Net)
    .after("C2", Plan::Page(tail_of(&[22])));
    let req = lab.player.begin_more(0).unwrap();
    assert!(lab.top_up(&fake, req).is_none());
    assert_eq!(lab.player.queue(), ids_of(&[1, 2, 11, 21, 22]));
    let again = lab.player.begin_more(0).expect("feed 1 is asked again");
    assert_eq!(again.cursors.len(), 1);
}

#[test]
fn top_up_failing_everywhere_tells_the_player_and_returns_the_error() {
    let lab = lab();
    let fake = running(&lab);
    let fake = Fake {
        next: HashMap::new(),
        ..fake
    }
    .after("C1", Plan::Net)
    .after("C2", Plan::Net);
    let req = lab.player.begin_more(0).unwrap();
    let err = lab.top_up(&fake, req).expect("every feed failed");
    assert_eq!(err.kind, ErrorKind::Network);
    assert_eq!(
        lab.player.log().last().map(String::as_str),
        Some("more_failed")
    );
    // The loading flag is released: the next low-water check can ask again.
    assert!(lab.player.begin_more(0).is_some());
}

#[test]
fn a_page_for_a_superseded_mix_is_dropped() {
    let lab = lab();
    let fake = running(&lab);
    let req = lab.player.begin_more(0).unwrap();
    // The user starts another mix while the page is on its way: its generation differs.
    let seeds = lab.seeds(1);
    lab.start_one(&Fake::default().page(1, &[91]), seeds[0].clone())
        .unwrap();
    let before = lab.player.queue();
    assert!(lab.top_up(&fake, req).is_none());
    assert_eq!(lab.player.queue(), before);
}
