//! Listening rooms (specs/019-listening-rooms): the commands and what they need of the app. The
//! room itself is `mixtape-room-app`. Exists only with the cargo feature `rooms`.

use crate::commands::CmdResult;
use crate::state::Session;
use mixtape_core::{AppError, ErrorKind, TrackId, tr};
use mixtape_room::guest::Guest;
use mixtape_room::host::{Host, tidy};
use mixtape_room::invite::{self, Invite};
use mixtape_room::wire;
use mixtape_room_app::actor::{self, Ev, Inbox, Role, Stage};
use mixtape_room_app::deck::Deck;
use mixtape_room_app::{net, refuse, text};
use mixtape_room_link as link;
use mixtape_yt::api::YtMusic;
use std::sync::Arc;
use tauri::State;

pub use mixtape_room_app::{
    Press, RoomInvite, RoomMember, RoomMemberState, RoomPhase, RoomRequest, RoomState, RoomView, in_a_room,
};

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

fn no_network(e: &link::LinkError) -> AppError {
    // The library's own words may name addresses.
    tracing::info!(kind = text::kind(e), "a room did not connect");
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
        Ok(Deck::new(player, st.db.clone(), st.audio.clone()))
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
    let role = Role::Host { room: Box::new(Host::new(name, secret)), invite: text.clone() };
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
    Ok(mixtape_room_app::check(&text)?)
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
    spawn(st, turn, Role::Guest { room: Box::new(room), host_name, again }, deck, inbox, rx, over)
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
