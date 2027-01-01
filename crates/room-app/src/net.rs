//! The connections of a room (specs/019-listening-rooms): iroh on one side, the room's thread
//! ([`super::actor`]) on the other. Nothing here knows what the messages mean.

use super::actor::{Ev, Inbox};
use mixtape_room::wire::{self, Message};
use mixtape_room_link::{Guest, Host, Link, PathKind};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;
use tokio::sync::{mpsc, watch};

/// Messages waiting for a member who reads slowly; one more and he is let go.
const OUTBOX: usize = 64;
const LAST_WORDS: Duration = Duration::from_secs(2);
const PATH_EVERY: Duration = Duration::from_secs(2);
/// One try; a good network needs half a second.
const CONNECT: Duration = Duration::from_secs(10);
/// A member says a few things a second at most; who says more is read slowly.
const READ_PER_SECOND: u32 = 40;
/// Handshakes under way.
const DOORS: usize = 8;
/// Between two tries to come back: this long after the first, up to three times as long later.
const AGAIN: Duration = Duration::from_secs(1);
/// A first connection is tried again for this long.
const JOIN_FOR: Duration = Duration::from_secs(45);

/// Sends to one connection. Dropping it ends the connection after what was sent.
#[derive(Clone)]
pub struct Outbox(pub(crate) mpsc::Sender<Vec<u8>>, pub(crate) Arc<tokio::sync::Notify>);

impl Outbox {
    /// Drops a link that says nothing any more: closed at once, without waiting for the other
    /// side to read.
    pub fn cut(&self) {
        self.1.notify_one();
    }

    /// `false` when the connection is over or hopelessly behind.
    pub fn send(&self, message: &Message) -> bool {
        match wire::encode(message) {
            Ok(body) => self.0.try_send(body).is_ok(),
            Err(e) => {
                tracing::warn!(error = %e, "a room message was not written");
                true
            }
        }
    }
}

/// Runs a link until it ends: `conn` names it to the room.
pub fn attach(conn: u32, link: Link, inbox: &Inbox) {
    let key = link.peer();
    let is_relay = |k: Option<mixtape_room_link::PathState>| k.is_some_and(|p| p.kind == PathKind::Relay);
    let mut relay = is_relay(link.path());
    let (mut tx, mut rx) = link.split();
    // A link that broke is closed at once: it is gone before anybody dials again (iroh #4600).
    let broken = Arc::new(tokio::sync::Notify::new());
    let dead = broken.clone();
    let (out, mut queue) = mpsc::channel::<Vec<u8>>(OUTBOX);
    if !inbox.send(Ev::Connected { conn, key, relay, out: Outbox(out, broken.clone()) }) {
        return;
    }
    let to_room = inbox.clone();
    tokio::spawn(async move {
        let mut look = tokio::time::interval(PATH_EVERY);
        let mut last_words = LAST_WORDS;
        loop {
            tokio::select! {
                // A dead link first: its queue may have ended with it.
                biased;
                () = dead.notified() => {
                    last_words = Duration::ZERO;
                    break;
                }
                body = queue.recv() => match body {
                    Some(body) => tokio::select! {
                        biased;
                        // A write to a dead link may wait for ever.
                        () = dead.notified() => {
                            last_words = Duration::ZERO;
                            break;
                        }
                        sent = tx.send(&body) => if sent.is_err() {
                            break;
                        },
                    },
                    None => break,
                },
                _ = look.tick() => {
                    let now = tx.path();
                    if now.is_some() && is_relay(now) != relay {
                        relay = !relay;
                        to_room.send(Ev::Path { conn, relay });
                    }
                }
            }
        }
        tx.finish(last_words).await;
    });
    let to_room = inbox.clone();
    tokio::spawn(async move {
        let (mut second, mut read) = (tokio::time::Instant::now(), 0u32);
        loop {
            let Ok(body) = rx.recv().await else {
                broken.notify_one();
                break;
            };
            if second.elapsed() >= Duration::from_secs(1) {
                (second, read) = (tokio::time::Instant::now(), 0);
            }
            read += 1;
            if read > READ_PER_SECOND {
                tokio::time::sleep_until(second + Duration::from_secs(1)).await;
            }
            // What cannot be read is dropped; a room goes on (spec, story 5).
            if let Ok(message) = wire::decode(&body)
                && !to_room.send(Ev::Message { conn, message })
            {
                break;
            }
        }
        // The room must hear of this, however busy it is.
        while !to_room.send(Ev::Gone { conn }) && !to_room.is_over() {
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    });
}

/// Lets connections in until `over`.
pub async fn serve(host: Host, inbox: Inbox, mut over: watch::Receiver<bool>) {
    let next = Arc::new(AtomicU32::new(1));
    let doors = Arc::new(tokio::sync::Semaphore::new(DOORS));
    loop {
        tokio::select! {
            knock = host.knock() => {
                let Some(knock) = knock else { break };
                // One who is slow at the door does not keep the others out.
                let Ok(door) = doors.clone().try_acquire_owned() else { continue };
                let (next, inbox) = (next.clone(), inbox.clone());
                tokio::spawn(async move {
                    if let Some(link) = knock.finish().await {
                        attach(next.fetch_add(1, Ordering::Relaxed), link, &inbox);
                    }
                    drop(door);
                });
            }
            () = inbox.network() => host.network_change().await,
            _ = over.changed() => break,
        }
    }
    // The last words of the room go out first.
    tokio::time::sleep(LAST_WORDS).await;
    host.close().await;
}

/// Where the host is.
#[derive(Clone)]
pub struct Address {
    pub key: [u8; 32],
    pub relay: Option<String>,
    /// Tests on one machine.
    pub local: Option<std::net::SocketAddr>,
}

pub async fn dial(guest: &Guest, to: &Address, hello: &[u8]) -> Result<Link, mixtape_room_link::LinkError> {
    match to.local {
        Some(at) => guest.connect_local(&to.key, at, hello, CONNECT).await,
        None => guest.connect(&to.key, to.relay.as_deref(), hello, CONNECT).await,
    }
}

/// The first connection: tried again until it stands, `None` once it is not `wanted` any more. Only
/// an invitation that cannot be used ends it at once.
pub async fn reach(
    guest: &Guest,
    to: &Address,
    hello: &[u8],
    wanted: impl Fn() -> bool,
) -> Result<Option<Link>, mixtape_room_link::LinkError> {
    let begun = tokio::time::Instant::now();
    let mut tries = 0u32;
    loop {
        if !wanted() {
            return Ok(None);
        }
        tries += 1;
        match dial(guest, to, hello).await {
            Ok(link) => {
                tracing::info!(tries, ms = begun.elapsed().as_millis() as u64, "a room was reached");
                return Ok(Some(link));
            }
            Err(e @ mixtape_room_link::LinkError::BadAddress) => return Err(e),
            Err(e) if begun.elapsed() >= JOIN_FOR => return Err(e),
            Err(e) => tracing::info!(tries, kind = super::text::kind(&e), "a room was not reached yet"),
        }
        tokio::time::sleep(AGAIN).await;
        // Addresses, name servers and relays are looked at anew.
        guest.network_change().await;
    }
}

/// Keeps a guest connected: dials again each time `again` says so, until `over`.
pub async fn stay(
    guest: Guest,
    to: Address,
    hello: Vec<u8>,
    inbox: Inbox,
    again: Arc<tokio::sync::Notify>,
    mut over: watch::Receiver<bool>,
) {
    let mut conn = 1u32;
    loop {
        let mut tries = 0u32;
        tokio::select! {
            () = again.notified() => {}
            () = inbox.network() => {
                guest.network_change().await;
                continue;
            }
            _ = over.changed() => break,
        }
        loop {
            let link = tokio::select! {
                link = dial(&guest, &to, &hello) => link,
                // The dial under way is for the network that was left.
                () = inbox.network() => {
                    guest.network_change().await;
                    continue;
                }
                _ = over.changed() => break,
            };
            match link {
                Ok(link) => {
                    conn += 1;
                    attach(conn, link, &inbox);
                    break;
                }
                Err(e) => tracing::debug!(error = %e, "the room is not reached yet"),
            }
            tries += 1;
            tokio::select! {
                () = tokio::time::sleep(AGAIN * tries.min(3)) => {}
                // On another network the next try need not wait.
                () = inbox.network() => guest.network_change().await,
                _ = over.changed() => break,
            }
        }
        if *over.borrow() {
            break;
        }
    }
    tokio::time::sleep(LAST_WORDS).await;
    guest.close().await;
}
