//! Tests of the PC's continue-on-device logic with a fake player and no window, sound or network.

use super::*;
use mixtape_core::{ArtistRef, TrackId};
use mixtape_library::peer_store::{Pairing, save_pairing, set_peer_rev};
use mixtape_player::{Origin, Queue, QueueContext, QueueParts};
use mixtape_sync::peer::Status;
use mixtape_sync::peer::carry::{CarryItem, DEFAULT_VOLUME};
use std::sync::atomic::{AtomicBool, Ordering};

const A: &str = "aaaaaaaaaaa";
const B: &str = "bbbbbbbbbbb";
const C: &str = "ccccccccccc";

fn tid(s: &str) -> TrackId {
    TrackId::from(s)
}

fn queue(ids: &[&str], current: Option<usize>) -> Queue {
    Queue::from_parts(QueueParts {
        items: ids.iter().map(|i| (tid(i), Origin::User)).collect(),
        current,
        repeat: Repeat::Off,
        shuffle: false,
        original_order: None,
        context: QueueContext::None,
    })
    .unwrap()
}

fn snapshot(ids: &[&str], current: Option<usize>, position_ms: u64, volume: f32) -> Snapshot {
    Snapshot {
        queue: queue(ids, current),
        position_ms,
        volume,
        mix: None,
    }
}

fn peer_track(id: &str) -> PeerTrack {
    PeerTrack {
        id: tid(id),
        title: format!("title {id}"),
        artists: vec![ArtistRef {
            id: None,
            name: "Artist".into(),
        }],
        album: None,
        duration_ms: 200_000,
    }
}

fn play_state(ids: &[&str], current: Option<usize>, position_ms: u64, stamp: u64) -> PlayState {
    PlayState {
        stamp,
        status: Status::Paused,
        played_ago_ms: 1_000,
        items: ids
            .iter()
            .map(|i| CarryItem {
                track: peer_track(i),
                origin: Origin::User,
            })
            .collect(),
        current,
        position_ms,
        ..PlayState::default()
    }
}

struct Fake {
    snapshot: Snapshot,
    playing: bool,
    ago: Option<Duration>,
    calls: Vec<&'static str>,
    sleep_cancelled: bool,
    restored: Option<(Snapshot, bool)>,
    previewing: bool,
}

struct FakeDeck(Mutex<Fake>);

impl FakeDeck {
    fn new(snapshot: Snapshot, playing: bool) -> Arc<Self> {
        Arc::new(Self(Mutex::new(Fake {
            snapshot,
            playing,
            ago: None,
            calls: Vec::new(),
            sleep_cancelled: false,
            restored: None,
            previewing: false,
        })))
    }
    fn fake(&self) -> MutexGuard<'_, Fake> {
        self.0.lock().unwrap()
    }
    fn calls(&self) -> Vec<&'static str> {
        self.fake().calls.clone()
    }
}

impl Deck for FakeDeck {
    fn carry_status(&self) -> (Snapshot, bool, Option<Duration>) {
        let f = self.fake();
        (f.snapshot.clone(), f.playing, f.ago)
    }
    fn volume(&self) -> f32 {
        self.fake().snapshot.volume
    }
    fn pause(&self) {
        let mut f = self.fake();
        f.calls.push("pause");
        f.playing = false;
    }
    fn play(&self) {
        let mut f = self.fake();
        f.calls.push("play");
        f.playing = true;
    }
    fn restore(&self, snapshot: Snapshot, play: bool) {
        let mut f = self.fake();
        f.calls.push("restore");
        f.restored = Some((snapshot.clone(), play));
        f.snapshot = snapshot;
        f.playing = play;
    }
    fn cancel_sleep(&self) {
        self.fake().sleep_cancelled = true;
    }
    fn previewing(&self) -> bool {
        self.fake().previewing
    }
}

#[derive(Debug, Clone, PartialEq)]
enum Ev {
    Status(CarryStatus),
    Hint(Option<CarryHint>),
    Result(CarryResult),
}

struct FakeEnv {
    _dir: tempfile::TempDir,
    db: Db,
    carry: CarryState,
    deck: Arc<FakeDeck>,
    running: AtomicBool,
    events: Mutex<Vec<Ev>>,
}

impl FakeEnv {
    fn new(deck: Arc<FakeDeck>) -> Arc<Self> {
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open(&dir.path().join("t.db")).unwrap();
        Arc::new(Self {
            _dir: dir,
            db,
            carry: CarryState::default(),
            deck,
            running: AtomicBool::new(true),
            events: Mutex::new(Vec::new()),
        })
    }

    /// A paired phone with a live link; the receiver is what the phone's end would see.
    fn linked(self: &Arc<Self>) -> mpsc::Receiver<Out> {
        self.pair("Phone");
        let (tx, rx) = mpsc::channel(OUTBOX);
        install(&**self, tx, None);
        rx
    }

    fn pair(&self, name: &str) {
        let name = name.to_owned();
        self.db
            .write(|t| {
                save_pairing(
                    t,
                    &Pairing {
                        peer_device: "phone-1".into(),
                        peer_name: name,
                        key: [7; 32],
                        addresses: vec![],
                        last_address: None,
                        paired_at: 1,
                        last_exchange: None,
                    },
                )
            })
            .unwrap();
    }

    fn events(&self) -> Vec<Ev> {
        self.events.lock().unwrap().clone()
    }

    fn results(&self) -> Vec<CarryResult> {
        self.events()
            .into_iter()
            .filter_map(|e| if let Ev::Result(r) = e { Some(r) } else { None })
            .collect()
    }

    fn hints(&self) -> Vec<Option<CarryHint>> {
        self.events()
            .into_iter()
            .filter_map(|e| if let Ev::Hint(h) = e { Some(h) } else { None })
            .collect()
    }
}

impl Env for FakeEnv {
    fn carry(&self) -> &CarryState {
        &self.carry
    }
    fn db(&self) -> &Db {
        &self.db
    }
    fn deck(&self, start: bool) -> CmdResult<Option<Arc<dyn Deck>>> {
        if start {
            self.running.store(true, Ordering::SeqCst);
        }
        Ok(self
            .running
            .load(Ordering::SeqCst)
            .then(|| self.deck.clone() as Arc<dyn Deck>))
    }
    fn emit_status(&self, s: &CarryStatus) {
        self.events.lock().unwrap().push(Ev::Status(s.clone()));
    }
    fn emit_hint(&self, h: Option<&CarryHint>) {
        self.events.lock().unwrap().push(Ev::Hint(h.cloned()));
    }
    fn emit_result(&self, r: &CarryResult) {
        self.events.lock().unwrap().push(Ev::Result(r.clone()));
    }
}

fn playing_env() -> Arc<FakeEnv> {
    FakeEnv::new(FakeDeck::new(
        snapshot(&[A, B, C], Some(1), 90_500, 0.35),
        true,
    ))
}

/// Answers the next transfer with `answer` (nothing: drops the reply) and hands back the state
/// it carried.
fn answer(
    mut rx: mpsc::Receiver<Out>,
    answer: Option<Result<(), TransferFailure>>,
) -> tokio::task::JoinHandle<PlayState> {
    tokio::spawn(async move {
        let Some(Out::Transfer { state, reply }) = rx.recv().await else {
            panic!("no transfer")
        };
        if let Some(a) = answer {
            let _ = reply.send(a);
        }
        state
    })
}

fn rejected(r: CmdResult<CarryResult>) -> AppError {
    let e = r.expect_err("must be rejected");
    assert_eq!(e.kind, ErrorKind::Invalid);
    e
}

// ---- sending ----

#[tokio::test]
async fn send_pauses_and_stays_paused_on_ok() {
    let env = playing_env();
    let sent = answer(env.linked(), Some(Ok(())));

    let r = send(&env).await.unwrap();

    assert_eq!(
        r,
        CarryResult {
            ok: true,
            reason: None
        }
    );
    assert_eq!(env.deck.calls(), ["pause"]);
    assert!(!env.deck.fake().playing);
    assert!(
        env.deck.fake().sleep_cancelled,
        "the sleep timer stays behind"
    );
    let state = sent.await.unwrap();
    assert_eq!(
        (state.current, state.position_ms, state.items.len()),
        (Some(1), 90_500, 3)
    );
    assert_eq!(
        state.status,
        Status::Paused,
        "it was paused before it was sent"
    );
    assert_eq!(env.results(), [r]);
    let status = status_now(&*env);
    assert!(!status.sending && status.reachable);
}

#[tokio::test]
async fn send_resumes_on_refusal_when_it_was_playing() {
    let env = playing_env();
    let sent = answer(
        env.linked(),
        Some(Err(TransferFailure::Refused(Refuse::Nothing))),
    );

    let r = send(&env).await.unwrap();

    sent.await.unwrap();
    assert_eq!(r, CarryResult::err(CarryReason::Nothing));
    assert_eq!(env.deck.calls(), ["pause", "play"]);
    assert!(!env.deck.fake().sleep_cancelled);
    assert!(!status_now(&*env).sending);
}

#[tokio::test]
async fn send_failures_map_to_reasons() {
    for (failure, reason) in [
        (TransferFailure::Refused(Refuse::Busy), CarryReason::Busy),
        (
            TransferFailure::Refused(Refuse::Invalid),
            CarryReason::Invalid,
        ),
        (
            TransferFailure::Refused(Refuse::Failed("нет".into())),
            CarryReason::Failed("нет".into()),
        ),
        (TransferFailure::Timeout, CarryReason::Timeout),
        (TransferFailure::Closed, CarryReason::Unreachable),
    ] {
        let env = playing_env();
        let sent = answer(env.linked(), Some(Err(failure)));
        assert_eq!(send(&env).await.unwrap(), CarryResult::err(reason));
        sent.await.unwrap();
        assert_eq!(env.deck.calls(), ["pause", "play"]);
    }
}

#[tokio::test]
async fn send_resumes_on_timeout_only_if_it_was_playing() {
    let env = FakeEnv::new(FakeDeck::new(snapshot(&[A, B], Some(0), 5_000, 0.5), false));
    let sent = answer(env.linked(), Some(Err(TransferFailure::Timeout)));

    let r = send(&env).await.unwrap();

    sent.await.unwrap();
    assert_eq!(r, CarryResult::err(CarryReason::Timeout));
    assert!(
        !env.deck.calls().contains(&"play"),
        "a paused PC stays paused"
    );
    assert!(!env.deck.fake().playing);
}

#[tokio::test]
async fn send_with_a_dropped_answer_counts_as_unreachable() {
    let env = playing_env();
    let sent = answer(env.linked(), None);
    let r = send(&env).await.unwrap();
    sent.await.unwrap();
    assert_eq!(r, CarryResult::err(CarryReason::Unreachable));
    assert_eq!(env.deck.calls(), ["pause", "play"]);
}

#[tokio::test]
async fn send_is_rejected_before_anything_when_it_cannot_go() {
    // Not paired.
    let env = playing_env();
    rejected(send(&env).await);

    // Paired, no live link.
    let env = playing_env();
    env.pair("Phone");
    rejected(send(&env).await);
    assert!(env.deck.calls().is_empty());

    // Phone too old (even with a link in the slot).
    let env = playing_env();
    let mut rx = env.linked();
    env.db.write(|t| set_peer_rev(t, 1)).unwrap();
    assert!(status_now(&*env).peer_outdated);
    rejected(send(&env).await);
    assert!(rx.try_recv().is_err());
    assert!(env.deck.calls().is_empty());

    // Empty queue.
    let env = FakeEnv::new(FakeDeck::new(snapshot(&[], None, 0, 0.5), false));
    let mut rx = env.linked();
    rejected(send(&env).await);
    assert!(rx.try_recv().is_err());
    assert!(env.deck.calls().is_empty());

    // A transfer already in flight.
    let env = playing_env();
    let mut rx = env.linked();
    env.carry.lock().sending = true;
    rejected(send(&env).await);
    assert!(rx.try_recv().is_err());
    assert!(env.deck.calls().is_empty(), "nothing was paused");
    assert!(
        env.results().is_empty(),
        "a rejection is an error, not a result"
    );
}

#[tokio::test]
async fn send_is_refused_while_a_fragment_of_the_game_plays() {
    // Paired and linked: everything else would let it go.
    let env = playing_env();
    let mut rx = env.linked();
    env.deck.fake().previewing = true;
    let e = rejected(send(&env).await);
    assert!(!e.message.is_empty(), "the owner is told why");
    assert!(rx.try_recv().is_err(), "nothing was sent to the phone");
    assert!(env.deck.calls().is_empty(), "the player was not paused");
    assert!(env.results().is_empty());

    // The tray's action tells it as a failed transfer instead.
    tray_continue(&env).await;
    let results = env.results();
    assert_eq!(results.len(), 1);
    assert!(!results[0].ok);
    assert!(matches!(results[0].reason, Some(CarryReason::Failed(_))));

    // Back to normal once the game is over.
    env.deck.fake().previewing = false;
    let sent = answer(env.linked(), Some(Ok(())));
    assert!(send(&env).await.unwrap().ok);
    sent.await.unwrap();
}

#[tokio::test]
async fn a_phone_on_revision_two_is_not_outdated() {
    let env = playing_env();
    let rx = env.linked();
    env.db.write(|t| set_peer_rev(t, 2)).unwrap();
    assert!(!status_now(&*env).peer_outdated);
    let sent = answer(rx, Some(Ok(())));
    assert!(send(&env).await.unwrap().ok);
    sent.await.unwrap();
}

#[tokio::test]
async fn a_second_send_while_the_first_waits_is_rejected() {
    let env = playing_env();
    let mut rx = env.linked();
    let first = {
        let env = env.clone();
        tokio::spawn(async move { send(&env).await })
    };
    let Some(Out::Transfer { reply, .. }) = rx.recv().await else {
        panic!()
    };
    assert!(status_now(&*env).sending);
    rejected(send(&env).await);
    reply.send(Ok(())).unwrap();
    assert!(first.await.unwrap().unwrap().ok);
}

#[tokio::test]
async fn the_tray_action_sends_and_tells_a_rejection_as_a_result() {
    let env = playing_env();
    let sent = answer(env.linked(), Some(Ok(())));
    tray_continue(&env).await;
    sent.await.unwrap();
    assert_eq!(env.results(), [CarryResult::ok()]);

    // Paired, no link: unreachable.
    let env = playing_env();
    env.pair("Phone");
    tray_continue(&env).await;
    assert_eq!(env.results(), [CarryResult::err(CarryReason::Unreachable)]);

    // Not paired: the reason in words.
    let env = playing_env();
    tray_continue(&env).await;
    assert!(
        matches!(&env.results()[..], [CarryResult { ok: false, reason: Some(CarryReason::Failed(t)) }] if !t.is_empty())
    );
}

// ---- receiving ----

fn stored(env: &FakeEnv, id: &str) -> Option<mixtape_core::Track> {
    env.db.read(|c| repo::track(c, &tid(id))).unwrap()
}

#[test]
fn take_over_restores_the_queue_keeps_the_volume_and_stubs_unknown_tracks() {
    let env = FakeEnv::new(FakeDeck::new(snapshot(&[C], Some(0), 0, 0.35), false));
    assert!(stored(&env, A).is_none());

    take_over(&*env, play_state(&[A, B, C], Some(1), 90_500, 9)).unwrap();

    let f = env.deck.fake();
    let (snap, play) = f.restored.as_ref().unwrap();
    assert!(*play, "it starts playing");
    assert_eq!(
        snap.volume, 0.35,
        "the user's own volume, not the default {DEFAULT_VOLUME}"
    );
    assert_eq!(snap.position_ms, 90_500);
    let parts = snap.queue.to_parts();
    assert_eq!(
        parts
            .items
            .iter()
            .map(|(i, _)| i.as_str())
            .collect::<Vec<_>>(),
        [A, B, C]
    );
    assert_eq!(parts.current, Some(1));
    drop(f);
    for id in [A, B, C] {
        let t = stored(&env, id).unwrap_or_else(|| panic!("{id} stored"));
        assert_eq!(t.title, format!("title {id}"));
    }
}

#[test]
fn take_over_leaves_a_known_track_as_it_is() {
    let env = playing_env();
    env.db
        .write(|t| {
            peer_store::store_tracks(
                t,
                &[PeerTrack {
                    title: "mine".into(),
                    ..peer_track(A)
                }],
            )
        })
        .unwrap();
    take_over(&*env, play_state(&[A], Some(0), 0, 1)).unwrap();
    assert_eq!(stored(&env, A).unwrap().title, "mine");
}

#[test]
fn take_over_drops_what_it_cannot_play_and_moves_to_the_next() {
    let env = playing_env();
    // A local file this PC has, and one it hasn't.
    env.db
        .write(|t| {
            peer_store::store_tracks(t, &[peer_track("local-1")])?;
            t.execute(
                "UPDATE tracks SET state = 'downloaded' WHERE id = 'local-1'",
                [],
            )?;
            Ok(())
        })
        .unwrap();

    take_over(
        &*env,
        play_state(&["local-2", "local-1", A], Some(0), 40_000, 3),
    )
    .unwrap();

    let f = env.deck.fake();
    let (snap, _) = f.restored.as_ref().unwrap();
    let parts = snap.queue.to_parts();
    assert_eq!(
        parts
            .items
            .iter()
            .map(|(i, _)| i.as_str())
            .collect::<Vec<_>>(),
        ["local-1", A]
    );
    assert_eq!(parts.current, Some(0), "the next playable one");
    assert_eq!(snap.position_ms, 0, "from its start");
    drop(f);
    assert!(
        stored(&env, "local-2").is_none(),
        "nothing stored for what is dropped"
    );
}

#[test]
fn take_over_refuses_when_nothing_is_playable_and_leaves_the_player_alone() {
    let env = playing_env();
    let before = env.deck.fake().snapshot.clone();
    assert_eq!(
        take_over(&*env, play_state(&["local-9"], Some(0), 0, 1)),
        Err(Refuse::Nothing)
    );
    assert!(env.deck.calls().is_empty());
    assert_eq!(env.deck.fake().snapshot, before);
    // No current item is the same.
    assert_eq!(
        take_over(&*env, play_state(&[A], None, 0, 1)),
        Err(Refuse::Nothing)
    );
    assert!(env.deck.calls().is_empty());
}

#[test]
fn take_over_refuses_while_a_transfer_of_its_own_is_in_flight() {
    let env = playing_env();
    env.carry.lock().sending = true;
    assert_eq!(
        take_over(&*env, play_state(&[A], Some(0), 0, 1)),
        Err(Refuse::Busy)
    );
    assert!(env.deck.calls().is_empty());
}

#[test]
fn take_over_refuses_an_invalid_state() {
    let env = playing_env();
    assert_eq!(
        take_over(&*env, play_state(&[A], Some(5), 0, 1)),
        Err(Refuse::Invalid)
    );
    assert!(env.deck.calls().is_empty());
}

#[test]
fn take_over_starts_a_parked_engine_and_hides_a_shown_hint() {
    let env = playing_env();
    env.running.store(false, Ordering::SeqCst);
    env.carry.lock().hint_shown = Some(4);
    take_over(&*env, play_state(&[A], Some(0), 0, 1)).unwrap();
    assert!(env.running.load(Ordering::SeqCst));
    assert_eq!(env.hints(), [None]);
}

// ---- this PC's state, pushes and the link slot ----

#[test]
fn the_state_carries_the_queue_and_a_stable_stamp() {
    let env = playing_env();
    let s = watching_state(&*env).unwrap();
    assert_eq!(s.status, Status::Playing);
    assert_eq!((s.current, s.position_ms), (Some(1), 90_500));
    assert_eq!(
        s.items
            .iter()
            .map(|i| i.track.id.as_str())
            .collect::<Vec<_>>(),
        [A, B, C]
    );
    assert!(s.stamp > 0 && s.stamp <= STAMP_MASK);
    assert_eq!(
        watching_state(&*env).unwrap().stamp,
        s.stamp,
        "asking again is no change"
    );
    assert_eq!(build_state(&*env, false, true).unwrap().stamp, s.stamp + 1);
    env.running.store(false, Ordering::SeqCst);
    assert!(
        watching_state(&*env).is_none(),
        "a parked engine has nothing to say"
    );
}

#[tokio::test]
async fn a_push_sends_the_newest_state_down_the_link() {
    let env = playing_env();
    let mut rx = env.linked();
    push_now(&env).await;
    let Some(Out::State(s)) = rx.recv().await else {
        panic!("no state")
    };
    assert_eq!(s.current, Some(1));
    // Without a link it is a no-op.
    push_now(&playing_env()).await;
}

#[test]
fn a_second_live_link_replaces_the_first() {
    let env = playing_env();
    env.pair("Phone");
    let (tx1, mut rx1) = mpsc::channel(OUTBOX);
    let (tx2, mut rx2) = mpsc::channel(OUTBOX);
    let t1 = install(&*env, tx1, Some(play_state(&[A], Some(0), 0, 1)));
    assert!(env.carry.is_current(t1));
    let t2 = install(&*env, tx2, None);

    assert_ne!(t1, t2);
    assert!(!env.carry.is_current(t1) && env.carry.is_current(t2));
    // The first link's outbox is closed (its drive ends) after what was queued.
    assert!(matches!(rx1.try_recv(), Ok(Out::State(_))));
    assert!(matches!(
        rx1.try_recv(),
        Err(mpsc::error::TryRecvError::Disconnected)
    ));
    assert!(matches!(
        rx2.try_recv(),
        Err(mpsc::error::TryRecvError::Empty)
    ));

    // The old link closing late doesn't overwrite what the new one remembered.
    let old = PcHost {
        env: env.clone(),
        ticket: t1,
    };
    let new = PcHost {
        env: env.clone(),
        ticket: t2,
    };
    let r = |stamp| Remembered::new(play_state(&[B], Some(0), 0, stamp), now_ms());
    new.heard(&r(2), true);
    old.heard(&r(1), false);
    assert_eq!(carry::remembered(&env.db).unwrap().unwrap().state.stamp, 2);
}

#[test]
fn unpairing_clears_the_link_the_remembered_state_and_the_hint() {
    let env = playing_env();
    let _rx = env.linked();
    let ticket = env.carry.lock().ticket;
    let host = PcHost {
        env: env.clone(),
        ticket,
    };
    host.heard(
        &Remembered::new(play_state(&[A], Some(0), 0, 5), now_ms()),
        true,
    );
    assert!(carry::remembered(&env.db).unwrap().is_some());
    env.carry.lock().hint_shown = Some(5);
    settings::set(&env.db, DISMISSED_KEY, &Some(4u64)).unwrap();

    env.db.write(|t| peer_store::remove_pairing(t)).unwrap();
    on_unpaired(&*env);

    assert!(carry::remembered(&env.db).unwrap().is_none());
    assert_eq!(dismissed(&*env), None);
    assert!(env.carry.lock().link.get().is_none());
    assert_eq!(env.carry.lock().hint_shown, None);
    assert!(hint_ask(&*env).is_none());
    let last = env
        .events()
        .into_iter()
        .filter_map(|e| if let Ev::Status(s) = e { Some(s) } else { None })
        .next_back()
        .unwrap();
    assert_eq!(
        (last.paired, last.reachable, last.sending),
        (false, false, false)
    );
    assert_eq!(env.hints().first(), Some(&None));
}

#[test]
fn status_events_are_sent_only_on_a_change() {
    let env = playing_env();
    env.pair("Phone");
    emit_status(&*env);
    emit_status(&*env);
    assert_eq!(env.events().len(), 1);
    let _rx = env.linked();
    emit_status(&*env);
    assert_eq!(env.events().len(), 2);
}

// ---- the hint ----

/// The phone was heard paused a moment ago and its link is gone.
fn hear_paused_phone(env: &Arc<FakeEnv>, stamp: u64) {
    env.pair("Phone");
    let (tx, _rx) = mpsc::channel(1);
    let ticket = install(&**env, tx, None);
    PcHost {
        env: env.clone(),
        ticket,
    }
    .heard(
        &Remembered::new(play_state(&[A, B], Some(1), 61_000, stamp), now_ms()),
        false,
    );
    let mut i = env.carry.lock();
    i.link.clear();
    i.ticket = 0;
}

fn idle_env() -> Arc<FakeEnv> {
    FakeEnv::new(FakeDeck::new(snapshot(&[C], Some(0), 0, 0.35), false))
}

#[test]
fn a_hint_shows_the_phones_track_and_accepting_it_restores_the_queue() {
    let env = idle_env();
    hear_paused_phone(&env, 77);

    let hint = hint_ask(&*env).expect("the phone played a moment ago");
    assert_eq!(
        (hint.stamp, hint.peer_name.as_str(), hint.title.as_str()),
        (77, "Phone", "title bbbbbbbbbbb")
    );
    assert_eq!(hint.position_ms, 61_000);
    assert_eq!(env.carry.lock().hint_shown, Some(77));

    hint_accept(&*env, 77).unwrap();

    let f = env.deck.fake();
    let (snap, play) = f.restored.as_ref().unwrap();
    assert!(*play);
    assert_eq!((snap.position_ms, snap.volume), (61_000, 0.35));
    assert_eq!(snap.queue.to_parts().current, Some(1));
    drop(f);
    assert_eq!(env.hints(), [None], "the hint is gone from the screen");
    assert_eq!(dismissed(&*env), Some(77));
}

#[test]
fn accepting_a_stale_stamp_fails_and_changes_nothing() {
    let env = idle_env();
    hear_paused_phone(&env, 77);
    assert_eq!(hint_accept(&*env, 5).unwrap_err().kind, ErrorKind::Invalid);
    assert!(env.deck.calls().is_empty());
}

#[test]
fn a_hint_is_not_offered_while_this_pc_plays() {
    let env = FakeEnv::new(FakeDeck::new(snapshot(&[C], Some(0), 0, 0.35), true));
    hear_paused_phone(&env, 77);
    assert!(hint_ask(&*env).is_none());
    assert!(hint_accept(&*env, 77).is_err());
}

#[test]
fn a_hint_is_not_offered_when_this_pc_played_after_the_phone() {
    let deck = FakeDeck::new(snapshot(&[C], Some(0), 0, 0.35), false);
    deck.fake().ago = Some(Duration::from_secs(1));
    let env = FakeEnv::new(deck);
    // The phone stopped 10 minutes ago; this PC stopped a second ago.
    env.pair("Phone");
    let mut s = play_state(&[A], Some(0), 0, 8);
    s.played_ago_ms = 0;
    let r = Remembered {
        heard_at: now_ms() - 600_000,
        ..Remembered::new(s, 0)
    };
    carry::remember(&env.db, &r).unwrap();
    assert!(hint_ask(&*env).is_none());
}

#[test]
fn dismissing_stores_the_stamp_and_survives_a_reload() {
    let env = idle_env();
    hear_paused_phone(&env, 77);
    assert!(hint_ask(&*env).is_some());

    hint_dismiss(&*env, 77).unwrap();
    assert!(hint_ask(&*env).is_none());
    assert_eq!(env.hints(), [None]);

    // A new session on the same database: the stamp is still dismissed.
    let again = Arc::new(FakeEnv {
        _dir: tempfile::tempdir().unwrap(),
        db: env.db.clone(),
        carry: CarryState::default(),
        deck: env.deck.clone(),
        running: AtomicBool::new(true),
        events: Mutex::new(Vec::new()),
    });
    assert!(hint_ask(&*again).is_none());
    // A newer state of the phone has a new stamp and shows again.
    carry::remember(
        &again.db,
        &Remembered::new(play_state(&[A], Some(0), 0, 78), now_ms()),
    )
    .unwrap();
    assert_eq!(hint_ask(&*again).map(|h| h.stamp), Some(78));
}

#[test]
fn the_hint_follows_the_phone_only_shortly_after_the_interface_asked() {
    let env = idle_env();
    env.pair("Phone");
    let (tx, _rx) = mpsc::channel(1);
    let ticket = install(&*env, tx, None);
    let host = PcHost {
        env: env.clone(),
        ticket,
    };
    let heard = Remembered::new(play_state(&[A], Some(0), 3_000, 12), now_ms());

    // Nobody asked: nothing is emitted.
    host.heard(&heard, true);
    assert!(env.hints().is_empty());

    // The interface asked and found nothing; the phone is heard a moment later.
    env.carry.lock().hint_asked = Some(Instant::now());
    host.heard(&heard, true);
    assert_eq!(env.hints().len(), 1);
    assert_eq!(env.hints()[0].as_ref().map(|h| h.stamp), Some(12));
    // The same hint again is not repeated.
    host.heard(&heard, true);
    assert_eq!(env.hints().len(), 1);

    // The phone plays now (link up): the hint goes.
    let mut playing = play_state(&[A], Some(0), 3_000, 13);
    playing.status = Status::Playing;
    host.heard(&Remembered::new(playing, now_ms()), true);
    assert_eq!(env.hints().last(), Some(&None));
}

// ---- player events ----

fn pb(playing: bool, position_ms: u64, timestamp_ms: u64, track: &str) -> PlaybackState {
    PlaybackState {
        track_id: Some(tid(track)),
        status: if playing {
            PlayStatus::Playing
        } else {
            PlayStatus::Paused
        },
        position_ms,
        timestamp_ms,
        ..PlaybackState::default()
    }
}

#[test]
fn only_real_changes_are_pushed() {
    let first = pb(true, 1_000, 10_000, A);
    assert!(Gate::changed(&None, &first));
    let g = Some(Gate::of(&first));
    // The 5 s drift correction: the position follows the clock.
    assert!(!Gate::changed(&g, &pb(true, 6_000, 15_000, A)));
    assert!(
        !Gate::changed(&g, &pb(true, 6_900, 15_000, A)),
        "a little drift is no seek"
    );
    // Pause, a new track, a seek forward or back.
    assert!(Gate::changed(&g, &pb(false, 2_000, 11_000, A)));
    assert!(Gate::changed(&g, &pb(true, 1_000, 11_000, B)));
    assert!(Gate::changed(&g, &pb(true, 60_000, 11_000, A)));
    assert!(Gate::changed(&g, &pb(true, 0, 40_000, A)));
    // A paused position that doesn't move is no change; one that jumps is a seek.
    let paused = Some(Gate::of(&pb(false, 5_000, 10_000, A)));
    assert!(!Gate::changed(&paused, &pb(false, 5_000, 20_000, A)));
    assert!(Gate::changed(&paused, &pb(false, 30_000, 20_000, A)));
    // Modes.
    let mut s = pb(true, 6_000, 15_000, A);
    s.shuffle = true;
    assert!(Gate::changed(&g, &s));
    s.shuffle = false;
    s.repeat = Repeat::All;
    assert!(Gate::changed(&g, &s));
}

#[test]
fn stamps_count_up_from_a_random_start_the_interface_can_hold() {
    let mut i = Inner::default();
    let a = i.current_stamp();
    assert!(a > 0 && a <= STAMP_MASK);
    assert_eq!(i.current_stamp(), a);
    assert_eq!(i.next_stamp(), a + 1);
    assert_eq!(i.next_stamp(), a + 2);
    i.stamp = STAMP_MASK;
    assert!(
        (1..=STAMP_MASK).contains(&i.next_stamp()),
        "stays below 2^52"
    );
}

// ---- shapes ----

#[test]
fn the_interface_shapes_are_camel_case() {
    let status = CarryStatus {
        paired: true,
        peer_name: None,
        reachable: false,
        peer_outdated: true,
        sending: false,
    };
    assert_eq!(
        serde_json::to_string(&status).unwrap(),
        r#"{"paired":true,"peerName":null,"reachable":false,"peerOutdated":true,"sending":false}"#
    );
    let hint = CarryHint {
        stamp: 3,
        peer_name: "P".into(),
        title: "T".into(),
        cover_key: None,
        position_ms: 9,
    };
    assert_eq!(
        serde_json::to_string(&hint).unwrap(),
        r#"{"stamp":3,"peerName":"P","title":"T","coverKey":null,"positionMs":9}"#
    );
    assert_eq!(
        serde_json::to_string(&CarryResult::ok()).unwrap(),
        r#"{"ok":true,"reason":null}"#
    );
    for (r, json) in [
        (CarryReason::Nothing, r#""nothing""#),
        (CarryReason::Busy, r#""busy""#),
        (CarryReason::Invalid, r#""invalid""#),
        (CarryReason::Timeout, r#""timeout""#),
        (CarryReason::Unreachable, r#""unreachable""#),
        (CarryReason::Failed("x".into()), r#"{"failed":"x"}"#),
    ] {
        assert_eq!(serde_json::to_string(&r).unwrap(), json);
    }
}

#[test]
fn the_window_of_ids_matches_the_state() {
    let ids: Vec<String> = (0..1500).map(|i| format!("t{i:05}")).collect();
    let refs: Vec<&str> = ids.iter().map(String::as_str).collect();
    let s = snapshot(&refs, Some(1000), 0, 0.5);
    let w = window_ids(&s);
    let state = carry::from_snapshot(&s, Status::Paused, None, &|_| None, 1);
    assert_eq!(w.len(), state.items.len());
    assert_eq!(w.first(), state.items.first().map(|i| &i.track.id));
}
