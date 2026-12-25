//! Two rooms' threads joined by hand, without a network: what one sends the other gets, until
//! the wire is cut. Their clocks can jump or stand still.

use super::net::Outbox;
use super::tests::{Side, side, until};
use super::*;
use mixtape_player::QueueContext;
use mixtape_room::wire::Message;
use std::sync::atomic::{AtomicUsize, Ordering};

struct Wired {
    host: Side,
    guest: Side,
    /// Pings the guest sent.
    pings: Arc<AtomicUsize>,
}

/// An outbox whose messages arrive in `to`.
fn wire_to(to: Inbox, pings: Arc<AtomicUsize>) -> Outbox {
    let (out, mut from) = tokio::sync::mpsc::channel::<Vec<u8>>(64);
    std::thread::spawn(move || {
        while let Some(body) = from.blocking_recv() {
            let message = wire::decode(&body).unwrap();
            if matches!(message, Message::Ping { .. }) {
                pings.fetch_add(1, Ordering::SeqCst);
            }
            to.send(Ev::Message { conn: 1, message });
        }
    });
    Outbox(out)
}

/// A host who plays and a guest who was let in.
async fn wired() -> Wired {
    let secret = [9; 16];
    let (host, rx, deck) = side(0..5);
    host.player.play_tracks((0..5).map(super::tests::id).collect(), 0, QueueContext::Library);
    let (over, _stop) = tokio::sync::watch::channel(false);
    let role = Role::Host { room: Box::new(Host::new("Ivan".into(), secret)), invite: "code".into() };
    let (stage, inbox) = (host.stage.clone(), host.inbox.clone());
    std::thread::spawn(move || actor::run(role, deck, stage, inbox, rx, over));

    let (guest, rx, deck) = side(100..103);
    let room = Guest::new(0, "Anna".into(), "test".into(), secret);
    let hello = room.hello();
    let (over, _stop) = tokio::sync::watch::channel(false);
    let again = Arc::new(tokio::sync::Notify::new());
    let role = Role::Guest { room: Box::new(room), host_name: Some("Ivan".into()), again };
    let (stage, inbox) = (guest.stage.clone(), guest.inbox.clone());
    std::thread::spawn(move || actor::run(role, deck, stage, inbox, rx, over));

    let pings = Arc::new(AtomicUsize::new(0));
    let to_host = wire_to(host.inbox.clone(), pings.clone());
    guest.inbox.send(Ev::Connected { conn: 1, key: [2; 32], relay: false, out: to_host });
    let to_guest = wire_to(guest.inbox.clone(), Arc::default());
    host.inbox.send(Ev::Connected { conn: 1, key: [1; 32], relay: false, out: to_guest });
    host.inbox.send(Ev::Message { conn: 1, message: hello });
    until("a request", || !host.stage.last().requests.is_empty()).await;
    host.inbox.send(Ev::Admit(host.stage.last().requests[0].id, true));
    until("following", || guest.stage.last().phase == RoomPhase::Following).await;
    Wired { host, guest, pings }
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
