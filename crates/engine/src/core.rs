//! The session behind the pipe: commands, events, covers.

use crate::host::Shared;
use crate::proto::{FromEngine, FromIsland};
use crate::serve::{Backend, Hello, Outbox};
use base64::Engine as _;
use mixtape_session::Session;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use tauri::{AppHandle, EventId, Listener};

/// The code of `failed` for a session that did not open: a database newer than the engine
/// gets the text the island knows, anything else its own.
pub fn failed_code(error: &str) -> String {
    let lower = error.to_lowercase();
    if ["version", "migration", "newer", "too far ahead"]
        .iter()
        .any(|w| lower.contains(w))
    {
        "music.error.update".to_owned()
    } else {
        error.to_owned()
    }
}

/// An error in the shape the plugin's commands answer with.
fn module_error(message: &str) -> Value {
    json!({ "kind": "module", "message": message })
}

pub struct Core {
    app: AppHandle,
    /// Or the code of `failed`.
    session: Result<Arc<Session>, String>,
    shared: Arc<Shared>,
    listening: Mutex<HashMap<String, EventId>>,
}

impl Core {
    pub fn new(app: AppHandle, session: Result<Arc<Session>, String>, shared: Arc<Shared>) -> Self {
        Self {
            app,
            session,
            shared,
            listening: Mutex::default(),
        }
    }

    fn answer(&self, id: u64, out: Result<Value, Value>) {
        let (ok, value) = match out {
            Ok(v) => (true, v),
            Err(v) => (false, v),
        };
        self.shared.send(FromEngine::Result { id, ok, value });
    }

    fn call(self: Arc<Self>, id: u64, cmd: String, args: Value) {
        if let Err(code) = &self.session {
            return self.answer(id, Err(module_error(code)));
        }
        // One task per call: a slow command holds no other, as with IPC.
        tauri::async_runtime::spawn(async move {
            let Some(sink) = self
                .shared
                .out
                .lock()
                .expect("outbox poisoned")
                .as_ref()
                .map(Outbox::sink)
            else {
                return;
            };
            let out = crate::table::call(&self.app, &cmd, args, &sink).await;
            self.answer(id, out);
        });
    }

    /// Repeats are harmless.
    fn listen(self: Arc<Self>, event: String) {
        let mut listening = self.listening.lock().expect("listeners poisoned");
        if listening.contains_key(&event) {
            return;
        }
        let (shared, name) = (self.shared.clone(), event.clone());
        let handle = self.app.listen_any(event.clone(), move |e| {
            shared.send(FromEngine::Event {
                event: name.clone(),
                payload: serde_json::from_str(e.payload()).unwrap_or(Value::Null),
            });
        });
        listening.insert(event, handle);
    }

    fn unlisten(&self, event: &str) {
        let handle = self
            .listening
            .lock()
            .expect("listeners poisoned")
            .remove(event);
        if let Some(handle) = handle {
            self.app.unlisten(handle);
        }
    }

    fn cover(self: Arc<Self>, id: u64, path: String) {
        let Ok(session) = &self.session else {
            return self.shared.send(FromEngine::Cover {
                id,
                status: 404,
                kind: None,
                body: String::new(),
            });
        };
        let covers = session.covers.clone();
        tauri::async_runtime::spawn_blocking(move || {
            let res = mixtape_session::cover_protocol::serve(&covers, &path);
            let kind = res
                .headers()
                .get("content-type")
                .and_then(|v| v.to_str().ok());
            self.shared.send(FromEngine::Cover {
                id,
                status: res.status().as_u16(),
                kind: kind.map(str::to_owned),
                body: base64::engine::general_purpose::STANDARD.encode(res.body()),
            });
        });
    }
}

impl Backend for Core {
    fn start(self: Arc<Self>, _hello: Hello, out: Outbox) {
        *self.shared.out.lock().expect("outbox poisoned") = Some(out);
        match &self.session {
            Ok(_) => self.shared.send(FromEngine::Ready),
            Err(code) => self.shared.send(FromEngine::Failed { code: code.clone() }),
        }
    }

    fn handle(self: Arc<Self>, msg: FromIsland) {
        match msg {
            FromIsland::Call { id, cmd, args } => self.call(id, cmd, args),
            FromIsland::Listen { event } => self.listen(event),
            FromIsland::Unlisten { event } => self.unlisten(&event),
            FromIsland::Cover { id, path } => self.cover(id, path),
            FromIsland::Api { id, .. } => self.answer(id, Err(module_error("unsupported"))),
            _ => {}
        }
    }

    fn stop(&self) {
        if let Ok(session) = &self.session {
            session.park();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_newer_database_is_told_as_update() {
        for e in [
            "rusqlite_migration error: MigrationDefinition(DatabaseTooFarAhead)",
            "the database version is newer",
        ] {
            assert_eq!(failed_code(e), "music.error.update", "{e}");
        }
        assert_eq!(failed_code("access is denied"), "access is denied");
    }
}
