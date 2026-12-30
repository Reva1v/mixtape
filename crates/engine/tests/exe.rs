//! The built engine itself: its exit codes, and one life of a session on a data folder of
//! its own. Never the user's library, never a pipe of the real island.

#![cfg(windows)]

use mixtape_session::handoff::pipe::create_single;
use serde_json::{Value, json};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::windows::named_pipe::ClientOptions;

fn pipe_name() -> String {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let nanos = std::time::UNIX_EPOCH.elapsed().unwrap().as_nanos() as u64;
    format!(
        r"\\.\pipe\droplet-mixtape-{:08x}{:08x}{:016x}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::SeqCst),
        nanos
    )
}

/// Killed when the test ends, however it ends.
struct Engine(Child);

impl Drop for Engine {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

impl Engine {
    fn start(data: &Path, args: &[&str]) -> Self {
        let child = Command::new(env!("CARGO_BIN_EXE_mixtape-engine"))
            .args(args)
            .env("MIXTAPE_DATA_DIR", data)
            .stdin(Stdio::null())
            .spawn()
            .unwrap();
        Self(child)
    }

    fn exit(mut self, within: Duration) -> Option<i32> {
        let end = Instant::now() + within;
        while Instant::now() < end {
            if let Some(status) = self.0.try_wait().unwrap() {
                return status.code();
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        panic!("the engine does not leave");
    }
}

#[test]
fn bad_arguments_exit_3_and_touch_nothing() {
    let data = tempfile::tempdir().unwrap();
    for args in [&[][..], &["--pipe", r"\\.\pipe\other", "--parent", "1"]] {
        assert_eq!(
            Engine::start(data.path(), args).exit(Duration::from_secs(20)),
            Some(3)
        );
    }
    assert_eq!(std::fs::read_dir(data.path()).unwrap().count(), 0);
}

#[tokio::test]
async fn a_taken_pipe_exits_5_before_the_session_opens() {
    let data = tempfile::tempdir().unwrap();
    let name = pipe_name();
    let _taken = create_single(&name).unwrap();
    let parent = std::process::id().to_string();
    let engine = Engine::start(data.path(), &["--pipe", &name, "--parent", &parent]);
    assert_eq!(engine.exit(Duration::from_secs(20)), Some(5));
    assert_eq!(std::fs::read_dir(data.path()).unwrap().count(), 0);
}

#[tokio::test]
async fn a_session_answers_commands_and_leaves_on_quit() {
    let data = tempfile::tempdir().unwrap();
    let name = pipe_name();
    let parent = std::process::id().to_string();
    let engine = Engine::start(data.path(), &["--pipe", &name, "--parent", &parent]);
    let end = Instant::now() + Duration::from_secs(20);
    let pipe = loop {
        match ClientOptions::new().open(&name) {
            Ok(pipe) => break pipe,
            Err(e) => assert!(Instant::now() < end, "no pipe: {e}"),
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    let (read, mut write) = tokio::io::split(pipe);
    let mut lines = BufReader::new(read).lines();
    let mut ask = async |m: Value| {
        write.write_all(format!("{m}\n").as_bytes()).await.unwrap();
    };
    let mut next = async || -> Value {
        let line = tokio::time::timeout(Duration::from_secs(30), lines.next_line())
            .await
            .expect("nothing from the engine")
            .unwrap()
            .expect("the engine closed the pipe");
        serde_json::from_str(&line).unwrap()
    };
    ask(json!({"t": "hello", "v": {"min": 1, "max": 1}, "island": "0", "after": "pause", "peers": {"smtc": false}})).await;
    assert_eq!(next().await["t"], "hello");
    assert_eq!(next().await, json!({"t": "ready"}));

    let call =
        |id: u64, cmd: &str, args: Value| json!({"t": "call", "id": id, "cmd": cmd, "args": args});
    ask(call(1, "host_caps", json!({}))).await;
    assert_eq!(
        next().await["value"],
        json!(["app_version", "update_check", "update_install"])
    );
    ask(call(2, "prefs_get", json!({}))).await;
    let prefs = next().await;
    assert_eq!(
        (&prefs["id"], &prefs["ok"]),
        (&json!(2), &json!(true)),
        "{prefs}"
    );
    ask(call(3, "library_rows", json!({}))).await;
    assert_eq!(
        next().await["value"],
        json!(
            "invalid args `viewId` for command `library_rows`: command library_rows missing required key viewId"
        )
    );
    ask(call(4, "dev_import_folder", json!({"path": "."}))).await;
    assert_eq!(
        next().await["value"],
        json!("Command dev_import_folder not found")
    );
    // A command without `async` runs on the main thread.
    ask(call(5, "stream_links_status", json!({}))).await;
    assert_eq!(next().await["ok"], json!(true));
    ask(json!({"t": "cover", "id": 6, "path": "/nothing/300"})).await;
    let cover = next().await;
    assert_eq!((&cover["t"], &cover["id"]), (&json!("cover"), &json!(6)));
    assert_ne!(cover["status"], json!(200));
    ask(json!({"t": "api", "id": 7, "op": "later", "args": {}})).await;
    assert_eq!(
        next().await["value"],
        json!({"kind": "module", "message": "unsupported"})
    );

    ask(json!({"t": "quit"})).await;
    assert_eq!(next().await, json!({"t": "bye"}));
    assert_eq!(engine.exit(Duration::from_secs(3)), Some(0));
    assert!(
        std::fs::read_dir(data.path()).unwrap().count() > 0,
        "the library is in the test folder"
    );
}
