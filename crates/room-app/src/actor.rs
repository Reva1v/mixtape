//! One room, one thread: it owns the room's state and is the only one that acts on it. Network
//! tasks, the player and the interface's commands send it events.

use super::deck::Deck;
use super::net::Outbox;
use super::{RoomMember, RoomPhase, RoomRequest, RoomView, text};
use mixtape_core::TrackId;
use mixtape_player::{Status, UserAction};
use mixtape_room::deck::{GuestDeck, HostDeck, Playing};
use mixtape_room::guest::{self, End, Guest, Press};
use mixtape_room::host::{self, Host};
use mixtape_room::wire::{ByeReason, Link, Listening, Member, Message};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, SyncSender, TrySendError, sync_channel};
use std::time::{Duration, Instant};

const TICK: Duration = Duration::from_millis(100);
/// Events waiting for the room: far more than a room makes, a bound against a flood.
const INBOX: usize = 1_024;

pub enum Ev {
    Connected { conn: u32, key: [u8; 32], relay: bool, out: Outbox },
    Message { conn: u32, message: Message },
    Path { conn: u32, relay: bool },
    Gone { conn: u32 },
    QueueChanged,
    Press(Press),
    Admit(u32, bool),
    Remove(u32),
    HostOnly(bool),
    /// New people wait for the host.
    AskFirst(bool),
    /// The device moved to another network.
    NetworkChanged,
    /// The system takes the sound; answered with whether the room took the pause. `ours`: it
    /// took the one before, which the system has not ended yet.
    SystemPause { ask: Ask, ours: bool },
    /// The system gives it back.
    SystemResume(Ask),
    /// The user pressed play; answered with whether he was held.
    Unhold(Ask),
}

/// A question to the room that its asker may give up on.
pub struct Ask {
    answer: SyncSender<bool>,
    /// Set by whoever comes first: the room that carries it out, or the asker who gives up.
    taken: Arc<AtomicBool>,
}

impl Ask {
    pub fn new() -> (Self, Receiver<bool>, Arc<AtomicBool>) {
        let (answer, rx) = sync_channel(1);
        let taken = Arc::new(AtomicBool::new(false));
        (Self { answer, taken: taken.clone() }, rx, taken)
    }

    /// Where to answer, or `None` when nobody waits for it to be done any more.
    pub fn take(self) -> Option<SyncSender<bool>> {
        (!self.taken.swap(true, Ordering::SeqCst)).then_some(self.answer)
    }
}

/// Set when the user ends or leaves the room; answered when it is done. Not an event, so that no
/// crowd of events can keep him in.
type Leave = Arc<Mutex<Option<SyncSender<()>>>>;

#[derive(Clone)]
pub struct Inbox(SyncSender<Ev>, Leave, Arc<AtomicBool>, Arc<tokio::sync::Notify>);

impl Inbox {
    pub fn channel() -> (Self, Receiver<Ev>) {
        let (tx, rx) = sync_channel(INBOX);
        (Self(tx, Leave::default(), Arc::default(), Arc::default()), rx)
    }

    /// Ends the room and waits until it is over, `limit` at most.
    pub fn leave(&self, limit: Duration) {
        let (tx, rx) = sync_channel(1);
        *self.1.lock().unwrap_or_else(|e| e.into_inner()) = Some(tx);
        let _ = rx.recv_timeout(limit);
    }

    /// Tells the network side and the room that the device moved to another network. Never
    /// blocks; many calls in a row are as good as one.
    pub fn network_changed(&self) {
        self.3.notify_one();
        self.send(Ev::NetworkChanged);
    }

    /// Resolves when the network changed since the last time.
    pub async fn network(&self) {
        self.3.notified().await;
    }

    pub fn is_over(&self) -> bool {
        self.2.load(Ordering::SeqCst)
    }

    fn leaving(&self) -> Option<SyncSender<()>> {
        self.1.lock().unwrap_or_else(|e| e.into_inner()).take()
    }

    /// `false` when the room is over (or drowning in events).
    pub fn send(&self, ev: Ev) -> bool {
        match self.0.try_send(ev) {
            Ok(()) => true,
            Err(TrySendError::Full(_)) => {
                tracing::warn!("the room is overloaded");
                false
            }
            Err(TrySendError::Disconnected(_)) => false,
        }
    }
}

/// What the room tells the app.
pub trait Stage: Send + Sync + 'static {
    fn show(&self, view: RoomView);
    fn toast(&self, text: String);
    /// Tracks that came with the room and have no cover here.
    fn unknown(&self, tracks: Vec<TrackId>);
    /// The room is over; nothing of it is called afterwards.
    fn closed(&self);
    /// The room's clock ([`Shell::now_ms`](crate::Shell::now_ms)).
    fn now_ms(&self) -> u64 {
        crate::monotonic_ms()
    }
}

pub enum Role {
    Host { room: Box<Host>, invite: String },
    Guest { room: Box<Guest>, host_name: Option<String>, again: Arc<tokio::sync::Notify> },
}

struct Actor {
    deck: Deck,
    stage: Arc<dyn Stage>,
    /// The stage's clock when the room began.
    started: u64,
    outs: HashMap<u32, Outbox>,
    shown: Option<RoomView>,
    inbox: Inbox,
    /// A guest: his own connection, relayed or not.
    relay: bool,
    next_tick: Instant,
    /// Held by a pause of the system (a muted host, a guest who stepped aside): the player's
    /// [`stops`](mixtape_player::Player::stops) when it began, by which a guest's kept pause
    /// is told. A host's hold does not end by a pause.
    held: Option<u64>,
}

/// Runs the room until it ends; `over` stops the network side when dropped.
pub fn run(role: Role, deck: Deck, stage: Arc<dyn Stage>, inbox: Inbox, rx: Receiver<Ev>, over: tokio::sync::watch::Sender<bool>) {
    let started = stage.now_ms();
    let mut a = Actor {
        deck,
        stage,
        started,
        outs: HashMap::new(),
        shown: None,
        inbox,
        relay: false,
        next_tick: Instant::now(),
        held: None,
    };
    let (ended, answer) = match role {
        Role::Host { room, invite } => a.host(*room, invite, &rx),
        Role::Guest { room, host_name, again } => a.guest(*room, host_name, &again, &rx),
    };
    // The queued last words are still sent: the writers see their queues end.
    a.outs.clear();
    let _ = over.send(true);
    a.inbox.2.store(true, Ordering::SeqCst);
    a.stage.closed();
    a.stage.show(RoomView { ended, ..RoomView::default() });
    if let Some(tx) = answer {
        let _ = tx.try_send(());
    }
}

type Ended = (Option<String>, Option<SyncSender<()>>);

impl Actor {
    fn now(&self) -> u64 {
        self.stage.now_ms().saturating_sub(self.started)
    }

    /// The next event, or `None` when a tick is due: events, however many, do not put it off.
    fn next(&mut self, rx: &Receiver<Ev>) -> Result<Option<Ev>, ()> {
        let wait = self.next_tick.saturating_duration_since(Instant::now());
        if !wait.is_zero() {
            match rx.recv_timeout(wait) {
                Ok(ev) => return Ok(Some(ev)),
                Err(RecvTimeoutError::Disconnected) => return Err(()),
                Err(RecvTimeoutError::Timeout) => {}
            }
        }
        self.next_tick = Instant::now() + TICK;
        Ok(None)
    }

    fn show(&mut self, view: RoomView) {
        if self.shown.as_ref() != Some(&view) {
            self.shown = Some(view.clone());
            self.stage.show(view);
        }
    }

    /// Tracks this library met here first get their covers and true names.
    fn complete(&self) {
        let new = self.deck.take_fresh();
        if !new.is_empty() {
            self.stage.unknown(new);
        }
    }

    // ---------- host ----------

    fn host(&mut self, mut room: Host, invite: String, rx: &Receiver<Ev>) -> Ended {
        self.deck.player.set_plain_transitions(true);
        let answer = loop {
            if let Some(tx) = self.inbox.leaving() {
                break Some(tx);
            }
            let ev = self.next(rx);
            let now = self.now();
            let mut reply = None;
            // Messages carry times of at most a day.
            if now >= mixtape_room::MAX_TIME_MS {
                break None;
            }
            let out = match ev {
                Ok(Some(Ev::Connected { conn, key, relay, out })) => {
                    self.outs.insert(conn, out);
                    room.connected(now, conn, key, relay)
                }
                Ok(Some(Ev::Message { conn, message })) => room.message(now, conn, message, &self.deck),
                Ok(Some(Ev::Path { conn, relay })) => room.path(conn, relay),
                Ok(Some(Ev::Gone { conn })) => {
                    self.outs.remove(&conn);
                    room.gone(now, conn)
                }
                Ok(Some(Ev::QueueChanged)) => {
                    room.queue_changed();
                    room.tick(now, &self.deck)
                }
                Ok(Some(Ev::Admit(id, allow))) => room.admit(now, id, allow),
                Ok(Some(Ev::Remove(id))) => room.remove(id),
                Ok(Some(Ev::HostOnly(on))) => room.set_host_only(on),
                Ok(Some(Ev::AskFirst(on))) => {
                    crate::identity::set_asks_first(self.deck.db(), on);
                    room.set_ask_first(now, on)
                }
                Ok(Some(Ev::Press(_) | Ev::NetworkChanged)) => Vec::new(),
                Ok(Some(Ev::SystemPause { ask, ours })) => {
                    if let Some(tx) = ask.take() {
                        reply = Some((tx, self.hold_host(&room, ours)));
                    }
                    Vec::new()
                }
                Ok(Some(Ev::SystemResume(ask))) => {
                    if let Some(tx) = ask.take() {
                        reply = Some((tx, self.unmute()));
                    }
                    Vec::new()
                }
                Ok(Some(Ev::Unhold(ask))) => {
                    if let Some(tx) = ask.take() {
                        let held = self.unmute();
                        // A track that is opening starts by itself; «play» would call it playing
                        // already, and the others would run ahead of its sound.
                        let status = self.deck.player.state().status;
                        let on_its_way = self.deck.player.is_opening()
                            || matches!(status, Status::Playing | Status::Loading | Status::Buffering);
                        // The room may have paused meanwhile, or have nothing at all.
                        if held && !on_its_way && self.deck.player.spot().current.is_some() {
                            self.deck.player.play();
                        }
                        reply = Some((tx, held));
                    }
                    Vec::new()
                }
                Ok(None) => room.tick(now, &self.deck),
                Err(()) => break None,
            };
            self.host_out(out, now, &mut room);
            self.complete();
            // A pause made meanwhile, by a guest, by him or by the sleep timer, ends no hold:
            // the room is paused and this phone stays silent, whoever presses «play» next.
            if room.members().len() < 2 {
                self.release_paused();
            }
            let view = RoomView { held: self.held.is_some(), ..host_view(&room, &invite) };
            self.show(view);
            answer_to(reply);
        };
        self.release_paused();
        let out = room.end();
        let now = self.now();
        self.host_out(out, now, &mut room);
        self.deck.player.set_plain_transitions(false);
        let ended = answer.is_none().then(|| text::end(End::Ended));
        (ended, answer)
    }

    /// A host with somebody listening is held whatever his player does, paused or idle too: a
    /// guest's «play» must not make this phone sound during a call. Muted, the player goes on
    /// as the room's clock, queue, autoplay and gapless order. A host alone is the shell's to
    /// pause; `ours`: a second pause before the first was ended; stopped meanwhile (the last
    /// guest left), there is nothing to pause nor to start again.
    fn hold_host(&mut self, room: &Host, ours: bool) -> bool {
        if self.held.is_some() {
            return true;
        }
        if room.members().len() < 2 {
            // A track that is opening will sound, whatever the status says meanwhile.
            let sounds = self.deck.player.is_opening()
                || matches!(HostDeck::spot(&self.deck).state, Playing::Playing | Playing::Loading | Playing::Stalled);
            return !sounds && ours;
        }
        self.held = Some(self.deck.player.stops());
        self.deck.player.set_muted(true);
        true
    }

    /// Ends a host's hold with the sound back.
    fn unmute(&mut self) -> bool {
        let held = self.held.take().is_some();
        if held {
            self.deck.player.set_muted(false);
        }
        held
    }

    /// Ends a host's hold because there is nobody to play for.
    fn release_paused(&mut self) {
        if self.held.take().is_some() {
            pause_then_unmute(&*self.deck.player);
        }
    }

    fn host_out(&mut self, out: Vec<host::Out>, now: u64, room: &mut Host) {
        for o in out {
            match o {
                host::Out::Send(conn, m) => {
                    if self.outs.get(&conn).is_some_and(|b| !b.send(&m)) {
                        self.outs.remove(&conn);
                        let _ = room.gone(now, conn);
                    }
                }
                host::Out::Close(conn) => {
                    let dead = room.is_dead(conn);
                    if let Some(link) = self.outs.remove(&conn)
                        && dead
                    {
                        link.cut();
                    }
                }
                host::Out::Note(n) => self.stage.toast(text::note(&n)),
                host::Out::Changed => {}
            }
        }
    }

    // ---------- guest ----------

    fn guest(&mut self, mut room: Guest, host_name: Option<String>, again: &tokio::sync::Notify, rx: &Receiver<Ev>) -> Ended {
        // Only the newest connection counts: an old one may end late.
        let mut current: Option<u32> = None;
        // Cut for its silence: the next dial waits until it is gone.
        let mut closing: Option<u32> = None;
        let mut taken = false;
        let ended = loop {
            if let Some(tx) = self.inbox.leaving() {
                break (None, Some(tx));
            }
            let ev = self.next(rx);
            let now = self.now();
            let mut state = false;
            let mut reply = None;
            let out = match ev {
                Ok(Some(Ev::Connected { conn, relay, out, .. })) => {
                    closing = None;
                    self.outs.clear();
                    self.outs.insert(conn, out);
                    current = Some(conn);
                    self.relay = relay;
                    room.connected(now)
                }
                Ok(Some(Ev::Message { conn, message })) if current == Some(conn) => {
                    state = matches!(message, Message::State { .. });
                    room.message(now, message, &self.deck)
                }
                Ok(Some(Ev::Path { conn, relay })) if current == Some(conn) => {
                    self.relay = relay;
                    room.path_changed(now);
                    Vec::new()
                }
                Ok(Some(Ev::Gone { conn })) if current == Some(conn) => {
                    current = None;
                    self.outs.clear();
                    if room.is_admitted() {
                        again.notify_one();
                    }
                    room.lost(now)
                }
                Ok(Some(Ev::Gone { conn })) if closing == Some(conn) => {
                    closing = None;
                    again.notify_one();
                    Vec::new()
                }
                Ok(Some(Ev::Press(p))) => room.press(now, p, &self.deck),
                // Once let in, a pause of the system is never the shell's to make: its «pause»
                // would be asked of the whole room.
                Ok(Some(Ev::SystemPause { ask, .. })) => match ask.take() {
                    Some(tx) if room.is_admitted() => {
                        reply = Some((tx, true));
                        let new = !room.is_aside();
                        let out = room.press(now, Press::Aside, &self.deck);
                        if new && room.is_aside() {
                            self.held = Some(self.deck.player.stops());
                        }
                        out
                    }
                    Some(tx) => {
                        reply = Some((tx, false));
                        Vec::new()
                    }
                    None => Vec::new(),
                },
                Ok(Some(Ev::SystemResume(ask))) => match ask.take() {
                    Some(tx) => {
                        reply = Some((tx, room.is_aside()));
                        room.press(now, Press::Back, &self.deck)
                    }
                    None => Vec::new(),
                },
                Ok(Some(Ev::Unhold(ask))) => match ask.take() {
                    Some(tx) => {
                        let held = room.is_aside();
                        reply = Some((tx, held));
                        if held { room.press(now, Press::Play, &self.deck) } else { Vec::new() }
                    }
                    None => Vec::new(),
                },
                Ok(Some(Ev::NetworkChanged)) => {
                    // Other delays on the new path: the common time is measured anew.
                    room.path_changed(now);
                    Vec::new()
                }
                Err(()) => break (None, None),
                Ok(None) => room.tick(now, &self.deck),
                Ok(Some(_)) => Vec::new(),
            };
            let mut over = None;
            for o in out {
                match o {
                    guest::Out::Send(m) => self.outs.values().for_each(|b| {
                        b.send(&m);
                    }),
                    guest::Out::Admitted => {
                        taken = self.take_player();
                        if !taken {
                            over = Some(text::busy());
                        }
                    }
                    guest::Out::Note(n) => self.stage.toast(text::note(&n)),
                    guest::Out::Changed => {}
                    // The link is gone before he dials again (iroh #4600).
                    guest::Out::Silent => {
                        tracing::info!("the room's host was not heard from: dialling again");
                        self.outs.values().for_each(Outbox::cut);
                        self.outs.clear();
                        closing = current.take();
                        if closing.is_none() {
                            again.notify_one();
                        }
                    }
                    guest::Out::Over(e) => over = Some(text::end(e)),
                }
            }
            if over.is_some() {
                break (over, None);
            }
            // The queue was given back meanwhile (a hand-off to the island, an update).
            if taken && !self.deck.player.is_guided() {
                break (None, None);
            }
            if state && taken {
                self.deck.set_queue(room.deck_queue());
                self.complete();
            }
            // The sleep timer ran out (or found him stopped): he stays stopped.
            if room.is_aside() && self.held.is_some_and(|stops| stops != self.deck.player.stops()) {
                room.keep_pause();
            }
            let view = self.guest_view(&room, host_name.as_deref());
            self.show(view);
            answer_to(reply);
        };
        let bye = Message::Bye { reason: ByeReason::Left };
        for b in self.outs.values() {
            b.send(&bye);
        }
        self.deck.player.guided_end();
        ended
    }

    fn take_player(&self) -> bool {
        let inbox = self.inbox.clone();
        self.deck.player.guided_start(Arc::new(move |a| {
            inbox.send(Ev::Press(press(a)));
        }))
    }

    fn guest_view(&self, room: &Guest, host_name: Option<&str>) -> RoomView {
        let phase = match (room.is_admitted(), room.is_away()) {
            (true, true) => RoomPhase::Reconnecting,
            (true, false) => RoomPhase::Following,
            (false, _) => RoomPhase::Waiting,
        };
        RoomView {
            phase,
            host_name: host_name.map(str::to_owned),
            invite: None,
            members: room.members().iter().map(|m| member(m, room.me(), self.relay)).collect(),
            requests: Vec::new(),
            host_only: room.host_only(),
            ask_first: false,
            can_control: room.may_control(),
            unsynced: room.is_unsynced(),
            unavailable: room.is_unavailable(),
            held: room.is_aside(),
            added_by: room
                .queue()
                .iter()
                .filter_map(|q| Some((q.item.to_string(), q.added_by.clone()?)))
                .collect(),
            ended: None,
        }
    }
}

/// The player as the end of a hold needs it.
trait Hush {
    fn pause(&self);
    fn set_muted(&self, muted: bool);
}

impl Hush for mixtape_player::Player {
    fn pause(&self) {
        mixtape_player::Player::pause(self);
    }
    fn set_muted(&self, muted: bool) {
        mixtape_player::Player::set_muted(self, muted);
    }
}

/// Paused first, then unmuted: no sound may start by itself after a call.
fn pause_then_unmute(player: &impl Hush) {
    player.pause();
    player.set_muted(false);
}

/// Answered after the view says the same.
fn answer_to(reply: Option<(SyncSender<bool>, bool)>) {
    if let Some((tx, answer)) = reply {
        let _ = tx.try_send(answer);
    }
}

fn press(a: UserAction) -> Press {
    match a {
        UserAction::Toggle => Press::Toggle,
        UserAction::Play => Press::Play,
        UserAction::Pause => Press::Pause,
        UserAction::Next => Press::Next,
        UserAction::Prev => Press::Prev,
        UserAction::Seek(ms) => Press::Seek(ms),
        UserAction::Jump(uid) => Press::Jump(uid),
        UserAction::PlayTracks(t) => Press::PlayTracks(t),
        UserAction::Other => Press::Other,
    }
}

fn host_view(room: &Host, invite: &str) -> RoomView {
    RoomView {
        phase: RoomPhase::Hosting,
        invite: Some(invite.to_owned()),
        members: room.members().iter().map(|m| member(m, Some(0), false)).collect(),
        requests: room.knocks().into_iter().map(|k| RoomRequest { id: k.id, name: k.name }).collect(),
        host_only: room.rights() != mixtape_room::wire::Rights::Everyone,
        ask_first: room.asks_first(),
        can_control: true,
        added_by: room.added_by().iter().map(|(uid, name)| (uid.to_string(), name.clone())).collect(),
        ..RoomView::default()
    }
}

/// `relay`: a guest's own connection, which is how he hears the host.
fn member(m: &Member, me: Option<u32>, relay: bool) -> RoomMember {
    RoomMember {
        id: m.id,
        name: m.name.clone(),
        host: m.id == 0,
        me: me == Some(m.id),
        state: match m.state {
            Listening::Loading => super::RoomMemberState::Loading,
            Listening::Paused => super::RoomMemberState::Paused,
            Listening::Unavailable => super::RoomMemberState::Unavailable,
            Listening::Offline => super::RoomMemberState::Offline,
            Listening::Listening | Listening::Unknown => super::RoomMemberState::Listening,
        },
        relay: if m.id == 0 { relay } else { m.link == Link::Relay },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct Said(Mutex<Vec<&'static str>>);

    impl Hush for Said {
        fn pause(&self) {
            self.0.lock().unwrap().push("pause");
        }
        fn set_muted(&self, muted: bool) {
            self.0.lock().unwrap().push(if muted { "mute" } else { "unmute" });
        }
    }

    #[test]
    fn a_hold_without_listeners_is_paused_before_it_is_unmuted() {
        let player = Said::default();
        pause_then_unmute(&player);
        assert_eq!(*player.0.lock().unwrap(), ["pause", "unmute"]);
    }
}
