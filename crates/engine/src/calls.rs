//! What a command's IPC wrapper does, without the webview: arguments, channels, the answer.

use crate::proto::{FromEngine, Raw};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use tauri::AppHandle;
use tauri::ipc::{Channel, InvokeResponseBody};

/// Where messages for the island go (events, channels, answers).
pub type Sink = Arc<dyn Fn(FromEngine) + Send + Sync>;

fn invalid(cmd: &str, key: &str, e: impl std::fmt::Display) -> Value {
    Value::String(format!("invalid args `{key}` for command `{cmd}`: {e}"))
}

/// As Tauri's `CommandItem`: a missing key is fine only for an `Option`.
pub fn arg<T: DeserializeOwned>(args: &Value, cmd: &str, key: &str) -> Result<T, Value> {
    match args.get(key) {
        Some(v) => T::deserialize(v).map_err(|e| invalid(cmd, key, e)),
        None => T::deserialize(&Value::Null).map_err(|_| {
            invalid(
                cmd,
                key,
                format!("command {cmd} missing required key {key}"),
            )
        }),
    }
}

/// The last thing a channel says: sent when its last handle is dropped, as Tauri does.
struct End {
    id: u64,
    next: AtomicU64,
    sink: Sink,
}

impl Drop for End {
    fn drop(&mut self) {
        (self.sink)(FromEngine::Channel {
            channel: self.id,
            raw: Raw {
                index: self.next.load(Ordering::SeqCst),
                message: None,
                end: Some(true),
            },
        });
    }
}

/// `__CHANNEL__:<n>` becomes a channel that writes to the island under its number.
pub fn channel<T>(args: &Value, cmd: &str, key: &str, sink: &Sink) -> Result<Channel<T>, Value> {
    let id: String = arg(args, cmd, key)?;
    let id: u64 = id
        .strip_prefix("__CHANNEL__:")
        .and_then(|n| n.parse().ok())
        .ok_or_else(|| invalid(cmd, key, "not a channel"))?;
    let out = End {
        id,
        next: AtomicU64::new(0),
        sink: sink.clone(),
    };
    Ok(Channel::new(move |body| {
        let message = match body {
            InvokeResponseBody::Json(s) => serde_json::from_str(&s).unwrap_or(Value::Null),
            InvokeResponseBody::Raw(bytes) => Value::from(bytes),
        };
        let index = out.next.fetch_add(1, Ordering::SeqCst);
        (out.sink)(FromEngine::Channel {
            channel: out.id,
            raw: Raw {
                index,
                message: Some(message),
                end: None,
            },
        });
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

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::sync::Mutex;

    #[test]
    fn a_missing_argument_is_fine_only_for_an_option() {
        let args = json!({"limit": 3});
        assert_eq!(arg::<Option<u32>>(&args, "c", "offset"), Ok(None));
        assert_eq!(arg::<Option<u32>>(&args, "c", "limit"), Ok(Some(3)));
        assert_eq!(
            arg::<u32>(&args, "library_rows", "offset"),
            Err(json!(
                "invalid args `offset` for command `library_rows`: command library_rows missing required key offset"
            ))
        );
        assert_eq!(arg::<Option<u32>>(&Value::Null, "c", "offset"), Ok(None));
    }

    #[test]
    fn an_argument_of_the_wrong_type_names_the_command_and_the_key() {
        let args = json!({"offset": "three", "on": null});
        let err = arg::<u32>(&args, "library_rows", "offset").unwrap_err();
        let err = err.as_str().unwrap();
        assert!(
            err.starts_with("invalid args `offset` for command `library_rows`: invalid type"),
            "{err}"
        );
        assert!(arg::<bool>(&args, "c", "on").is_err(), "null is not a bool");
        assert_eq!(arg::<Option<bool>>(&args, "c", "on"), Ok(None));
    }

    fn collect() -> (Sink, Arc<Mutex<Vec<FromEngine>>>) {
        let log = Arc::new(Mutex::new(Vec::new()));
        let l = log.clone();
        (Arc::new(move |m| l.lock().unwrap().push(m)), log)
    }

    #[test]
    fn a_channel_counts_its_messages_and_says_when_it_ends() {
        let (sink, log) = collect();
        let ch: Channel<u32> =
            channel(&json!({"onEvent": "__CHANNEL__:7"}), "c", "onEvent", &sink).unwrap();
        let other = ch.clone();
        ch.send(10).unwrap();
        other.send(11).unwrap();
        drop(ch);
        assert_eq!(log.lock().unwrap().len(), 2, "a clone still lives");
        drop(other);
        let got = serde_json::to_value(&*log.lock().unwrap()).unwrap();
        assert_eq!(
            got,
            json!([
                {"t": "channel", "channel": 7, "raw": {"index": 0, "message": 10}},
                {"t": "channel", "channel": 7, "raw": {"index": 1, "message": 11}},
                {"t": "channel", "channel": 7, "raw": {"index": 2, "end": true}},
            ])
        );
    }

    #[test]
    fn what_is_not_a_channel_is_refused() {
        let (sink, log) = collect();
        for bad in [json!("7"), json!("__CHANNEL__:x"), json!(7)] {
            let args = json!({ "onEvent": bad });
            assert!(
                channel::<u32>(&args, "c", "onEvent", &sink).is_err(),
                "{args}"
            );
        }
        assert!(channel::<u32>(&json!({}), "c", "onEvent", &sink).is_err());
        assert!(log.lock().unwrap().is_empty());
    }
}
