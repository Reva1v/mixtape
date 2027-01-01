//! Two rooms' threads joined by hand, without a network: what one sends the other gets, until
//! the wire is cut. Their clocks can jump or stand still.

use super::net::Outbox;
use super::tests::{Side, side, until};
use super::*;
use mixtape_player::QueueContext;
use mixtape_room::wire::Message;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

struct Wired {
    host: Side,
    guest: Side,
    /// Pings the guest sent.
    pings: Arc<AtomicUsize>,
    /// Nothing gets through either way, and neither side is told.
    hole: Arc<AtomicBool>,
    /// The guest asked for a new dial.
    again: Arc<tokio::sync::Notify>,
    /// Each side's sending end of the link was dropped.
    closed_by_host: Arc<AtomicBool>,
    closed_by_guest: Arc<AtomicBool>,
    /// Each side asked for its link to be cut.
    cut_by_host: Arc<tokio::sync::Notify>,
    cut_by_guest: Arc<tokio::sync::Notify>,
}

/// An outbox whose messages arrive in `to`.
fn wire_to(to: Inbox, pings: Arc<AtomicUsize>, hole: Arc<AtomicBool>, closed: Arc<AtomicBool>) -> Outbox {
    let (out, mut from) = tokio::sync::mpsc::channel::<Vec<u8>>(64);
    std::thread::spawn(move || {
        while let Some(body) = from.blocking_recv() {
            let message = wire::decode(&body).unwrap();
            if matches!(message, Message::Ping { .. }) {
                pings.fetch_add(1, Ordering::SeqCst);
            }
            if !hole.load(Ordering::SeqCst) {
                to.send(Ev::Message { conn: 1, message });
            }
        }
        closed.store(true, Ordering::SeqCst);
    });
    Outbox(out, Arc::default())
}

/// A host who plays and a guest who was let in.
async fn wired() -> Wired {
    let secret = [9; 16];
    let (host, rx, deck) = side(0..5);
    host.player.play_tracks((0..5).map(super::tests::id).collect(), 0, QueueContext::Library);
    let (over, _stop) = tokio::sync::watch::channel(false);
    let mut room = Host::new("Ivan".into(), secret);
    room.set_ask_first(0, true);
    let role = Role::Host { room: Box::new(room), invite: "code".into() };
    let (stage, inbox) = (host.stage.clone(), host.inbox.clone());
    std::thread::spawn(move || actor::run(role, deck, stage, inbox, rx, over));

    let (guest, rx, deck) = side(100..103);
    let room = Guest::new(0, "Anna".into(), "test".into(), secret);
    let hello = room.hello();
    let (over, _stop) = tokio::sync::watch::channel(false);
    let again = Arc::new(tokio::sync::Notify::new());
    let redial = again.clone();
    let role = Role::Guest { room: Box::new(room), host_name: Some("Ivan".into()), again };
    let (stage, inbox) = (guest.stage.clone(), guest.inbox.clone());
    std::thread::spawn(move || actor::run(role, deck, stage, inbox, rx, over));

    let pings = Arc::new(AtomicUsize::new(0));
    let hole = Arc::new(AtomicBool::new(false));
    let (closed_by_host, closed_by_guest) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicBool::new(false)));
    let to_host = wire_to(host.inbox.clone(), pings.clone(), hole.clone(), closed_by_guest.clone());
    let cut_by_guest = to_host.1.clone();
    guest.inbox.send(Ev::Connected { conn: 1, key: [2; 32], relay: false, out: to_host });
    let to_guest = wire_to(guest.inbox.clone(), Arc::default(), hole.clone(), closed_by_host.clone());
    let cut_by_host = to_guest.1.clone();
    host.inbox.send(Ev::Connected { conn: 1, key: [1; 32], relay: false, out: to_guest });
    host.inbox.send(Ev::Message { conn: 1, message: hello });
    until("a request", || !host.stage.last().requests.is_empty()).await;
    host.inbox.send(Ev::Admit(host.stage.last().requests[0].id, true));
    until("following", || guest.stage.last().phase == RoomPhase::Following).await;
    Wired { host, guest, pings, hole, again: redial, closed_by_host, closed_by_guest, cut_by_host, cut_by_guest }
}

impl Wired {
    fn cut(&self) {
        self.host.inbox.send(Ev::Gone { conn: 1 });
        self.guest.inbox.send(Ev::Gone { conn: 1 });
    }

    fn end(&self) {
        self.host.inbox.leave(Duration::from_secs(3));
        self.guest.inbox.leave(Duration::from_secs(3));
    }
}

/// As after ten minutes of sleep.
const SLEPT_MS: u64 = 10 * 60_000;

#[tokio::test(flavor = "multi_thread")]
async fn a_clock_that_jumps_ends_a_guest_who_was_away_too_long() {
    let w = wired().await;
    w.cut();
    until("away", || w.guest.stage.last().phase == RoomPhase::Reconnecting).await;
    until("the host sees it", || w.host.stage.last().members.iter().any(|m| m.state == RoomMemberState::Offline)).await;
    w.host.stage.jumped.store(SLEPT_MS, Ordering::SeqCst);
    w.guest.stage.jumped.store(SLEPT_MS, Ordering::SeqCst);
    until("he is let go", || w.host.stage.last().members.len() == 1).await;
    until("and knows why", || w.guest.stage.last().ended.is_some()).await;
    assert!(w.guest.stage.closed.load(Ordering::SeqCst) && !w.guest.player.is_guided());
    w.end();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_clock_that_stands_still_ends_nothing() {
    let w = wired().await;
    let now = monotonic_ms().max(1);
    w.host.stage.frozen.store(now, Ordering::SeqCst);
    w.guest.stage.frozen.store(now, Ordering::SeqCst);
    w.host.player.next();
    until("the plan still goes out", || w.guest.player.spot().current == w.host.player.spot().current).await;
    w.cut();
    until("away", || w.guest.stage.last().phase == RoomPhase::Reconnecting).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(!w.guest.stage.closed.load(Ordering::SeqCst) && !w.host.stage.closed.load(Ordering::SeqCst));
    assert_eq!(w.host.stage.last().members.len(), 2);
    w.end();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_network_change_measures_the_guests_clock_anew() {
    let w = wired().await;
    let pings = || w.pings.load(Ordering::SeqCst);
    // The quick ones at the start, then one in half a minute.
    until("measured", || pings() >= mixtape_room::clock::QUICK_SAMPLES).await;
    tokio::time::sleep(Duration::from_millis(1_500)).await;
    let before = pings();
    tokio::time::sleep(Duration::from_millis(1_500)).await;
    assert_eq!(pings(), before, "quiet now");
    w.host.inbox.network_changed();
    w.guest.inbox.network_changed();
    let start = std::time::Instant::now();
    until("asked again", || pings() > before).await;
    assert!(start.elapsed() < Duration::from_secs(5), "at once, not with the next round");
    w.end();
    // After the end nothing happens.
    w.guest.inbox.network_changed();
    w.host.inbox.network_changed();
}

/// Long enough for several ticks of the room.
async fn ticks() {
    tokio::time::sleep(Duration::from_millis(500)).await;
}

/// The side's clock stands, and it is heard from at that moment; then it goes on in steps, as an
/// awake device's does, to just 24 seconds of silence. Gives the moment.
async fn quiet_for_24_seconds(side: &Side) -> u64 {
    let now = monotonic_ms().max(1);
    side.stage.frozen.store(now, Ordering::SeqCst);
    side.inbox.send(Ev::Message { conn: 1, message: Message::Unknown });
    ticks().await;
    for step in 1..=6 {
        side.stage.frozen.store(now + step * 4_000, Ordering::SeqCst);
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    now
}

#[tokio::test(flavor = "multi_thread")]
async fn a_guest_who_hears_nothing_for_25_seconds_cuts_the_link_and_dials_once_it_is_gone() {
    let w = wired().await;
    w.hole.store(true, Ordering::SeqCst);
    let now = quiet_for_24_seconds(&w.guest).await;
    assert_eq!(w.guest.stage.last().phase, RoomPhase::Following, "24 s keep the link");
    assert!(!w.closed_by_guest.load(Ordering::SeqCst));
    w.guest.stage.frozen.store(now + 25_001, Ordering::SeqCst);
    let five = Duration::from_secs(5);
    tokio::time::timeout(five, w.cut_by_guest.notified()).await.expect("cut");
    until("away", || w.guest.stage.last().phase == RoomPhase::Reconnecting).await;
    until("the dead link is dropped", || w.closed_by_guest.load(Ordering::SeqCst)).await;
    let early = tokio::time::timeout(Duration::from_millis(500), w.again.notified()).await;
    assert!(early.is_err(), "not before the old link is over");
    // What its reader says once it is closed.
    w.guest.inbox.send(Ev::Gone { conn: 1 });
    tokio::time::timeout(five, w.again.notified()).await.expect("dials again");
    assert!(!w.guest.stage.closed.load(Ordering::SeqCst), "the room goes on");
    w.end();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_host_who_hears_nothing_for_25_seconds_cuts_the_link_and_keeps_the_place() {
    let w = wired().await;
    let state = || w.host.stage.last().members.get(1).map(|m| m.state);
    w.hole.store(true, Ordering::SeqCst);
    let now = quiet_for_24_seconds(&w.host).await;
    assert_ne!(state(), Some(RoomMemberState::Offline), "24 s keep the link");
    assert!(!w.closed_by_host.load(Ordering::SeqCst));
    w.host.stage.frozen.store(now + 25_001, Ordering::SeqCst);
    tokio::time::timeout(Duration::from_secs(5), w.cut_by_host.notified()).await.expect("cut");
    until("offline", || state() == Some(RoomMemberState::Offline)).await;
    until("the link is dropped", || w.closed_by_host.load(Ordering::SeqCst)).await;
    assert_eq!(w.host.stage.last().members.len(), 2);
    w.end();
}
