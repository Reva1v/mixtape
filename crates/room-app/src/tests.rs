//! Two players in one process, a real link between them on 127.0.0.1. No device, no internet:
//! tracks are remote and their streams never open, so an item only ever reaches «loading».

use super::check as room_check;
use super::*;
use actor::{Role, Stage};
use deck::Deck;
use mixtape_core::TrackId;
use mixtape_room::guest::Guest;
use mixtape_room::host::Host;
use mixtape_room::invite::Invite;
use mixtape_room::wire;
use mixtape_room_link as link;
use std::sync::Arc;
use mixtape_library::Db;
use mixtape_library::repo::{self, TrackMeta};
use mixtape_player::{Opened, Player, QueueContext, Status, StreamProvider};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Instant;

pub(crate) struct Never;

impl StreamProvider for Never {
    fn open(&self, _id: &TrackId, _done: Opened) {}
    fn prefetch(&self, _current: Option<&TrackId>, _upcoming: &[TrackId]) {}
}

#[derive(Default)]
pub(crate) struct Watch {
    pub(crate) views: Mutex<Vec<RoomView>>,
    toasts: Mutex<Vec<String>>,
    unknown: Mutex<Vec<TrackId>>,
    pub(crate) closed: AtomicBool,
    /// How far the clock jumped ahead.
    pub(crate) jumped: AtomicU64,
    /// Above 0, the clock stands at this time.
    pub(crate) frozen: AtomicU64,
    /// The room's thread stands still when it next looks at the clock.
    stalled: AtomicBool,
}

impl Stage for Watch {
    fn show(&self, view: RoomView) {
        self.views.lock().unwrap().push(view);
    }
    fn toast(&self, text: String) {
        self.toasts.lock().unwrap().push(text);
    }
    fn unknown(&self, tracks: Vec<TrackId>) {
        self.unknown.lock().unwrap().extend(tracks);
    }
    fn closed(&self) {
        self.closed.store(true, Ordering::SeqCst);
    }
    fn now_ms(&self) -> u64 {
        while self.stalled.load(Ordering::SeqCst) {
            std::thread::sleep(Duration::from_millis(10));
        }
        match self.frozen.load(Ordering::SeqCst) {
            0 => crate::monotonic_ms() + self.jumped.load(Ordering::SeqCst),
            at => at,
        }
    }
}

impl Watch {
    pub(crate) fn last(&self) -> RoomView {
        self.views.lock().unwrap().last().cloned().unwrap_or_default()
    }
}

pub(crate) struct Side {
    pub(crate) _dir: tempfile::TempDir,
    pub(crate) db: Db,
    pub(crate) player: Arc<Player>,
    pub(crate) stage: Arc<Watch>,
    pub(crate) inbox: Inbox,
}

pub(crate) fn id(n: usize) -> TrackId {
    TrackId::new(format!("track{n:06}"))
}

pub(crate) fn meta(n: usize) -> TrackMeta {
    TrackMeta {
        id: id(n),
        title: format!("Song {n}"),
        artists: vec![],
        album: None,
        track_no: None,
        duration_ms: 200_000,
        cover_key: None,
    }
}

pub(crate) fn side(tracks: std::ops::Range<usize>) -> (Side, std::sync::mpsc::Receiver<Ev>, Deck) {
    let dir = tempfile::tempdir().unwrap();
    let db = Db::open(&dir.path().join("t.db")).unwrap();
    let rows: Vec<TrackMeta> = tracks.map(meta).collect();
    db.write(move |t| rows.iter().try_for_each(|r| repo::upsert_track(t, r))).unwrap();
    let (inbox, rx) = Inbox::channel();
    let to_room = inbox.clone();
    let sink = Arc::new(move |ev| {
        if matches!(ev, mixtape_player::PlayerEvent::QueueChanged) {
            to_room.send(Ev::QueueChanged);
        }
    });
    let player = Player::start(db.clone(), dir.path().to_path_buf(), sink, Some(Arc::new(Never))).unwrap();
    let deck = Deck::new(player.clone(), db.clone(), Default::default());
    (Side { _dir: dir, db, player, stage: Arc::default(), inbox }, rx, deck)
}

pub(crate) async fn until(what: &str, f: impl Fn() -> bool) {
    let start = Instant::now();
    while !f() {
        assert!(start.elapsed() < Duration::from_secs(15), "never: {what}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

struct Pair {
    host: Side,
    guest: Side,
    /// Cuts the guest's network when dropped.
    address: net::Address,
}

/// The host plays tracks 0..5 from the second; the guest has 100..103 and waits to be let in.
async fn pair() -> Pair {
    pair_over(true).await
}

async fn pair_over(one_machine: bool) -> Pair {
    let local = || link::Options { local: one_machine.then(|| ([127, 0, 0, 1], 0).into()), ..Default::default() };
    let (host, rx, deck) = side(0..5);
    host.player.play_tracks((0..5).map(id).collect(), 1, QueueContext::Library);
    let ep = link::Host::open(&local()).await.unwrap();
    let address = net::Address { key: ep.key(), relay: ep.relay(), local: ep.local_addr().filter(|_| one_machine) };
    let secret = [9; 16];
    let (over, stop) = tokio::sync::watch::channel(false);
    tokio::spawn(net::serve(ep, host.inbox.clone(), stop));
    let (stage, inbox) = (host.stage.clone(), host.inbox.clone());
    let mut room = Host::new("Ivan".into(), secret);
    room.set_ask_first(0, true);
    let role = Role::Host { room: Box::new(room), invite: "code".into() };
    std::thread::spawn(move || actor::run(role, deck, stage, inbox, rx, over));

    let (guest, rx, deck) = side(100..103);
    guest.player.play_tracks((100..103).map(id).collect(), 0, QueueContext::Library);
    let room = Guest::new(0, "Anna".into(), "test".into(), secret);
    let hello = wire::encode(&room.hello()).unwrap();
    let ep = link::Guest::open(&local()).await.unwrap();
    let first = net::dial(&ep, &address, &hello).await.unwrap();
    let (over, stop) = tokio::sync::watch::channel(false);
    let again = Arc::new(tokio::sync::Notify::new());
    net::attach(1, first, &guest.inbox);
    tokio::spawn(net::stay(ep, address.clone(), hello, guest.inbox.clone(), again.clone(), stop));
    let (stage, inbox) = (guest.stage.clone(), guest.inbox.clone());
    let role = Role::Guest { room: Box::new(room), host_name: Some("Ivan".into()), again };
    std::thread::spawn(move || actor::run(role, deck, stage, inbox, rx, over));
    Pair { host, guest, address }
}

async fn admitted() -> Pair {
    let_in(pair().await).await
}

async fn let_in(p: Pair) -> Pair {
    until("a request", || !p.host.stage.last().requests.is_empty()).await;
    let who = p.host.stage.last().requests[0].clone();
    assert_eq!(who.name, "Anna");
    until("waiting", || p.guest.stage.last().phase == RoomPhase::Waiting).await;
    assert!(!p.guest.player.is_guided(), "his own queue until he is let in");
    p.host.inbox.send(Ev::Admit(who.id, true));
    until("following", || p.guest.stage.last().phase == RoomPhase::Following).await;
    until("the host's track", || p.guest.player.spot().current == p.host.player.spot().current).await;
    p
}

fn leave_and_wait(s: &Side) {
    let start = Instant::now();
    s.inbox.leave(Duration::from_secs(3));
    assert!(start.elapsed() < Duration::from_secs(3) && s.stage.closed.load(Ordering::SeqCst));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_guest_gets_the_queue_controls_the_host_and_leaves_with_his_own() {
    let p = admitted().await;
    assert_eq!(p.guest.player.queued_ids(), (1..5).map(id).collect::<Vec<_>>());
    let stored = p.guest.db.read(|c| repo::track(c, &id(1))).unwrap().unwrap();
    assert_eq!(stored.title, "Song 1", "the names came with the room");
    assert!(p.guest.stage.unknown.lock().unwrap().contains(&id(1)));
    let v = p.guest.stage.last();
    assert!(v.can_control && !v.host_only);
    assert_eq!(v.members.iter().map(|m| (m.host, m.me)).collect::<Vec<_>>(), [(true, false), (false, true)]);

    p.guest.player.next();
    until("a skip by the guest", || p.host.player.current_track().unwrap().id == id(2)).await;
    until("it comes back", || p.guest.player.spot().current == p.host.player.spot().current).await;
    p.guest.inbox.send(Ev::Press(Press::Add { tracks: vec![id(101)], next: true }));
    until("the host completes it", || p.host.stage.unknown.lock().unwrap().contains(&id(101))).await;
    until("an added track", || p.host.player.queued_ids().contains(&id(101))).await;
    until("his name", || p.guest.stage.last().added_by.values().any(|n| n == "Anna")).await;
    assert_eq!(p.host.db.read(|c| repo::track(c, &id(101))).unwrap().unwrap().title, "Song 101");

    leave_and_wait(&p.guest);
    assert!(!p.guest.player.is_guided());
    assert_eq!(p.guest.player.queued_ids(), (100..103).map(id).collect::<Vec<_>>());
    assert_eq!(p.guest.player.state().status, Status::Paused);
    assert_eq!(p.guest.stage.last(), RoomView::default(), "his own leaving needs no reason");
    until("the host sees it", || p.host.stage.last().members.len() == 1).await;
}

/// By hand, `-- --ignored`: the way a friend comes, through n0's public service.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "uses the internet"]
async fn a_room_through_the_public_service() {
    let started = Instant::now();
    let p = let_in(pair_over(false).await).await;
    println!("in the room after {} ms", started.elapsed().as_millis());
    p.guest.player.next();
    until("a skip by the guest", || p.host.player.current_track().unwrap().id == id(2)).await;
    leave_and_wait(&p.host);
    until("the end", || p.guest.stage.last().ended.is_some()).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_end_of_the_room_reaches_the_guest_with_a_reason() {
    let p = admitted().await;
    leave_and_wait(&p.host);
    until("the end", || p.guest.stage.closed.load(Ordering::SeqCst)).await;
    until("a reason", || p.guest.stage.last().ended.is_some()).await;
    assert_eq!(p.guest.player.queued_ids(), (100..103).map(id).collect::<Vec<_>>());
    assert!(!p.guest.inbox.send(Ev::QueueChanged), "nothing of the room is left");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_guest_who_was_not_let_in_keeps_everything() {
    let p = pair().await;
    until("a request", || !p.host.stage.last().requests.is_empty()).await;
    p.host.inbox.send(Ev::Admit(p.host.stage.last().requests[0].id, false));
    until("the refusal", || p.guest.stage.last().ended.is_some()).await;
    assert_eq!(p.guest.player.queued_ids(), (100..103).map(id).collect::<Vec<_>>());
    assert!(!p.guest.player.is_guided());
    assert!(p.guest.stage.unknown.lock().unwrap().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn giving_the_queue_back_elsewhere_ends_the_room() {
    let p = admitted().await;
    // A hand-off to the island.
    p.guest.player.guided_end();
    until("he left", || p.guest.stage.closed.load(Ordering::SeqCst)).await;
    until("the host sees it", || p.host.stage.last().members.len() == 1).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn rubbish_from_a_stranger_does_nothing() {
    let p = admitted().await;
    let ep = link::Guest::open(&link::Options { local: Some(([127, 0, 0, 1], 0).into()), ..Default::default() }).await.unwrap();
    let mut l = net::dial(&ep, &p.address, b"{\"t\":\"hello\"").await.unwrap();
    l.send(&[0xff; 4_000]).await.unwrap();
    l.send(b"{\"t\":\"ask\",\"id\":1,\"action\":{\"do\":\"skip\",\"item\":1}}").await.unwrap();
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert_eq!(p.host.player.current_track().unwrap().id, id(1));
    assert!(p.host.stage.last().requests.is_empty());
    assert_eq!(p.host.stage.last().members.len(), 2);
}

#[test]
fn an_opening_that_was_given_up_is_not_taken() {
    let state = RoomState::default();
    let (turn, view) = state.begin(RoomPhase::Opening).unwrap();
    assert_eq!(view.phase, RoomPhase::Opening);
    assert!(state.begin(RoomPhase::Connecting).is_err(), "one room at a time");
    state.leave();
    let (inbox, _rx) = Inbox::channel();
    assert!(!state.take(turn, &inbox, false));
    assert!(!state.give_up(turn));
    let (turn, _) = state.begin(RoomPhase::Connecting).unwrap();
    assert!(state.take(turn, &inbox, true));
    assert!(!state.press(|| Press::Other), "not let in: the queue is his own");
    state.lock().view.phase = RoomPhase::Following;
    assert!(state.press(|| Press::Other));
}

#[test]
fn the_invitation_can_be_read_back_and_says_whose_it_is() {
    let invite = Invite { host_key: [5; 32], secret: [6; 16], relay: None, host_name: Some("Іван".into()), hidden: false };
    let text = invite.link().unwrap();
    assert_eq!(room_check(&text).unwrap().host_name.as_deref(), Some("Іван"));
    for bad in ["", "привет", &text[..text.len() / 2]] {
        assert_eq!(room_check(bad).unwrap_err().kind, ErrorKind::Invalid);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_flood_neither_stops_the_room_nor_keeps_the_host_in_it() {
    let p = admitted().await;
    let flood = p.host.inbox.clone();
    let stop = Arc::new(AtomicBool::new(false));
    let done = stop.clone();
    std::thread::spawn(move || {
        while !done.load(Ordering::SeqCst) {
            flood.send(Ev::Message { conn: 77, message: wire::Message::Unknown });
        }
    });
    tokio::time::sleep(Duration::from_millis(300)).await;
    p.host.player.next();
    until("the plan still goes out", || p.guest.player.spot().current == p.host.player.spot().current).await;
    let host = p.host;
    tokio::task::spawn_blocking(move || leave_and_wait(&host)).await.unwrap();
    stop.store(true, Ordering::SeqCst);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_cut_link_comes_back_without_a_new_admission() {
    let p = admitted().await;
    let shown = p.guest.stage.views.lock().unwrap().len();
    for _ in 0..10 {
        p.host.inbox.network_changed();
        p.guest.inbox.network_changed();
    }
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(p.guest.stage.last().phase, RoomPhase::Following, "many changes in a row do no harm");
    // The host drops the connection, and the guest's side hears of it.
    assert!(p.host.inbox.send(Ev::Gone { conn: 1 }));
    p.guest.inbox.network_changed();
    let since = |phase| p.guest.stage.views.lock().unwrap().iter().skip(shown).any(|v| v.phase == phase);
    until("he notices", || since(RoomPhase::Reconnecting)).await;
    until("back", || p.guest.stage.last().phase == RoomPhase::Following).await;
    assert!(p.host.stage.last().requests.is_empty());
    until("both here", || p.host.stage.last().members.len() == 2).await;
    p.host.player.next();
    until("followed", || p.guest.player.spot().current == p.host.player.spot().current).await;
    leave_and_wait(&p.guest);
    p.guest.inbox.network_changed();
    leave_and_wait(&p.host);
}

/// As after flight mode: this side's clock runs far ahead and it hears nothing meanwhile. In
/// steps, as the clock of an awake device goes.
async fn silence_on(s: &Side, noticed: impl Fn() -> bool) {
    for _ in 0..100 {
        s.stage.jumped.fetch_add(4_000, Ordering::SeqCst);
        tokio::time::sleep(Duration::from_millis(150)).await;
        if noticed() {
            return;
        }
    }
    panic!("the silence was never noticed");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_silent_link_is_dropped_by_either_side_and_the_guest_comes_back() {
    let p = admitted().await;
    for guest_notices in [true, false] {
        let shown = p.guest.stage.views.lock().unwrap().len();
        let since = |phase| p.guest.stage.views.lock().unwrap().iter().skip(shown).any(|v| v.phase == phase);
        if guest_notices {
            // An app of the host that stands still: the link lives, and nothing is answered.
            p.host.stage.stalled.store(true, Ordering::SeqCst);
            silence_on(&p.guest, || since(RoomPhase::Reconnecting)).await;
            p.host.stage.stalled.store(false, Ordering::SeqCst);
        } else {
            let shown = p.host.stage.views.lock().unwrap().len();
            let offline = || {
                let views = p.host.stage.views.lock().unwrap();
                views.iter().skip(shown).any(|v| v.members.iter().any(|m| m.state == RoomMemberState::Offline))
            };
            silence_on(&p.host, offline).await;
            until("the guest is told", || since(RoomPhase::Reconnecting)).await;
        }
        until("back", || p.guest.stage.last().phase == RoomPhase::Following).await;
        until("both here", || p.host.stage.last().members.iter().all(|m| m.state != RoomMemberState::Offline)).await;
        assert_eq!(p.host.stage.last().members.len(), 2);
        assert!(p.host.stage.last().requests.is_empty(), "no new admission");
        p.host.player.next();
        until("followed", || p.guest.player.spot().current == p.host.player.spot().current).await;
    }
    leave_and_wait(&p.guest);
    leave_and_wait(&p.host);
}

/// A room without its thread: what is asked of it waits in the inbox.
fn stalled(guest: bool) -> (RoomState, std::sync::mpsc::Receiver<Ev>) {
    let state = RoomState::default();
    let (turn, _) = state.begin(RoomPhase::Opening).unwrap();
    let (inbox, rx) = Inbox::channel();
    assert!(state.take(turn, &inbox, guest));
    if guest {
        state.lock().view.phase = RoomPhase::Following;
    }
    (state, rx)
}

fn asked(rx: &std::sync::mpsc::Receiver<Ev>) -> actor::Ask {
    match rx.try_recv().expect("queued") {
        Ev::SystemPause { ask, .. } | Ev::SystemResume(ask) | Ev::Unhold(ask) => ask,
        _ => panic!("not a question"),
    }
}

#[test]
fn what_a_busy_room_did_not_answer_is_not_done_after_the_shell_did_its_own() {
    let (state, rx) = stalled(false);
    assert!(!state.system_pause());
    assert!(asked(&rx).take().is_none(), "the shell paused: the room must not hold too");
    assert!(!state.unhold());
    assert!(asked(&rx).take().is_none());
}

#[test]
fn a_busy_room_still_takes_a_guests_pause_and_its_end() {
    let (state, rx) = stalled(true);
    assert!(state.system_pause(), "the shell's «pause» would stop everybody");
    assert!(asked(&rx).take().is_some(), "carried out when its turn comes, once");
    assert!(state.system_resume());
    assert!(asked(&rx).take().is_some());
}

#[test]
fn an_answer_the_room_is_already_giving_is_waited_for() {
    let (state, rx) = stalled(false);
    let room = std::thread::spawn(move || {
        let Ok(Ev::SystemPause { ask, .. }) = rx.recv() else { panic!("not asked") };
        let answer = ask.take().unwrap();
        std::thread::sleep(Duration::from_millis(1_500));
        answer.send(true).unwrap();
    });
    assert!(state.system_pause());
    room.join().unwrap();
}
