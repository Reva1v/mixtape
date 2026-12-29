//! What a command's IPC wrapper does, without the webview: arguments, channels, the answer.

use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use tauri::AppHandle;
use tauri::ipc::{Channel, InvokeResponseBody};

/// Where messages for the client go (events, channels, answers).
pub type Sink = Arc<dyn Fn(Value) + Send + Sync>;

fn invalid(cmd: &str, key: &str, e: impl std::fmt::Display) -> Value {
    Value::String(format!("invalid args `{key}` for command `{cmd}`: {e}"))
}

/// As Tauri's `CommandItem`: a missing key is fine only for an `Option`.
pub fn arg<T: DeserializeOwned>(args: &Value, cmd: &str, key: &str) -> Result<T, Value> {
    match args.get(key) {
        Some(v) => T::deserialize(v).map_err(|e| invalid(cmd, key, e)),
        None => T::deserialize(&Value::Null)
            .map_err(|_| invalid(cmd, key, format!("command {cmd} missing required key {key}"))),
    }
}

/// `__CHANNEL__:<id>` becomes a channel that writes to the client, numbered as Tauri numbers them.
pub fn channel<T>(args: &Value, cmd: &str, key: &str, sink: &Sink) -> Result<Channel<T>, Value> {
    let id: String = arg(args, cmd, key)?;
    let id: u64 = id
        .strip_prefix("__CHANNEL__:")
        .and_then(|n| n.parse().ok())
        .ok_or_else(|| invalid(cmd, key, "not a channel"))?;
    let sink = sink.clone();
    let index = AtomicUsize::new(0);
    Ok(Channel::new(move |body| {
        let message = match body {
            InvokeResponseBody::Json(s) => serde_json::from_str(&s).unwrap_or(Value::Null),
            InvokeResponseBody::Raw(bytes) => json!(bytes),
        };
        let index = index.fetch_add(1, Ordering::Relaxed);
        sink(json!({"t": "channel", "channel": id, "raw": {"index": index, "message": message}}));
        Ok(())
    }))
}

/// Through a string, as Tauri serializes: an `f32` stays as short as it is written.
pub fn json<T: Serialize>(v: &T) -> Value {
    serde_json::to_string(v)
        .and_then(|s| serde_json::from_str(&s))
        .unwrap_or(Value::Null)
}

pub fn value<T: Serialize>(v: T) -> Result<Value, Value> {
    Ok(json(&v))
}

pub fn result<T: Serialize, E: Serialize>(r: Result<T, E>) -> Result<Value, Value> {
    r.map(|v| json(&v)).map_err(|e| json(&e))
}

/// Tauri runs a command that is not `async` on the main thread.
pub async fn on_main(
    app: &AppHandle,
    f: impl FnOnce() -> Result<Value, Value> + Send + 'static,
) -> Result<Value, Value> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    app.run_on_main_thread(move || {
        let _ = tx.send(f());
    })
    .map_err(|e| Value::String(e.to_string()))?;
    rx.await.map_err(|e| Value::String(e.to_string()))?
}
