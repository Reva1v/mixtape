//! Spike 052: Mixtape's session in a process of its own, without a browser window.

pub mod calls;
pub mod host;
pub mod link;
pub mod owner;
mod serve;
#[rustfmt::skip]
pub mod table;
mod window;

use host::{EngineHost, HostHandle};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;
use tauri::{Manager, RunEvent};

/// The engine never touches the user's library by default in the spike.
pub fn require_data_dir() {
    if std::env::var_os("MIXTAPE_DATA_DIR").is_none() {
        eprintln!("MIXTAPE_DATA_DIR is not set: the spike refuses to run on the real library");
        std::process::exit(3);
    }
}

pub fn run(context: tauri::Context, pipe: String, idle: Duration) {
    require_data_dir();
    let host = Arc::new(EngineHost::default());
    let setup_host = host.clone();
    tauri::Builder::default()
        .plugin(mixtape_session::plugin(Arc::new(HostHandle(host.clone()))))
        .setup(move |app| {
            if std::env::var_os("MIXTAPE_ENGINE_BARE").is_some() {
                // M6's second number: what the process costs without the session.
                return Ok(());
            }
            setup_host.hwnd.store(window::create()?, Ordering::Relaxed);
            let session = mixtape_session::open(app.handle())?;
            if std::env::var_os("MIXTAPE_ENGINE_NO_SMTC").is_none() {
                session.media.install(app.handle());
            }
            // Only on asked pipe names in the spike: the real ones belong to the running island.
            if let Ok(names) = std::env::var("MIXTAPE_ENGINE_LINK") {
                tauri::async_runtime::spawn(owner::start(app.handle().clone(), session.clone(), setup_host.clone(), names));
            }
            tauri::async_runtime::spawn(serve::run(app.handle().clone(), setup_host.clone(), pipe.clone(), idle));
            assert!(app.webview_windows().is_empty(), "the engine must have no webview");
            Ok(())
        })
        .build(context)
        .expect("engine")
        .run(|_app, event| {
            if let RunEvent::ExitRequested { code: None, api, .. } = event {
                api.prevent_exit();
            }
        });
}
