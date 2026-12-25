//! Listening rooms (specs/019-listening-rooms): open or join one, and what the interface sees of
//! it. Exists only with the cargo feature `rooms`; without an open room nothing of it runs.

mod actor;
mod deck;
mod net;
mod text;

use crate::commands::CmdResult;
use crate::state::Session;
use actor::{Ev, Inbox, Role, Stage};
use deck::Deck;
use mixtape_core::{AppError, ErrorKind, TrackId, tr};
use mixtape_room::guest::Guest;
use mixtape_room::host::{Host, tidy};
use mixtape_room::invite::{self, Invite};
use mixtape_room::wire;
use mixtape_room_link as link;
use mixtape_yt::api::YtMusic;
use serde::Serialize;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;
use tauri::State;
use ts_rs::TS;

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
    /// The whole message to copy (host).
    #[ts(optional)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub invite: Option<String>,
    pub members: Vec<RoomMember>,
    pub requests: Vec<RoomRequest>,
    pub host_only: bool,
    pub can_control: bool,
    pub unsynced: bool,
    /// The current track cannot be played here.
    pub unavailable: bool,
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
}

/// In [`Session`].
#[derive(Default)]
pub struct RoomState(Mutex<Slot>);

impl RoomState {
    fn lock(&self) -> MutexGuard<'_, Slot> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn begin(&self, phase: RoomPhase) -> CmdResult<(u64, RoomView)> {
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
            s.inbox.take()
        };
        if let Some(inbox) = inbox {
            let (tx, rx) = std::sync::mpsc::sync_channel(1);
            if inbox.send(Ev::Leave(tx)) {
                let _ = rx.recv_timeout(Duration::from_secs(3));
            }
        }
    }
}

struct AppStage {
    st: Arc<Session>,
    turn: u64,
}

impl Stage for AppStage {
    fn show(&self, view: RoomView) {
        show(&self.st, self.turn, view);
    }

    fn toast(&self, text: String) {
        crate::events::toast_info(&self.st.app, text);
    }

    fn unknown(&self, tracks: Vec<TrackId>) {
        let st = self.st.clone();
        tauri::async_runtime::spawn(async move { complete(&st, tracks).await });
    }

    fn closed(&self) {
        let mut s = self.st.room.lock();
        if s.turn == self.turn {
            s.inbox = None;
        }
    }
}

fn show(st: &Arc<Session>, turn: u64, view: RoomView) {
    {
        let mut s = st.room.lock();
        // Its own end is shown by the one who left; a later room is not overwritten.
        if s.turn != turn {
            return;
        }
        s.view = RoomView { ended: None, ..view.clone() };
    }
    crate::host::emit(&st.app, "room:changed", view);
}

/// Covers, albums and artists of tracks that came with a room, from YouTube as for a shared link.
async fn complete(st: &Arc<Session>, tracks: Vec<TrackId>) {
    for id in tracks {
        if !st.room.is_open() {
            return;
        }
        let Ok(found) = st.yt.track(&id).await else { continue };
        if let Err(e) = mixtape_sync::sources::store_tracks(st.yt.http(), &st.db, &st.covers, vec![found]).await {
            tracing::debug!(error = %e, "a room's track was not completed");
            continue;
        }
        let st = st.clone();
        let _ = tauri::async_runtime::spawn_blocking(move || {
            crate::host::emit(&st.app, "queue:changed", ());
            let current = st.running_player().and_then(|p| p.current_track());
            if let Some(t) = current.filter(|t| t.id == id) {
                crate::events::announce_track(&st, t);
            }
        })
        .await;
    }
}

fn refuse(text: &str) -> AppError {
    AppError::new(ErrorKind::Invalid, text.to_owned())
}

/// Something else that needs the player was asked for.
pub fn in_a_room() -> AppError {
    refuse(tr("Leave the room first", "Спочатку вийдіть із кімнати", "Сначала выйдите из комнаты"))
}

fn no_network(e: &link::LinkError) -> AppError {
    tracing::info!(error = %e, "a room did not connect");
    AppError::new(ErrorKind::Network, text::link(e).to_owned())
}

type St<'a> = State<'a, Arc<Session>>;

/// The player, when it is free for a room.
async fn ready(st: &Arc<Session>) -> CmdResult<Deck> {
    let st = st.clone();
    crate::commands::blocking(move || {
        if !crate::commands::settings::Prefs::load(&st).rooms {
            return Err(refuse(tr("Rooms are turned off in settings", "Кімнати вимкнено в налаштуваннях", "Комнаты выключены в настройках")));
        }
        let player = st.player()?;
        if player.is_previewing() {
            return Err(refuse(&text::busy()));
        }
        Ok(Deck { player, db: st.db.clone(), audio: st.audio.clone() })
    })
    .await
}

fn spawn(st: &Arc<Session>, turn: u64, role: Role, deck: Deck, inbox: Inbox, rx: std::sync::mpsc::Receiver<Ev>, over: tokio::sync::watch::Sender<bool>) -> CmdResult<()> {
    let stage = Arc::new(AppStage { st: st.clone(), turn });
    std::thread::Builder::new()
        .name("room".into())
        .spawn(move || actor::run(role, deck, stage, inbox, rx, over))
        .map(|_| ())
        .map_err(|e| AppError::new(ErrorKind::Internal, e.to_string()))
}

fn current_view(st: &Session) -> RoomView {
    st.room.lock().view.clone()
}

#[tauri::command]
pub fn room_status(state: St<'_>) -> RoomView {
    current_view(&state)
}

#[tauri::command]
pub async fn room_open(state: St<'_>, name: String) -> CmdResult<RoomView> {
    let st = state.inner().clone();
    let deck = ready(&st).await?;
    let (turn, view) = st.room.begin(RoomPhase::Opening)?;
    crate::host::emit(&st.app, "room:changed", view);
    let opened = open(&st, turn, &name, deck).await;
    if opened.is_err() && st.room.give_up(turn) {
        crate::host::emit(&st.app, "room:changed", RoomView::default());
    }
    opened?;
    Ok(current_view(&st))
}

async fn open(st: &Arc<Session>, turn: u64, name: &str, deck: Deck) -> CmdResult<()> {
    let host = link::Host::open(&link::Options::default()).await.map_err(|e| no_network(&e))?;
    let mut secret = [0; 16];
    getrandom::fill(&mut secret).map_err(|e| AppError::new(ErrorKind::Internal, e.to_string()))?;
    let name = tidy(name);
    let invite = Invite {
        host_key: host.key(),
        secret,
        relay: host.relay().filter(|r| invite::is_valid_relay(r)),
        host_name: Some(name.clone()),
    };
    let text = text::invitation(&invite.link().map_err(|e| AppError::new(ErrorKind::Internal, e.to_string()))?);
    let (inbox, rx) = Inbox::channel();
    if !st.room.take(turn, &inbox, false) {
        host.close().await;
        return Ok(());
    }
    let (over, stop) = tokio::sync::watch::channel(false);
    tauri::async_runtime::spawn(net::serve(host, inbox.clone(), stop));
    let role = Role::Host { room: Host::new(name, secret), invite: text.clone() };
    {
        let mut s = st.room.lock();
        if s.turn == turn {
            s.view = RoomView { phase: RoomPhase::Hosting, invite: Some(text), can_control: true, ..RoomView::default() };
        }
    }
    spawn(st, turn, role, deck, inbox, rx, over)
}

/// Reads an invitation; connects to nothing.
#[tauri::command]
pub fn room_check(text: String) -> CmdResult<RoomInvite> {
    let invite = invite::find_in_text(&text).map_err(|e| refuse(text::invite(e)))?;
    Ok(RoomInvite { host_name: invite.host_name.as_deref().map(tidy) })
}

#[tauri::command]
pub async fn room_join(state: St<'_>, text: String, name: String) -> CmdResult<RoomView> {
    let st = state.inner().clone();
    let invite = invite::find_in_text(&text).map_err(|e| refuse(text::invite(e)))?;
    let deck = ready(&st).await?;
    let (turn, mut view) = st.room.begin(RoomPhase::Connecting)?;
    view.host_name = invite.host_name.as_deref().map(tidy);
    show(&st, turn, view);
    let joined = join(&st, turn, invite, &name, deck).await;
    if joined.is_err() && st.room.give_up(turn) {
        crate::host::emit(&st.app, "room:changed", RoomView::default());
    }
    joined?;
    Ok(current_view(&st))
}

async fn join(st: &Arc<Session>, turn: u64, invite: Invite, name: &str, deck: Deck) -> CmdResult<()> {
    let room = Guest::new(0, tidy(name), env!("CARGO_PKG_VERSION").into(), invite.secret);
    let hello = wire::encode(&room.hello()).map_err(|e| AppError::new(ErrorKind::Internal, e.to_string()))?;
    let to = net::Address { key: invite.host_key, relay: invite.relay, local: None };
    let guest = link::Guest::open(&link::Options::default()).await.map_err(|e| no_network(&e))?;
    let first = match net::dial(&guest, &to, &hello).await {
        Ok(l) => l,
        Err(e) => {
            guest.close().await;
            return Err(no_network(&e));
        }
    };
    let (inbox, rx) = Inbox::channel();
    if !st.room.take(turn, &inbox, true) {
        first.close();
        guest.close().await;
        return Ok(());
    }
    let (over, stop) = tokio::sync::watch::channel(false);
    let again = Arc::new(tokio::sync::Notify::new());
    net::attach(1, first, &inbox);
    tauri::async_runtime::spawn(net::stay(guest, to, hello, inbox.clone(), again.clone(), stop));
    let host_name = invite.host_name.as_deref().map(tidy);
    {
        let mut s = st.room.lock();
        if s.turn == turn {
            s.view = RoomView { phase: RoomPhase::Waiting, host_name: host_name.clone(), ..RoomView::default() };
        }
    }
    spawn(st, turn, Role::Guest { room, host_name, again }, deck, inbox, rx, over)
}

/// Ends or leaves the room, also while it is being opened.
pub fn leave(st: &Arc<Session>) {
    st.room.leave();
    st.room.lock().view = RoomView::default();
    crate::host::emit(&st.app, "room:changed", RoomView::default());
}

#[tauri::command]
pub async fn room_leave(state: St<'_>) -> CmdResult<()> {
    let st = state.inner().clone();
    crate::commands::blocking(move || {
        leave(&st);
        Ok(())
    })
    .await
}

#[tauri::command]
pub fn room_admit(state: St<'_>, id: u32, allow: bool) {
    state.room.send(Ev::Admit(id, allow));
}

#[tauri::command]
pub fn room_remove(state: St<'_>, id: u32) {
    state.room.send(Ev::Remove(id));
}

#[tauri::command]
pub fn room_rights(state: St<'_>, host_only: bool) {
    state.room.send(Ev::HostOnly(host_only));
}

#[cfg(test)]
mod tests;
