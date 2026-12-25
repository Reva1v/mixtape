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
        while let Ok(body) = rx.recv().await {
            // What cannot be read is dropped; a room goes on (spec, story 5).
            if let Ok(message) = wire::decode(&body)
                && !to_room.send(Ev::Message { conn, message })
            {
                break;
            }
        }
        to_room.send(Ev::Gone { conn });
    });
}

/// Lets connections in until `over`.
pub(super) async fn serve(host: Host, inbox: Inbox, mut over: watch::Receiver<bool>) {
    let next = AtomicU32::new(1);
    loop {
        tokio::select! {
            link = host.accept() => match link {
                Some(link) => attach(next.fetch_add(1, Ordering::Relaxed), link, &inbox),
                None => break,
            },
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
