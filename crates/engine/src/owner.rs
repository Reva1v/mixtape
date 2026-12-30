//! The engine's answers on the hand-off channel (M8): the standalone Mixtape goes first. While it
//! holds the playback the engine starts nothing. The island's full owner machine stays where it is
//! (`music/owner.rs`); this is the part of it that needs the session.

use crate::host::EngineHost;
use crate::link::{Channel, Handler, Probe};
use mixtape_library::views::ViewKind;
use mixtape_session::Session;
use mixtape_session::handoff::{Handoff, Peer};
use serde_json::json;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use tauri::AppHandle;

struct EngineOwner {
    app: AppHandle,
    session: Arc<Session>,
    host: Arc<EngineHost>,
}

impl EngineOwner {
    fn away(&self, away: bool) {
        self.host.away.store(away, Ordering::SeqCst);
        self.host.send(json!({"t": "owner", "owner": if away { "standalone" } else { "island" }}));
    }
}

impl Handler for EngineOwner {
    fn connected(&self, _peer: &Peer) {
        self.host.send(json!({"t": "linked"}));
    }
    fn claimed(&self) -> Option<Handoff> {
        self.away(true);
        self.session.handoff_out()
    }
    fn gave(&self, _ok: bool) {
        self.session.park();
        self.session.media.clear();
    }
    fn bye(&self, state: Option<Handoff>) {
        self.away(false);
        if let Some(state) = state
            && let Err(e) = self.session.handoff_in(state, false)
        {
            self.host.send(json!({"t": "error", "message": e.message}));
        }
    }
    fn lost(&self) {
        self.away(false);
    }
    fn changed(&self, kinds: Vec<ViewKind>) {
        mixtape_session::commands::library::emit_changed_local(&self.app, &kinds);
    }
}

/// A command that would start the engine's own playback while the standalone app has it.
pub fn needs_playback(cmd: &str) -> bool {
    cmd.starts_with("mix_")
        || matches!(
            cmd,
            "play" | "player_toggle" | "player_next" | "player_prev" | "player_seek" | "queue_add"
                | "queue_jump" | "discover_play" | "discover_replay" | "discover_play_finds"
                | "discover_mix_finds"
        )
}

/// Serves `-island` and looks for a running app at start. `names` is `<island pipe>|<app pipe>`.
pub async fn start(app: AppHandle, session: Arc<Session>, host: Arc<EngineHost>, names: String) {
    let Some((island, standalone)) = names.split_once('|') else { return };
    let handler = Arc::new(EngineOwner { app, session, host: host.clone() });
    let rt = tokio::runtime::Handle::current();
    match Channel::start(&rt, island, standalone, handler.clone()) {
        Ok(ch) => {
            if ch.probe().await == Probe::Linked {
                handler.away(true);
            }
            *host.link.lock().expect("link poisoned") = Some(ch);
        }
        Err(e) => host.send(json!({"t": "error", "message": e.to_string()})),
    }
}
