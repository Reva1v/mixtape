//! The named pipe: one client, a JSON object per line each way.

use crate::calls::Sink;
use crate::host::EngineHost;
use base64::Engine as _;
use mixtape_session::Session;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use tauri::{AppHandle, EventId, Listener, Manager};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::windows::named_pipe::ServerOptions;
use tokio::sync::mpsc;

pub async fn run(app: AppHandle, host: Arc<EngineHost>, pipe: String, idle: Duration) {
    let mut first = true;
    loop {
        let server = match ServerOptions::new()
            .first_pipe_instance(first)
            .reject_remote_clients(true)
            .create(&pipe)
        {
            Ok(s) => s,
            Err(e) => {
                eprintln!("pipe: {e}");
                return app.exit(2);
            }
        };
        first = false;
        // Nobody for `idle`: the engine goes, so it is never left behind.
        match tokio::time::timeout(idle, server.connect()).await {
            Ok(Ok(())) => {}
            _ => return app.exit(0),
        }
        let (read, mut write) = tokio::io::split(server);
        let (tx, mut rx) = mpsc::unbounded_channel::<Value>();
        let writer = tauri::async_runtime::spawn(async move {
            while let Some(msg) = rx.recv().await {
                let mut line = msg.to_string();
                line.push('\n');
                if write.write_all(line.as_bytes()).await.is_err() {
                    break;
                }
            }
        });
        let sink: Sink = Arc::new(move |msg| {
            let _ = tx.send(msg);
        });
        *host.client.lock().expect("client poisoned") = Some(sink.clone());
        let listening: HashMap<String, EventId> = serve(&app, &host, &sink, read).await;
        for id in listening.into_values() {
            app.unlisten(id);
        }
        *host.client.lock().expect("client poisoned") = None;
        writer.abort();
    }
}

async fn serve(
    app: &AppHandle,
    host: &Arc<EngineHost>,
    sink: &Sink,
    read: impl tokio::io::AsyncRead + Unpin,
) -> HashMap<String, EventId> {
    let mut listening = HashMap::new();
    let mut lines = BufReader::new(read).lines();
    static QUIT: AtomicBool = AtomicBool::new(false);
    while let Ok(Some(line)) = lines.next_line().await {
        let Ok(msg) = serde_json::from_str::<Value>(&line) else { continue };
        let id = msg["id"].clone();
        match msg["t"].as_str() {
            Some("call") => {
                if host.away.load(Ordering::SeqCst)
                    && crate::owner::needs_playback(msg["cmd"].as_str().unwrap_or(""))
                {
                    sink(json!({"t": "result", "id": id, "ok": false,
                        "value": {"kind": "busy", "message": "Mixtape has the playback"}}));
                    continue;
                }
                let (app, sink) = (app.clone(), sink.clone());
                // One task per call: a slow command does not hold the others, as with IPC.
                tauri::async_runtime::spawn(async move {
                    let cmd = msg["cmd"].as_str().unwrap_or("").to_owned();
                    let args = msg["args"].clone();
                    let out = crate::table::call(&app, &cmd, args, &sink).await;
                    let (ok, value) = match out {
                        Ok(v) => (true, v),
                        Err(v) => (false, v),
                    };
                    sink(json!({"t": "result", "id": id, "ok": ok, "value": value}));
                });
            }
            Some("listen") => {
                let Some(event) = msg["event"].as_str().map(str::to_owned) else { continue };
                if !listening.contains_key(&event) {
                    let (out, name) = (sink.clone(), event.clone());
                    let handle = app.listen_any(event.clone(), move |e| {
                        let payload: Value = serde_json::from_str(e.payload()).unwrap_or(Value::Null);
                        out(json!({"t": "event", "event": name, "payload": payload}));
                    });
                    listening.insert(event, handle);
                }
                sink(json!({"t": "result", "id": id, "ok": true, "value": null}));
            }
            Some("unlisten") => {
                if let Some(h) = msg["event"].as_str().and_then(|e| listening.remove(e)) {
                    app.unlisten(h);
                }
            }
            Some("cover") => {
                let store = app.state::<Arc<Session>>().covers.clone();
                let path = msg["path"].as_str().unwrap_or("").to_owned();
                let sink = sink.clone();
                tauri::async_runtime::spawn_blocking(move || {
                    let res = mixtape_session::cover_protocol::serve(&store, &path);
                    let kind = res.headers().get("content-type").and_then(|v| v.to_str().ok());
                    sink(json!({"t": "cover", "id": id, "status": res.status().as_u16(), "type": kind,
                        "body": base64::engine::general_purpose::STANDARD.encode(res.body())}));
                });
            }
            Some("smtc") => {
                let session = app.state::<Arc<Session>>();
                sink(json!({"t": "result", "id": id, "ok": true, "value": {"installed": session.media.installed()}}));
            }
            Some("quit") => {
                QUIT.store(true, Ordering::Relaxed);
                app.state::<Arc<Session>>().park();
                app.exit(0);
            }
            _ => {}
        }
    }
    listening
}
