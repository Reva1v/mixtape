//! The engine as the session's host: no interface window, SMTC on its own invisible window,
//! everything the island would do goes to the client over the pipe.

use crate::calls::{Sink, json};
use mixtape_core::Track;
use mixtape_player::PlaybackState;
use mixtape_session::{Host, HostKind};
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use tauri::AppHandle;

#[derive(Default)]
pub struct EngineHost {
    pub hwnd: AtomicIsize,
    pub client: Mutex<Option<Sink>>,
    /// The standalone Mixtape has the playback.
    pub away: AtomicBool,
    pub link: Mutex<Option<crate::link::Channel>>,
}

impl EngineHost {
    pub fn send(&self, msg: Value) {
        let sink = self.client.lock().expect("client poisoned").clone();
        if let Some(sink) = sink {
            sink(msg);
        }
    }
}

pub struct HostHandle(pub std::sync::Arc<EngineHost>);

impl Host for HostHandle {
    fn kind(&self) -> HostKind {
        HostKind::Island
    }
    fn ui_window(&self) -> Option<String> {
        Some("mixtape".to_owned())
    }
    fn show_ui(&self, _app: &AppHandle, screen: Option<&str>) {
        self.0.send(json!({"t": "show_ui", "screen": screen}));
    }
    fn smtc_hwnd(&self, _app: &AppHandle) -> Option<isize> {
        Some(self.0.hwnd.load(Ordering::Relaxed)).filter(|h| *h != 0)
    }
    fn taskbar_buttons(&self) -> bool {
        false
    }
    fn sidecar(&self, name: &str) -> PathBuf {
        let dir = std::env::var_os("MIXTAPE_ENGINE_SIDECARS")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(r"Z:\no-sidecars"));
        dir.join(format!("{name}.exe"))
    }
    fn caps(&self) -> Vec<String> {
        ["app_version", "update_check", "update_install"].map(str::to_owned).to_vec()
    }
    fn on_state(&self, _app: &AppHandle, s: &PlaybackState) {
        self.0.send(json!({"t": "state", "state": json(s)}));
    }
    fn on_track(&self, _app: &AppHandle, t: &Track) {
        self.0.send(json!({"t": "track", "track": json(t)}));
    }
}
