//! Listening rooms (specs/019-listening-rooms) without a shell: the room's thread, its links, the
//! player as the room sees it and what the interface shows. The PC app and the phone share it,
//! each through its own [`Shell`]; without an open room nothing of it runs.

mod actor;
mod deck;
#[cfg(test)]
mod hold_tests;
mod identity;
mod net;
#[cfg(test)]
mod net_tests;
#[cfg(test)]
#[path = "../../sync/src/qr_read.rs"]
mod qr_read;
#[cfg(test)]
mod shell_tests;
#[cfg(test)]
mod tests;
mod text;
#[cfg(test)]
mod wired_tests;

use actor::{Ask, Ev, Inbox, Role, Stage};
use mixtape_core::{AppError, ErrorKind, TrackId, tr, trf};
use mixtape_room::guest::Guest;
use mixtape_room::host::{Host, tidy};
use mixtape_room::invite::{self, Invite};
use mixtape_room::wire;
use mixtape_room_link as link;
use serde::Serialize;
use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::sync::atomic::Ordering;
use std::sync::mpsc::RecvTimeoutError;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};
use tokio::runtime::Handle;
use ts_rs::TS;

pub use deck::Deck;
pub use link::Options as LinkOptions;
pub use mixtape_room::guest::Press;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum RoomPhase {
    #[default]
    None,
    Opening,
    Hosting,
    Connecting,
    /// To be let in.
    Waiting,
    Following,
    Reconnecting,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum RoomMemberState {
    Listening,
    Loading,
    Paused,
    Unavailable,
    Offline,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct RoomMember {
    pub id: u32,
    pub name: String,
    pub host: bool,
    pub me: bool,
    pub state: RoomMemberState,
    /// Connected through n0's server, not directly.
    pub relay: bool,
}

/// Somebody who waits to be let in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct RoomRequest {
    pub id: u32,
    pub name: String,
}

/// `room:changed` and the answer of the commands.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct RoomView {
    pub phase: RoomPhase,
    #[ts(optional)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub host_name: Option<String>,
    /// The invitation's link, what is copied and shared (host).
    #[ts(optional)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub invite: Option<String>,
    pub members: Vec<RoomMember>,
    pub requests: Vec<RoomRequest>,
    pub host_only: bool,
    /// New people wait for the host to let them in (host).
    pub ask_first: bool,
    pub can_control: bool,
    pub unsynced: bool,
    /// The current track cannot be played here.
    pub unavailable: bool,
    /// Stopped or muted for this member alone, by a pause the system made. A host's stays
    /// over a pause of the room: it is shown paused or playing, and he does not sound.
    pub held: bool,
    /// Queue item → who added it.
    pub added_by: BTreeMap<String, String>,
    /// Once, when a room ended not by the user: why.
    #[ts(optional)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ended: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct RoomInvite {
    /// As the invitation says; nobody has checked it.
    #[ts(optional)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub host_name: Option<String>,
    /// The room hides its members' addresses from each other (specs/020).
    pub hidden: bool,
    /// It is the room this device is in, or is on its way to.
    pub current: bool,
}

/// What the room needs of the app around it: the PC's (Tauri) or the phone's. The room's own
/// state lives in the shell too.
pub trait Shell: Send + Sync + 'static {
    /// Lives in the shell's state.
    fn room(&self) -> &RoomState;
    /// The player, when it is free for a room. Blocking. Refuses when rooms are turned off
    /// ([`turned_off`]) and while a game's fragment plays ([`Deck::for_room`]).
    fn deck(&self) -> Result<Deck, AppError>;
    /// Where the room's network tasks run.
    fn runtime(&self) -> Handle;
    /// The view changed. Called from any thread; must not block.
    fn show(&self, view: RoomView);
    /// A short message for the screen («Anna: pause»).
    fn toast(&self, text: String);
    /// Tracks that came with a room and have no cover here: fetch covers and names. Must not
    /// block; stops once [`RoomState::is_open`] is `false`.
    fn complete(&self, tracks: Vec<TrackId>);
    /// The setting «Direct connection»: members may see each other's IP address. Read when a room
    /// is opened or joined; off, everything goes through the relay (specs/020).
    fn direct(&self) -> bool {
        false
    }
    /// Monotonic milliseconds. A phone's clock also counts the time it sleeps.
    fn now_ms(&self) -> u64 {
        monotonic_ms()
    }
    /// Tests on one machine; the apps leave it as it is.
    #[doc(hidden)]
    fn network(&self) -> Network {
        Network::default()
    }
}

/// Where a room binds and where a guest looks for its host.
#[doc(hidden)]
#[derive(Debug, Clone, Default)]
pub struct Network {
    pub link: LinkOptions,
    /// The host's address, instead of what the invitation says.
    pub host_at: Option<SocketAddr>,
}

fn monotonic_ms() -> u64 {
    static FIRST: OnceLock<Instant> = OnceLock::new();
    u64::try_from(FIRST.get_or_init(Instant::now).elapsed().as_millis()).unwrap_or(u64::MAX)
}

#[derive(Default)]
struct Slot {
    /// Counts openings and closings: a start that took long finds out it is not wanted any more.
    turn: u64,
    /// A start is under way.
    starting: bool,
    guest: bool,
    inbox: Option<Inbox>,
    view: RoomView,
    /// The invitation's link alone (host).
    link: Option<String>,
    /// The host's key of the room that is open or on its way.
    at: Option<[u8; 32]>,
    /// The room took a pause of the system: the resume that follows is the room's too, also
    /// when the hold ended meanwhile, so that the shell starts nothing by itself. A second pause
    /// before that resume does not forget it.
    took: bool,
}

/// What becomes of a question the room has not answered in time.
enum Late {
    /// It is carried out when its turn comes; the asker takes this for the answer.
    Stays(bool),
    /// It is dropped, so that it is not carried out after the shell did its own.
    GivenUp,
}

/// In the shell's state.
#[derive(Default)]
pub struct RoomState(Mutex<Slot>);

impl RoomState {
    fn lock(&self) -> MutexGuard<'_, Slot> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn begin(&self, phase: RoomPhase) -> Result<(u64, RoomView), AppError> {
        let mut s = self.lock();
        if s.starting || s.inbox.is_some() {
            return Err(refuse(tr(
                "Leave the current room first",
                "Спочатку вийдіть із поточної кімнати",
                "Сначала выйдите из текущей комнаты",
            )));
        }
        s.turn += 1;
        s.starting = true;
        s.view = RoomView { phase, ..RoomView::default() };
        s.link = None;
        s.at = None;
        s.took = false;
        Ok((s.turn, s.view.clone()))
    }

    /// Takes the room up unless it was given up meanwhile.
    fn take(&self, turn: u64, inbox: &Inbox, guest: bool) -> bool {
        let mut s = self.lock();
        if s.turn != turn {
            return false;
        }
        s.starting = false;
        s.guest = guest;
        s.inbox = Some(inbox.clone());
        true
    }

    fn give_up(&self, turn: u64) -> bool {
        let mut s = self.lock();
        let mine = s.turn == turn;
        if mine {
            s.starting = false;
            s.view = RoomView::default();
        }
        mine
    }

    /// Whether the start of this turn was not given up.
    fn is_wanted(&self, turn: u64) -> bool {
        self.lock().turn == turn
    }

    fn is_at(&self, host: &[u8; 32]) -> bool {
        let s = self.lock();
        (s.starting || s.inbox.is_some()) && s.at.as_ref() == Some(host)
    }

    fn set_at(&self, turn: u64, host: [u8; 32]) {
        let mut s = self.lock();
        if s.turn == turn {
            s.at = Some(host);
        }
    }

    fn send(&self, ev: Ev) -> bool {
        self.lock().inbox.clone().is_some_and(|i| i.send(ev))
    }

    pub fn is_open(&self) -> bool {
        self.lock().inbox.is_some()
    }

    /// The player's queue changed (any thread, never blocks).
    pub fn queue_changed(&self) {
        self.send(Ev::QueueChanged);
    }

    /// Hands what a guest pressed to the room; `false` when this player is the user's own.
    pub fn press(&self, press: impl FnOnce() -> Press) -> bool {
        let inbox = {
            let s = self.lock();
            // Not let in yet: the queue is still his.
            if !s.guest || !matches!(s.view.phase, RoomPhase::Following | RoomPhase::Reconnecting) {
                return false;
            }
            s.inbox.clone()
        };
        inbox.is_some_and(|i| i.send(Ev::Press(press())))
    }

    /// Ends or leaves the room and waits until the player is the user's again.
    pub fn leave(&self) {
        let inbox = {
            let mut s = self.lock();
            s.turn += 1;
            s.starting = false;
            s.link = None;
            s.inbox.take()
        };
        if let Some(inbox) = inbox {
            inbox.leave(Duration::from_secs(3));
        }
    }

    /// The host lets somebody in, or not.
    pub fn admit(&self, id: u32, allow: bool) {
        self.send(Ev::Admit(id, allow));
    }

    /// The host removes a member.
    pub fn remove(&self, id: u32) {
        self.send(Ev::Remove(id));
    }

    /// Who controls the room: the host alone, or everyone.
    pub fn rights(&self, host_only: bool) {
        self.send(Ev::HostOnly(host_only));
    }

    /// Whether new people wait for the host; kept for his next rooms.
    pub fn ask_first(&self, on: bool) {
        self.send(Ev::AskFirst(on));
    }

    /// The system takes the sound (a call, another app). `true`: the room took it; `false`: the
    /// shell pauses as always. For a guest who was let in it is always `true`: the shell's
    /// «pause» would be asked of the whole room.
    ///
    /// This and the two below wait for the room's thread (a moment): not to be called from
    /// [`Shell::show`] or [`Shell::toast`], nor from the player's event sink, which the room's
    /// own thread runs when it commands the player.
    pub fn system_pause(&self) -> bool {
        let (ours, guest) = {
            let s = self.lock();
            let admitted = matches!(s.view.phase, RoomPhase::Following | RoomPhase::Reconnecting);
            (s.took, s.guest && admitted)
        };
        // A guest's stays queued however long the room is busy; a host's is given up.
        let late = if guest { Late::Stays(true) } else { Late::GivenUp };
        let took = self.ask(|ask| Ev::SystemPause { ask, ours }, late);
        self.lock().took = took;
        took
    }

    /// The system gives the sound back. `true`: the room took it; `false`: the shell resumes as
    /// always.
    pub fn system_resume(&self) -> bool {
        let took = std::mem::take(&mut self.lock().took);
        if took {
            self.ask(Ev::SystemResume, Late::Stays(true));
        }
        took
    }

    /// The user pressed play while held: `true` when the room brought him back, `false` when
    /// he was not held and the shell plays as always.
    pub fn unhold(&self) -> bool {
        self.ask(Ev::Unhold, Late::GivenUp)
    }

    fn ask(&self, ev: impl FnOnce(Ask) -> Ev, late: Late) -> bool {
        let Some(inbox) = self.lock().inbox.clone() else { return false };
        let (ask, answer, taken) = Ask::new();
        if !inbox.send(ev(ask)) {
            return false;
        }
        match (answer.recv_timeout(Duration::from_secs(1)), late) {
            (Ok(answer), _) => answer,
            (Err(RecvTimeoutError::Disconnected), _) => false,
            (Err(RecvTimeoutError::Timeout), Late::Stays(answer)) => answer,
            // Never carried out after this, unless the room is at it already.
            (Err(RecvTimeoutError::Timeout), Late::GivenUp) => {
                taken.swap(true, Ordering::SeqCst) && answer.recv_timeout(Duration::from_secs(2)).unwrap_or(false)
            }
        }
    }

    pub fn is_held(&self) -> bool {
        self.lock().view.held
    }

    /// The device moved to another network. Nothing without a room.
    pub fn network_changed(&self) {
        let inbox = self.lock().inbox.clone();
        if let Some(inbox) = inbox {
            inbox.network_changed();
        }
    }
}

fn refuse(text: &str) -> AppError {
    AppError::new(ErrorKind::Invalid, text.to_owned())
}

/// Something else that needs the player was asked for.
pub fn in_a_room() -> AppError {
    refuse(tr("Leave the room first", "Спочатку вийдіть із кімнати", "Сначала выйдите из комнаты"))
}

/// What [`Shell::deck`] answers while the preference is off.
pub fn turned_off() -> AppError {
    refuse(tr("Rooms are turned off in settings", "Кімнати вимкнено в налаштуваннях", "Комнаты выключены в настройках"))
}

fn internal(e: impl std::fmt::Display) -> AppError {
    let text = trf!("Internal error: {e}", "Внутрішня помилка: {e}", "Внутренняя ошибка: {e}");
    AppError::new(ErrorKind::Internal, text)
}

fn no_network(e: &link::LinkError) -> AppError {
    // The library's own words may name addresses.
    tracing::info!(kind = text::kind(e), "a room did not connect");
    AppError::new(ErrorKind::Network, text::link(e).to_owned())
}

pub fn status(s: &dyn Shell) -> RoomView {
    s.room().lock().view.clone()
}

/// Reads an invitation; connects to nothing.
pub fn check(text: &str) -> Result<RoomInvite, AppError> {
    let invite = invite::find_in_text(text).map_err(|e| refuse(text::invite(e)))?;
    Ok(RoomInvite { host_name: invite.host_name.as_deref().map(tidy), hidden: invite.hidden, current: false })
}

/// [`check`], which also says whether this device is in that room already.
pub fn check_here(s: &dyn Shell, text: &str) -> Result<RoomInvite, AppError> {
    let here = invite::find_in_text(text).is_ok_and(|i| s.room().is_at(&i.host_key));
    Ok(RoomInvite { current: here, ..check(text)? })
}

/// The invitation's link alone (`https://…#room=…`), for the host of an open room.
pub fn invite_link(s: &dyn Shell) -> Option<String> {
    let slot = s.room().lock();
    slot.link.clone().filter(|_| slot.inbox.is_some() && !slot.guest)
}

/// [`invite_link`] as a QR code (SVG), for the host of an open room.
pub fn invite_qr(s: &dyn Shell) -> Result<Option<String>, AppError> {
    invite_link(s).map(|link| mixtape_sync::qr::svg(&link)).transpose()
}

/// Opens a room with what plays now.
pub async fn open(s: Arc<dyn Shell>, name: String) -> Result<RoomView, AppError> {
    let runtime = s.runtime();
    let task = async move {
        let deck = free_player(&s).await?;
        let (turn, view) = s.room().begin(RoomPhase::Opening)?;
        s.show(view);
        let opened = host_up(&s, turn, &name, deck).await;
        settle(&*s, turn, opened)
    };
    runtime.spawn(task).await.map_err(internal)?
}

/// Joins the room of the invitation in `text`; in that room already, nothing happens.
pub async fn join(s: Arc<dyn Shell>, text: String, name: String) -> Result<RoomView, AppError> {
    let invite = invite::find_in_text(&text).map_err(|e| refuse(text::invite(e)))?;
    if s.room().is_at(&invite.host_key) {
        return Ok(status(&*s));
    }
    let runtime = s.runtime();
    let task = async move {
        let deck = free_player(&s).await?;
        let (turn, mut view) = s.room().begin(RoomPhase::Connecting)?;
        s.room().set_at(turn, invite.host_key);
        view.host_name = invite.host_name.as_deref().map(tidy);
        publish(&*s, turn, view);
        let joined = guest_up(&s, turn, invite, &name, deck).await;
        settle(&*s, turn, joined)
    };
    runtime.spawn(task).await.map_err(internal)?
}

/// Ends or leaves the room, also while it is being opened. Blocking, 3 s at most.
pub fn leave(s: &dyn Shell) {
    s.room().leave();
    s.room().lock().view = RoomView::default();
    s.show(RoomView::default());
}

async fn free_player(s: &Arc<dyn Shell>) -> Result<Deck, AppError> {
    let shell = s.clone();
    s.runtime().spawn_blocking(move || shell.deck()).await.map_err(internal)?
}

/// [`Shell::direct`] reads the settings from the disk.
async fn direct(s: &Arc<dyn Shell>) -> Result<bool, AppError> {
    let shell = s.clone();
    s.runtime().spawn_blocking(move || shell.direct()).await.map_err(internal)
}

/// The end of a start: one that failed leaves no trace.
fn settle(s: &dyn Shell, turn: u64, started: Result<(), AppError>) -> Result<RoomView, AppError> {
    if started.is_err() && s.room().give_up(turn) {
        s.show(RoomView::default());
    }
    started?;
    Ok(status(s))
}

/// `hidden`: no direct path exists for this endpoint, so no other member learns its address.
fn link_options(network: &Network, hidden: bool) -> LinkOptions {
    LinkOptions { relay_only: hidden, ..network.link.clone() }
}

/// A guest hides unless both the room and he allow direct connections.
fn guest_hides(invite: &Invite, direct: bool) -> bool {
    invite.hidden || !direct
}

async fn host_up(s: &Arc<dyn Shell>, turn: u64, name: &str, deck: Deck) -> Result<(), AppError> {
    let hidden = !direct(s).await?;
    let options = link_options(&s.network(), hidden);
    let host = match link::Host::open(&options).await {
        // A network that was just waking up gets another chance.
        Err(link::LinkError::NoRelay) if s.room().is_wanted(turn) => link::Host::open(&options).await,
        opened => opened,
    };
    let host = host.map_err(|e| no_network(&e))?;
    let mut secret = [0; 16];
    getrandom::fill(&mut secret).map_err(internal)?;
    let name = tidy(name);
    let invite = Invite {
        host_key: host.key(),
        secret,
        relay: host.relay().filter(|r| invite::is_valid_relay(r)),
        host_name: Some(name.clone()),
        hidden,
    };
    let url = invite.link().map_err(internal)?;
    let (inbox, rx) = Inbox::channel();
    if !s.room().take(turn, &inbox, false) {
        host.close().await;
        return Ok(());
    }
    s.room().set_at(turn, host.key());
    let ask_first = {
        let db = deck.db().clone();
        s.runtime().spawn_blocking(move || identity::asks_first(&db)).await.map_err(internal)?
    };
    let (over, stop) = tokio::sync::watch::channel(false);
    tokio::spawn(net::serve(host, inbox.clone(), stop));
    let mut room = Host::new(name, secret);
    room.set_ask_first(0, ask_first);
    let role = Role::Host { room: Box::new(room), invite: url.clone() };
    {
        let mut slot = s.room().lock();
        if slot.turn == turn {
            slot.view = RoomView { phase: RoomPhase::Hosting, invite: Some(url.clone()), can_control: true, ask_first, ..RoomView::default() };
            slot.link = Some(url);
        }
    }
    run(s, turn, role, deck, inbox, rx, over)
}

async fn guest_up(s: &Arc<dyn Shell>, turn: u64, invite: Invite, name: &str, deck: Deck) -> Result<(), AppError> {
    let room = Guest::new(0, tidy(name), env!("CARGO_PKG_VERSION").into(), invite.secret);
    let hello = wire::encode(&room.hello()).map_err(internal)?;
    let network = s.network();
    let hidden = guest_hides(&invite, direct(s).await?);
    let db = deck.db().clone();
    let known = invite.clone();
    let identity = s.runtime().spawn_blocking(move || identity::of(&db, &known)).await.map_err(internal)??;
    let options = LinkOptions { identity: Some(identity), ..link_options(&network, hidden) };
    let to = net::Address { key: invite.host_key, relay: invite.relay, local: network.host_at };
    let guest = link::Guest::open(&options).await.map_err(|e| no_network(&e))?;
    let first = match net::reach(&guest, &to, &hello, || s.room().is_wanted(turn)).await {
        Ok(Some(l)) => l,
        // Given up meanwhile.
        Ok(None) => {
            guest.close().await;
            return Ok(());
        }
        Err(e) => {
            guest.close().await;
            return Err(no_network(&e));
        }
    };
    let (inbox, rx) = Inbox::channel();
    if !s.room().take(turn, &inbox, true) {
        first.close();
        guest.close().await;
        return Ok(());
    }
    let (over, stop) = tokio::sync::watch::channel(false);
    let again = Arc::new(tokio::sync::Notify::new());
    net::attach(1, first, &inbox);
    tokio::spawn(net::stay(guest, to, hello, inbox.clone(), again.clone(), stop));
    let host_name = invite.host_name.as_deref().map(tidy);
    {
        let mut slot = s.room().lock();
        if slot.turn == turn {
            slot.view = RoomView { phase: RoomPhase::Waiting, host_name: host_name.clone(), ..RoomView::default() };
        }
    }
    run(s, turn, Role::Guest { room: Box::new(room), host_name, again }, deck, inbox, rx, over)
}

/// The room's own thread.
fn run(
    s: &Arc<dyn Shell>,
    turn: u64,
    role: Role,
    deck: Deck,
    inbox: Inbox,
    rx: std::sync::mpsc::Receiver<Ev>,
    over: tokio::sync::watch::Sender<bool>,
) -> Result<(), AppError> {
    let stage = Arc::new(Turn { shell: s.clone(), turn });
    std::thread::Builder::new()
        .name("room".into())
        .spawn(move || actor::run(role, deck, stage, inbox, rx, over))
        .map(|_| ())
        .map_err(internal)
}

/// What one room, the turn's, tells its shell.
struct Turn {
    shell: Arc<dyn Shell>,
    turn: u64,
}

impl Stage for Turn {
    fn show(&self, view: RoomView) {
        publish(&*self.shell, self.turn, view);
    }

    fn toast(&self, text: String) {
        self.shell.toast(text);
    }

    fn unknown(&self, tracks: Vec<TrackId>) {
        self.shell.complete(tracks);
    }

    fn now_ms(&self) -> u64 {
        self.shell.now_ms()
    }

    fn closed(&self) {
        let mut s = self.shell.room().lock();
        if s.turn == self.turn {
            s.inbox = None;
        }
    }
}

fn publish(s: &dyn Shell, turn: u64, view: RoomView) {
    {
        let mut slot = s.room().lock();
        // Its own end is shown by the one who left; a later room is not overwritten.
        if slot.turn != turn {
            return;
        }
        slot.view = RoomView { ended: None, ..view.clone() };
    }
    s.show(view);
}
