//! Tests of the discovery game's logic with a fake stage and sources: no sound device, no
//! network, no window. One test runs it over the real player with the test engine (no sound) and
//! streams that never answer, to prove the old queue comes back.

use super::*;
use mixtape_library::discover::{Candidate, Drop as LibDrop, Rules, SourceHit, SourceKind};
use mixtape_library::peer_store::{PeerTrack, store_tracks};
use mixtape_player::{Opened, StreamProvider};
use mixtape_sync::discover::finds_title;
use std::collections::BTreeMap;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

fn tid(s: &str) -> TrackId {
    TrackId::from(format!("{s:x<11}").as_str())
}

/// The id of candidate `i`.
fn cid(i: usize) -> TrackId {
    tid(&format!("c{i}"))
}

#[test]
fn a_card_uses_the_candidates_cover_and_falls_back_to_the_still() {
    let mut r = ranked(0, 200_000);
    assert_eq!(
        yt_track(&r).thumbnail.as_deref(),
        Some(format!("https://i.ytimg.com/vi/{}/hqdefault.jpg", cid(0)).as_str())
    );
    r.candidate.thumbnail = Some("https://lh3.example/cover.jpg".into());
    assert_eq!(yt_track(&r).thumbnail.as_deref(), Some("https://lh3.example/cover.jpg"));
}

fn ranked(i: usize, duration_ms: u64) -> Ranked {
    Ranked {
        candidate: Candidate {
            id: cid(i),
            title: format!("Song {i}"),
            artists: vec![format!("Artist {i}")],
            duration_ms,
            is_video: false,
            thumbnail: None,
            hits: vec![SourceHit {
                kind: SourceKind::HomeForYou,
                rank: 1,
                seed_artist: None,
            }],
        },
        score: 1.0 - i as f32 / 100.0,
        reason: lib::Reason::Popular,
    }
}

fn pool_of(n: usize) -> Pool {
    Pool {
        built_at: now_ms(),
        ranked: (0..n).map(|i| ranked(i, 200_000)).collect(),
        widened: false,
        empty_history: false,
        report: BTreeMap::new(),
        rules: Rules::default(),
        stats: Default::default(),
    }
}

// ---- The fake stage ----

#[derive(Default)]
struct FakeStage {
    calls: Mutex<Vec<String>>,
    generation: AtomicUsize,
    previewing: AtomicBool,
}

impl FakeStage {
    fn calls(&self) -> Vec<String> {
        self.calls.lock().unwrap().clone()
    }
    fn previews(&self) -> Vec<String> {
        self.calls()
            .into_iter()
            .filter(|c| c.starts_with("preview "))
            .collect()
    }
    fn log(&self, s: String) {
        self.calls.lock().unwrap().push(s);
    }
    fn next_generation(&self) -> u64 {
        self.generation.fetch_add(1, Ordering::SeqCst) as u64 + 1
    }
}

impl Stage for FakeStage {
    fn preview(&self, id: TrackId, from_ms: u64, until_ms: u64) -> u64 {
        self.log(format!("preview {id} {from_ms} {until_ms}"));
        self.previewing.store(true, Ordering::SeqCst);
        self.next_generation()
    }
    fn replay(&self) -> Option<u64> {
        self.log("replay".into());
        self.previewing
            .load(Ordering::SeqCst)
            .then(|| self.next_generation())
    }
    fn full(&self) -> Option<u64> {
        self.log("full".into());
        self.previewing
            .load(Ordering::SeqCst)
            .then(|| self.generation.load(Ordering::SeqCst) as u64)
    }
    fn pause(&self) {
        self.log("pause".into());
    }
    fn end_preview(&self, how: EndPreview) {
        self.log(format!("end {how:?}"));
        self.previewing.store(false, Ordering::SeqCst);
    }
    fn play_tracks(&self, ids: Vec<TrackId>, context: QueueContext) {
        self.previewing.store(false, Ordering::SeqCst);
        let ids: Vec<String> = ids.iter().map(|i| i.as_str().to_owned()).collect();
        self.log(format!("play {} {context:?}", ids.join(",")));
    }
}

// ---- The fake env ----

#[derive(Debug, Clone, PartialEq)]
enum Ev {
    Preview(TrackId, PreviewState),
    Replace(Box<ReplaceEvent>),
    Ended(String),
}

struct FakeEnv {
    _dir: tempfile::TempDir,
    db: Db,
    discover: DiscoverState,
    online: AtomicBool,
    stage: Arc<dyn Stage>,
    pool: Mutex<Pool>,
    pool_calls: AtomicUsize,
    store_calls: AtomicUsize,
    /// What a resolve answers per id; anything not listed resolves to 200 s.
    resolves: Mutex<HashMap<TrackId, Result<u64, String>>>,
    resolved: Mutex<Vec<TrackId>>,
    tasks: Mutex<Vec<Task>>,
    events: Mutex<Vec<Ev>>,
    mixes: Mutex<Vec<Vec<TrackId>>>,
}

impl FakeEnv {
    fn with_stage(stage: Arc<dyn Stage>, pool: Pool) -> Arc<Self> {
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open(&dir.path().join("t.db")).unwrap();
        Self::with_db(stage, pool, dir, db)
    }

    fn with_db(stage: Arc<dyn Stage>, pool: Pool, dir: tempfile::TempDir, db: Db) -> Arc<Self> {
        Arc::new(Self {
            _dir: dir,
            db,
            discover: DiscoverState::default(),
            online: AtomicBool::new(true),
            stage,
            pool: Mutex::new(pool),
            pool_calls: AtomicUsize::new(0),
            store_calls: AtomicUsize::new(0),
            resolves: Mutex::new(HashMap::new()),
            resolved: Mutex::new(Vec::new()),
            tasks: Mutex::new(Vec::new()),
            events: Mutex::new(Vec::new()),
            mixes: Mutex::new(Vec::new()),
        })
    }

    fn new(n: usize) -> (Arc<Self>, Arc<FakeStage>) {
        let stage = Arc::new(FakeStage::default());
        (Self::with_stage(stage.clone(), pool_of(n)), stage)
    }

    fn events(&self) -> Vec<Ev> {
        self.events.lock().unwrap().clone()
    }

    fn replacements(&self) -> Vec<ReplaceEvent> {
        self.events()
            .into_iter()
            .filter_map(|e| {
                if let Ev::Replace(r) = e {
                    Some(*r)
                } else {
                    None
                }
            })
            .collect()
    }

    fn previews(&self, state: PreviewState) -> Vec<TrackId> {
        self.events()
            .into_iter()
            .filter_map(|e| match e {
                Ev::Preview(id, s) if s == state => Some(id),
                _ => None,
            })
            .collect()
    }

    fn set_resolve(&self, id: &TrackId, r: Result<u64, String>) {
        self.resolves.lock().unwrap().insert(id.clone(), r);
    }

    /// Runs the background work the game queued (prefetches, a queued play), including what that
    /// work queues in turn.
    async fn drain(&self) {
        loop {
            let task = self.tasks.lock().unwrap().pop();
            match task {
                Some(t) => t.await,
                None => break,
            }
        }
    }

    fn verdict_rows(&self) -> i64 {
        self.db
            .read(|c| Ok(c.query_row("SELECT count(*) FROM discover_verdicts", [], |r| r.get(0))?))
            .unwrap()
    }

    fn finds(&self) -> u32 {
        self.db.read(store::finds_count).unwrap()
    }

    fn verdict(&self, id: &TrackId) -> Option<Verdict> {
        self.db
            .read(|c| store::verdict(c, id))
            .unwrap()
            .map(|(v, _)| v)
    }
}

impl Env for FakeEnv {
    fn discover(&self) -> &DiscoverState {
        &self.discover
    }
    fn db(&self) -> &Db {
        &self.db
    }
    fn online(&self) -> bool {
        self.online.load(Ordering::SeqCst)
    }
    fn guest(&self) -> bool {
        false
    }
    fn stage(&self, _start: bool) -> CmdResult<Option<Arc<dyn Stage>>> {
        Ok(Some(self.stage.clone()))
    }
    async fn pool(&self, _n: usize, _seed: u64, _now: i64) -> CmdResult<Pool> {
        self.pool_calls.fetch_add(1, Ordering::SeqCst);
        Ok(self.pool.lock().unwrap().clone())
    }
    async fn store(&self, tracks: Vec<YtTrack>) -> CmdResult<()> {
        self.store_calls.fetch_add(1, Ordering::SeqCst);
        let rows: Vec<PeerTrack> = tracks
            .into_iter()
            .map(|t| PeerTrack {
                id: t.id,
                title: t.title,
                artists: t.artists,
                album: None,
                duration_ms: t.duration_ms,
            })
            .collect();
        self.db.write(move |t| store_tracks(t, &rows))?;
        Ok(())
    }
    async fn resolve(&self, id: &TrackId) -> Result<u64, String> {
        self.resolved.lock().unwrap().push(id.clone());
        self.resolves
            .lock()
            .unwrap()
            .get(id)
            .cloned()
            .unwrap_or(Ok(200_000))
    }
    async fn mix(&self, seeds: Vec<TrackId>) -> CmdResult<()> {
        self.mixes.lock().unwrap().push(seeds);
        Ok(())
    }
    fn spawn(&self, task: Task) {
        self.tasks.lock().unwrap().push(task);
    }
    fn emit_preview(&self, e: &PreviewEvent) {
        self.events
            .lock()
            .unwrap()
            .push(Ev::Preview(e.track_id.clone(), e.state));
    }
    fn emit_replace(&self, e: &ReplaceEvent) {
        self.events.lock().unwrap().push(Ev::Replace(Box::new(e.clone())));
    }
    fn emit_ended(&self, e: &EndedEvent) {
        self.events
            .lock()
            .unwrap()
            .push(Ev::Ended(e.round_id.clone()));
    }
}

fn mins(n: i64) -> i64 {
    n * 60 * 1000
}

async fn started(env: &Arc<FakeEnv>, size: u32) -> Round {
    start(env, size).await.expect("a round starts")
}

fn state(id: &TrackId, status: Status) -> PlayerEvent {
    PlayerEvent::State(PlaybackState {
        track_id: Some(id.clone()),
        status,
        ..PlaybackState::default()
    })
}

fn changed(env: &FakeEnv, id: &TrackId) -> PlayerEvent {
    let t = env
        .db
        .read(|c| repo::track(c, id))
        .unwrap()
        .expect("a stored track");
    PlayerEvent::TrackChanged {
        track: t,
        palette: vec![],
    }
}

// ---- Starting ----

#[tokio::test]
async fn offline_asks_for_nothing() {
    let (env, stage) = FakeEnv::new(30);
    env.online.store(false, Ordering::SeqCst);
    let e = start(&env, 15).await.unwrap_err();
    assert_eq!(e.kind, DiscoverErrorKind::Offline);
    assert_eq!(env.pool_calls.load(Ordering::SeqCst), 0, "no request");
    assert_eq!(env.store_calls.load(Ordering::SeqCst), 0);
    assert!(stage.calls().is_empty());
    assert!(!env.discover.is_active(), "the game never took the player");
}

#[tokio::test]
async fn a_network_failure_of_the_pool_reads_as_offline() {
    let e: DiscoverError = AppError::new(ErrorKind::Network, "no answer").into();
    assert_eq!(e.kind, DiscoverErrorKind::Offline);
    let e: DiscoverError = AppError::new(ErrorKind::YouTube, "bad").into();
    assert_eq!(e.kind, DiscoverErrorKind::Failed);
}

#[tokio::test]
async fn an_empty_pool_is_empty_with_the_drop_report() {
    let (env, _) = FakeEnv::new(0);
    {
        let mut p = env.pool.lock().unwrap();
        p.report.insert(LibDrop::Played, 12);
        p.report.insert(LibDrop::HeardArtist, 3);
        p.empty_history = true;
    }
    let e = start(&env, 15).await.unwrap_err();
    assert_eq!(e.kind, DiscoverErrorKind::Empty);
    assert_eq!(
        e.report,
        vec![
            DropCount {
                reason: DropReason::Played,
                count: 12
            },
            DropCount {
                reason: DropReason::HeardArtist,
                count: 3
            },
        ]
    );
    assert!(e.empty_history);
    assert_eq!(
        env.store_calls.load(Ordering::SeqCst),
        0,
        "nothing was stored for a round that is not"
    );
    assert!(!env.discover.is_active());
}

#[tokio::test]
async fn fewer_cards_than_the_minimum_is_empty_and_a_few_more_is_a_short_round() {
    let (env, _) = FakeEnv::new(MIN_ROUND - 1);
    assert_eq!(
        start(&env, 15).await.unwrap_err().kind,
        DiscoverErrorKind::Empty
    );

    let (env, _) = FakeEnv::new(7);
    let round = started(&env, 15).await;
    assert_eq!(round.cards.len(), 7);
    assert!(round.short, "asked for 15, only 7 exist");
}

#[tokio::test]
async fn a_round_has_its_cards_stored_and_nothing_plays_yet() {
    let (env, stage) = FakeEnv::new(30);
    let round = started(&env, 10).await;
    assert_eq!(round.cards.len(), 10);
    assert!(!round.short);
    assert_eq!(round.cards[0].track.id, cid(0));
    assert!(matches!(round.cards[0].reason, Reason::Popular));
    // 10 cards and 5 in reserve have rows (covers, the player and the playlist need them).
    let rows: i64 = env
        .db
        .read(|c| Ok(c.query_row("SELECT count(*) FROM tracks", [], |r| r.get(0))?))
        .unwrap();
    assert_eq!(rows, 15);
    assert!(
        stage.calls().is_empty(),
        "the interface asks for the first fragment itself"
    );
    assert_eq!(
        env.discover.lock().round.as_ref().unwrap().reserve.len(),
        RESERVE
    );
    // The size is remembered for the start card.
    assert_eq!(status_now(&*env).unwrap().round_size, 10);
}

#[tokio::test]
async fn the_pool_is_reused_for_half_an_hour_and_rounds_do_not_repeat_cards() {
    let (env, _) = FakeEnv::new(30);
    let first = started(&env, 10).await;
    let second = started(&env, 10).await;
    assert_eq!(
        env.pool_calls.load(Ordering::SeqCst),
        1,
        "the pool was reused"
    );
    let seen: HashSet<_> = first.cards.iter().map(|c| c.track.id.clone()).collect();
    assert!(
        second.cards.iter().all(|c| !seen.contains(&c.track.id)),
        "no card twice"
    );
    assert_ne!(first.id, second.id);

    // Too few left for a third round of 10 (30 - 20 = 10 left but the cards of the first
    // round's reserve... enough): drain it, then ask again.
    env.discover
        .lock()
        .pool
        .as_mut()
        .unwrap()
        .taken
        .extend((0..30).map(cid));
    started(&env, 10).await;
    assert_eq!(
        env.pool_calls.load(Ordering::SeqCst),
        2,
        "a drained pool is built again"
    );

    // And one older than 30 minutes.
    env.discover.lock().pool.as_mut().unwrap().pool.built_at -= mins(31);
    started(&env, 10).await;
    assert_eq!(env.pool_calls.load(Ordering::SeqCst), 3);
}

// ---- A fragment ----

#[tokio::test]
async fn a_fragment_starts_at_its_window_and_the_next_stream_is_warmed() {
    let (env, stage) = FakeEnv::new(30);
    let round = started(&env, 10).await;
    play(&env, &round.id, &cid(0)).await.unwrap();
    // 30 % of 200 s = 60 s, for 30 s.
    assert_eq!(
        stage.previews(),
        [format!("preview {} 60000 90000", cid(0))]
    );
    assert_eq!(env.previews(PreviewState::Loading), [cid(0)]);
    env.drain().await;
    assert!(
        env.resolved.lock().unwrap().contains(&cid(1)),
        "the next card's stream is resolved ahead"
    );
}

#[tokio::test]
async fn a_card_without_a_length_gets_its_window_from_the_resolved_stream() {
    let mut pool = pool_of(30);
    pool.ranked[0] = ranked(0, 0);
    let stage = Arc::new(FakeStage::default());
    let env = FakeEnv::with_stage(stage.clone(), pool);
    env.set_resolve(&cid(0), Ok(240_000));
    let round = started(&env, 10).await;
    assert_eq!(
        (round.cards[0].start_ms, round.cards[0].len_ms),
        (0, 0),
        "unknown up front"
    );
    play(&env, &round.id, &cid(0)).await.unwrap();
    // 30 % of 240 s = 72 s.
    assert_eq!(
        stage.previews(),
        [format!("preview {} 72000 102000", cid(0))]
    );
}

#[tokio::test]
async fn a_fragment_for_a_card_that_is_not_current_is_ignored() {
    let (env, stage) = FakeEnv::new(30);
    let round = started(&env, 10).await;
    play(&env, &round.id, &cid(4)).await.unwrap();
    play(&env, "no-such-round", &cid(0)).await.unwrap();
    assert!(stage.previews().is_empty());
}

#[tokio::test]
async fn playing_the_next_card_before_the_verdict_for_this_one_waits_for_it() {
    let (env, stage) = FakeEnv::new(30);
    let round = started(&env, 10).await;
    play(&env, &round.id, &cid(0)).await.unwrap();
    // The interface's ask for the next card overtook the verdict.
    play(&env, &round.id, &cid(1)).await.unwrap();
    assert_eq!(stage.previews().len(), 1, "not yet");
    judge(&env, &round.id, &cid(0), Verdict::Skip).unwrap();
    env.drain().await;
    let previews = stage.previews();
    assert_eq!(previews.len(), 2);
    assert!(previews[1].starts_with(&format!("preview {}", cid(1))));
}

#[tokio::test]
async fn the_stale_end_of_an_older_fragment_is_ignored_and_the_current_ends_once() {
    let (env, _) = FakeEnv::new(30);
    let round = started(&env, 10).await;
    play(&env, &round.id, &cid(0)).await.unwrap();
    let ended = |env: &FakeEnv| env.previews(PreviewState::Ended);

    on_player_event(
        &env,
        &PlayerEvent::PreviewEnded {
            track_id: cid(0),
            generation: 99,
        },
    );
    assert!(ended(&env).is_empty(), "another generation");
    on_player_event(
        &env,
        &PlayerEvent::PreviewEnded {
            track_id: cid(5),
            generation: 1,
        },
    );
    assert!(ended(&env).is_empty(), "another card");
    on_player_event(
        &env,
        &PlayerEvent::PreviewEnded {
            track_id: cid(0),
            generation: 1,
        },
    );
    on_player_event(
        &env,
        &PlayerEvent::PreviewEnded {
            track_id: cid(0),
            generation: 1,
        },
    );
    assert_eq!(ended(&env), [cid(0)], "once");

    // After the verdict the old fragment's end means nothing.
    judge(&env, &round.id, &cid(0), Verdict::Skip).unwrap();
    on_player_event(
        &env,
        &PlayerEvent::PreviewEnded {
            track_id: cid(0),
            generation: 1,
        },
    );
    assert_eq!(ended(&env).len(), 1);
}

#[tokio::test]
async fn playing_is_announced_once_with_the_window() {
    let (env, _) = FakeEnv::new(30);
    let round = started(&env, 10).await;
    play(&env, &round.id, &cid(0)).await.unwrap();
    on_player_event(&env, &state(&cid(0), Status::Loading));
    on_player_event(&env, &state(&cid(0), Status::Playing));
    on_player_event(&env, &state(&cid(0), Status::Playing));
    assert_eq!(env.previews(PreviewState::Playing), [cid(0)]);
}

#[tokio::test]
async fn replay_and_full_go_to_the_player() {
    let (env, stage) = FakeEnv::new(30);
    let round = started(&env, 10).await;
    play(&env, &round.id, &cid(0)).await.unwrap();
    replay(&env).unwrap();
    full(&env).unwrap();
    assert_eq!(stage.calls()[1..], ["replay", "full"]);
    assert_eq!(env.previews(PreviewState::Loading), [cid(0), cid(0)]);
}

// ---- Verdicts ----

#[tokio::test]
async fn a_verdict_moves_on_without_starting_anything() {
    let (env, stage) = FakeEnv::new(30);
    let round = started(&env, 10).await;
    play(&env, &round.id, &cid(0)).await.unwrap();
    let p = judge(&env, &round.id, &cid(0), Verdict::Find).unwrap();
    assert_eq!(
        p,
        Progress {
            judged: 1,
            finds: 1,
            total: 10,
            done: false
        }
    );
    assert_eq!(
        stage.previews().len(),
        1,
        "the interface asks for the next fragment"
    );
    assert_eq!(env.verdict(&cid(0)), Some(Verdict::Find));
    assert_eq!(env.finds(), 1, "a find goes to «Находки»");
    judge(&env, &round.id, &cid(1), Verdict::Skip).unwrap();
    assert_eq!(env.verdict(&cid(1)), Some(Verdict::Skip));
    assert_eq!(env.finds(), 1, "a skip does not");
}

#[tokio::test]
async fn a_verdict_for_a_stale_card_is_ignored_and_a_double_one_is_applied_once() {
    let (env, _) = FakeEnv::new(30);
    let round = started(&env, 10).await;
    judge(&env, &round.id, &cid(0), Verdict::Find).unwrap();
    let again = judge(&env, &round.id, &cid(0), Verdict::Skip).unwrap();
    assert_eq!(again.judged, 1);
    assert_eq!(
        env.verdict(&cid(0)),
        Some(Verdict::Find),
        "the second swipe changed nothing"
    );
    let far = judge(&env, &round.id, &cid(7), Verdict::Find).unwrap();
    assert_eq!(far.judged, 1);
    assert_eq!(env.verdict_rows(), 1, "one row");
    assert_eq!(env.finds(), 1);
    let none = judge(&env, "other-round", &cid(1), Verdict::Find).unwrap();
    assert_eq!((none.judged, none.total), (0, 0));
}

#[tokio::test]
async fn a_swipe_while_the_next_card_loads_is_applied_once_and_its_fragment_never_starts() {
    let (env, stage) = FakeEnv::new(30);
    let round = started(&env, 10).await;
    play(&env, &round.id, &cid(0)).await.unwrap();
    judge(&env, &round.id, &cid(0), Verdict::Skip).unwrap();
    // The card after it is still loading (its fragment was never asked for) when it is swiped.
    let p = judge(&env, &round.id, &cid(1), Verdict::Find).unwrap();
    assert_eq!(p.judged, 2);
    // The late end of the first fragment and a duplicate of the swipe change nothing.
    on_player_event(
        &env,
        &PlayerEvent::PreviewEnded {
            track_id: cid(0),
            generation: 1,
        },
    );
    assert_eq!(
        judge(&env, &round.id, &cid(1), Verdict::Find)
            .unwrap()
            .judged,
        2
    );
    assert_eq!(env.verdict_rows(), 2);
    assert_eq!(env.finds(), 1);
    play(&env, &round.id, &cid(2)).await.unwrap();
    assert_eq!(stage.previews().len(), 2, "card 1 was never played");
}

#[tokio::test]
async fn the_last_verdict_finishes_the_round_and_silences_the_fragment() {
    let (env, stage) = FakeEnv::new(5);
    let round = started(&env, 5).await;
    for i in 0..4 {
        assert!(!judge(&env, &round.id, &cid(i), Verdict::Skip).unwrap().done);
    }
    let last = judge(&env, &round.id, &cid(4), Verdict::Find).unwrap();
    assert!(last.done);
    assert_eq!(stage.calls().last().map(String::as_str), Some("pause"));
}

// ---- Undo ----

#[tokio::test]
async fn undo_of_a_find_takes_it_out_of_the_finds_and_gives_the_card_back() {
    let (env, _) = FakeEnv::new(30);
    let round = started(&env, 10).await;
    assert!(
        undo(&env, &round.id).unwrap().is_none(),
        "nothing to take back at the first card"
    );
    judge(&env, &round.id, &cid(0), Verdict::Find).unwrap();
    assert_eq!(env.finds(), 1);
    let card = undo(&env, &round.id).unwrap().expect("the card comes back");
    assert_eq!(card.track.id, cid(0));
    assert_eq!(env.verdict(&cid(0)), None);
    assert_eq!(env.finds(), 0);
    // The card is the current one again and can be judged anew.
    let p = judge(&env, &round.id, &cid(0), Verdict::Skip).unwrap();
    assert_eq!(
        p,
        Progress {
            judged: 1,
            finds: 0,
            total: 10,
            done: false
        }
    );
}

#[tokio::test]
async fn undo_restores_the_verdict_that_was_there_before() {
    let (env, _) = FakeEnv::new(30);
    let round = started(&env, 10).await;
    // A skip of this song arrived from the phone while the round was on.
    env.db
        .write(|t| store::judge(t, &cid(0), Verdict::Skip, 1_000, "phone"))
        .unwrap();
    judge(&env, &round.id, &cid(0), Verdict::Find).unwrap();
    assert_eq!(env.verdict(&cid(0)), Some(Verdict::Find));
    assert_eq!(env.finds(), 1);
    undo(&env, &round.id).unwrap();
    let (v, at) = env
        .db
        .read(|c| store::verdict(c, &cid(0)))
        .unwrap()
        .unwrap();
    assert_eq!(
        (v, at),
        (Verdict::Skip, 1_000),
        "the old verdict and its time"
    );
    assert_eq!(env.finds(), 0, "the find it added is gone");
}

#[tokio::test]
async fn undo_keeps_a_find_that_was_there_before_the_round() {
    let (env, _) = FakeEnv::new(30);
    let round = started(&env, 10).await;
    env.db
        .write(|t| store::add_find(t, &cid(0), finds_title()))
        .unwrap();
    judge(&env, &round.id, &cid(0), Verdict::Find).unwrap();
    undo(&env, &round.id).unwrap();
    assert_eq!(
        env.finds(),
        1,
        "this round did not add it, so it does not remove it"
    );
}

// ---- Failures ----

#[tokio::test]
async fn an_unplayable_card_is_replaced_from_the_reserve_without_a_verdict() {
    let (env, stage) = FakeEnv::new(30);
    let round = started(&env, 10).await;
    play(&env, &round.id, &cid(0)).await.unwrap();
    let reserve_first = env.discover.lock().round.as_ref().unwrap().reserve[0]
        .track
        .id
        .clone();

    let flow = on_player_event(&env, &PlayerEvent::Error("Playback error".into()));
    assert_eq!(flow, Flow::Mute, "no toast");
    assert_eq!(env.previews(PreviewState::Failed), [cid(0)]);
    let replaced = env.replacements();
    assert_eq!(replaced.len(), 1);
    assert_eq!(replaced[0].failed, cid(0));
    assert_eq!(replaced[0].card.as_ref().unwrap().track.id, reserve_first);
    assert_eq!(replaced[0].round_id, round.id);
    assert_eq!(env.verdict_rows(), 0, "no verdict");
    let p = judge(&env, &round.id, &cid(0), Verdict::Skip).unwrap();
    assert_eq!(p.judged, 0, "the failed card is no longer the current one");
    assert_eq!(
        stage.previews().len(),
        1,
        "the interface asks for the replacement itself"
    );

    play(&env, &round.id, &reserve_first).await.unwrap();
    assert!(stage.previews()[1].starts_with(&format!("preview {reserve_first}")));
    // A second error for a fragment that is no longer asked for is an ordinary error.
    on_player_event(&env, &state(&reserve_first, Status::Playing));
}

#[tokio::test]
async fn an_error_outside_a_fragment_is_still_a_toast() {
    let (env, _) = FakeEnv::new(30);
    assert_eq!(
        on_player_event(&env, &PlayerEvent::Error("x".into())),
        Flow::Pass
    );
    let round = started(&env, 10).await;
    assert_eq!(
        on_player_event(&env, &PlayerEvent::Error("x".into())),
        Flow::Pass,
        "no fragment was asked for yet"
    );
    play(&env, &round.id, &cid(0)).await.unwrap();
    judge(&env, &round.id, &cid(0), Verdict::Skip).unwrap();
    assert_eq!(
        on_player_event(&env, &PlayerEvent::Error("x".into())),
        Flow::Pass,
        "between cards"
    );
}

#[tokio::test]
async fn a_card_whose_stream_cannot_be_resolved_is_replaced_before_it_is_played() {
    let (env, stage) = FakeEnv::new(30);
    env.set_resolve(&cid(0), Err("blocked".into()));
    let round = started(&env, 10).await;
    play(&env, &round.id, &cid(0)).await.unwrap();
    assert!(stage.previews().is_empty(), "the player was never asked");
    assert_eq!(env.previews(PreviewState::Failed), [cid(0)]);
    assert_eq!(env.replacements().len(), 1);
    assert_eq!(env.verdict_rows(), 0);
}

#[tokio::test]
async fn a_next_card_that_fails_to_resolve_is_replaced_quietly() {
    let (env, _) = FakeEnv::new(30);
    env.set_resolve(&cid(1), Err("blocked".into()));
    let round = started(&env, 10).await;
    play(&env, &round.id, &cid(0)).await.unwrap();
    env.drain().await;
    let replaced = env.replacements();
    assert_eq!(replaced.len(), 1);
    assert_eq!(replaced[0].failed, cid(1));
    assert!(replaced[0].card.is_some());
    assert!(
        env.previews(PreviewState::Failed).is_empty(),
        "the card in front is untouched"
    );
    // The replacement sits in the failed card's place.
    let live = env.discover.lock();
    let deck = &live.round.as_ref().unwrap().deck;
    assert_eq!(deck[0].track.id, cid(0));
    assert_eq!(
        deck[1].track.id,
        replaced[0].card.as_ref().unwrap().track.id
    );
}

#[tokio::test]
async fn with_the_reserve_used_up_the_round_gets_shorter_and_the_summary_says_so() {
    // 5 cards and 2 in reserve; three cards fail one after another.
    let (env, _) = FakeEnv::new(7);
    let round = started(&env, 5).await;
    assert_eq!(round.cards.len(), 5);
    assert!(!round.short);
    let mut current = cid(0);
    for step in 0..3 {
        play(&env, &round.id, &current).await.unwrap();
        on_player_event(&env, &PlayerEvent::Error("boom".into()));
        let last = env.replacements().pop().unwrap();
        match (step, last.card) {
            (0..=1, Some(c)) => current = c.track.id,
            (2, None) => {}
            (s, c) => panic!("step {s}: unexpected replacement {c:?}"),
        }
    }
    assert_eq!(env.verdict_rows(), 0);
    let total = env.discover.lock().round.as_ref().unwrap().deck.len();
    assert_eq!(total, 4, "one card fewer");
    for i in 1..5 {
        judge(
            &env,
            &round.id,
            &cid(i),
            if i == 2 { Verdict::Find } else { Verdict::Skip },
        )
        .unwrap();
    }
    let summary = end(&env, &round.id).unwrap();
    assert!(summary.short);
    assert_eq!((summary.judged, summary.total), (4, 4));
    assert_eq!(summary.finds.len(), 1);
}

// ---- Ending ----

#[tokio::test]
async fn the_summary_lists_the_finds_in_swipe_order_and_stops_the_fragment() {
    let (env, stage) = FakeEnv::new(30);
    let round = started(&env, 10).await;
    for (i, v) in [Verdict::Find, Verdict::Skip, Verdict::Find, Verdict::Skip]
        .into_iter()
        .enumerate()
    {
        judge(&env, &round.id, &cid(i), v).unwrap();
    }
    let s = end(&env, &round.id).unwrap();
    assert_eq!(
        s.finds.iter().map(|t| t.id.clone()).collect::<Vec<_>>(),
        [cid(0), cid(2)]
    );
    assert_eq!((s.judged, s.total, s.short), (4, 10, false));
    assert!(s.playlist_id.is_some());
    assert_eq!(stage.calls().last().map(String::as_str), Some("pause"));
    // After the summary the verdicts are closed.
    assert!(undo(&env, &round.id).unwrap().is_none());
    assert_eq!(
        judge(&env, &round.id, &cid(4), Verdict::Find)
            .unwrap()
            .judged,
        0
    );
}

#[tokio::test]
async fn a_summary_without_finds_has_no_playlist() {
    let (env, _) = FakeEnv::new(30);
    let round = started(&env, 10).await;
    judge(&env, &round.id, &cid(0), Verdict::Skip).unwrap();
    let s = end(&env, &round.id).unwrap();
    assert!(s.finds.is_empty());
    assert!(s.playlist_id.is_none());
    assert_eq!(end(&env, "gone").unwrap_err().kind, ErrorKind::NotFound);
}

#[tokio::test]
async fn closing_puts_the_old_music_back_and_is_idempotent() {
    let (env, stage) = FakeEnv::new(30);
    let round = started(&env, 10).await;
    play(&env, &round.id, &cid(0)).await.unwrap();
    close(&env).unwrap();
    assert_eq!(
        stage.calls().last().map(String::as_str),
        Some("end Restore")
    );
    assert!(!env.discover.is_active());
    close(&env).unwrap();
    assert_eq!(
        stage
            .calls()
            .iter()
            .filter(|c| c.starts_with("end"))
            .count(),
        1,
        "once"
    );
}

#[tokio::test]
async fn playing_the_finds_drops_the_old_queue_and_a_later_close_does_nothing() {
    let (env, stage) = FakeEnv::new(30);
    let round = started(&env, 10).await;
    judge(&env, &round.id, &cid(0), Verdict::Find).unwrap();
    judge(&env, &round.id, &cid(1), Verdict::Skip).unwrap();
    judge(&env, &round.id, &cid(2), Verdict::Find).unwrap();
    play_finds(&env, &round.id).unwrap();
    let calls = stage.calls();
    assert_eq!(calls[calls.len() - 2], "end Drop");
    assert!(calls[calls.len() - 1].starts_with(&format!("play {},{}", cid(0), cid(2))));
    assert!(!env.discover.is_active());
    let before = stage.calls().len();
    close(&env).unwrap();
    assert_eq!(
        stage.calls().len(),
        before,
        "close after «listen all» restores nothing"
    );
}

#[tokio::test]
async fn playing_the_finds_of_a_round_without_any_is_refused() {
    let (env, stage) = FakeEnv::new(30);
    let round = started(&env, 10).await;
    judge(&env, &round.id, &cid(0), Verdict::Skip).unwrap();
    assert_eq!(
        play_finds(&env, &round.id).unwrap_err().kind,
        ErrorKind::Invalid
    );
    assert_eq!(
        mix_finds(&env, &round.id).await.unwrap_err().kind,
        ErrorKind::Invalid
    );
    assert!(
        stage.calls().iter().all(|c| !c.starts_with("end")),
        "the game is still on"
    );
    assert!(env.discover.is_active());
}

#[tokio::test]
async fn a_mix_from_the_finds_seeds_every_find_in_swipe_order() {
    let (env, _) = FakeEnv::new(30);
    let round = started(&env, 10).await;
    judge(&env, &round.id, &cid(0), Verdict::Skip).unwrap();
    judge(&env, &round.id, &cid(1), Verdict::Find).unwrap();
    judge(&env, &round.id, &cid(2), Verdict::Find).unwrap();
    mix_finds(&env, &round.id).await.unwrap();
    assert_eq!(*env.mixes.lock().unwrap(), [vec![cid(1), cid(2)]]);
    assert!(!env.discover.is_active());
}

// ---- Player events: who hears the fragments ----

fn real_music(id: &str) -> PlaybackState {
    PlaybackState {
        track_id: Some(tid(id)),
        status: Status::Playing,
        ..PlaybackState::default()
    }
}

#[tokio::test]
async fn nothing_outside_hears_a_fragment_and_the_music_before_it_is_told_to_pause_once() {
    let (env, _) = FakeEnv::new(30);
    // Before the game everything passes, and the last state is kept.
    assert_eq!(
        on_player_event(&env, &PlayerEvent::State(real_music("song"))),
        Flow::Pass
    );
    let round = started(&env, 10).await;
    play(&env, &round.id, &cid(0)).await.unwrap();

    // The player announces the fragment: the track first, then states.
    let first = on_player_event(&env, &changed(&env, &cid(0)));
    let Flow::Pause(paused) = first else {
        panic!("expected the pause of the old music, got {first:?}")
    };
    assert_eq!(paused.track_id, Some(tid("song")));
    assert_eq!(paused.status, Status::Paused);
    for s in [Status::Loading, Status::Playing, Status::Paused] {
        assert_eq!(
            on_player_event(&env, &state(&cid(0), s)),
            Flow::Mute,
            "{s:?}"
        );
    }
    assert_eq!(
        on_player_event(
            &env,
            &PlayerEvent::PreviewEnded {
                track_id: cid(0),
                generation: 1
            }
        ),
        Flow::Mute
    );
    // The next card's states too, and the late ones of the old card.
    judge(&env, &round.id, &cid(0), Verdict::Skip).unwrap();
    assert_eq!(on_player_event(&env, &changed(&env, &cid(1))), Flow::Mute);
    assert_eq!(
        on_player_event(&env, &state(&cid(0), Status::Paused)),
        Flow::Mute
    );
    assert!(env.discover.is_active());
}

#[tokio::test]
async fn the_events_of_the_restored_music_pass_again_after_leaving() {
    let (env, _) = FakeEnv::new(30);
    let round = started(&env, 10).await;
    play(&env, &round.id, &cid(0)).await.unwrap();
    on_player_event(&env, &changed(&env, &cid(0)));
    close(&env).unwrap();
    assert_eq!(
        on_player_event(&env, &state(&tid("song"), Status::Paused)),
        Flow::Pass
    );
}

#[tokio::test]
async fn something_else_starting_ends_the_round_and_tells_the_interface() {
    let (env, _) = FakeEnv::new(30);
    let round = started(&env, 10).await;
    play(&env, &round.id, &cid(0)).await.unwrap();
    on_player_event(&env, &changed(&env, &cid(0)));
    // The owner starts an album: the player drops the preview itself and announces the track.
    env.db
        .write(|t| {
            store_tracks(
                t,
                &[PeerTrack {
                    id: tid("album"),
                    title: "Album song".into(),
                    artists: vec![],
                    album: None,
                    duration_ms: 1,
                }],
            )
        })
        .unwrap();
    let flow = on_player_event(&env, &changed(&env, &tid("album")));
    assert_eq!(
        flow,
        Flow::Pass,
        "this is real music: Last.fm and the rest hear it"
    );
    assert_eq!(env.events().last(), Some(&Ev::Ended(round.id.clone())));
    assert!(!env.discover.is_active());
    // A late end of the old fragment is not a thing any more.
    assert_eq!(
        on_player_event(&env, &state(&tid("album"), Status::Playing)),
        Flow::Pass
    );
    close(&env).unwrap();
}

// ---- The real player (test engine, streams that never answer) ----

struct Silent;

impl StreamProvider for Silent {
    fn open(&self, _id: &TrackId, _done: Opened) {}
    fn prefetch(&self, _current: Option<&TrackId>, _upcoming: &[TrackId]) {}
}

#[tokio::test]
async fn leaving_the_game_gives_the_previous_queue_back_paused() {
    let dir = tempfile::tempdir().unwrap();
    let db = Db::open(&dir.path().join("t.db")).unwrap();
    let rows: Vec<PeerTrack> = (0..3)
        .map(|i| PeerTrack {
            id: tid(&format!("q{i}")),
            title: format!("Queued {i}"),
            artists: vec![],
            album: None,
            duration_ms: 200_000,
        })
        .collect();
    db.write(move |t| store_tracks(t, &rows)).unwrap();
    let lib_db = db.clone();

    // The player's events reach the game's filter, as `events.rs` does.
    let env_slot: Arc<OnceLock<Arc<FakeEnv>>> = Arc::default();
    let flows: Arc<Mutex<Vec<Flow>>> = Arc::default();
    let sink: mixtape_player::EventSink = {
        let (slot, flows) = (env_slot.clone(), flows.clone());
        Arc::new(move |ev| {
            if let Some(env) = slot.get() {
                let flow = on_player_event(env, &ev);
                if matches!(ev, PlayerEvent::State(_) | PlayerEvent::TrackChanged { .. }) {
                    flows.lock().unwrap().push(flow);
                }
            }
        })
    };
    let player = Player::start(db, dir.path().to_path_buf(), sink, Some(Arc::new(Silent))).unwrap();
    let env = FakeEnv::with_db(player.clone(), pool_of(30), dir, lib_db);
    env_slot.set(env.clone()).ok().unwrap();

    player.play_tracks(vec![tid("q0"), tid("q1"), tid("q2")], 1, QueueContext::None);
    assert_eq!(player.current_track().unwrap().id, tid("q1"));
    flows.lock().unwrap().clear();

    let round = started(&env, 10).await;
    play(&env, &round.id, &cid(0)).await.unwrap();
    assert!(player.is_previewing());
    assert!(
        flows.lock().unwrap().iter().all(|f| *f != Flow::Pass),
        "while the fragment plays nothing reaches Last.fm, Discord, SMTC or carry: {:?}",
        flows.lock().unwrap()
    );
    assert!(
        matches!(flows.lock().unwrap()[0], Flow::Pause(_)),
        "the old music is told to pause first"
    );
    assert_eq!(player.state().track_id, Some(cid(0)));

    close(&env).unwrap();
    assert!(!player.is_previewing());
    assert_eq!(
        player.queued_ids(),
        [tid("q0"), tid("q1"), tid("q2")],
        "the queue is back"
    );
    assert_eq!(player.current_track().unwrap().id, tid("q1"));
    assert_eq!(
        player.state().status,
        mixtape_player::Status::Paused,
        "and paused"
    );
}

#[test]
fn a_broadcast_has_no_length_for_the_game_and_is_marked() {
    use mixtape_yt::resolver::Container;
    let dir = tempfile::tempdir().unwrap();
    let db = Db::open(&dir.path().join("t.db")).unwrap();
    let id = tid("radio000001");
    let marked = || db.read(|c| live::is_live(c, &id)).unwrap();
    let stream = |container, duration_ms| ResolvedStream {
        url: "u".into(),
        itag: 234,
        container,
        size: None,
        duration_ms,
        expires_at: u64::MAX,
    };
    assert!(card_length(&db, &id, &stream(Container::Hls, 0)).is_err());
    assert!(marked());
    assert_eq!(card_length(&db, &id, &stream(Container::Webm, 180_000)), Ok(180_000));
    assert!(!marked(), "a file answer clears the mark");
}
