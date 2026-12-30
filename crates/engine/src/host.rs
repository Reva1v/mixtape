//! The engine as the session's host: no interface window of its own yet, SMTC on an
//! invisible window, and what the island has to do goes to it over the pipe.

use crate::core::Core;
use crate::proto::FromEngine;
use crate::serve::Outbox;
use mixtape_core::Track;
use mixtape_player::PlaybackState;
use mixtape_session::{Host, HostKind};
use std::path::PathBuf;
use std::sync::atomic::{AtomicIsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock, Weak};
use tauri::AppHandle;

/// What the host and the core both reach.
#[derive(Default)]
pub struct Shared {
    /// The invisible window for SMTC; 0 = none.
    pub hwnd: AtomicIsize,
    pub out: Mutex<Option<Outbox>>,
    /// Hears the player through the host.
    pub core: OnceLock<Weak<Core>>,
}

impl Shared {
    /// Nothing is sent before the island's `hello`.
    pub fn send(&self, msg: FromEngine) {
        let out = self.out.lock().expect("outbox poisoned").clone();
        if let Some(out) = out {
            out.send(msg);
        }
    }
}

pub struct EngineHost(pub Arc<Shared>);

impl Host for EngineHost {
    fn kind(&self) -> HostKind {
        HostKind::Island
    }

    fn ui_window(&self) -> Option<String> {
        Some("mixtape".to_owned())
    }

    fn show_ui(&self, _app: &AppHandle, screen: Option<&str>) {
        self.0.send(FromEngine::ShowUi {
            screen: screen.map(str::to_owned),
        });
    }

    fn smtc_hwnd(&self, _app: &AppHandle) -> Option<isize> {
        Some(self.0.hwnd.load(Ordering::Relaxed)).filter(|h| *h != 0)
    }

    fn taskbar_buttons(&self) -> bool {
        false
    }

    /// The tools lie beside the engine.
    fn sidecar(&self, name: &str) -> PathBuf {
        let file = format!("{name}.exe");
        std::env::current_exe()
            .ok()
            .and_then(|exe| exe.parent().map(|dir| dir.join(&file)))
            .unwrap_or_else(|| PathBuf::from(file))
    }

    fn on_state(&self, _app: &AppHandle, state: &PlaybackState) {
        if let Some(core) = self.0.core.get().and_then(Weak::upgrade) {
            core.on_state(state);
        }
    }

    fn on_track(&self, _app: &AppHandle, track: &Track) {
        if let Some(core) = self.0.core.get().and_then(Weak::upgrade) {
            core.on_track(track);
        }
    }

    /// The island's own commands the interface may call.
    fn caps(&self) -> Vec<String> {
        ["app_version", "update_check", "update_install"]
            .map(str::to_owned)
            .to_vec()
    }
}
