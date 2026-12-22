//! The mix flows over a fake `RadioSource` and a fake player: no network (thumbnails are
//! stripped, so no cover is fetched), no audio device, no window (spec 011 T022).

use super::*;
use mixtape_artwork::CoverStore;
use mixtape_core::ArtistRef;
use mixtape_library::Db;
use mixtape_library::repo::TrackMeta;
use mixtape_player::autoplay::{Autoplay, Facts, Phase};
use mixtape_player::{MixSession, Repeat};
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
        plays: None,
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
    /// The first-page request never answers (a hung connection).
    stall: bool,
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
        if self.stall {
            std::future::pending::<()>().await;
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
    /// The player's own autoplay rules (the real, pure state machine), switched on.
    autoplay: Arc<Mutex<Autoplay>>,
}

impl FakePlayer {
    /// A player that holds the queue `ids` and has autoplay on.
    fn album(ids: &[u32]) -> Self {
        let p = FakePlayer::default();
        *p.queue.lock().unwrap() = ids_of(ids);
        p.autoplay.lock().unwrap().set_enabled(true);
        p
    }

    fn queue(&self) -> Vec<TrackId> {
        self.queue.lock().unwrap().clone()
    }

    fn log(&self) -> Vec<String> {
        self.log.lock().unwrap().clone()
    }

    fn begin_more(&self, remaining: usize) -> Option<MoreRequest> {
        self.mix.lock().unwrap().as_mut()?.begin_more(remaining)
    }

    /// What the real player reads under its lock at the end of an album: one track left.
    fn facts(&self) -> Facts {
        let queue = self.queue();
        Facts {
            is_mix: false,
            repeat: Repeat::Off,
            active: true,
            remaining: 0,
            last: queue.last().cloned(),
            last_live: false,
        }
    }

    /// The queue reached its end: the request the player would send to the shell.
    fn autoplay_due(&self) -> Option<AutoplayRequest> {
        let facts = self.facts();
        self.autoplay.lock().unwrap().begin(&facts)
    }

    /// `Player::autoplay_retry`.
    fn autoplay_retry(&self) -> Option<AutoplayRequest> {
        let facts = self.facts();
        self.autoplay.lock().unwrap().retry(&facts)
    }

    fn autoplay_phase(&self) -> Phase {
        self.autoplay.lock().unwrap().phase().clone()
    }

    /// The owner replaced the queue.
    fn autoplay_reset(&self) {
        self.autoplay.lock().unwrap().reset();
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

    async fn autoplay_accept(&self, generation: u64, page: MixPage) -> CmdResult<()> {
        let mut ap = self.autoplay.lock().unwrap();
        let Some(seed) = ap.seed().filter(|_| ap.accepts(generation)).cloned() else {
            self.log.lock().unwrap().push("autoplay_stale".into());
            return Ok(());
        };
        let (session, tracks) = MixSession::continue_from(seed, page, &self.queue());
        if tracks.is_empty() {
            self.log.lock().unwrap().push("autoplay_empty".into());
            ap.failed(generation, false);
        } else {
            self.log.lock().unwrap().push("autoplay_accept".into());
            ap.appended();
            *self.mix.lock().unwrap() = Some(session);
            self.queue.lock().unwrap().extend(tracks);
        }
        Ok(())
    }

    fn autoplay_failed(&self, generation: u64, network: bool) {
        self.log
            .lock()
            .unwrap()
            .push(format!("autoplay_failed network={network}"));
        self.autoplay.lock().unwrap().failed(generation, network);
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

const HOUR: Duration = Duration::from_secs(3600);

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

    /// The shell's side of an `AutoplayDue` on `lab.player`.
    fn autoplay(&self, fake: &Fake, account: bool, limit: Duration, req: AutoplayRequest) {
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
        run(autoplay_run(&env, account, limit, req))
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

// ---------- autoplay (spec 013) ----------

/// A lab whose player holds the album `1..=3` and has asked for autoplay (seed: track 3).
fn album_lab() -> (Lab, AutoplayRequest) {
    let mut lab = lab();
    lab.player = FakePlayer::album(&[1, 2, 3]);
    let req = lab.player.autoplay_due().expect("due at the end of the album");
    assert_eq!(req, AutoplayRequest { seed: yt(3), generation: req.generation });
    (lab, req)
}

#[test]
fn autoplay_appends_the_radio_after_the_album_without_its_own_tracks() {
    let (lab, req) = album_lab();
    // The radio of track 3 starts with the seed and brings back album track 1 and a new song.
    let fake = Fake::default().page(3, &[1, 31, 32]);
    lab.autoplay(&fake, true, HOUR, req);
    assert_eq!(lab.player.queue(), ids_of(&[1, 2, 3, 31, 32]));
    assert_eq!(lab.player.log(), ["autoplay_accept"]);
    assert_eq!(lab.player.autoplay_phase(), Phase::Active);
    assert_eq!(fake.calls(), ["radio vid00000003"]);
}

#[test]
fn autoplay_without_an_account_fails_quietly_and_asks_nothing() {
    let (lab, req) = album_lab();
    let fake = Fake::default().page(3, &[31]);
    lab.autoplay(&fake, false, HOUR, req);
    assert!(fake.calls().is_empty(), "no request without an account");
    assert_eq!(lab.player.log(), ["autoplay_failed network=false"]);
    assert_eq!(lab.player.queue(), ids_of(&[1, 2, 3]));
    // A missing account is no reason to retry when the network returns.
    assert_eq!(lab.player.autoplay_phase(), Phase::Failed { retry: false });
    assert!(lab.player.autoplay_retry().is_none());
    assert!(!lab.auth_seen.load(Ordering::SeqCst), "not an expired sign-in");
}

#[test]
fn a_radio_that_does_not_answer_in_time_fails_as_a_network_error() {
    let (lab, req) = album_lab();
    let fake = Fake {
        stall: true,
        ..Fake::default().page(3, &[31])
    };
    lab.autoplay(&fake, true, Duration::from_millis(50), req);
    assert_eq!(lab.player.log(), ["autoplay_failed network=true"]);
    assert_eq!(lab.player.queue(), ids_of(&[1, 2, 3]));
    assert_eq!(lab.player.autoplay_phase(), Phase::Failed { retry: true });
}

#[test]
fn offline_fails_then_the_network_returning_retries_exactly_once() {
    let (lab, req) = album_lab();
    let down = Fake::default().plan(3, Plan::Net);
    lab.autoplay(&down, true, HOUR, req.clone());
    assert_eq!(lab.player.log(), ["autoplay_failed network=true"]);
    assert_eq!(lab.player.autoplay_phase(), Phase::Failed { retry: true });

    // `net.rs`: the network is back. The player asks again, for the same queue.
    let again = lab.player.autoplay_retry().expect("one retry");
    assert_eq!(again, req);
    // Still down: the second failure is final.
    lab.autoplay(&down, true, HOUR, again);
    assert_eq!(lab.player.autoplay_phase(), Phase::Failed { retry: false });
    assert!(lab.player.autoplay_retry().is_none(), "never a second retry");
    assert_eq!(lab.player.queue(), ids_of(&[1, 2, 3]));
}

#[test]
fn the_retry_that_gets_through_appends_the_mix() {
    let (lab, req) = album_lab();
    lab.autoplay(&Fake::default().plan(3, Plan::Net), true, HOUR, req);
    let again = lab.player.autoplay_retry().expect("one retry");
    lab.autoplay(&Fake::default().page(3, &[31]), true, HOUR, again);
    assert_eq!(lab.player.queue(), ids_of(&[1, 2, 3, 31]));
    assert_eq!(lab.player.autoplay_phase(), Phase::Active);
}

#[test]
fn a_radio_with_nothing_new_fails_without_a_retry() {
    let (lab, req) = album_lab();
    // Only the seed and tracks the album already has.
    let fake = Fake::default().page(3, &[1, 2]);
    lab.autoplay(&fake, true, HOUR, req);
    assert_eq!(lab.player.log(), ["autoplay_failed network=false"]);
    assert_eq!(lab.player.autoplay_phase(), Phase::Failed { retry: false });
    assert_eq!(lab.player.queue(), ids_of(&[1, 2, 3]));
}

#[test]
fn a_track_the_radio_cannot_make_a_mix_for_fails_without_a_retry() {
    let (lab, req) = album_lab();
    lab.autoplay(&Fake::default(), true, HOUR, req);
    assert_eq!(lab.player.log(), ["autoplay_failed network=false"]);
    assert_eq!(lab.player.autoplay_phase(), Phase::Failed { retry: false });
}

#[test]
fn an_expired_sign_in_is_reported_and_not_retried() {
    let (lab, req) = album_lab();
    lab.autoplay(&Fake::default().plan(3, Plan::Auth), true, HOUR, req);
    assert!(lab.auth_seen.load(Ordering::SeqCst));
    assert_eq!(lab.player.log(), ["autoplay_failed network=false"]);
    assert_eq!(lab.player.autoplay_phase(), Phase::Failed { retry: false });
}

#[test]
fn a_page_for_a_replaced_queue_is_ignored() {
    let (lab, req) = album_lab();
    // The owner plays something else while the radio is on its way: the generation moves on.
    let state = lab.player.autoplay.clone();
    let mut fake = Fake::default().page(3, &[31]);
    fake.on_radio = Some(Box::new(move || state.lock().unwrap().reset()));
    lab.autoplay(&fake, true, HOUR, req);
    assert_eq!(lab.player.log(), ["autoplay_stale"]);
    assert_eq!(lab.player.queue(), ids_of(&[1, 2, 3]));
    assert_eq!(lab.player.autoplay_phase(), Phase::Idle);
}

#[test]
fn a_failure_for_a_replaced_queue_changes_nothing() {
    let (lab, req) = album_lab();
    lab.player.autoplay_reset();
    lab.autoplay(&Fake::default().plan(3, Plan::Net), true, HOUR, req);
    assert_eq!(lab.player.autoplay_phase(), Phase::Idle, "the new queue is not marked failed");
    assert!(lab.player.autoplay_retry().is_none());
}

#[test]
fn a_marked_live_track_is_not_queued_for_download_and_others_are() {
    let dir = tempfile::tempdir().unwrap();
    let db = Db::open(&dir.path().join("t.db")).unwrap();
    let (radio, song) = (yt(1), yt(2));
    let (marked, plain) = (radio.clone(), song.clone());
    db.write(move |t| {
        for id in [&marked, &plain] {
            repo::upsert_track(
                t,
                &TrackMeta {
                    id: id.clone(),
                    title: "Song".into(),
                    artists: Vec::new(),
                    album: None,
                    track_no: None,
                    duration_ms: 0,
                    cover_key: None,
                },
            )?;
        }
        live::set_live(t, &marked, true, 1)
    })
    .unwrap();
    let jobs_queued = || db.read(jobs::summary).unwrap().queued;

    let err = queue_download(&db, dir.path(), radio.clone()).unwrap_err();
    assert_eq!(err.kind, ErrorKind::Invalid);
    assert_eq!(err.message, mixtape_sync::downloader::live_refusal());
    assert_eq!(jobs_queued(), 0, "nothing was queued");

    assert!(!queue_download(&db, dir.path(), song).unwrap(), "queued, nothing moved in");
    assert_eq!(jobs_queued(), 1);
}
