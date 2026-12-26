//! The connections' own duties, over 127.0.0.1: a dead link is closed at once, and a change of
//! network is told to the endpoint, also while a dial hangs.

use super::actor::{Ev, Inbox};
use super::net;
use mixtape_room_link as link;
use std::collections::HashSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};
use tokio::sync::watch;

fn local() -> link::Options {
    link::Options { local: Some(([127, 0, 0, 1], 0).into()), ..Default::default() }
}

/// A host on a thread of its own who takes one guest and then does nothing at all: no answer, no
/// acknowledgement, no goodbye. Dropping the sender lets it go.
fn frozen_host() -> (net::Address, Receiver<()>, std::sync::mpsc::Sender<()>) {
    let (address, at) = channel();
    let (froze, frozen) = channel();
    let (thaw, thawed) = channel::<()>();
    std::thread::spawn(move || {
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        runtime.block_on(async move {
            let host = link::Host::open(&local()).await.unwrap();
            address.send(net::Address { key: host.key(), relay: None, local: host.local_addr() }).unwrap();
            let mut link = host.accept().await.unwrap();
            link.recv().await.unwrap();
            // What it owes by now goes out first.
            tokio::time::sleep(Duration::from_millis(300)).await;
            froze.send(()).unwrap();
            let _ = thawed.recv();
        });
    });
    (at.recv().unwrap(), frozen, thaw)
}

fn event(rx: &Receiver<Ev>) -> Ev {
    rx.recv_timeout(Duration::from_secs(5)).expect("an event of the link")
}

#[tokio::test(flavor = "multi_thread")]
async fn a_cut_link_to_a_silent_side_closes_at_once() {
    let (address, frozen, thaw) = frozen_host();
    let guest = link::Guest::open(&local()).await.unwrap();
    let first = net::dial(&guest, &address, b"hello").await.unwrap();
    let (inbox, rx) = Inbox::channel();
    net::attach(1, first, &inbox);
    let Ev::Connected { out, .. } = event(&rx) else { panic!("not connected") };
    frozen.recv().unwrap();
    // Without the cut it would wait two seconds for a word that never comes.
    let start = Instant::now();
    out.cut();
    drop(out);
    while !matches!(event(&rx), Ev::Gone { conn: 1 }) {}
    assert!(start.elapsed() < Duration::from_millis(1_000), "{:?}", start.elapsed());
    drop(thaw);
}

async fn until(what: &str, mut f: impl FnMut() -> bool) {
    let start = Instant::now();
    while !f() {
        assert!(start.elapsed() < Duration::from_secs(5), "never: {what}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

fn count(changes: &Arc<AtomicUsize>) -> usize {
    changes.load(Ordering::SeqCst)
}

#[tokio::test(flavor = "multi_thread")]
async fn the_hosts_endpoint_hears_of_another_network() {
    let host = link::Host::open(&local()).await.unwrap();
    let changes = host.network_changes();
    let (inbox, _rx) = Inbox::channel();
    let (over, stop) = watch::channel(false);
    let serving = tokio::spawn(net::serve(host, inbox.clone(), stop));
    assert_eq!(count(&changes), 0);
    inbox.network_changed();
    until("told", || count(&changes) == 1).await;
    inbox.network_changed();
    until("told again", || count(&changes) == 2).await;
    over.send(true).unwrap();
    serving.await.unwrap();
}

/// The ids of the connections that were tried at a socket which never answers: each new try has
/// its own.
fn tries(socket: &std::net::UdpSocket, seen: &mut HashSet<Vec<u8>>) -> usize {
    let mut packet = [0; 2048];
    while let Ok((n, _)) = socket.recv_from(&mut packet) {
        // A long header: flags, the version, the length of the destination id and the id.
        if n > 6 && packet[0] & 0x80 != 0 {
            let id = usize::from(packet[5]);
            if let Some(id) = packet.get(6..6 + id) {
                seen.insert(id.to_vec());
            }
        }
    }
    seen.len()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_change_of_network_starts_a_hanging_dial_anew() {
    let nobody = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    nobody.set_nonblocking(true).unwrap();
    // A key nobody has, at an address where nobody answers.
    let key = link::Host::open(&local()).await.unwrap().key();
    let address = net::Address { key, relay: None, local: Some(nobody.local_addr().unwrap()) };
    let guest = link::Guest::open(&local()).await.unwrap();
    let changes = guest.network_changes();
    let (inbox, _rx) = Inbox::channel();
    let again = Arc::new(tokio::sync::Notify::new());
    let (over, stop) = watch::channel(false);
    let staying = tokio::spawn(net::stay(guest, address, b"hello".to_vec(), inbox.clone(), again.clone(), stop));

    // Before any dial.
    inbox.network_changed();
    until("told while waiting", || count(&changes) == 1).await;

    let mut seen = HashSet::new();
    again.notify_one();
    until("a dial", || tries(&nobody, &mut seen) == 1).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(tries(&nobody, &mut seen), 1, "one and the same try");
    inbox.network_changed();
    until("told while dialling", || count(&changes) == 2).await;
    until("a new try, long before the old one gives up", || tries(&nobody, &mut seen) == 2).await;
    over.send(true).unwrap();
    staying.await.unwrap();
}
