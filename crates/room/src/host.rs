//! The host's side of a room: who is in, what plays, and what a guest may change. His player is
//! the source of truth; the room only reports it and hands it the guests' requests.
//!
//! Every call returns what to do on the connections. Times are milliseconds since the room was
//! opened, which is the common time.

use crate::deck::{HostDeck, Note, Playing};
use crate::follow::{NUDGE_UP_TO_MS, SETTLE_JUMP_ABOVE_MS};
use crate::limits::{TokenBucket, Verdict};
use crate::plan::Plan;
use crate::wire::{
    Action, AskResult, ByeReason, Link, Listening, MAX_FRAME, MAX_ITEMS_PER_MESSAGE, MAX_MEMBERS,
    MAX_QUEUE, Member, Message, QueueItem, REVISION, Refusal, Rights, TrackInfo, compatible, encode,
};
use std::collections::{HashMap, HashSet};

pub type Conn = u32;

/// A stranger has this long to say who he is.
pub const HELLO_MS: u64 = 10_000;
/// Waiting to be let in.
pub const ADMIT_MS: u64 = 5 * 60_000;
/// Somebody who was not let in may ask again after this.
pub const DECLINED_MS: u64 = 30_000;
/// The host's player catches up with the room after a stall at most this often; otherwise the
/// room waits for him.
const CATCH_UP_EVERY_MS: u64 = 60_000;
/// A member who lost the connection keeps his place.
pub const AWAY_MS: u64 = 2 * 60_000;
pub const PLAN_EVERY_MS: u64 = 10_000;
/// A player that says «playing» this long, and not that it waits for the network, is believed
/// without a sound: a host with no audio device must not keep the others waiting.
const SOUND_WAIT_MS: u64 = 1_000;
/// Changes of the members' states go out together.
const MEMBERS_EVERY_MS: u64 = 1_000;
/// Connections that are not members yet.
const MAX_WAITING: usize = 4;
const HOST_ID: u32 = 0;

#[derive(Debug, Clone, PartialEq)]
pub enum Out {
    Send(Conn, Message),
    /// After what was sent before.
    Close(Conn),
    Note(Note),
    /// Something the interface shows changed.
    Changed,
}

#[derive(Debug)]
struct Stranger {
    key: [u8; 32],
    relay: bool,
    since: u64,
    /// Said who he is and knows the secret.
    name: Option<String>,
    beats: bool,
}

#[derive(Debug)]
struct Guest {
    id: u32,
    key: [u8; 32],
    name: String,
    conn: Option<Conn>,
    relay: bool,
    state: Listening,
    away_since: Option<u64>,
    /// When anything last came from him.
    heard: u64,
    /// He pings often: [`crate::SILENCE_MS`] for him, [`crate::OLD_SILENCE_MS`] otherwise.
    beats: bool,
    bucket: TokenBucket,
}

impl Guest {
    /// How long he may say nothing.
    fn patience(&self) -> u64 {
        if self.beats { crate::SILENCE_MS } else { crate::OLD_SILENCE_MS }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Knock {
    pub id: u32,
    pub name: String,
}

pub struct Host {
    name: String,
    secret: [u8; 16],
    epoch: u64,
    revision: u64,
    rights: Rights,
    queue: Vec<QueueItem>,
    queue_dirty: bool,
    added_by: HashMap<u64, String>,
    plan: Option<Plan>,
    /// The length of the plan's item, 0 when unknown.
    length: u64,
    /// Since when the player says «playing» with nothing heard.
    unheard: Option<u64>,
    plan_sent: u64,
    members_dirty: bool,
    members_sent: u64,
    strangers: HashMap<Conn, Stranger>,
    guests: Vec<Guest>,
    removed: HashSet<[u8; 32]>,
    /// Not let in, and when.
    declined: HashMap<[u8; 32], u64>,
    /// New people wait for the host; otherwise the invitation is enough.
    ask_first: bool,
    /// Where the sound ran dry, while it is.
    stalled: Option<u64>,
    caught_up: Option<u64>,
    next_id: u32,
    ticked: u64,
    /// Closed for silence: not waited for.
    dead: HashSet<Conn>,
}

impl Host {
    #[must_use]
    pub fn new(name: String, secret: [u8; 16]) -> Self {
        Self {
            ticked: 0,
            length: 0,
            unheard: None,
            dead: HashSet::new(),
            name,
            secret,
            epoch: 1,
            revision: 0,
            rights: Rights::Everyone,
            queue: Vec::new(),
            queue_dirty: true,
            added_by: HashMap::new(),
            plan: None,
            plan_sent: 0,
            members_dirty: false,
            members_sent: 0,
            strangers: HashMap::new(),
            guests: Vec::new(),
            removed: HashSet::new(),
            declined: HashMap::new(),
            ask_first: false,
            stalled: None,
            caught_up: None,
            next_id: HOST_ID,
        }
    }

    // ---------- what the interface shows ----------

    /// The host first.
    #[must_use]
    pub fn members(&self) -> Vec<Member> {
        let host = Member {
            id: HOST_ID,
            name: self.name.clone(),
            state: match self.plan.as_ref() {
                Some(p) if p.playing => Listening::Listening,
                _ => Listening::Paused,
            },
            link: Link::Direct,
        };
        std::iter::once(host)
            .chain(self.guests.iter().map(|g| Member {
                id: g.id,
                name: g.name.clone(),
                state: g.state,
                link: if g.relay { Link::Relay } else { Link::Direct },
            }))
            .collect()
    }

    #[must_use]
    pub fn knocks(&self) -> Vec<Knock> {
        let mut out: Vec<(u64, Knock)> = self
            .strangers
            .iter()
            .filter_map(|(id, s)| {
                let name = s.name.clone()?;
                Some((s.since, Knock { id: *id, name }))
            })
            .collect();
        out.sort_by_key(|(since, k)| (*since, k.id));
        out.into_iter().map(|(_, k)| k).collect()
    }

    #[must_use]
    pub fn rights(&self) -> Rights {
        self.rights
    }

    #[must_use]
    pub fn asks_first(&self) -> bool {
        self.ask_first
    }

    #[must_use]
    pub fn added_by(&self) -> &HashMap<u64, String> {
        &self.added_by
    }

    // ---------- connections ----------

    /// Asked once for a connection to close: `true` when it said nothing any more, so that
    /// nothing is to be waited for on it.
    pub fn is_dead(&mut self, conn: Conn) -> bool {
        self.dead.remove(&conn)
    }

    pub fn connected(&mut self, now: u64, conn: Conn, key: [u8; 32], relay: bool) -> Vec<Out> {
        if self.strangers.len() >= MAX_WAITING {
            return vec![Out::Close(conn)];
        }
        self.strangers.insert(
            conn,
            Stranger {
                key,
                relay,
                since: now,
                name: None,
                beats: false,
            },
        );
        Vec::new()
    }

    /// The path of a connection moved between direct and relay.
    pub fn path(&mut self, conn: Conn, relay: bool) -> Vec<Out> {
        if let Some(s) = self.strangers.get_mut(&conn) {
            s.relay = relay;
        }
        match self.guests.iter_mut().find(|g| g.conn == Some(conn)) {
            Some(g) if g.relay != relay => {
                g.relay = relay;
                self.members_dirty = true;
                vec![Out::Changed]
            }
            _ => Vec::new(),
        }
    }

    pub fn gone(&mut self, now: u64, conn: Conn) -> Vec<Out> {
        if let Some(s) = self.strangers.remove(&conn) {
            return if s.name.is_some() { vec![Out::Changed] } else { Vec::new() };
        }
        let Some(g) = self.guests.iter_mut().find(|g| g.conn == Some(conn)) else {
            return Vec::new();
        };
        g.conn = None;
        g.state = Listening::Offline;
        g.away_since = Some(now);
        self.members_dirty = true;
        vec![Out::Changed]
    }

    pub fn message(&mut self, now: u64, conn: Conn, message: Message, deck: &dyn HostDeck) -> Vec<Out> {
        if self.strangers.contains_key(&conn) {
            return self.stranger_says(now, conn, message);
        }
        let Some(at) = self.guests.iter().position(|g| g.conn == Some(conn)) else {
            return Vec::new();
        };
        if let Some(g) = self.guests.get_mut(at) {
            g.heard = now;
        }
        match message {
            Message::Ping { t1 } => vec![Out::Send(conn, Message::Pong { t1, t2: now, t3: now })],
            Message::Status { state, .. } => {
                let state = match state {
                    Listening::Unknown | Listening::Offline => Listening::Listening,
                    known => known,
                };
                match self.guests.get_mut(at) {
                    Some(g) if g.state != state => {
                        g.state = state;
                        self.members_dirty = true;
                        vec![Out::Changed]
                    }
                    _ => Vec::new(),
                }
            }
            Message::Ask { id, action } => self.asked(now, at, conn, id, action, deck),
            Message::Bye { .. } => {
                let g = self.guests.remove(at);
                self.members_dirty = true;
                vec![Out::Close(conn), Out::Note(Note::Left(g.name)), Out::Changed]
            }
            _ => Vec::new(),
        }
    }

    fn stranger_says(&mut self, now: u64, conn: Conn, message: Message) -> Vec<Out> {
        let Message::Hello { rev, name, secret, beats, .. } = message else {
            return Vec::new();
        };
        let Some(s) = self.strangers.get(&conn) else {
            return Vec::new();
        };
        if s.name.is_some() {
            return Vec::new();
        }
        let (key, relay) = (s.key, s.relay);
        // Nothing about the room is told to somebody without the secret.
        if !secret.matches(&self.secret) {
            return self.refuse(conn, Refusal::Secret);
        }
        if !compatible(rev) {
            return self.refuse(conn, Refusal::Version);
        }
        if self.removed.contains(&key) {
            return self.refuse(conn, Refusal::Removed);
        }
        if let Some(g) = self.guests.iter_mut().find(|g| g.key == key) {
            // Back after a break; the old connection may still look alive.
            let old = g.conn.replace(conn);
            g.relay = relay;
            g.away_since = None;
            g.heard = now;
            g.beats = beats;
            g.name = tidy(&name);
            g.state = Listening::Loading;
            g.bucket = TokenBucket::new(now);
            self.strangers.remove(&conn);
            self.members_dirty = true;
            let mut out: Vec<Out> = old.map(Out::Close).into_iter().collect();
            out.push(Out::Send(conn, self.state(Some(conn))));
            out.push(Out::Changed);
            return out;
        }
        if self.declined.get(&key).is_some_and(|at| now.saturating_sub(*at) < DECLINED_MS) {
            return self.refuse(conn, Refusal::Removed);
        }
        if self.guests.len() + 1 >= MAX_MEMBERS {
            return self.refuse(conn, Refusal::Full);
        }
        // The same device knocked before: one request, over the newer connection.
        let before: Vec<Conn> =
            self.strangers.iter().filter(|(c, s)| **c != conn && s.key == key && s.name.is_some()).map(|(c, _)| *c).collect();
        let mut out: Vec<Out> = Vec::new();
        for old in &before {
            self.strangers.remove(old);
            out.push(Out::Close(*old));
        }
        let name = tidy(&name);
        if let Some(s) = self.strangers.get_mut(&conn) {
            s.name = Some(name.clone());
            s.since = now;
            s.beats = beats;
        }
        if !self.ask_first {
            out.extend(self.admit(now, conn, true));
            return out;
        }
        out.push(Out::Send(conn, Message::Wait { rev: REVISION }));
        if before.is_empty() {
            out.push(Out::Note(Note::Knock(name)));
        }
        out.push(Out::Changed);
        out
    }

    fn refuse(&mut self, conn: Conn, reason: Refusal) -> Vec<Out> {
        let known = self.strangers.remove(&conn).is_some_and(|s| s.name.is_some());
        let mut out = vec![
            Out::Send(conn, Message::Refused { rev: REVISION, reason }),
            Out::Close(conn),
        ];
        if known {
            out.push(Out::Changed);
        }
        out
    }

    // ---------- the host's decisions ----------

    pub fn admit(&mut self, now: u64, id: u32, allow: bool) -> Vec<Out> {
        if self.strangers.get(&id).is_none_or(|s| s.name.is_none()) {
            return Vec::new();
        }
        if !allow {
            if let Some(s) = self.strangers.get(&id) {
                self.declined.insert(s.key, now);
            }
            return self.refuse(id, Refusal::Removed);
        }
        if self.guests.len() + 1 >= MAX_MEMBERS {
            return self.refuse(id, Refusal::Full);
        }
        let Some(s) = self.strangers.remove(&id) else {
            return Vec::new();
        };
        self.next_id += 1;
        let name = s.name.unwrap_or_default();
        self.guests.push(Guest {
            id: self.next_id,
            key: s.key,
            name: name.clone(),
            conn: Some(id),
            relay: s.relay,
            state: Listening::Loading,
            away_since: None,
            heard: now,
            beats: s.beats,
            bucket: TokenBucket::new(now),
        });
        self.members_dirty = true;
        vec![
            Out::Send(id, self.state(Some(id))),
            Out::Note(Note::Joined(name)),
            Out::Changed,
        ]
    }

    pub fn remove(&mut self, member: u32) -> Vec<Out> {
        let Some(at) = self.guests.iter().position(|g| g.id == member) else {
            return Vec::new();
        };
        let g = self.guests.remove(at);
        self.removed.insert(g.key);
        self.members_dirty = true;
        let mut out = Vec::new();
        if let Some(conn) = g.conn {
            out.push(Out::Send(conn, Message::Bye { reason: ByeReason::Removed }));
            out.push(Out::Close(conn));
        }
        out.push(Out::Changed);
        out
    }

    pub fn set_host_only(&mut self, on: bool) -> Vec<Out> {
        let rights = if on { Rights::HostOnly } else { Rights::Everyone };
        if rights == self.rights {
            return Vec::new();
        }
        self.rights = rights;
        let mut out = self.broadcast_state();
        out.push(Out::Changed);
        out
    }

    /// Whether new people wait to be let in. Turned off, those who wait come in.
    pub fn set_ask_first(&mut self, now: u64, on: bool) -> Vec<Out> {
        if on == self.ask_first {
            return Vec::new();
        }
        self.ask_first = on;
        let mut out = vec![Out::Changed];
        if !on {
            for k in self.knocks() {
                out.extend(self.admit(now, k.id, true));
            }
        }
        out
    }

    /// The room is over.
    pub fn end(&mut self) -> Vec<Out> {
        let bye = |c: Conn| {
            [
                Out::Send(c, Message::Bye { reason: ByeReason::Ended }),
                Out::Close(c),
            ]
        };
        let out = self
            .guests
            .iter()
            .filter_map(|g| g.conn)
            .chain(self.strangers.keys().copied())
            .flat_map(bye)
            .collect();
        self.guests.clear();
        self.strangers.clear();
        out
    }

    // ---------- what guests ask for ----------

    fn asked(&mut self, now: u64, at: usize, conn: Conn, id: u32, action: Action, deck: &dyn HostDeck) -> Vec<Out> {
        let Some(g) = self.guests.get_mut(at) else {
            return Vec::new();
        };
        match g.bucket.take(now) {
            Verdict::Allow => {}
            Verdict::Drop => return Vec::new(),
            Verdict::Disconnect => return vec![Out::Close(conn)],
        }
        let name = g.name.clone();
        if action == Action::Sync {
            return vec![Out::Send(conn, self.state(Some(conn)))];
        }
        let (result, note) = self.act(&name, action, deck);
        let mut out = vec![Out::Send(conn, Message::Answer { id, result })];
        out.extend(note.map(Out::Note));
        if result == AskResult::Done {
            self.queue_dirty = true;
            out.extend(self.tick(now, deck));
        }
        out
    }

    fn act(&mut self, name: &str, action: Action, deck: &dyn HostDeck) -> (AskResult, Option<Note>) {
        let who = || name.to_owned();
        if let Action::Add { tracks, next } = action {
            let tracks: Vec<TrackInfo> = tracks
                .into_iter()
                .filter(|t| playable_everywhere(t.id.as_str()) && !t.host_only)
                .collect();
            if tracks.is_empty() {
                return (AskResult::Unsupported, None);
            }
            // The host's own queue may be of any length; what guests put there is bounded.
            if self.added_by.len() + tracks.len() > MAX_QUEUE {
                return (AskResult::Full, None);
            }
            let n = tracks.len();
            for item in deck.add(tracks, next) {
                self.added_by.insert(item, who());
            }
            return (AskResult::Done, Some(Note::Added(who(), n)));
        }
        if self.rights != Rights::Everyone {
            return (AskResult::Denied, None);
        }
        let spot = deck.spot();
        let current = |item: u64| spot.item == Some(item);
        let queued = |item: u64| self.queue.iter().any(|q| q.item == item);
        let note = match action {
            Action::Play { item } if current(item) => {
                deck.play();
                Note::Resumed(who())
            }
            Action::Play { item } if queued(item) => {
                deck.jump(item);
                Note::Picked(who())
            }
            Action::Pause { item } if current(item) => {
                deck.pause();
                Note::Paused(who())
            }
            Action::Seek { item, pos_ms } if current(item) => {
                deck.seek(if spot.duration_ms > 0 { pos_ms.min(spot.duration_ms) } else { pos_ms });
                Note::Moved(who())
            }
            Action::Skip { item } if current(item) => {
                deck.next();
                Note::Skipped(who())
            }
            Action::Remove { item } if queued(item) && !current(item) => {
                deck.remove(item);
                return (AskResult::Done, None);
            }
            Action::Move { item, after }
                if queued(item) && !current(item) && after != Some(item) && after.is_none_or(queued) =>
            {
                deck.place(item, after);
                return (AskResult::Done, None);
            }
            Action::Unknown => return (AskResult::Unsupported, None),
            _ => return (AskResult::Stale, None),
        };
        (AskResult::Done, Some(note))
    }

    // ---------- what the player does ----------

    /// The host's queue changed; the next [`tick`](Self::tick) reads it.
    pub fn queue_changed(&mut self) {
        self.queue_dirty = true;
    }

    /// A few times a second, and after anything the player did.
    pub fn tick(&mut self, now: u64, deck: &dyn HostDeck) -> Vec<Out> {
        // Woken up: what the guests sent meanwhile is read first.
        if now.saturating_sub(self.ticked) > crate::WAKE_GAP_MS {
            for g in &mut self.guests {
                g.heard = g.heard.max(now.saturating_sub(g.patience() - crate::WAKE_GRACE_MS));
            }
        }
        self.ticked = now;
        let mut out = self.expire(now);
        let mut whole = false;
        let spot = deck.spot();
        if spot.state != Playing::Playing || spot.heard {
            self.unheard = None;
        } else {
            self.unheard.get_or_insert(now);
        }
        let moved_on = spot.item != self.plan.as_ref().map(|p| p.item);
        if std::mem::take(&mut self.queue_dirty) || moved_on {
            let queue = self.read_queue(deck);
            if queue != self.queue {
                self.queue = queue;
                self.revision += 1;
                whole = true;
            }
        }
        let caught_up = self.catch_up(now, &spot, deck);
        let planned = if caught_up { self.plan.clone() } else { self.plan_from(now, &spot) };
        let kept = match (&self.plan, &planned) {
            (None, None) => true,
            (Some(old), Some(new)) => same_course(old, new, now),
            _ => false,
        };
        self.length = spot.duration_ms;
        if !kept {
            self.revision += 1;
            self.plan = planned.map(|p| Plan { revision: self.revision, ..p });
            self.members_dirty = true;
            whole |= self.plan.is_none();
            out.push(Out::Changed);
        }
        if self.members_dirty && now.saturating_sub(self.members_sent) >= MEMBERS_EVERY_MS {
            whole = true;
        }
        if whole {
            self.members_dirty = false;
            self.members_sent = now;
            self.plan_sent = now;
            out.extend(self.broadcast_state());
        } else if !kept || now.saturating_sub(self.plan_sent) >= PLAN_EVERY_MS {
            if kept
                && !caught_up
                && let Some(p) = self.plan_from(now, &spot)
            {
                // The same course, measured again.
                self.plan = Some(Plan { revision: self.plan.as_ref().map_or(0, |p| p.revision), ..p });
            }
            self.plan_sent = now;
            if let Some(p) = &self.plan {
                let message = Message::Plan(p.clone());
                out.extend(self.conns().map(|c| Out::Send(c, message.clone())));
            }
        }
        out
    }

    /// After a stall of his own the host goes on where the others are by now, instead of moving
    /// them back. `true` when his player was told to.
    fn catch_up(&mut self, now: u64, spot: &crate::deck::Spot, deck: &dyn HostDeck) -> bool {
        let Some(plan) = self.plan.as_ref().filter(|p| p.playing && Some(p.item) == spot.item && !spot.live) else {
            self.stalled = None;
            return false;
        };
        let common = plan.position(now);
        match spot.state {
            Playing::Stalled | Playing::Loading => {
                self.stalled.get_or_insert(spot.pos_ms);
                return false;
            }
            Playing::Playing if !spot.heard => return false,
            Playing::Playing => {}
            _ => {
                self.stalled = None;
                return false;
            }
        }
        let Some(from) = self.stalled.take() else { return false };
        let lag = common.saturating_sub(spot.pos_ms);
        // Somewhere else than where it ran dry: somebody moved it meanwhile.
        let same_place = spot.pos_ms.abs_diff(from) <= NUDGE_UP_TO_MS;
        let room_left = spot.duration_ms == 0 || common.saturating_add(crate::BORDER_MS) < spot.duration_ms;
        let lately = self.caught_up.is_some_and(|at| now.saturating_sub(at) < CATCH_UP_EVERY_MS);
        // Alone, he loses nothing of his track.
        let heard_by_others = self.guests.iter().any(|g| g.conn.is_some());
        tracing::info!(lag_ms = lag, "the room's host ran dry and is back");
        if lag <= NUDGE_UP_TO_MS || !same_place || !room_left || lately || !heard_by_others {
            return false;
        }
        self.caught_up = Some(now);
        deck.seek(common);
        true
    }

    fn plan_from(&self, now: u64, spot: &crate::deck::Spot) -> Option<Plan> {
        let item = spot.item?;
        let track = self.queue.iter().find(|q| q.item == item)?.track.id.clone();
        let here = self.plan.as_ref().filter(|p| p.item == item);
        let playing = match spot.state {
            Playing::Playing if spot.heard || spot.live => true,
            // Said to play, but no sound yet: a track just picked is waited for, or the others
            // would start, and be thrown back once it is there (bug room-stutter).
            Playing::Playing => {
                here.map_or_else(|| self.ran_out(now), |p| p.playing)
                    || self.unheard.is_some_and(|at| now.saturating_sub(at) >= SOUND_WAIT_MS)
            }
            // A stall of the host is his own: the others play on, and he moves the plan when the
            // sound is back.
            Playing::Stalled | Playing::Loading => match here.filter(|p| p.playing) {
                Some(p) => return Some(p.clone()),
                None => false,
            },
            _ => false,
        };
        Some(Plan {
            epoch: self.epoch,
            revision: self.revision,
            item,
            track,
            anchor_pos_ms: spot.pos_ms,
            anchor_at: now,
            playing,
        })
    }

    /// The plan's item came to its end by itself: the next one follows without a gap.
    fn ran_out(&self, now: u64) -> bool {
        self.plan.as_ref().is_some_and(|p| {
            p.playing && (self.length == 0 || p.position(now).saturating_add(crate::BORDER_MS) >= self.length)
        })
    }

    fn read_queue(&mut self, deck: &dyn HostDeck) -> Vec<QueueItem> {
        let items = deck.queue();
        if !self.added_by.is_empty() {
            let all = deck.all_items();
            self.added_by.retain(|item, _| all.contains(item));
        }
        let mut queue: Vec<QueueItem> = items
            .into_iter()
            .take(MAX_ITEMS_PER_MESSAGE)
            .map(|(item, mut track)| {
                track.host_only = !playable_everywhere(track.id.as_str());
                track.artists.truncate(crate::wire::MAX_ARTISTS);
                QueueItem { item, track, added_by: self.added_by.get(&item).cloned() }
            })
            .collect();
        // Long titles in many letters: fewer items, rather than none.
        while queue.len() > 1 && !fits(&queue) {
            queue.truncate(queue.len() / 2);
        }
        queue
    }

    fn expire(&mut self, now: u64) -> Vec<Out> {
        let late: Vec<Conn> = self
            .strangers
            .iter()
            .filter(|(_, s)| {
                now.saturating_sub(s.since) >= if s.name.is_some() { ADMIT_MS } else { HELLO_MS }
            })
            .map(|(c, _)| *c)
            .collect();
        let mut out = Vec::new();
        for conn in late {
            let named = self.strangers.remove(&conn).is_some_and(|s| s.name.is_some());
            out.push(Out::Close(conn));
            if named {
                out.push(Out::Changed);
            }
        }
        // A dead link: closed, and the member keeps his place as after any cut.
        for g in &mut self.guests {
            if now.saturating_sub(g.heard) <= g.patience() {
                continue;
            }
            let Some(conn) = g.conn.take() else { continue };
            g.state = Listening::Offline;
            g.away_since = Some(now);
            self.members_dirty = true;
            self.dead.insert(conn);
            out.push(Out::Close(conn));
            out.push(Out::Changed);
        }
        while let Some(at) = self
            .guests
            .iter()
            .position(|g| g.away_since.is_some_and(|t| now.saturating_sub(t) >= AWAY_MS))
        {
            let g = self.guests.remove(at);
            self.members_dirty = true;
            out.push(Out::Note(Note::Left(g.name)));
            out.push(Out::Changed);
        }
        out
    }

    fn conns(&self) -> impl Iterator<Item = Conn> + '_ {
        self.guests.iter().filter_map(|g| g.conn)
    }

    fn broadcast_state(&self) -> Vec<Out> {
        self.conns().map(|c| Out::Send(c, self.state(Some(c)))).collect()
    }

    fn state(&self, to: Option<Conn>) -> Message {
        Message::State {
            rev: REVISION,
            epoch: self.epoch,
            revision: self.revision,
            queue: self.queue.clone(),
            plan: self.plan.clone(),
            members: self.members(),
            you: self.guests.iter().find(|g| g.conn == to).map(|g| g.id),
            rights: self.rights,
        }
    }
}

/// YouTube's ids have 11 characters; the rest are files and imports of one device.
#[must_use]
pub fn playable_everywhere(id: &str) -> bool {
    id.len() == 11
}

/// A name for the screen: never empty.
#[must_use]
pub fn tidy(name: &str) -> String {
    let name = name.split_whitespace().collect::<Vec<_>>().join(" ");
    if name.is_empty() { "?".into() } else { name }
}

/// Whether the player is where the old plan says it should be.
fn same_course(old: &Plan, new: &Plan, now: u64) -> bool {
    (old.item, &old.track, old.playing) == (new.item, &new.track, new.playing)
        && old.position(now).abs_diff(new.position(now)) <= SETTLE_JUMP_ABOVE_MS
}

/// With room for the plan, the members and the envelope.
fn fits(queue: &[QueueItem]) -> bool {
    let message = Message::State {
        rev: REVISION,
        epoch: 0,
        revision: 0,
        queue: queue.to_vec(),
        plan: None,
        members: Vec::new(),
        you: None,
        rights: Rights::Everyone,
    };
    encode(&message).is_ok_and(|b| b.len() + 4 * 1024 <= MAX_FRAME)
}
