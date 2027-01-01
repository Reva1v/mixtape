//! A PC room without a player (specs/019, tasks-phone K01): the phone's probe build joins it.
//! The real `room::host::Host` over the real link, a fixed queue of three items whose plan runs,
//! everybody is let in. No sound, no windows.
//!
//! ```text
//! cargo run -p mixtape-room-link --example room_host -- --local 127.0.0.1:45000
//! cargo run -p mixtape-room-link --example room_host -- --relay-only
//! cargo run -p mixtape-room-link --example room_host
//! ```
//!
//! `--local` listens on this address only, without relay or internet (an Android emulator reaches
//! it as `10.0.2.2`). `--relay-only` goes through n0's service and opens no IP socket, so Windows
//! asks nothing of its firewall. The invitation holds the room's secret: it is for the terminal
//! only. Names and addresses of the others are never printed.

use mixtape_core::TrackId;
use mixtape_room::deck::{HostDeck, Note, Playing, Spot};
use mixtape_room::host::{Host, Out};
use mixtape_room::invite::{self, Invite};
use mixtape_room::wire::{self, Message, TrackInfo};
use mixtape_room_link::{self as link, PathKind};
use std::collections::{HashMap, HashSet};
use std::net::SocketAddr;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::{mpsc, watch};
use tokio::time::Instant;

const TRACK_MS: u64 = 180_000;
const TICK: Duration = Duration::from_millis(100);
const PATH_EVERY: Duration = Duration::from_secs(2);
const LAST_WORDS: Duration = Duration::from_secs(2);
const HOST_NAME: &str = "PC probe";

/// What the room prints, a line at a time.
type Log = Arc<dyn Fn(String) + Send + Sync>;

// ---------- the deck: three items, played round and round without sound ----------

#[derive(Debug, Clone, Copy)]
struct Head {
    /// Index of the current item.
    at: usize,
    playing: bool,
    pos_ms: u64,
    /// When `pos_ms` was true.
    since: Instant,
}

struct FixedDeck {
    tracks: Vec<(u64, TrackInfo)>,
    head: Mutex<Head>,
}

impl FixedDeck {
    fn new() -> Self {
        // Ids must be 11 characters: what every member can play (FR-016).
        let tracks = ["probetrack1", "probetrack2", "probetrack3"]
            .iter()
            .enumerate()
            .map(|(i, id)| {
                let info = TrackInfo {
                    id: TrackId::new(*id),
                    title: format!("Probe track {}", i + 1),
                    artists: vec!["Probe".into()],
                    album: None,
                    duration_ms: Some(TRACK_MS),
                    host_only: false,
                };
                (i as u64 + 1, info)
            })
            .collect();
        let head = Head {
            at: 0,
            playing: true,
            pos_ms: 0,
            since: Instant::now(),
        };
        Self {
            tracks,
            head: Mutex::new(head),
        }
    }

    /// The head as of now: a track that ran out gives way to the next one.
    fn head(&self) -> Head {
        let mut h = self.head.lock().unwrap_or_else(|e| e.into_inner());
        if h.playing {
            let now = Instant::now();
            let ran = u64::try_from(now.duration_since(h.since).as_millis()).unwrap_or(u64::MAX);
            let total = h.pos_ms.saturating_add(ran);
            let skipped = usize::try_from(total / TRACK_MS).unwrap_or(0);
            h.at = (h.at + skipped % self.tracks.len()) % self.tracks.len();
            h.pos_ms = total % TRACK_MS;
            h.since = now;
        }
        *h
    }

    fn set(&self, change: impl FnOnce(&mut Head)) {
        let mut h = self.head();
        change(&mut h);
        h.since = Instant::now();
        *self.head.lock().unwrap_or_else(|e| e.into_inner()) = h;
    }

    fn go(&self, at: usize) {
        self.set(|h| (h.at, h.pos_ms, h.playing) = (at, 0, true));
    }
}

impl HostDeck for FixedDeck {
    fn spot(&self) -> Spot {
        let h = self.head();
        Spot {
            item: self.tracks.get(h.at).map(|t| t.0),
            state: if h.playing {
                Playing::Playing
            } else {
                Playing::Paused
            },
            pos_ms: h.pos_ms,
            duration_ms: TRACK_MS,
            heard: true,
            live: false,
        }
    }

    fn queue(&self) -> Vec<(u64, TrackInfo)> {
        self.tracks.iter().skip(self.head().at).cloned().collect()
    }

    fn all_items(&self) -> HashSet<u64> {
        self.tracks.iter().map(|t| t.0).collect()
    }

    fn play(&self) {
        self.set(|h| h.playing = true);
    }

    fn pause(&self) {
        self.set(|h| h.playing = false);
    }

    fn seek(&self, ms: u64) {
        self.set(|h| h.pos_ms = ms.min(TRACK_MS - 1));
    }

    fn next(&self) {
        self.go((self.head().at + 1) % self.tracks.len());
    }

    fn jump(&self, item: u64) {
        if let Some(at) = self.tracks.iter().position(|t| t.0 == item) {
            self.go(at);
        }
    }

    // The queue is fixed.
    fn remove(&self, _item: u64) {}

    fn place(&self, _item: u64, _after: Option<u64>) {}

    fn add(&self, _tracks: Vec<TrackInfo>, _next: bool) -> Vec<u64> {
        Vec::new()
    }
}

// ---------- the connections ----------

enum Ev {
    Connected {
        conn: u32,
        key: [u8; 32],
        relay: bool,
        out: mpsc::UnboundedSender<Message>,
    },
    Message {
        conn: u32,
        message: Message,
    },
    Path {
        conn: u32,
        relay: bool,
    },
    Gone {
        conn: u32,
    },
}

fn way(relay: bool) -> &'static str {
    if relay { "relay" } else { "direct" }
}

/// Runs a link until it ends.
fn attach(conn: u32, link: link::Link, inbox: mpsc::UnboundedSender<Ev>) {
    let key = link.peer();
    let is_relay = |p: Option<link::PathState>| p.is_some_and(|p| p.kind == PathKind::Relay);
    let mut relay = is_relay(link.path());
    let (mut tx, mut rx) = link.split();
    let (out, mut queue) = mpsc::unbounded_channel::<Message>();
    if inbox
        .send(Ev::Connected {
            conn,
            key,
            relay,
            out,
        })
        .is_err()
    {
        return;
    }
    let to_room = inbox.clone();
    tokio::spawn(async move {
        let mut look = tokio::time::interval(PATH_EVERY);
        loop {
            tokio::select! {
                message = queue.recv() => {
                    let Some(message) = message else { break };
                    let Ok(body) = wire::encode(&message) else { continue };
                    if tx.send(&body).await.is_err() {
                        break;
                    }
                }
                _ = look.tick() => {
                    let now = tx.path();
                    if now.is_some() && is_relay(now) != relay {
                        relay = !relay;
                        let _ = to_room.send(Ev::Path { conn, relay });
                    }
                }
            }
        }
        tx.finish(LAST_WORDS).await;
    });
    tokio::spawn(async move {
        while let Ok(body) = rx.recv().await {
            if let Ok(message) = wire::decode(&body)
                && inbox.send(Ev::Message { conn, message }).is_err()
            {
                break;
            }
        }
        let _ = inbox.send(Ev::Gone { conn });
    });
}

// ---------- the room ----------

struct Room {
    room: Host,
    deck: FixedDeck,
    outs: HashMap<u32, mpsc::UnboundedSender<Message>>,
    log: Log,
    opened: Instant,
}

impl Room {
    fn now(&self) -> u64 {
        u64::try_from(self.opened.elapsed().as_millis()).unwrap_or(u64::MAX)
    }

    fn say(&self, line: String) {
        (self.log)(format!("[{:>8.1} s] {line}", self.now() as f64 / 1000.0));
    }

    fn event(&mut self, ev: Ev) {
        let now = self.now();
        let out = match ev {
            Ev::Connected {
                conn,
                key,
                relay,
                out,
            } => {
                self.say(format!("connection {conn}: {}", way(relay)));
                self.outs.insert(conn, out);
                self.room.connected(now, conn, key, relay)
            }
            Ev::Message { conn, message } => {
                match &message {
                    Message::Ping { t1 } => {
                        self.say(format!("clock sample {conn}: guest {t1} ms, room {now} ms"));
                    }
                    Message::Status { state, diff_ms } => {
                        self.say(format!("member state {conn}: {state:?}, {diff_ms} ms off"));
                    }
                    _ => {}
                }
                let hello = matches!(message, Message::Hello { .. });
                let out = self.room.message(now, conn, message, &self.deck);
                // Known by his key: let in again with no knock.
                if hello
                    && out
                        .iter()
                        .any(|o| matches!(o, Out::Send(_, Message::State { .. })))
                {
                    self.say(format!("back {conn}"));
                }
                out
            }
            Ev::Path { conn, relay } => {
                self.say(format!("path {conn}: {}", way(relay)));
                self.room.path(conn, relay)
            }
            Ev::Gone { conn } => {
                self.say(format!("connection {conn} is over"));
                self.outs.remove(&conn);
                self.room.gone(now, conn)
            }
        };
        self.apply(out);
    }

    fn tick(&mut self) {
        let now = self.now();
        let out = self.room.tick(now, &self.deck);
        self.apply(out);
    }

    fn apply(&mut self, out: Vec<Out>) {
        for o in out {
            match o {
                Out::Send(conn, message) => {
                    if let Some(to) = self.outs.get(&conn) {
                        let _ = to.send(message);
                    }
                }
                Out::Close(conn) => {
                    self.outs.remove(&conn);
                }
                Out::Note(Note::Knock(_)) => {
                    let now = self.now();
                    for knock in self.room.knocks() {
                        let out = self.room.admit(now, knock.id, true);
                        self.apply(out);
                    }
                }
                Out::Note(Note::Joined(_)) => self.say("joined".into()),
                Out::Note(Note::Left(_)) => self.say("left".into()),
                Out::Note(Note::Paused(_)) => self.say("a guest paused".into()),
                Out::Note(Note::Resumed(_)) => self.say("a guest resumed".into()),
                Out::Note(_) | Out::Changed => {}
            }
        }
    }
}

/// Runs the room until `over` changes, then says goodbye.
async fn serve(host: link::Host, secret: [u8; 16], mut over: watch::Receiver<bool>, log: Log) {
    let (inbox, mut events) = mpsc::unbounded_channel();
    let mut room = Room {
        room: Host::new(HOST_NAME.into(), secret),
        deck: FixedDeck::new(),
        outs: HashMap::new(),
        log,
        opened: Instant::now(),
    };
    let next = Arc::new(AtomicU32::new(1));
    let mut tick = tokio::time::interval(TICK);
    loop {
        tokio::select! {
            knock = host.knock() => {
                let Some(knock) = knock else { break };
                let (next, inbox) = (next.clone(), inbox.clone());
                tokio::spawn(async move {
                    if let Some(link) = knock.finish().await {
                        attach(next.fetch_add(1, Ordering::Relaxed), link, inbox);
                    }
                });
            }
            Some(ev) = events.recv() => room.event(ev),
            _ = tick.tick() => room.tick(),
            _ = over.changed() => break,
        }
    }
    let bye = room.room.end();
    room.apply(bye);
    room.outs.clear();
    tokio::time::sleep(LAST_WORDS).await;
    host.close().await;
}

// ---------- the program ----------

fn options(args: &[String]) -> Result<link::Options, String> {
    let mut o = link::Options::default();
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--local" => {
                let addr = args.next().ok_or("--local needs an address")?;
                let addr: SocketAddr = addr.parse().map_err(|_| "--local needs ip:port")?;
                o.local = Some(addr);
            }
            "--relay-only" => o.relay_only = true,
            other => return Err(format!("unknown argument {other}")),
        }
    }
    if o.local.is_some() && o.relay_only {
        return Err("--local has no relay".into());
    }
    Ok(o)
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let options = options(&args)?;
    let host = link::Host::open(&options).await?;
    let mut secret = [0; 16];
    getrandom::fill(&mut secret)?;
    let invite = Invite {
        host_key: host.key(),
        secret,
        relay: host.relay().filter(|r| invite::is_valid_relay(r)),
        host_name: Some(HOST_NAME.into()),
        hidden: options.relay_only,
    };
    println!("invite: {}", invite.link()?);
    if options.local.is_some()
        && let Some(at) = host.local_addr()
    {
        println!("at: {at}");
    }
    // Ends with the process; the sender only keeps the room open.
    let (_open, over) = watch::channel(false);
    serve(host, secret, over, Arc::new(|line| println!("{line}"))).await;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use mixtape_room::deck::GuestDeck;
    use mixtape_room::guest::{self, End, Guest};
    use mixtape_room::wire::Refusal;

    const LIMIT: Duration = Duration::from_secs(10);
    const SECRET: [u8; 16] = [7; 16];

    /// A guest's player that does nothing: the test looks at what is said, not at what sounds.
    struct Deaf;

    impl GuestDeck for Deaf {
        fn spot(&self) -> Spot {
            Spot::default()
        }
        fn set_queue(&self, _items: Vec<(u64, TrackInfo)>) {}
        fn load(&self, _item: u64, _ms: u64, _play: bool) -> bool {
            true
        }
        fn play(&self) {}
        fn pause(&self) {}
        fn seek(&self, _ms: u64) {}
        fn set_speed(&self, _speed: f32) {}
        fn describe(&self, _tracks: &[TrackId]) -> Vec<TrackInfo> {
            Vec::new()
        }
    }

    struct Open {
        key: [u8; 32],
        at: SocketAddr,
        lines: Arc<Mutex<Vec<String>>>,
        over: watch::Sender<bool>,
        task: tokio::task::JoinHandle<()>,
    }

    fn local() -> link::Options {
        link::Options {
            local: Some(([127, 0, 0, 1], 0).into()),
            ..Default::default()
        }
    }

    async fn open() -> Open {
        let host = link::Host::open(&local()).await.unwrap();
        let (key, at) = (host.key(), host.local_addr().unwrap());
        let lines = Arc::new(Mutex::new(Vec::new()));
        let seen = lines.clone();
        let (over, stop) = watch::channel(false);
        let log: Log = Arc::new(move |line| seen.lock().unwrap().push(line));
        let task = tokio::spawn(serve(host, SECRET, stop, log));
        Open {
            key,
            at,
            lines,
            over,
            task,
        }
    }

    async fn hear(link: &mut link::Link) -> Message {
        let body = tokio::time::timeout(LIMIT, link.recv())
            .await
            .unwrap()
            .unwrap();
        wire::decode(&body).unwrap()
    }

    #[tokio::test]
    async fn a_guest_gets_in_receives_the_state_and_a_pong() {
        let room = open().await;
        let mut me = Guest::new(0, "Somebody".into(), "test".into(), SECRET);
        let guest = link::Guest::open(&local()).await.unwrap();
        let hello = wire::encode(&me.hello()).unwrap();
        let mut link = guest
            .connect_local(&room.key, room.at, &hello, LIMIT)
            .await
            .unwrap();

        let mut queue = 0;
        while !me.is_admitted() {
            let m = hear(&mut link).await;
            if let Message::State { queue: q, plan, .. } = &m {
                queue = q.len();
                assert!(plan.as_ref().is_some_and(|p| p.playing), "the plan runs");
            }
            me.message(1, m, &Deaf);
        }
        assert_eq!(queue, 3);
        link.send(&wire::encode(&Message::Ping { t1: 41 }).unwrap())
            .await
            .unwrap();
        loop {
            if let Message::Pong { t1, t2, t3 } = hear(&mut link).await {
                assert_eq!(t1, 41);
                assert!(t3 >= t2);
                break;
            }
        }
        link.send(
            &wire::encode(&Message::Bye {
                reason: wire::ByeReason::Left,
            })
            .unwrap(),
        )
        .await
        .unwrap();
        tokio::time::timeout(LIMIT, async {
            while !room
                .lines
                .lock()
                .unwrap()
                .iter()
                .any(|l| l.ends_with("left"))
            {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .unwrap();
        let lines = room.lines.lock().unwrap().join("\n");
        assert!(lines.contains("joined"));
        assert!(lines.contains("clock sample"));
        assert!(!lines.contains("Somebody"), "no names: {lines}");
        assert!(!lines.contains("127.0.0.1"), "no addresses: {lines}");
        room.over.send(true).unwrap();
        tokio::time::timeout(LIMIT, room.task)
            .await
            .unwrap()
            .unwrap();
    }

    #[tokio::test]
    async fn a_wrong_secret_is_refused() {
        let room = open().await;
        let mut me = Guest::new(0, "Stranger".into(), "test".into(), [8; 16]);
        let guest = link::Guest::open(&local()).await.unwrap();
        let hello = wire::encode(&me.hello()).unwrap();
        let mut link = guest
            .connect_local(&room.key, room.at, &hello, LIMIT)
            .await
            .unwrap();
        let out = me.message(1, hear(&mut link).await, &Deaf);
        assert_eq!(out, vec![guest::Out::Over(End::Refused(Refusal::Secret))]);
        assert!(!me.is_admitted());
        assert!(
            !room
                .lines
                .lock()
                .unwrap()
                .iter()
                .any(|l| l.ends_with("joined"))
        );
        room.over.send(true).unwrap();
        tokio::time::timeout(LIMIT, room.task)
            .await
            .unwrap()
            .unwrap();
    }

    #[test]
    fn arguments() {
        let of = |a: &[&str]| options(&a.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>());
        assert!(of(&[]).unwrap().local.is_none());
        assert!(of(&["--relay-only"]).unwrap().relay_only);
        assert_eq!(
            of(&["--local", "127.0.0.1:45000"])
                .unwrap()
                .local
                .unwrap()
                .port(),
            45000
        );
        for bad in [
            &["--local"][..],
            &["--local", "here"],
            &["--fast"],
            &["--local", "127.0.0.1:1", "--relay-only"],
        ] {
            assert!(of(bad).is_err(), "{bad:?}");
        }
    }

    #[tokio::test(start_paused = true)]
    async fn the_fixed_queue_plays_round_and_stops_on_pause() {
        let deck = FixedDeck::new();
        assert_eq!(deck.spot().item, Some(1));
        tokio::time::advance(Duration::from_millis(TRACK_MS + 500)).await;
        assert_eq!((deck.spot().item, deck.spot().pos_ms), (Some(2), 500));
        assert_eq!(deck.queue().len(), 2);
        deck.pause();
        tokio::time::advance(Duration::from_secs(1_000)).await;
        assert_eq!(
            (deck.spot().state, deck.spot().pos_ms),
            (Playing::Paused, 500)
        );
        deck.jump(3);
        deck.next();
        assert_eq!(deck.spot().item, Some(1), "after the last comes the first");
        deck.seek(u64::MAX);
        assert_eq!(deck.spot().pos_ms, TRACK_MS - 1);
        deck.jump(99);
        assert_eq!(deck.spot().item, Some(1));
    }
}
