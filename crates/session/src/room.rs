//! Listening rooms (specs/019-listening-rooms): the app as the room's shell, and the commands.
//! The room itself is `mixtape-room-app`. Exists only with the cargo feature `rooms`; without an
//! open room nothing of it runs.

use crate::commands::CmdResult;
use crate::state::Session;
use mixtape_core::{AppError, TrackId};
use mixtape_room_app::{self as app, Deck, Shell};
use std::sync::Arc;
use tauri::State;

pub use mixtape_room_app::{
    Press, RoomInvite, RoomMember, RoomMemberState, RoomPhase, RoomRequest, RoomState, RoomView, in_a_room,
};

struct Pc(Arc<Session>);

impl Shell for Pc {
    fn room(&self) -> &RoomState {
        &self.0.room
    }

    fn deck(&self) -> Result<Deck, AppError> {
        let st = &self.0;
        if !crate::commands::settings::Prefs::load(st).rooms {
            return Err(app::turned_off());
        }
        Deck::for_room(st.player()?, st.db.clone(), st.audio.clone())
    }

    fn direct(&self) -> bool {
        crate::commands::settings::Prefs::load(&self.0).rooms_direct
    }

    fn runtime(&self) -> tokio::runtime::Handle {
        tauri::async_runtime::handle().inner().clone()
    }

    fn show(&self, view: RoomView) {
        crate::host::emit(&self.0.app, "room:changed", view);
    }

    fn toast(&self, text: String) {
        crate::events::toast_info(&self.0.app, text);
    }

    fn complete(&self, tracks: Vec<TrackId>) {
        let st = self.0.clone();
        tauri::async_runtime::spawn(async move { complete(&st, tracks).await });
    }
}

fn shell(st: &Arc<Session>) -> Arc<Pc> {
    Arc::new(Pc(st.clone()))
}

/// Covers, albums and artists of tracks that came with a room, from YouTube as for a shared link.
async fn complete(st: &Arc<Session>, tracks: Vec<TrackId>) {
    use mixtape_yt::api::YtMusic;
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

type St<'a> = State<'a, Arc<Session>>;

#[tauri::command]
pub fn room_status(state: St<'_>) -> RoomView {
    app::status(&*shell(&state))
}

#[tauri::command]
pub async fn room_open(state: St<'_>, name: String) -> CmdResult<RoomView> {
    app::open(shell(&state), name).await
}

/// Reads an invitation; connects to nothing.
#[tauri::command]
pub fn room_check(state: St<'_>, text: String) -> CmdResult<RoomInvite> {
    app::check_here(&*shell(&state), &text)
}

#[tauri::command]
pub async fn room_join(state: St<'_>, text: String, name: String) -> CmdResult<RoomView> {
    app::join(shell(&state), text, name).await
}

/// Ends or leaves the room, also while it is being opened.
pub fn leave(st: &Arc<Session>) {
    app::leave(&*shell(st));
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
    state.room.admit(id, allow);
}

#[tauri::command]
pub fn room_remove(state: St<'_>, id: u32) {
    state.room.remove(id);
}

/// The invitation's link as a QR code (SVG); `null` unless this side hosts a room.
#[tauri::command]
pub fn room_qr(state: St<'_>) -> CmdResult<Option<String>> {
    app::invite_qr(&*shell(&state))
}

#[tauri::command]
pub fn room_rights(state: St<'_>, host_only: bool) {
    state.room.rights(host_only);
}

/// Whether new people wait for the host to let them in; kept for his next rooms.
#[tauri::command]
pub fn room_ask(state: St<'_>, on: bool) {
    state.room.ask_first(on);
}
