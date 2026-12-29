//! The built-in engine for comparison: the same plugin called through Tauri's real IPC from a
//! hidden webview. `probe <cases.json> <out.json>`; for M1 only.

use mixtape_engine::host::{EngineHost, HostHandle};
use serde_json::{Value, json};
use std::sync::{Arc, mpsc};
use std::time::Duration;
use tauri::ipc::{CallbackFn, InvokeBody, InvokeResponse, InvokeResponseBody};
use tauri::webview::InvokeRequest;
use tauri::{WebviewUrl, WebviewWindowBuilder};

fn main() {
    mixtape_engine::require_data_dir();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let cases: Vec<Value> = serde_json::from_slice(&std::fs::read(&args[0]).expect("cases")).expect("json");
    let out = args[1].clone();
    tauri::Builder::default()
        .plugin(mixtape_session::plugin(Arc::new(HostHandle(Arc::new(EngineHost::default())))))
        .setup(move |app| {
            mixtape_session::open(app.handle())?;
            let window = WebviewWindowBuilder::new(app, "probe", WebviewUrl::default())
                .visible(false)
                .focused(false)
                .skip_taskbar(true)
                .build()?;
            let key = app.invoke_key().to_owned();
            let handle = app.handle().clone();
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_secs(1));
                let mut results = Vec::new();
                for case in &cases {
                    let cmd = case["cmd"].as_str().expect("cmd").to_owned();
                    let (tx, rx) = mpsc::channel();
                    let request = InvokeRequest {
                        cmd: format!("plugin:mixtape|{cmd}"),
                        callback: CallbackFn(1),
                        error: CallbackFn(2),
                        url: "http://tauri.localhost/".parse().expect("url"),
                        body: InvokeBody::Json(case["args"].clone()),
                        headers: Default::default(),
                        invoke_key: key.clone(),
                    };
                    let started = std::time::Instant::now();
                    window.as_ref().clone().on_message(
                        request,
                        Box::new(move |_, _, response, _, _| {
                            let _ = tx.send(response);
                        }),
                    );
                    let (ok, value) = match rx.recv_timeout(Duration::from_secs(40)) {
                        Ok(InvokeResponse::Ok(InvokeResponseBody::Json(s))) => {
                            (json!(true), serde_json::from_str(&s).unwrap_or(Value::Null))
                        }
                        Ok(InvokeResponse::Ok(InvokeResponseBody::Raw(b))) => (json!(true), json!(b)),
                        Ok(InvokeResponse::Err(e)) => (json!(false), e.0),
                        Err(_) => (json!("timeout"), Value::Null),
                    };
                    let ms = started.elapsed().as_secs_f64() * 1000.0;
                    results.push(json!({"label": case["label"], "cmd": cmd, "ok": ok, "value": value, "ms": ms}));
                }
                std::fs::write(&out, serde_json::to_vec_pretty(&results).expect("json")).expect("write");
                handle.exit(0);
            });
            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("probe");
}
