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
const CONNECT: Duration = Duration::from_secs(20);
/// A member says a few things a second at most; who says more is read slowly.
const READ_PER_SECOND: u32 = 40;
/// Handshakes under way.
const DOORS: usize = 8;
/// Between two tries to come back.
const AGAIN: Duration = Duration::from_secs(3);

/// Sends to one connection. Dropping it ends the connection after what was sent.
#[derive(Clone)]
pub struct Outbox(mpsc::Sender<Vec<u8>>);

impl Outbox {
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
pub(super) fn attach(conn: u32, link: Link, inbox: &Inbox) {
    let key = link.peer();
    let is_relay = |k: Option<mixtape_room_link::PathState>| k.is_some_and(|p| p.kind == PathKind::Relay);
    let mut relay = is_relay(link.path());
    let (mut tx, mut rx) = link.split();
    let (out, mut queue) = mpsc::channel::<Vec<u8>>(OUTBOX);
    if !inbox.send(Ev::Connected { conn, key, relay, out: Outbox(out) }) {
        return;
    }
    let to_room = inbox.clone();
    tokio::spawn(async move {
        let mut look = tokio::time::interval(PATH_EVERY);
        loop {
            tokio::select! {
                body = queue.recv() => match body {
                    Some(body) => {
                        if tx.send(&body).await.is_err() {
                            break;
                        }
                    }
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
        tx.finish(LAST_WORDS).await;
    });
    let to_room = inbox.clone();
    tokio::spawn(async move {
        let (mut second, mut read) = (tokio::time::Instant::now(), 0u32);
        while let Ok(body) = rx.recv().await {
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
pub(super) async fn serve(host: Host, inbox: Inbox, mut over: watch::Receiver<bool>) {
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
            _ = over.changed() => break,
        }
    }
    // The last words of the room go out first.
    tokio::time::sleep(LAST_WORDS).await;
    host.close().await;
}

/// Where the host is.
#[derive(Clone)]
pub(super) struct Address {
    pub key: [u8; 32],
    pub relay: Option<String>,
    /// Tests on one machine.
    pub local: Option<std::net::SocketAddr>,
}

pub(super) async fn dial(guest: &Guest, to: &Address, hello: &[u8]) -> Result<Link, mixtape_room_link::LinkError> {
    match to.local {
        Some(at) => guest.connect_local(&to.key, at, hello, CONNECT).await,
        None => guest.connect(&to.key, to.relay.as_deref(), hello, CONNECT).await,
    }
}

/// Keeps a guest connected: dials again each time `again` says so, until `over`.
pub(super) async fn stay(
    guest: Guest,
    to: Address,
    hello: Vec<u8>,
    inbox: Inbox,
    again: Arc<tokio::sync::Notify>,
    mut over: watch::Receiver<bool>,
) {
    let mut conn = 1u32;
    loop {
        tokio::select! {
            () = again.notified() => {}
            _ = over.changed() => break,
        }
        loop {
            let link = tokio::select! {
                link = dial(&guest, &to, &hello) => link,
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
            tokio::select! {
                () = tokio::time::sleep(AGAIN) => {}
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
