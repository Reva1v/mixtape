//! Listening rooms (specs/019-listening-rooms) without a shell: the room's thread, its links, the
//! player as the room sees it and what the interface shows. The PC app and the phone share it;
//! without an open room nothing of it runs.

pub mod actor;
pub mod deck;
pub mod net;
pub mod text;

use actor::{Ev, Inbox};
use mixtape_core::{AppError, ErrorKind, tr};
use mixtape_room::host::tidy;
use mixtape_room::invite;
use serde::Serialize;
use std::collections::BTreeMap;
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;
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
pub struct Slot {
    /// Counts openings and closings: a start that took long finds out it is not wanted any more.
    pub turn: u64,
    /// A start is under way.
    starting: bool,
    guest: bool,
    pub inbox: Option<Inbox>,
    pub view: RoomView,
}

/// In the shell's state.
#[derive(Default)]
pub struct RoomState(Mutex<Slot>);

impl RoomState {
    pub fn lock(&self) -> MutexGuard<'_, Slot> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn begin(&self, phase: RoomPhase) -> Result<(u64, RoomView), AppError> {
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
    pub fn take(&self, turn: u64, inbox: &Inbox, guest: bool) -> bool {
        let mut s = self.lock();
        if s.turn != turn {
            return false;
        }
        s.starting = false;
        s.guest = guest;
        s.inbox = Some(inbox.clone());
        true
    }

    pub fn give_up(&self, turn: u64) -> bool {
        let mut s = self.lock();
        let mine = s.turn == turn;
        if mine {
            s.starting = false;
            s.view = RoomView::default();
        }
        mine
    }

    pub fn send(&self, ev: Ev) -> bool {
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
            inbox.leave(Duration::from_secs(3));
        }
    }
}

pub fn refuse(text: &str) -> AppError {
    AppError::new(ErrorKind::Invalid, text.to_owned())
}

/// Something else that needs the player was asked for.
pub fn in_a_room() -> AppError {
    refuse(tr("Leave the room first", "Спочатку вийдіть із кімнати", "Сначала выйдите из комнаты"))
}

/// Reads an invitation; connects to nothing.
pub fn check(text: &str) -> Result<RoomInvite, AppError> {
    let invite = invite::find_in_text(text).map_err(|e| refuse(text::invite(e)))?;
    Ok(RoomInvite { host_name: invite.host_name.as_deref().map(tidy) })
}

#[cfg(test)]
mod tests;
