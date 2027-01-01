//! A whole room on virtual time: a host, guests, simulated players and connections with delay.

use mixtape_core::TrackId;
use mixtape_room::deck::{GuestDeck, HostDeck, Note, Playing, Spot};
use mixtape_room::guest::{self, End, Guest, Press};
use mixtape_room::host::{self, Host};
use mixtape_room::wire::{self, ByeReason, Listening, Message, Refusal, Rights, Secret, TrackInfo};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};

const SECRET: [u8; 16] = [7; 16];
const STEP: u64 = 20;
const LONG: u64 = 60_000;

fn track(id: &str) -> TrackInfo {
    TrackInfo {
        id: TrackId::new(id),
        title: format!("title {id}"),
        artists: vec!["artist".into()],
        album: None,
        duration_ms: Some(LONG),
        host_only: false,
    }
}

/// `trk00000001` and so on: 11 characters, as YouTube's.
fn yt(n: u64) -> String {
    format!("trk{n:08}")
}

#[derive(Default)]
struct Sim {
    queue: Vec<(u64, TrackInfo)>,
    at: Option<usize>,
    state: Playing,
    pos: u64,
    /// Until the sound of a load or seek comes.
    silent: u64,
    load_ms: u64,
    seek_ms: u64,
    broken: HashSet<String>,
    next_item: u64,
    loads: u32,
    seeks: u32,
    net: Option<Net>,
    /// Times the sound stopped, whatever the reason.
    gaps: u32,
    /// What it plays per second, in thousandths above or below; fractions of a step are kept.
    speed: i64,
    owed: i64,
    /// No audio device: nothing is ever heard.
    mute: bool,
}

/// A stream as the real player has it: found first («loading»), said to play before there is any
/// sound, then «stalled» until enough of it is there.
#[derive(Clone, Default)]
struct Net {
    /// To find the stream of an item.
    find_ms: u64,
    /// How much sound comes in a second, in ms.
    speed: u64,
    finding: u64,
    from: u64,
    to: u64,
    /// The player's word and the sound.
    wanted: bool,
    sounding: bool,
    /// The network is gone until then.
    dead: u64,
}

impl Sim {
    /// How much of the track goes by in `ms`.
    fn played(owed: &mut i64, speed: i64, ms: u64) -> u64 {
        *owed += ms as i64 * speed;
        let more = *owed / 1_000;
        *owed -= more * 1_000;
        ms.saturating_add_signed(more)
    }

    fn run_net(&mut self, ms: u64) {
        let was = self.net.as_ref().is_some_and(|n| n.sounding);
        let Some(n) = self.net.as_mut() else { return };
        if self.at.is_none() || matches!(self.state, Playing::Idle | Playing::Failed) {
            return;
        }
        if n.dead > 0 {
            n.dead = n.dead.saturating_sub(ms);
        } else if n.finding > 0 {
            n.finding = n.finding.saturating_sub(ms);
            if n.finding == 0 {
                (n.from, n.to) = (self.pos, self.pos);
                if n.wanted {
                    self.state = Playing::Playing;
                }
            }
            return;
        } else {
            n.to = (n.to + n.speed * ms / 1000).min(LONG);
        }
        if !n.wanted || n.finding > 0 {
            return;
        }
        let ahead = n.to.saturating_sub(self.pos);
        if !n.sounding {
            if ahead < 1_000 && n.to < LONG {
                // One look at «playing» without a sound, as the engine has it.
                self.state = Playing::Stalled;
                return;
            }
            n.sounding = true;
        }
        if ahead < ms && n.to < LONG {
            n.sounding = false;
            self.state = Playing::Stalled;
        } else {
            self.state = Playing::Playing;
            self.pos += Self::played(&mut self.owed, self.speed, ms);
        }
        if self.pos >= LONG {
            let at = self.at.unwrap_or(0);
            if at + 1 < self.queue.len() {
                // The next one was fetched in advance.
                self.at = Some(at + 1);
                self.pos = 0;
                (n.from, n.to) = (0, 5_000);
            } else {
                self.state = Playing::Idle;
                self.pos = 0;
            }
        }
        if was && !n.sounding {
            self.gaps += 1;
        }
    }

    fn hush(&mut self) {
        if let Some(n) = self.net.as_mut()
            && std::mem::take(&mut n.sounding)
        {
            self.gaps += 1;
        }
    }
}

#[derive(Default)]
struct Deck(RefCell<Sim>);

impl Deck {
    fn host(n: u64) -> Self {
        let d = Self::default();
        {
            let mut s = d.0.borrow_mut();
            s.queue = (1..=n).map(|i| (i, track(&yt(i)))).collect();
            s.next_item = n + 1;
            s.at = Some(0);
            s.state = Playing::Playing;
            s.load_ms = 300;
            s.seek_ms = 50;
        }
        d
    }

    fn guest(load_ms: u64, seek_ms: u64) -> Self {
        let d = Self::default();
        d.0.borrow_mut().load_ms = load_ms;
        d.0.borrow_mut().seek_ms = seek_ms;
        d
    }

    /// The same over a network.
    fn online(self, find_ms: u64, speed: u64) -> Self {
        {
            let mut s = self.0.borrow_mut();
            let wanted = s.state == Playing::Playing;
            s.net = Some(Net { find_ms, speed, wanted, sounding: wanted, to: 5_000, ..Net::default() });
        }
        self
    }

    fn dead(&self, ms: u64) {
        let mut s = self.0.borrow_mut();
        let pos = s.pos;
        let n = s.net.as_mut().unwrap();
        (n.dead, n.to) = (ms, pos + 100);
    }

    fn gaps(&self) -> u32 {
        self.0.borrow().gaps
    }

    fn run(&self, ms: u64) {
        let mut s = self.0.borrow_mut();
        if s.net.is_some() {
            return s.run_net(ms);
        }
        if !matches!(s.state, Playing::Playing | Playing::Loading) {
            return;
        }
        if s.silent > 0 {
            s.silent = s.silent.saturating_sub(ms);
            return;
        }
        s.state = Playing::Playing;
        let speed = s.speed;
        let played = Sim::played(&mut s.owed, speed, ms);
        s.pos += played;
        let Some(at) = s.at else { return };
        if s.pos >= LONG {
            if at + 1 < s.queue.len() {
                s.at = Some(at + 1);
                s.pos -= LONG;
            } else {
                s.state = Playing::Idle;
                s.pos = 0;
            }
        }
    }

    fn start(&self, item: u64, ms: u64, play: bool) -> bool {
        let mut s = self.0.borrow_mut();
        let Some(at) = s.queue.iter().position(|(i, _)| *i == item) else { return false };
        s.at = Some(at);
        s.pos = ms;
        s.loads += 1;
        s.silent = s.load_ms;
        s.state = if s.broken.contains(s.queue[at].1.id.as_str()) {
            Playing::Failed
        } else if play {
            Playing::Loading
        } else {
            Playing::Paused
        };
        s.hush();
        if let Some(n) = s.net.as_mut() {
            n.wanted = play;
            n.finding = n.find_ms;
        }
        true
    }

    fn see(&self) -> Spot {
        let s = self.0.borrow();
        Spot {
            item: s.at.and_then(|a| s.queue.get(a)).map(|(i, _)| *i),
            state: s.state,
            pos_ms: s.pos,
            duration_ms: LONG,
            heard: !s.mute && s.net.as_ref().map_or(s.silent == 0, |n| n.sounding || s.state == Playing::Paused),
            live: false,
        }
    }

    fn go(&self, ms: u64) {
        let mut s = self.0.borrow_mut();
        s.pos = ms;
        // Not there yet: it will only begin elsewhere.
        if s.state == Playing::Loading {
            return;
        }
        s.seeks += 1;
        s.silent = s.seek_ms;
        s.hush();
        if let Some(n) = s.net.as_mut()
            && !(n.from..=n.to).contains(&ms)
        {
            (n.from, n.to) = (ms, ms);
        }
    }

    fn set(&self, state: Playing) {
        let mut s = self.0.borrow_mut();
        if let Some(n) = s.net.as_mut() {
            n.wanted = state == Playing::Playing;
            if !n.wanted {
                s.hush();
            } else if s.net.as_ref().is_some_and(|n| n.finding > 0) {
                s.state = Playing::Loading;
                return;
            }
        }
        s.state = state;
    }
}

impl HostDeck for Deck {
    fn spot(&self) -> Spot {
        self.see()
    }
    fn queue(&self) -> Vec<(u64, TrackInfo)> {
        let s = self.0.borrow();
        s.queue.iter().skip(s.at.unwrap_or(usize::MAX)).take(100).cloned().collect()
    }
    fn all_items(&self) -> HashSet<u64> {
        self.0.borrow().queue.iter().map(|(i, _)| *i).collect()
    }
    fn play(&self) {
        self.set(Playing::Playing);
    }
    fn pause(&self) {
        self.set(Playing::Paused);
    }
    fn seek(&self, ms: u64) {
        self.go(ms);
    }
    fn next(&self) {
        let next = {
            let s = self.0.borrow();
            s.at.and_then(|a| s.queue.get(a + 1)).map(|(i, _)| *i)
        };
        if let Some(i) = next {
            self.start(i, 0, true);
        }
    }
    fn jump(&self, item: u64) {
        self.start(item, 0, true);
    }
    fn remove(&self, item: u64) {
        self.0.borrow_mut().queue.retain(|(i, _)| *i != item);
    }
    fn place(&self, item: u64, after: Option<u64>) {
        let mut s = self.0.borrow_mut();
        let from = s.queue.iter().position(|(i, _)| *i == item).unwrap();
        let moved = s.queue.remove(from);
        let to = match after {
            Some(a) => s.queue.iter().position(|(i, _)| *i == a).unwrap() + 1,
            None => s.at.unwrap() + 1,
        };
        s.queue.insert(to, moved);
    }
    fn add(&self, tracks: Vec<TrackInfo>, next: bool) -> Vec<u64> {
        let mut s = self.0.borrow_mut();
        let to = if next { s.at.map_or(0, |a| a + 1) } else { s.queue.len() };
        let mut items = Vec::new();
        for (to, t) in (to..).zip(tracks) {
            let item = s.next_item;
            s.next_item += 1;
            s.queue.insert(to, (item, t));
            items.push(item);
        }
        items
    }
}

impl GuestDeck for Deck {
    fn spot(&self) -> Spot {
        self.see()
    }
    fn set_queue(&self, items: Vec<(u64, TrackInfo)>) {
        let here = self.see().item;
        let mut s = self.0.borrow_mut();
        s.queue = items;
        s.at = s.queue.iter().position(|(i, _)| Some(*i) == here);
        if s.at.is_none() {
            s.state = Playing::Idle;
        }
    }
    fn load(&self, item: u64, ms: u64, play: bool) -> bool {
        self.start(item, ms, play)
    }
    fn play(&self) {
        if self.see().state != Playing::Failed {
            self.set(Playing::Playing);
        }
    }
    fn pause(&self) {
        self.set(Playing::Paused);
    }
    fn seek(&self, ms: u64) {
        self.go(ms);
    }
    fn set_speed(&self, speed: f32) {
        self.0.borrow_mut().speed = ((speed - 1.0) * 100_000.0).round() as i64 / 100;
    }
    fn describe(&self, tracks: &[TrackId]) -> Vec<TrackInfo> {
        tracks.iter().map(|t| track(t.as_str())).collect()
    }
}

struct Member {
    guest: Guest,
    deck: Deck,
    key: [u8; 32],
    conn: Option<u32>,
    /// One way.
    delay: u64,
    joined_at: u64,
    over: Option<End>,
    notes: Vec<Note>,
    /// Nothing gets through either way, and neither side is told: a phone in flight mode.
    hole: bool,
    /// Links he dropped as silent.
    silent: u32,
    /// The room's time of the last message that reached him, and of his last that reached the host.
    got: u64,
    told: u64,
    /// The longest either side went without hearing the other.
    longest: u64,
}

/// A host who lets people in by hand.
fn asking(name: &str) -> Host {
    let mut h = Host::new(name.into(), SECRET);
    h.set_ask_first(0, true);
    h
}

struct Room {
    now: u64,
    host: Host,
    deck: Deck,
    members: Vec<Member>,
    /// (due, to the host?, conn, message)
    air: Vec<(u64, bool, u32, Message)>,
    next_conn: u32,
    notes: Vec<Note>,
    closed: HashSet<u32>,
}

impl Room {
    fn new(tracks: u64) -> Self {
        Self {
            now: 0,
            host: asking("Host"),
            deck: Deck::host(tracks),
            members: Vec::new(),
            air: Vec::new(),
            next_conn: 100,
            notes: Vec::new(),
            closed: HashSet::new(),
        }
    }

    /// Through the real encoder, as on the wire.
    fn send(&mut self, delay: u64, to_host: bool, conn: u32, m: &Message) {
        let m = wire::decode(&wire::encode(m).expect("encodes")).expect("decodes");
        self.air.push((self.now + delay, to_host, conn, m));
    }

    fn connect(&mut self, i: usize) {
        self.next_conn += 1;
        let conn = self.next_conn;
        let key = self.members[i].key;
        let out = self.host.connected(self.now, conn, key, false);
        self.host_out(out);
        let m = &mut self.members[i];
        m.conn = Some(conn);
        let local = self.now - m.joined_at;
        m.guest.connected(local);
        let (hello, delay) = (m.guest.hello(), m.delay);
        self.send(delay, true, conn, &hello);
    }

    fn join(&mut self, name: &str, delay: u64, deck: Deck) -> usize {
        self.join_with(name, delay, deck, SECRET)
    }

    fn join_with(&mut self, name: &str, delay: u64, deck: Deck, secret: [u8; 16]) -> usize {
        let i = self.members.len();
        self.members.push(Member {
            guest: Guest::new(0, name.into(), "0.0.0".into(), secret),
            deck,
            key: [i as u8 + 1; 32],
            conn: None,
            delay,
            joined_at: self.now,
            over: None,
            notes: Vec::new(),
            hole: false,
            silent: 0,
            got: 0,
            told: 0,
            longest: 0,
        });
        self.connect(i);
        i
    }

    fn cut(&mut self, i: usize) {
        let conn = self.members[i].conn.take().unwrap();
        self.air.retain(|(_, _, c, _)| *c != conn);
        let out = self.host.gone(self.now, conn);
        self.host_out(out);
        let local = self.now - self.members[i].joined_at;
        let out = self.members[i].guest.lost(local);
        self.guest_out(i, out);
    }

    fn host_out(&mut self, out: Vec<host::Out>) {
        for o in out {
            match o {
                host::Out::Send(conn, m) => {
                    let delay = self.members.iter().find(|m| m.conn == Some(conn)).map_or(0, |m| m.delay);
                    self.send(delay, false, conn, &m);
                }
                host::Out::Close(conn) => {
                    self.closed.insert(conn);
                }
                host::Out::Note(n) => self.notes.push(n),
                host::Out::Changed => {}
            }
        }
    }

    fn guest_out(&mut self, i: usize, out: Vec<guest::Out>) {
        for o in out {
            match o {
                guest::Out::Send(m) => {
                    if let Some(conn) = self.members[i].conn {
                        let delay = self.members[i].delay;
                        self.send(delay, true, conn, &m);
                    }
                }
                guest::Out::Note(n) => self.members[i].notes.push(n),
                guest::Out::Over(e) => self.members[i].over = Some(e),
                // Dropped by him; the host is told nothing.
                guest::Out::Silent => {
                    self.members[i].conn = None;
                    self.members[i].silent += 1;
                }
                guest::Out::Admitted | guest::Out::Changed => {}
            }
        }
    }

    fn press(&mut self, i: usize, p: Press) {
        let m = &mut self.members[i];
        let out = m.guest.press(self.now - m.joined_at, p, &m.deck);
        self.guest_out(i, out);
    }

    fn step(&mut self) {
        self.now += STEP;
        self.deck.run(STEP);
        for m in &self.members {
            m.deck.run(STEP);
        }
        let (due, later): (Vec<_>, Vec<_>) = std::mem::take(&mut self.air).into_iter().partition(|a| a.0 <= self.now);
        self.air = later;
        for (_, to_host, conn, m) in due {
            if let Some(x) = self.members.iter_mut().find(|x| x.conn == Some(conn)) {
                if x.hole {
                    continue;
                }
                let last = if to_host { &mut x.told } else { &mut x.got };
                if *last > 0 && x.guest.is_admitted() {
                    x.longest = x.longest.max(self.now - *last);
                }
                *last = self.now;
            }
            if to_host {
                let out = self.host.message(self.now, conn, m, &self.deck);
                self.host_out(out);
            } else if let Some(i) = self.members.iter().position(|x| x.conn == Some(conn)) {
                let me = &mut self.members[i];
                let is_state = matches!(m, Message::State { .. });
                let out = me.guest.message(self.now - me.joined_at, m, &me.deck);
                if is_state {
                    me.deck.set_queue(me.guest.deck_queue());
                }
                self.guest_out(i, out);
            }
        }
        if self.now.is_multiple_of(100) {
            let out = self.host.tick(self.now, &self.deck);
            self.host_out(out);
            for i in 0..self.members.len() {
                let me = &mut self.members[i];
                if me.over.is_none() {
                    let out = me.guest.tick(self.now - me.joined_at, &me.deck);
                    self.guest_out(i, out);
                }
            }
        }
    }

    fn run(&mut self, ms: u64) {
        for _ in 0..ms / STEP {
            self.step();
        }
    }

    fn admit_all(&mut self) {
        for k in self.host.knocks() {
            let out = self.host.admit(self.now, k.id, true);
            self.host_out(out);
        }
    }

    /// A room with one guest who has been listening for a while.
    fn pair(tracks: u64, delay: u64) -> Self {
        let mut r = Self::new(tracks);
        r.run(5_000);
        r.join("Anna", delay, Deck::guest(700, 120));
        r.run(1_000);
        r.admit_all();
        r.run(8_000);
        r
    }

    fn apart(&self, i: usize) -> u64 {
        let (h, g) = (self.deck.see(), self.members[i].deck.see());
        assert_eq!(h.item, g.item, "the same item");
        h.pos_ms.abs_diff(g.pos_ms)
    }

    fn assert_together(&self, i: usize) {
        assert_eq!(self.members[i].deck.see().state, self.deck.see().state);
        // The rest goes without a jump: `what_is_left_goes_without_a_break`.
        assert!(self.apart(i) <= 1_000, "{} ms apart", self.apart(i));
    }
}

#[test]
fn a_guest_waits_to_be_let_in_and_then_listens_at_the_same_place() {
    let mut r = Room::new(3);
    r.run(20_000);
    let a = r.join("  Anna \n ", 60, Deck::guest(700, 120));
    r.run(3_000);
    assert_eq!(r.host.knocks()[0].name, "Anna");
    assert!(!r.members[a].guest.is_admitted());
    assert!(r.members[a].guest.members().is_empty(), "nothing is told before");
    assert_eq!(r.members[a].deck.0.borrow().loads, 0);
    r.admit_all();
    r.run(8_000);
    r.assert_together(a);
    assert_eq!(r.members[a].guest.members().len(), 2);
    assert_eq!(r.members[a].guest.me(), Some(1));
    assert_eq!(r.host.members()[1].state, Listening::Listening);
    assert_eq!(r.notes, [Note::Knock("Anna".into()), Note::Joined("Anna".into())]);
}

#[test]
fn a_wrong_secret_a_refusal_and_a_full_room_tell_nothing() {
    let mut r = Room::new(3);
    let bad = r.join_with("Eve", 10, Deck::guest(0, 0), [8; 16]);
    r.run(1_000);
    assert_eq!(r.members[bad].over, Some(End::Refused(Refusal::Secret)));
    assert!(r.host.knocks().is_empty());
    let no = r.join("Bob", 10, Deck::guest(0, 0));
    r.run(1_000);
    let id = r.host.knocks()[0].id;
    let out = r.host.admit(r.now, id, false);
    r.host_out(out);
    r.run(1_000);
    assert_eq!(r.members[no].over, Some(End::Refused(Refusal::Removed)));
    // The same device cannot ask again at once.
    r.members[no].over = None;
    r.connect(no);
    r.run(1_000);
    assert!(r.host.knocks().is_empty());
    for n in ["a", "b", "c"] {
        r.join(n, 10, Deck::guest(0, 0));
        r.run(500);
        r.admit_all();
    }
    let late = r.join("d", 10, Deck::guest(0, 0));
    r.run(1_000);
    assert_eq!(r.members[late].over, Some(End::Refused(Refusal::Full)));
    assert_eq!(r.host.members().len(), 4);
}

#[test]
fn strangers_time_out_and_cannot_pile_up() {
    let mut r = Room::new(1);
    for conn in 1..=4 {
        assert!(r.host.connected(0, conn, [conn as u8; 32], false).is_empty());
    }
    assert_eq!(r.host.connected(0, 5, [5; 32], false), [host::Out::Close(5)]);
    r.run(host::HELLO_MS + 200);
    assert_eq!(r.closed.len(), 4);
    let a = r.join("Anna", 10, Deck::guest(0, 0));
    r.run(host::ADMIT_MS + 1_000);
    assert!(r.host.knocks().is_empty());
    r.run(20_000);
    assert_eq!(r.members[a].over, Some(End::NoAnswer));
}

#[test]
fn everything_the_host_does_happens_for_the_guest() {
    let mut r = Room::pair(5, 80);
    r.deck.set(Playing::Paused);
    r.run(1_000);
    r.assert_together(0);
    r.deck.set(Playing::Playing);
    r.run(5_000);
    r.assert_together(0);
    r.deck.go(40_000);
    r.run(5_000);
    r.assert_together(0);
    r.deck.next();
    r.host.queue_changed();
    r.run(5_000);
    assert_eq!(r.deck.see().item, Some(2));
    r.assert_together(0);
    r.deck.jump(5);
    r.host.queue_changed();
    r.run(5_000);
    r.assert_together(0);
}

#[test]
fn a_track_ends_for_both_without_a_new_load() {
    let mut r = Room::pair(4, 80);
    let loads = r.members[0].deck.0.borrow().loads;
    r.run(170_000);
    assert_eq!(r.deck.see().item, Some(4), "three borders passed");
    r.assert_together(0);
    assert_eq!(r.members[0].deck.0.borrow().loads, loads, "gapless on both sides");
    // The end of the queue is an end for both.
    r.run(60_000);
    assert_eq!(r.deck.see().state, Playing::Idle);
    assert!(!matches!(r.members[0].deck.see().state, Playing::Playing | Playing::Loading));
}

#[test]
fn a_guest_controls_and_everybody_sees_who() {
    let mut r = Room::pair(5, 80);
    r.press(0, Press::Toggle);
    r.run(1_000);
    assert_eq!(r.deck.see().state, Playing::Paused);
    r.assert_together(0);
    r.press(0, Press::Toggle);
    r.run(1_000);
    r.press(0, Press::Seek(30_000));
    r.run(5_000);
    assert!(r.deck.see().pos_ms >= 30_000);
    r.assert_together(0);
    r.press(0, Press::Next);
    r.run(5_000);
    r.press(0, Press::Jump(4));
    r.run(5_000);
    assert_eq!(r.deck.see().item, Some(4));
    r.assert_together(0);
    let who = || "Anna".to_owned();
    assert_eq!(
        r.notes[2..],
        [Note::Paused(who()), Note::Resumed(who()), Note::Moved(who()), Note::Skipped(who()), Note::Picked(who())]
    );
}

#[test]
fn two_people_skip_the_same_track_once() {
    let mut r = Room::pair(6, 80);
    r.join("Bob", 90, Deck::guest(400, 50));
    r.run(1_000);
    r.admit_all();
    r.run(6_000);
    r.press(0, Press::Next);
    r.press(1, Press::Next);
    r.run(6_000);
    assert_eq!(r.deck.see().item, Some(2));
    r.assert_together(0);
    r.assert_together(1);
}

#[test]
fn a_guest_adds_tracks_with_his_name_and_the_music_goes_on() {
    let mut r = Room::pair(3, 80);
    let loads = r.members[0].deck.0.borrow().loads;
    let ids = |v: &[u64]| v.iter().map(|n| TrackId::new(yt(*n))).collect::<Vec<_>>();
    r.press(0, Press::Add { tracks: ids(&[50]), next: true });
    r.press(0, Press::Add { tracks: ids(&[60, 61]), next: false });
    r.run(1_500);
    let queue: Vec<&str> = r.members[0].guest.queue().iter().map(|q| q.track.id.as_str()).collect();
    assert_eq!(queue, [yt(1), yt(50), yt(2), yt(3), yt(60), yt(61)]);
    assert_eq!(r.members[0].guest.queue()[1].added_by.as_deref(), Some("Anna"));
    assert_eq!(r.members[0].guest.queue()[2].added_by, None);
    assert_eq!(r.members[0].deck.0.borrow().loads, loads);
    r.assert_together(0);
    // A file of the guest's own cannot be shared.
    r.press(0, Press::Add { tracks: vec![TrackId::new("local123")], next: true });
    r.run(500);
    assert_eq!(r.members[0].guest.queue().len(), 6);
    // Play a track: it comes next and the room goes to it.
    r.press(0, Press::PlayTracks(ids(&[70, 71])));
    r.run(5_000);
    assert_eq!(r.members[0].guest.queue()[0].track.id.as_str(), yt(70));
    r.assert_together(0);
    let item = r.members[0].guest.queue()[1].item;
    r.press(0, Press::Remove(item));
    r.run(1_000);
    assert!(r.members[0].guest.queue().iter().all(|q| q.item != item));
}

#[test]
fn moving_an_item_puts_it_after_the_one_named() {
    let mut r = Room::pair(4, 50);
    r.press(0, Press::Place(4, Some(1)));
    r.run(1_000);
    let order = |r: &Room| r.members[0].guest.queue().iter().map(|q| q.item).collect::<Vec<_>>();
    assert_eq!(order(&r), [1, 4, 2, 3]);
    r.press(0, Press::Place(3, None));
    r.run(1_000);
    assert_eq!(order(&r), [1, 3, 4, 2]);
    // The playing item and unknown ones stay.
    r.press(0, Press::Place(1, Some(2)));
    r.press(0, Press::Remove(1));
    r.press(0, Press::Remove(99));
    r.run(1_000);
    assert_eq!(order(&r), [1, 3, 4, 2]);
}

#[test]
fn with_host_only_a_guest_pauses_himself_and_may_still_add() {
    let mut r = Room::pair(3, 80);
    let out = r.host.set_host_only(true);
    r.host_out(out);
    r.run(500);
    assert!(!r.members[0].guest.may_control());
    for p in [Press::Next, Press::Seek(1), Press::Jump(3), Press::Remove(2)] {
        r.press(0, p);
    }
    r.run(1_000);
    assert_eq!(r.members[0].notes, vec![Note::HostOnly; 4]);
    assert_eq!(r.deck.see().item, Some(1));
    r.press(0, Press::Toggle);
    r.run(4_000);
    assert_eq!(r.deck.see().state, Playing::Playing, "the others play on");
    assert_eq!(r.members[0].deck.see().state, Playing::Paused);
    assert_eq!(r.host.members()[1].state, Listening::Paused);
    r.press(0, Press::Toggle);
    r.run(4_000);
    r.assert_together(0);
    r.press(0, Press::Add { tracks: vec![TrackId::new(yt(9))], next: false });
    r.run(1_000);
    assert_eq!(r.members[0].guest.queue().len(), 4);
}

#[test]
fn a_dishonest_guest_is_refused_by_the_host_too() {
    let mut r = Room::pair(3, 10);
    let out = r.host.set_host_only(true);
    r.host_out(out);
    let conn = r.members[0].conn.unwrap();
    let ask = |action| Message::Ask { id: 1, action };
    let out = r.host.message(r.now, conn, ask(wire::Action::Skip { item: 1 }), &r.deck);
    assert_eq!(out, [host::Out::Send(conn, Message::Answer { id: 1, result: wire::AskResult::Denied })]);
    let mut closed = false;
    for _ in 0..200 {
        let out = r.host.message(r.now, conn, ask(wire::Action::Pause { item: 1 }), &r.deck);
        closed |= out.contains(&host::Out::Close(conn));
    }
    assert!(closed, "a flood ends the connection");
    assert_eq!(r.deck.see().state, Playing::Playing);
}

#[test]
fn a_pause_that_is_the_guests_own_stays_his() {
    // The sleep timer, a call: the player stops by itself.
    let mut r = Room::pair(4, 80);
    r.members[0].deck.set(Playing::Paused);
    r.run(5_000);
    assert_eq!(r.members[0].deck.see().state, Playing::Paused, "not started again by the room");
    assert_eq!(r.deck.see().state, Playing::Playing);
    // Meanwhile the room goes on to another track.
    r.deck.next();
    r.run(5_000);
    r.press(0, Press::Play);
    r.run(6_000);
    r.assert_together(0);
}

#[test]
fn a_lost_connection_goes_unnoticed_by_the_music_and_needs_no_new_admission() {
    let mut r = Room::pair(4, 80);
    r.run(30_000);
    r.cut(0);
    assert!(r.members[0].guest.is_away());
    assert_eq!(r.host.members()[1].state, Listening::Offline);
    // Over a track's border.
    r.run(25_000);
    assert_eq!(r.members[0].deck.see().state, Playing::Playing);
    r.connect(0);
    r.run(6_000);
    assert!(r.host.knocks().is_empty());
    r.assert_together(0);
    assert_eq!(r.members[0].over, None);
}

#[test]
fn a_connection_that_stays_away_ends_the_room_for_the_guest() {
    let mut r = Room::pair(9, 80);
    r.cut(0);
    r.run(guest::RETURN_MS + 1_000);
    assert_eq!(r.members[0].over, Some(End::Lost));
    assert_eq!(r.host.members().len(), 1);
    assert_eq!(r.notes.last(), Some(&Note::Left("Anna".into())));
}

#[test]
fn a_new_connection_of_a_member_replaces_the_one_that_looks_alive() {
    let mut r = Room::pair(3, 20);
    let old = r.members[0].conn.unwrap();
    r.connect(0);
    r.run(1_000);
    assert!(r.closed.contains(&old));
    assert_eq!(r.host.members().len(), 2);
    let out = r.host.gone(r.now, old);
    assert!(out.is_empty(), "the late end of the old one changes nothing");
    r.run(4_000);
    r.assert_together(0);
}

#[test]
fn a_track_that_fails_for_the_guest_is_tried_again_and_then_waited_out() {
    let mut r = Room::pair(4, 80);
    r.deck.0.borrow_mut().queue.iter_mut().for_each(|(_, t)| t.duration_ms = Some(LONG));
    r.members[0].deck.0.borrow_mut().broken.insert(yt(2));
    let loads = r.members[0].deck.0.borrow().loads;
    r.deck.next();
    r.run(1_500);
    assert!(!r.members[0].guest.is_unavailable(), "not said after the first try");
    assert_eq!(r.host.members()[1].state, Listening::Loading);
    r.run(10_000);
    assert_eq!(r.members[0].deck.see().state, Playing::Failed);
    assert!(r.members[0].guest.is_unavailable());
    assert_eq!(r.host.members()[1].state, Listening::Unavailable);
    assert_eq!(r.deck.see().state, Playing::Playing);
    // Held there for five minutes: the tries end.
    r.deck.set(Playing::Paused);
    r.run(300_000);
    assert_eq!(r.members[0].deck.0.borrow().loads - loads, 1 + guest::RETRY_MS.len() as u32);
    r.deck.set(Playing::Playing);
    r.deck.next();
    r.run(5_000);
    r.assert_together(0);
    assert!(!r.members[0].guest.is_unavailable());
}

#[test]
fn a_track_that_loads_at_the_second_try_plays_at_the_common_place() {
    let mut r = Room::pair(4, 80);
    r.members[0].deck.0.borrow_mut().broken.insert(yt(2));
    r.deck.next();
    r.run(1_500);
    assert_eq!(r.members[0].deck.see().state, Playing::Failed);
    r.members[0].deck.0.borrow_mut().broken.clear();
    r.run(3_000);
    r.assert_together(0);
    assert_eq!(r.host.members()[1].state, Listening::Listening);
}

#[test]
fn a_new_connection_gives_a_failed_track_its_tries_back() {
    let mut r = Room::pair(4, 80);
    r.members[0].deck.0.borrow_mut().broken.insert(yt(2));
    r.deck.next();
    r.run(2_000);
    r.deck.set(Playing::Paused);
    r.run(200_000);
    let loads = r.members[0].deck.0.borrow().loads;
    r.cut(0);
    r.connect(0);
    r.run(4_000);
    assert_eq!(r.members[0].deck.0.borrow().loads, loads + 1);
}

#[test]
fn a_file_of_the_host_is_silent_for_guests() {
    let mut r = Room::pair(3, 80);
    r.deck.add(vec![track("local_file")], true);
    r.deck.next();
    r.host.queue_changed();
    r.run(4_000);
    assert!(r.members[0].guest.queue()[0].track.host_only);
    assert!(r.members[0].guest.is_unavailable());
    assert_ne!(r.members[0].deck.see().state, Playing::Playing);
    r.deck.next();
    r.host.queue_changed();
    r.run(5_000);
    r.assert_together(0);
}

#[test]
fn a_stall_of_the_host_does_not_stop_the_guest() {
    let mut r = Room::pair(3, 80);
    r.deck.set(Playing::Stalled);
    r.run(3_000);
    assert_eq!(r.members[0].deck.see().state, Playing::Playing);
    r.deck.set(Playing::Playing);
    r.run(6_000);
    r.assert_together(0);
}

#[test]
fn removing_a_member_and_ending_the_room() {
    let mut r = Room::pair(3, 20);
    r.join("Bob", 20, Deck::guest(100, 50));
    r.run(1_000);
    r.admit_all();
    r.run(1_000);
    let anna = r.host.members()[1].id;
    let out = r.host.remove(anna);
    r.host_out(out);
    r.run(1_000);
    assert_eq!(r.members[0].over, Some(End::Removed));
    assert!(r.host.remove(0).is_empty(), "not the host himself");
    let conn = r.members[1].conn.unwrap();
    let out = r.host.end();
    assert!(out.contains(&host::Out::Send(conn, Message::Bye { reason: ByeReason::Ended })));
    r.host_out(out);
    r.run(500);
    assert_eq!(r.members[1].over, Some(End::Ended));
}

#[test]
fn an_older_or_unknown_member_is_told_so() {
    let mut r = Room::new(1);
    r.host.connected(0, 1, [1; 32], false);
    let hello = Message::Hello { rev: 0, app: String::new(), name: "x".into(), secret: Secret::new(SECRET), beats: true };
    let out = r.host.message(0, 1, hello, &r.deck);
    assert!(matches!(out[0], host::Out::Send(1, Message::Refused { reason: Refusal::Version, .. })));
    // An unknown message changes nothing.
    let mut r = Room::pair(2, 20);
    let conn = r.members[0].conn.unwrap();
    assert!(r.host.message(r.now, conn, Message::Unknown, &r.deck).is_empty());
}

#[test]
fn a_guest_tells_where_the_room_is() {
    let stranger = Guest::new(0, "a".into(), "0".into(), SECRET);
    assert_eq!((stranger.place(0), stranger.plan()), (None, None), "no clock and no plan yet");
    let mut r = Room::pair(3, 20);
    let m = &r.members[0];
    let place = m.guest.place(r.now - m.joined_at).unwrap();
    let host = r.deck.see();
    assert!(place.abs_diff(host.pos_ms) <= 100, "{place} and the host at {}", host.pos_ms);
    assert_eq!(m.guest.plan().map(|p| p.item), host.item);
    // His own pause does not stop the room.
    let now = r.now - m.joined_at;
    let m = &mut r.members[0];
    m.guest.press(now, Press::Pause, &m.deck);
    r.run(5_000);
    let m = &r.members[0];
    let later = m.guest.place(r.now - m.joined_at).unwrap();
    assert!(later.abs_diff(r.deck.see().pos_ms) <= 100, "{later}");
}

#[test]
fn long_foreign_titles_still_fit_into_a_message() {
    let mut r = Room::new(100);
    for (_, t) in &mut r.deck.0.borrow_mut().queue {
        t.title = "Ї".repeat(300);
        t.artists = vec!["Щ".repeat(300); 20];
    }
    let a = r.join("Anna", 20, Deck::guest(300, 50));
    r.run(1_000);
    r.admit_all();
    r.run(5_000);
    let n = r.members[a].guest.queue().len();
    assert!((2..100).contains(&n), "{n}");
    r.assert_together(a);
}

#[test]
fn a_long_evening_with_random_actions_ends_together() {
    for seed in 1..=6u64 {
        let mut x = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15);
        let mut rnd = move |n: u64| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x % n
        };
        let mut r = Room::pair(40, 20 + rnd(150));
        r.join("Bob", 20 + rnd(150), Deck::guest(200 + rnd(1_500), 50 + rnd(300)));
        r.run(1_000);
        r.admit_all();
        r.run(6_000);
        for _ in 0..60 {
            let who = rnd(2) as usize;
            match rnd(9) {
                0 => r.press(who, Press::Toggle),
                1 => r.press(who, Press::Next),
                2 => r.press(who, Press::Seek(rnd(LONG))),
                3 => r.press(who, Press::Add { tracks: vec![TrackId::new(yt(100 + rnd(900)))], next: rnd(2) == 0 }),
                4 => {
                    let q: Vec<u64> = r.members[who].guest.queue().iter().map(|q| q.item).collect();
                    if q.len() > 3 {
                        r.press(who, Press::Place(q[3], Some(q[1])));
                    }
                }
                5 => r.deck.go(rnd(LONG)),
                6 if r.members[who].conn.is_some() => {
                    r.cut(who);
                    r.run(rnd(20_000));
                    r.connect(who);
                }
                _ => {}
            }
            r.host.queue_changed();
            r.run(rnd(6_000));
        }
        if r.deck.see().state == Playing::Paused {
            r.deck.set(Playing::Playing);
        }
        r.deck.go(1_000);
        r.run(15_000);
        assert_eq!(r.deck.see().state, Playing::Playing, "seed {seed}");
        let of = |g: &Guest| g.queue().iter().map(|q| q.item).collect::<Vec<_>>();
        assert_eq!(of(&r.members[0].guest), of(&r.members[1].guest), "seed {seed}");
        r.assert_together(0);
        r.assert_together(1);
    }
}

#[test]
fn few_corrections_in_a_quiet_hour() {
    let mut r = Room::pair(70, 120);
    let (loads, seeks) = {
        let s = r.members[0].deck.0.borrow();
        (s.loads, s.seeks)
    };
    let mut apart = 0u32;
    for _ in 0..3_600 {
        r.run(1_000);
        let (h, g) = (r.deck.see(), r.members[0].deck.see());
        if h.item != g.item || h.pos_ms.abs_diff(g.pos_ms) > 300 {
            apart += 1;
        }
    }
    let s = r.members[0].deck.0.borrow();
    assert!(apart < 180, "{apart} of 3600 seconds apart");
    assert_eq!(s.loads, loads);
    assert!(s.seeks - seeks <= 60, "{} seeks", s.seeks - seeks);
}

#[test]
fn rights_the_guest_does_not_know_are_the_hosts() {
    let mut r = Room::pair(2, 20);
    let conn = r.members[0].conn.unwrap();
    let state = Message::State {
        rev: 1,
        epoch: 1,
        revision: 999,
        queue: vec![],
        plan: None,
        members: vec![],
        you: None,
        rights: Rights::Unknown,
    };
    r.send(0, false, conn, &state);
    r.run(100);
    assert!(!r.members[0].guest.may_control());
    let _: HashMap<u64, String> = r.host.added_by().clone();
}

#[test]
fn a_long_queue_of_the_host_takes_tracks_of_guests() {
    let mut r = Room::pair(400, 50);
    let one = |n: u64| vec![TrackId::new(yt(n))];
    r.press(0, Press::PlayTracks(one(900)));
    r.run(5_000);
    assert_eq!(r.members[0].guest.queue()[0].track.id.as_str(), yt(900));
    r.assert_together(0);
    // Beyond the part that is sent: the name is kept until the item comes near.
    r.press(0, Press::Add { tracks: one(901), next: false });
    r.run(1_000);
    r.host.queue_changed();
    r.run(1_000);
    assert!(r.host.added_by().values().any(|n| n == "Anna"));
}

#[test]
fn a_refused_addition_does_not_skip_the_rooms_track() {
    let mut r = Room::pair(5, 50);
    let many = |from: u64| (from..from + 50).map(|n| TrackId::new(yt(n))).collect::<Vec<_>>();
    for n in 0..10 {
        r.press(0, Press::Add { tracks: many(1_000 + n * 50), next: false });
        r.run(1_000);
    }
    let before = r.deck.see().item;
    r.press(0, Press::PlayTracks(many(9_000)));
    r.run(2_000);
    assert_eq!(r.members[0].notes, [Note::QueueFull]);
    assert_eq!(r.deck.see().item, before);
}

#[test]
fn a_timer_that_stops_at_the_next_track_is_the_guests_own_pause() {
    let mut r = Room::pair(4, 80);
    // The guest's player waits at the start of the next item while the host finishes this one.
    r.members[0].deck.start(2, 0, false);
    r.run(3_000);
    assert_eq!(r.members[0].deck.see().state, Playing::Paused);
    r.run(70_000);
    assert_eq!(r.members[0].deck.see().state, Playing::Paused, "asleep for the rest of the evening");
}

#[test]
fn a_guest_without_a_connection_can_pause_and_go_on() {
    let mut r = Room::pair(4, 80);
    r.cut(0);
    r.press(0, Press::Toggle);
    assert_eq!(r.members[0].deck.see().state, Playing::Paused);
    r.press(0, Press::Toggle);
    assert_eq!(r.members[0].deck.see().state, Playing::Playing);
    r.connect(0);
    r.run(6_000);
    r.assert_together(0);
}

// ---------- a pause made by the system (plan-phone D2) ----------

fn asks(r: &Room) -> usize {
    r.air.iter().filter(|a| a.1 && matches!(a.3, Message::Ask { .. })).count()
}

/// Presses and returns how many requests went to the host.
fn pressed_asks(r: &mut Room, p: Press) -> usize {
    let before = asks(r);
    r.press(0, p);
    asks(r) - before
}

fn state_of(r: &Room) -> Playing {
    r.members[0].deck.see().state
}

#[test]
fn aside_stops_one_member_whatever_his_rights_and_asks_nobody() {
    let mut r = Room::pair(4, 80);
    assert!(r.members[0].guest.may_control());
    assert_eq!(pressed_asks(&mut r, Press::Aside), 0);
    assert_eq!(state_of(&r), Playing::Paused, "at once");
    r.run(5_000);
    assert_eq!(state_of(&r), Playing::Paused);
    assert_eq!(r.deck.see().state, Playing::Playing, "the others play on");
    assert_eq!(r.host.members()[1].state, Listening::Paused);
    assert!(r.members[0].guest.is_aside());
    assert_eq!(pressed_asks(&mut r, Press::Back), 0);
    r.run(6_000);
    r.assert_together(0);
    assert!(!r.members[0].guest.is_aside());
    assert_eq!(r.notes.iter().filter(|n| matches!(n, Note::Paused(_) | Note::Resumed(_))).count(), 0);
}

#[test]
fn aside_twice_and_back_twice_are_one_each() {
    let mut r = Room::pair(4, 80);
    r.press(0, Press::Aside);
    r.press(0, Press::Aside);
    assert!(r.members[0].guest.is_aside(), "still his to take");
    r.run(2_000);
    r.press(0, Press::Back);
    r.press(0, Press::Back);
    r.run(6_000);
    r.assert_together(0);
}

#[test]
fn aside_holds_while_loading() {
    let mut r = Room::pair(4, 80);
    {
        // The guest's player is still opening its track.
        let mut s = r.members[0].deck.0.borrow_mut();
        s.state = Playing::Loading;
        s.silent = 700;
    }
    r.press(0, Press::Aside);
    assert_eq!(state_of(&r), Playing::Paused);
    r.run(5_000);
    assert_eq!(state_of(&r), Playing::Paused);
    r.press(0, Press::Back);
    r.run(6_000);
    r.assert_together(0);
}

#[test]
fn aside_and_back_while_away_need_no_host() {
    let mut r = Room::pair(4, 80);
    r.cut(0);
    r.press(0, Press::Aside);
    assert_eq!(state_of(&r), Playing::Paused);
    r.run(2_000);
    r.press(0, Press::Back);
    r.run(1_000);
    assert!(matches!(state_of(&r), Playing::Loading | Playing::Playing), "goes on alone");
    // Aside across the return: still stopped after it, until the system gives the sound back.
    r.press(0, Press::Aside);
    r.connect(0);
    r.run(5_000);
    assert_eq!(state_of(&r), Playing::Paused);
    r.press(0, Press::Back);
    r.run(6_000);
    r.assert_together(0);
}

#[test]
fn aside_with_a_track_that_cannot_play_here() {
    let mut r = Room::pair(4, 80);
    r.members[0].deck.0.borrow_mut().broken.insert(yt(2));
    r.deck.next();
    r.run(5_000);
    assert_eq!(state_of(&r), Playing::Failed);
    r.press(0, Press::Aside);
    r.run(2_000);
    assert_eq!(r.host.members()[1].state, Listening::Paused);
    r.press(0, Press::Back);
    r.run(3_000);
    r.deck.next();
    r.run(6_000);
    r.assert_together(0);
}

#[test]
fn back_in_a_room_paused_meanwhile_starts_nothing_and_asks_nobody() {
    let mut r = Room::pair(4, 80);
    r.press(0, Press::Aside);
    r.run(1_000);
    r.deck.set(Playing::Paused);
    r.run(3_000);
    assert_eq!(pressed_asks(&mut r, Press::Back), 0);
    r.run(5_000);
    assert_eq!(state_of(&r), Playing::Paused);
    assert_eq!(r.deck.see().state, Playing::Paused, "not started for the others");
    // The room goes on: so does he, without having done anything.
    r.deck.set(Playing::Playing);
    r.run(6_000);
    r.assert_together(0);
}

#[test]
fn back_without_aside_does_nothing() {
    let mut r = Room::pair(4, 80);
    let loads = r.members[0].deck.0.borrow().loads;
    r.press(0, Press::Back);
    assert_eq!(r.members[0].deck.0.borrow().loads, loads);
    r.assert_together(0);
    // His own pause is not the system's to end.
    let out = r.host.set_host_only(true);
    r.host_out(out);
    r.run(500);
    r.press(0, Press::Pause);
    r.press(0, Press::Aside);
    assert!(!r.members[0].guest.is_aside(), "nothing of his changes");
    r.press(0, Press::Back);
    r.run(5_000);
    assert_eq!(state_of(&r), Playing::Paused);
}

#[test]
fn a_call_in_a_paused_room_stays_silent_though_somebody_resumes_it() {
    let mut r = Room::pair(4, 80);
    r.deck.set(Playing::Paused);
    r.run(3_000);
    assert_eq!(pressed_asks(&mut r, Press::Aside), 0);
    assert!(r.members[0].guest.is_aside(), "his to hold though the room stands");
    r.deck.set(Playing::Playing);
    r.run(6_000);
    assert_eq!(state_of(&r), Playing::Paused);
    assert_eq!(pressed_asks(&mut r, Press::Back), 0);
    r.run(6_000);
    r.assert_together(0);
}

#[test]
fn a_call_after_the_sleep_timer_changes_nothing_and_asks_nobody() {
    let mut r = Room::pair(4, 80);
    assert!(r.members[0].guest.may_control());
    // The timer stops his player, past the room.
    r.members[0].deck.set(Playing::Paused);
    r.run(2_000);
    assert_eq!(pressed_asks(&mut r, Press::Aside), 0);
    assert!(!r.members[0].guest.is_aside(), "the pause stays the timer's");
    assert_eq!(pressed_asks(&mut r, Press::Back), 0);
    r.run(5_000);
    assert_eq!(state_of(&r), Playing::Paused);
    assert_eq!(r.deck.see().state, Playing::Playing);
}

#[test]
fn toggle_after_aside_behaves_as_always() {
    let mut r = Room::pair(4, 80);
    r.press(0, Press::Aside);
    r.run(3_000);
    assert_eq!(pressed_asks(&mut r, Press::Toggle), 0, "his own pause ends by itself");
    assert!(!r.members[0].guest.is_aside());
    r.run(6_000);
    r.assert_together(0);
}

#[test]
fn his_own_pause_during_aside_outlasts_it() {
    let mut r = Room::pair(4, 80);
    r.press(0, Press::Aside);
    assert_eq!(pressed_asks(&mut r, Press::Pause), 1, "with rights it is the room's pause");
    r.run(3_000);
    assert_eq!(r.deck.see().state, Playing::Paused);
    r.press(0, Press::Back);
    r.run(1_000);
    r.deck.set(Playing::Playing);
    r.run(5_000);
    assert_eq!(state_of(&r), Playing::Paused, "he paused: nothing brings him back");
}

#[test]
fn a_track_change_during_aside_is_followed_on_the_way_back() {
    let mut r = Room::pair(4, 80);
    r.press(0, Press::Aside);
    let loads = r.members[0].deck.0.borrow().loads;
    r.deck.next();
    r.run(5_000);
    assert_eq!(r.members[0].deck.0.borrow().loads, loads, "nothing is opened meanwhile");
    r.press(0, Press::Back);
    r.run(6_000);
    assert_eq!(r.members[0].deck.see().item, Some(2));
    r.assert_together(0);
}

#[test]
fn a_kept_pause_is_not_ended_by_back_and_nobody_steps_aside_before_admission() {
    let mut r = Room::pair(4, 80);
    r.press(0, Press::Aside);
    r.members[0].guest.keep_pause();
    r.press(0, Press::Back);
    r.run(5_000);
    assert_eq!(state_of(&r), Playing::Paused);

    let mut r = Room::new(3);
    let a = r.join("Anna", 50, Deck::guest(700, 120));
    r.run(1_000);
    r.press(a, Press::Aside);
    assert!(!r.members[a].guest.is_aside());
}

// ---------- the silence rule ----------

impl Room {
    /// Lets the time run up to `at` of the room's clock.
    fn until(&mut self, at: u64) {
        while self.now < at {
            self.step();
        }
    }
}

#[test]
fn a_quiet_room_that_lives_is_never_taken_for_dead() {
    // A paused host, and one with nothing to play at all: no plan goes out then.
    for tracks in [3, 0] {
        let mut r = Room::pair(tracks, 80);
        r.deck.set(Playing::Paused);
        r.run(8_000);
        r.members[0].longest = 0;
        r.run(10 * 60_000);
        let m = &r.members[0];
        assert!(m.longest <= mixtape_room::clock::PING_MS + 300, "{} ms of silence, {tracks} tracks", m.longest);
        assert_eq!((m.silent, m.over, m.guest.is_away()), (0, None, false), "{tracks} tracks");
        assert!(r.closed.is_empty());
        assert_ne!(r.host.members()[1].state, Listening::Offline);
    }
}

#[test]
fn a_guest_drops_a_silent_link_after_25_seconds_and_comes_back() {
    let mut r = Room::pair(8, 80);
    r.members[0].hole = true;
    let heard = r.members[0].got;
    r.until(heard + mixtape_room::SILENCE_MS);
    assert_eq!((r.members[0].silent, r.members[0].guest.is_away()), (0, false));
    r.run(200);
    assert_eq!((r.members[0].silent, r.members[0].guest.is_away()), (1, true));
    assert_eq!(r.members[0].over, None, "his place is kept");
    r.run(20_000);
    assert_eq!(r.members[0].silent, 1, "said once for a link");

    r.members[0].hole = false;
    r.connect(0);
    r.run(8_000);
    r.assert_together(0);
    assert!(!r.members[0].guest.is_away());
    assert!(r.host.knocks().is_empty(), "no new admission");
    assert_eq!(r.host.members().len(), 2);
    r.run(60_000);
    assert_eq!(r.members[0].silent, 1);

    // The new link dies too: counted from its own last word.
    r.members[0].hole = true;
    let heard = r.members[0].got;
    r.until(heard + mixtape_room::SILENCE_MS);
    assert_eq!(r.members[0].silent, 1);
    r.run(200);
    assert_eq!(r.members[0].silent, 2);
}

#[test]
fn the_host_closes_a_silent_link_and_keeps_the_place_as_after_a_cut() {
    let mut r = Room::pair(8, 80);
    r.members[0].hole = true;
    let conn = r.members[0].conn.unwrap();
    let told = r.members[0].told;
    r.until(told + mixtape_room::SILENCE_MS);
    assert!(r.closed.is_empty());
    assert_ne!(r.host.members()[1].state, Listening::Offline);
    r.run(200);
    assert_eq!(r.closed.iter().copied().collect::<Vec<_>>(), [conn]);
    assert_eq!(r.host.members()[1].state, Listening::Offline);
    assert!(!r.notes.contains(&Note::Left("Anna".into())), "not gone yet");
    // A late word of the closed link, and its end, change nothing.
    let out = r.host.message(r.now, conn, Message::Ping { t1: 0 }, &r.deck);
    assert!(out.is_empty());
    assert!(r.host.gone(r.now, conn).is_empty());
    r.run(host::AWAY_MS + 500);
    assert!(r.notes.contains(&Note::Left("Anna".into())));
    assert_eq!(r.host.members().len(), 1);
}

/// A host with one guest let in at 0, by hand: `beats` as his greeting says.
fn let_in_by_hand(beats: bool) -> (Host, Deck, Message) {
    let (mut h, deck) = (asking("Ivan"), Deck::host(3));
    h.tick(0, &deck);
    h.connected(0, 1, [1; 32], false);
    let hello = Message::Hello { rev: 1, app: "0".into(), name: "a".into(), secret: Secret::new(SECRET), beats };
    h.message(0, 1, hello, &deck);
    let id = h.knocks()[0].id;
    let state = h.admit(0, id, true).into_iter().find_map(|o| match o {
        host::Out::Send(_, m @ Message::State { .. }) => Some(m),
        _ => None,
    });
    (h, deck, state.unwrap())
}

/// Ticks every second after `from` and at `to`, as a room that is awake does; whether the link
/// of conn 1 was closed meanwhile.
fn host_closes(h: &mut Host, deck: &Deck, from: u64, to: u64) -> bool {
    let times = (from + 1_000..to).step_by(1_000).chain([to]);
    let mut closed = false;
    // Every tick runs, also after the close.
    for at in times {
        closed |= h.tick(at, deck).contains(&host::Out::Close(1));
    }
    closed
}

/// The same for a guest and his «silent».
fn guest_drops(g: &mut Guest, deck: &Deck, from: u64, to: u64) -> bool {
    let times = (from + 1_000..to).step_by(1_000).chain([to]);
    let mut dropped = false;
    for at in times {
        dropped |= g.tick(at, deck).contains(&guest::Out::Silent);
    }
    dropped
}

#[test]
fn a_guest_of_0_15_is_given_the_longer_time_his_pings_need() {
    for (beats, patience) in [(true, mixtape_room::SILENCE_MS), (false, mixtape_room::OLD_SILENCE_MS)] {
        let (mut h, deck, _) = let_in_by_hand(beats);
        assert!(!host_closes(&mut h, &deck, 0, 24_000), "beats {beats}");
        assert!(!host_closes(&mut h, &deck, 24_000, patience), "beats {beats}");
        assert!(!h.is_dead(1));
        assert!(host_closes(&mut h, &deck, patience, patience + 1), "beats {beats}");
        assert!(h.is_dead(1) && !h.is_dead(1), "said once: nothing is waited for on it");
        assert!(!host_closes(&mut h, &deck, patience + 1, patience + 500), "once");
    }
    // Every word of his starts the count anew.
    let (mut h, deck, _) = let_in_by_hand(true);
    assert!(!host_closes(&mut h, &deck, 0, 20_000));
    h.message(20_000, 1, Message::Status { state: Listening::Listening, diff_ms: 0 }, &deck);
    assert!(!host_closes(&mut h, &deck, 20_000, 45_000));
    assert!(host_closes(&mut h, &deck, 45_000, 45_001));
    // One the host lets go himself may still be reading: not dead.
    let (mut h, deck, _) = let_in_by_hand(true);
    let member = h.members()[1].id;
    assert!(h.remove(member).contains(&host::Out::Close(1)));
    assert!(!h.is_dead(1));
    h.tick(100, &deck);
}

#[test]
fn a_guest_counts_from_the_last_word_of_his_host() {
    let (_, _, state) = let_in_by_hand(true);
    let deck = Deck::guest(0, 0);
    let mut g = Guest::new(0, "a".into(), "0".into(), SECRET);
    g.connected(0);
    g.message(1_000, state.clone(), &deck);
    assert!(!guest_drops(&mut g, &deck, 0, 26_000));
    assert!(guest_drops(&mut g, &deck, 26_000, 26_001));
    assert!(g.is_away());
    assert!(!guest_drops(&mut g, &deck, 26_001, 60_000), "said once");
    // Told to wait again (the host had let his place go): that silence is no broken link.
    g.connected(70_000);
    g.message(70_100, Message::Wait { rev: 1 }, &deck);
    assert!(!guest_drops(&mut g, &deck, 70_000, 200_000));
    g.message(200_000, state, &deck);
    assert!(!guest_drops(&mut g, &deck, 200_000, 225_000));
    assert!(guest_drops(&mut g, &deck, 225_000, 225_001));
}

#[test]
fn a_device_that_slept_reads_what_waits_before_anybody_is_taken_for_silent() {
    const WOKE: u64 = 10 * 60_000;
    let grace = mixtape_room::WAKE_GRACE_MS;
    // The host.
    let (mut h, deck, _) = let_in_by_hand(true);
    h.tick(1_000, &deck);
    assert!(!h.tick(WOKE, &deck).contains(&host::Out::Close(1)), "the first tick after");
    assert!(!host_closes(&mut h, &deck, WOKE, WOKE + grace));
    assert!(host_closes(&mut h, &deck, WOKE + grace, WOKE + grace + 1), "nothing waited");
    let (mut h, deck, _) = let_in_by_hand(true);
    h.tick(WOKE, &deck);
    h.message(WOKE + 100, 1, Message::Ping { t1: 1 }, &deck);
    assert!(!host_closes(&mut h, &deck, WOKE, WOKE + 100 + mixtape_room::SILENCE_MS), "what waited counts");

    // The guest.
    let (_, _, state) = let_in_by_hand(true);
    let deck = Deck::guest(0, 0);
    let mut g = Guest::new(0, "a".into(), "0".into(), SECRET);
    g.connected(0);
    g.message(100, state.clone(), &deck);
    g.tick(200, &deck);
    assert!(!g.tick(WOKE, &deck).contains(&guest::Out::Silent));
    assert!(!guest_drops(&mut g, &deck, WOKE, WOKE + grace));
    assert!(guest_drops(&mut g, &deck, WOKE + grace, WOKE + grace + 1));
    g.connected(WOKE * 2);
    g.message(WOKE * 2 + 100, state, &deck);
    assert!(!guest_drops(&mut g, &deck, WOKE * 2, WOKE * 2 + 100 + mixtape_room::SILENCE_MS));
}

#[test]
fn nobody_is_judged_while_he_waits_to_be_let_in() {
    // Music enough for the whole wait.
    let mut r = Room::new(8);
    r.join("Anna", 80, Deck::guest(700, 120));
    r.run(4 * 60_000);
    assert_eq!((r.members[0].silent, r.members[0].over), (0, None));
    assert_eq!(r.host.knocks().len(), 1);
    assert!(r.closed.is_empty());
    r.admit_all();
    r.run(8_000);
    r.assert_together(0);
    assert_eq!(r.members[0].silent, 0);
}

// ---------- over a network (bug room-stutter) ----------

/// Within what is taken back without a break.
fn near(r: &Room) {
    assert_eq!(r.members[0].deck.see().state, r.deck.see().state);
    assert!(r.apart(0) <= 1_500, "{} ms apart", r.apart(0));
}

/// Host and guest who both have to fetch what they play.
fn online(tracks: u64, delay: u64, host: (u64, u64), guest: (u64, u64)) -> Room {
    let mut r = Room::new(tracks);
    r.deck = Deck::host(tracks).online(host.0, host.1);
    r.run(3_000);
    r.join("Anna", delay, Deck::guest(0, 0).online(guest.0, guest.1));
    r.run(1_000);
    r.admit_all();
    r.run(35_000);
    near(&r);
    r
}

#[test]
fn a_picked_track_starts_once_for_everybody() {
    for host in [(300, 4_000), (2_500, 1_500), (900, 2_500)] {
        for guest in [(300, 4_000), (2_500, 1_500), (4_000, 3_000)] {
            let mut r = online(8, 90, host, guest);
            for skip in 0..3 {
                let (h, g, loads) = (r.deck.gaps(), r.members[0].deck.gaps(), r.members[0].deck.0.borrow().loads);
                r.deck.next();
                r.host.queue_changed();
                r.run(45_000);
                let (h, g) = (r.deck.gaps() - h, r.members[0].deck.gaps() - g);
                let loads = r.members[0].deck.0.borrow().loads - loads;
                eprintln!("host {host:?}, guest {guest:?}, skip {skip}: gaps {h} and {g}, loads {loads}, {} ms apart", r.apart(0));
                near(&r);
                assert_eq!((h, loads), (1, 1), "only the skip itself, fetched once");
                // The skip, a jump to the host for one who was not ready with him, and the rest of
                // the difference once more.
                assert!(g <= if guest.0 <= host.0 { 2 } else { 3 }, "{g} gaps");
            }
        }
    }
}

#[test]
fn a_hiccup_of_the_host_is_not_heard_by_the_guest() {
    let mut r = online(3, 90, (900, 2_500), (900, 2_500));
    let g = r.members[0].deck.gaps();
    r.deck.dead(3_000);
    r.run(20_000);
    near(&r);
    assert_eq!(r.members[0].deck.gaps() - g, 0);
}

#[test]
fn a_hiccup_of_the_guest_is_his_own_and_he_comes_back_once() {
    let mut r = online(3, 90, (900, 2_500), (900, 2_500));
    let (h, g) = (r.deck.gaps(), r.members[0].deck.gaps());
    r.members[0].deck.dead(3_000);
    r.run(25_000);
    near(&r);
    assert_eq!(r.deck.gaps(), h, "the host hears nothing of it");
    assert!(r.members[0].deck.gaps() - g <= 3, "{} gaps", r.members[0].deck.gaps() - g);
}

#[test]
fn a_guest_on_a_poor_network_is_not_chased_through_the_track() {
    // He gets the sound slower than it plays: whatever is done, he runs dry again and again.
    let mut r = online(3, 90, (900, 4_000), (900, 3_000));
    r.deck.next();
    r.host.queue_changed();
    r.run(1_500);
    r.members[0].deck.0.borrow_mut().net.as_mut().unwrap().speed = 800;
    let (h, seeks) = (r.deck.gaps(), r.members[0].deck.0.borrow().seeks);
    r.run(40_000);
    assert_eq!(r.deck.gaps(), h);
    let seeks = r.members[0].deck.0.borrow().seeks - seeks;
    assert!(seeks <= 2, "{seeks} jumps in 40 s");
}

#[test]
fn an_album_plays_through_without_a_gap() {
    let mut r = online(4, 90, (900, 2_500), (900, 2_500));
    let (h, g) = (r.deck.gaps(), r.members[0].deck.gaps());
    r.run(130_000);
    near(&r);
    assert_eq!((r.deck.gaps() - h, r.members[0].deck.gaps() - g), (0, 0));
}

#[test]
fn a_host_without_an_audio_device_keeps_nobody_waiting() {
    let mut r = Room::pair(4, 60);
    r.deck.0.borrow_mut().mute = true;
    r.deck.next();
    r.host.queue_changed();
    r.run(1_000);
    assert_ne!(r.members[0].deck.see().state, Playing::Playing);
    r.run(6_000);
    r.assert_together(0);
}

// ---------- specs/024 ----------

#[test]
fn what_is_left_goes_without_a_break() {
    for off in [1_400i64, -1_400, 500, -200] {
        let mut r = Room::pair(4, 80);
        let m = &r.members[0].deck;
        let seeks = m.0.borrow().seeks;
        let at = r.deck.see().pos_ms.saturating_add_signed(off);
        m.0.borrow_mut().pos = at;
        r.run(150_000);
        assert!(r.apart(0) <= 100, "{off}: {} ms apart", r.apart(0));
        assert_eq!(r.members[0].deck.0.borrow().seeks, seeks, "{off}: no jump");
        let speed = r.members[0].deck.0.borrow().speed;
        assert!(speed.abs() <= 4, "{off}: {speed}, near the track's own speed again");
    }
}

#[test]
fn a_short_stall_of_either_side_breaks_nobody_elses_sound() {
    let mut r = online(5, 90, (900, 2_500), (900, 2_500));
    let (h, g) = (r.deck.gaps(), r.members[0].deck.gaps());
    let seeks = |r: &Room| (r.deck.0.borrow().seeks, r.members[0].deck.0.borrow().seeks);
    let before = seeks(&r);
    r.deck.dead(500);
    r.run(70_000);
    assert_eq!((r.deck.gaps() - h, r.members[0].deck.gaps() - g), (1, 0), "his own stall only");
    r.members[0].deck.dead(500);
    r.run(70_000);
    assert_eq!((r.deck.gaps() - h, r.members[0].deck.gaps() - g), (1, 1));
    assert_eq!(seeks(&r), before, "nobody jumped");
    near(&r);
}

#[test]
fn a_host_who_keeps_running_dry_does_not_jump_every_time() {
    let mut r = online(5, 90, (900, 2_500), (900, 2_500));
    let seeks = r.deck.0.borrow().seeks;
    r.deck.dead(3_000);
    r.run(12_000);
    r.deck.dead(3_000);
    r.run(12_000);
    assert_eq!(r.deck.0.borrow().seeks - seeks, 1, "once a minute; then the room waits for him");
    near(&r);
}

#[test]
fn a_host_alone_goes_on_where_he_ran_dry() {
    let mut r = Room::new(3);
    r.deck = Deck::host(3).online(900, 2_500);
    r.run(3_000);
    r.deck.dead(3_000);
    r.run(10_000);
    assert_eq!(r.deck.0.borrow().seeks, 0);
}

#[test]
fn a_seek_of_the_host_that_has_to_load_is_still_where_he_wanted_it() {
    let mut r = online(3, 90, (900, 2_500), (900, 2_500));
    r.deck.go(5_000);
    r.run(6_000);
    near(&r);
    assert!(r.deck.see().pos_ms < 13_000);
}

#[test]
fn the_invitation_is_enough_unless_the_host_asks() {
    let mut r = Room::new(3);
    r.host.set_ask_first(0, false);
    assert!(!Host::new("Host".into(), SECRET).asks_first(), "so it is by itself");
    r.run(1_000);
    let a = r.join("Anna", 60, Deck::guest(700, 120));
    r.run(1_000);
    assert!(r.members[a].guest.is_admitted());
    assert!(r.host.knocks().is_empty());
    assert_eq!(r.notes, [Note::Joined("Anna".into())]);
    // A wrong secret is no invitation.
    let bad = r.join_with("Eve", 10, Deck::guest(0, 0), [8; 16]);
    r.run(1_000);
    assert_eq!(r.members[bad].over, Some(End::Refused(Refusal::Secret)));
    // Removed is removed, though the door is open.
    let id = r.host.members()[1].id;
    let out = r.host.remove(id);
    r.host_out(out);
    r.run(500);
    r.members[a].over = None;
    r.connect(a);
    r.run(500);
    assert_eq!(r.members[a].over, Some(End::Refused(Refusal::Removed)));
    assert_eq!(r.host.members().len(), 1);
}

#[test]
fn those_who_wait_come_in_when_the_host_stops_asking() {
    let mut r = Room::new(3);
    for name in ["Anna", "Bob"] {
        r.join(name, 20, Deck::guest(0, 0));
    }
    r.run(1_000);
    assert_eq!(r.host.knocks().len(), 2);
    let out = r.host.set_ask_first(r.now, false);
    r.host_out(out);
    r.run(1_000);
    assert!(r.members.iter().all(|m| m.guest.is_admitted()));
    assert!(r.host.set_ask_first(r.now, false).is_empty(), "nothing new");
}

/// The same device again, as after a restart of its app: everything new but the key.
fn again(r: &mut Room, i: usize, name: &str) -> usize {
    let n = r.join(name, 40, Deck::guest(0, 0));
    // `join` has greeted with its own key already: greet with the device's instead.
    let conn = r.members[n].conn.unwrap();
    r.air.retain(|(_, _, c, _)| *c != conn);
    let out = r.host.gone(r.now, conn);
    r.host_out(out);
    r.members[n].key = r.members[i].key;
    r.connect(n);
    n
}

#[test]
fn a_device_that_comes_again_is_one_member_however_often() {
    for ask in [true, false] {
        let mut r = Room::new(3);
        r.host.set_ask_first(0, ask);
        let mut last = r.join("Anna", 40, Deck::guest(0, 0));
        r.run(500);
        r.admit_all();
        r.run(500);
        for n in 0..5 {
            last = again(&mut r, last, &format!("Anna {n}"));
            r.run(1_000);
            assert!(r.members[last].guest.is_admitted(), "without asking: {ask}");
            assert_eq!(r.host.members().len(), 2);
            assert!(r.host.knocks().is_empty());
            assert_eq!(r.host.members()[1].name, format!("Anna {n}"), "by his newest name");
        }
    }
}

#[test]
fn a_device_that_knocks_twice_is_one_request() {
    let mut r = Room::new(3);
    let a = r.join("Anna", 40, Deck::guest(0, 0));
    r.run(500);
    let old = r.members[a].conn.unwrap();
    let b = again(&mut r, a, "Anna");
    r.run(500);
    assert_eq!(r.host.knocks().len(), 1);
    assert!(r.closed.contains(&old));
    assert_eq!(r.notes, [Note::Knock("Anna".into())], "said once");
    r.admit_all();
    r.run(500);
    assert!(r.members[b].guest.is_admitted());
}

#[test]
fn somebody_declined_may_ask_again_after_half_a_minute() {
    let mut r = Room::new(3);
    let a = r.join("Anna", 40, Deck::guest(0, 0));
    r.run(500);
    let id = r.host.knocks()[0].id;
    let out = r.host.admit(r.now, id, false);
    r.host_out(out);
    r.run(host::DECLINED_MS - 1_000);
    r.members[a].over = None;
    r.connect(a);
    r.run(500);
    assert!(r.host.knocks().is_empty());
    r.run(1_000);
    r.connect(a);
    r.run(500);
    assert_eq!(r.host.knocks().len(), 1);
}

#[test]
fn a_guest_gone_for_four_minutes_comes_back_by_himself() {
    let mut r = Room::pair(8, 60);
    r.host.set_ask_first(r.now, false);
    r.cut(0);
    r.run(4 * 60_000);
    assert_eq!(r.host.members().len(), 1, "his place was given up");
    assert_eq!(r.members[0].over, None);
    r.connect(0);
    r.run(8_000);
    assert_eq!(r.host.members().len(), 2);
    r.assert_together(0);
}
