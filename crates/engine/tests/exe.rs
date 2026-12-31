//! The built engine itself: its exit codes, the session on demand, who plays, the hand-off
//! and every operation, on a data folder and pipe names of its own. Never the user's library,
//! never a pipe of the real island or Mixtape: the test build (`no-device`) reaches only the
//! pipes named here.

#![cfg(windows)]

use mixtape_session::handoff::pipe::create_single;
use mixtape_session::handoff::{Link, Msg, Server, Side};
use serde_json::{Value, json};
use std::collections::VecDeque;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, Lines, ReadHalf, WriteHalf};
use tokio::net::windows::named_pipe::{ClientOptions, NamedPipeClient};

fn unique() -> String {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let nanos = std::time::UNIX_EPOCH.elapsed().unwrap().as_nanos() as u64;
    format!(
        "{:08x}{:08x}{:016x}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::SeqCst),
        nanos
    )
}

fn pipe_name() -> String {
    format!(r"\\.\pipe\droplet-mixtape-{}", unique())
}

/// The island's and the standalone app's hand-off pipes of one test.
fn link_names() -> (String, String) {
    let base = format!(r"\\.\pipe\mixtape-engine-test-{}", unique());
    (format!("{base}-island"), format!("{base}-app"))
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
    fn start(data: &Path, args: &[&str], envs: &[(&str, String)]) -> Self {
        let child = Command::new(env!("CARGO_BIN_EXE_mixtape-engine"))
            .args(args)
            .env("MIXTAPE_DATA_DIR", data)
            .env_remove("MIXTAPE_ENGINE_LINK")
            .env_remove("MIXTAPE_ENGINE_EXES")
            .envs(envs.iter().map(|(k, v)| (k, v)))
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

/// The island's side of one engine.
struct Island {
    lines: Lines<BufReader<ReadHalf<NamedPipeClient>>>,
    write: WriteHalf<NamedPipeClient>,
    /// Messages the engine sent by itself (statuses, notices, …), in order.
    seen: VecDeque<Value>,
    next_id: u64,
    engine: Engine,
}

impl Island {
    /// An engine, connected; nothing sent yet.
    async fn connect(data: &Path, envs: &[(&str, String)]) -> Self {
        Self::connect_with(data, envs, &[]).await
    }

    async fn connect_with(data: &Path, envs: &[(&str, String)], more: &[&str]) -> Self {
        let name = pipe_name();
        let parent = std::process::id().to_string();
        let args = [&["--pipe", &name, "--parent", &parent], more].concat();
        let engine = Engine::start(data, &args, envs);
        let end = Instant::now() + Duration::from_secs(30);
        let pipe = loop {
            match ClientOptions::new().open(&name) {
                Ok(pipe) => break pipe,
                Err(e) => assert!(Instant::now() < end, "no pipe: {e}"),
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        };
        let (read, write) = tokio::io::split(pipe);
        Self {
            lines: BufReader::new(read).lines(),
            write,
            seen: VecDeque::new(),
            next_id: 0,
            engine,
        }
    }

    /// An engine after `hello`, with the answer to it (`ready` or `failed`).
    async fn start(data: &Path, envs: &[(&str, String)], smtc: bool) -> (Self, Value) {
        let mut island = Self::connect(data, envs).await;
        island.hello(smtc).await;
        assert_eq!(island.next().await["t"], "hello");
        let answer = island.next().await;
        (island, answer)
    }

    async fn hello(&mut self, smtc: bool) {
        self.send(
            json!({"t": "hello", "v": {"min": 1, "max": 1}, "island": "0",
            "after": "pause", "peers": {"smtc": smtc}}),
        )
        .await;
    }

    async fn send(&mut self, m: Value) {
        self.write
            .write_all(format!("{m}\n").as_bytes())
            .await
            .unwrap();
    }

    async fn next(&mut self) -> Value {
        let line = tokio::time::timeout(Duration::from_secs(30), self.lines.next_line())
            .await
            .expect("nothing from the engine")
            .unwrap()
            .expect("the engine closed the pipe");
        serde_json::from_str(&line).unwrap()
    }

    /// The first message that `wanted` accepts, among those already seen and then new ones.
    async fn wait(&mut self, wanted: impl Fn(&Value) -> bool) -> Value {
        if let Some(i) = self.seen.iter().position(&wanted) {
            return self.seen.remove(i).unwrap();
        }
        loop {
            let m = self.next().await;
            if wanted(&m) {
                return m;
            }
            self.seen.push_back(m);
        }
    }

    async fn status_of(&mut self, owner: &str) -> Value {
        self.wait(|m| m["t"] == "status" && m["status"]["owner"] == owner)
            .await["status"]
            .clone()
    }

    async fn result(&mut self, id: u64) -> (bool, Value) {
        let m = self.wait(|m| m["t"] == "result" && m["id"] == id).await;
        (m["ok"].as_bool().unwrap(), m["value"].clone())
    }

    async fn call(&mut self, cmd: &str, args: Value) -> (bool, Value) {
        self.next_id += 1;
        let id = self.next_id;
        self.send(json!({"t": "call", "id": id, "cmd": cmd, "args": args}))
            .await;
        self.result(id).await
    }

    async fn api(&mut self, op: &str, args: Value) -> (bool, Value) {
        self.next_id += 1;
        let id = self.next_id;
        self.send(json!({"t": "api", "id": id, "op": op, "args": args}))
            .await;
        self.result(id).await
    }

    async fn quit(mut self) {
        self.send(json!({"t": "quit"})).await;
        self.wait(|m| m["t"] == "bye").await;
        assert_eq!(self.engine.exit(Duration::from_secs(3)), Some(0));
    }
}

fn refused(code: &str) -> (bool, Value) {
    (false, json!({"kind": "module", "message": code}))
}

#[test]
fn bad_arguments_exit_3_and_touch_nothing() {
    let data = tempfile::tempdir().unwrap();
    for args in [&[][..], &["--pipe", r"\\.\pipe\other", "--parent", "1"]] {
        let engine = Engine::start(data.path(), args, &[]);
        assert_eq!(engine.exit(Duration::from_secs(20)), Some(3));
    }
    assert_eq!(std::fs::read_dir(data.path()).unwrap().count(), 0);
}

#[tokio::test]
async fn a_taken_pipe_exits_5_before_the_session_opens() {
    let data = tempfile::tempdir().unwrap();
    let name = pipe_name();
    let _taken = create_single(&name).unwrap();
    let parent = std::process::id().to_string();
    let engine = Engine::start(data.path(), &["--pipe", &name, "--parent", &parent], &[]);
    assert_eq!(engine.exit(Duration::from_secs(20)), Some(5));
    assert_eq!(std::fs::read_dir(data.path()).unwrap().count(), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_session_answers_commands_and_leaves_on_quit() {
    let data = tempfile::tempdir().unwrap();
    let (mut island, ready) = Island::start(data.path(), &[], false).await;
    assert_eq!(ready, json!({"t": "ready"}));
    let status = island.status_of("idle").await;
    assert_eq!(
        (&status["playing"], &status["track"]),
        (&json!(false), &json!(null))
    );

    let (ok, caps) = island.call("host_caps", json!({})).await;
    assert!(ok);
    assert_eq!(
        caps,
        json!(["app_version", "update_check", "update_install"])
    );
    let (ok, prefs) = island.call("prefs_get", json!({})).await;
    assert!(ok, "{prefs}");
    assert_eq!(
        island.call("library_rows", json!({})).await,
        (
            false,
            json!(
                "invalid args `viewId` for command `library_rows`: command library_rows missing required key viewId"
            )
        )
    );
    assert_eq!(
        island.call("dev_import_folder", json!({"path": "."})).await,
        (false, json!("Command dev_import_folder not found"))
    );
    // A command without `async` runs on the main thread.
    assert!(island.call("stream_links_status", json!({})).await.0);
    island
        .send(json!({"t": "cover", "id": 900, "path": "/nothing/300"}))
        .await;
    let cover = island.wait(|m| m["t"] == "cover").await;
    assert_eq!(cover["id"], json!(900));
    assert_ne!(cover["status"], json!(200));
    assert_eq!(island.api("later", json!({})).await, refused("unsupported"));
    island.quit().await;
    assert!(
        std::fs::read_dir(data.path()).unwrap().count() > 0,
        "the library is in the test folder"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn every_operation_of_the_samples_gets_an_answer() {
    let data = tempfile::tempdir().unwrap();
    let (mut island, _) = Island::start(data.path(), &[], false).await;
    let samples: Vec<Value> = include_str!("engine-v1.jsonl")
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| serde_json::from_str::<Value>(l).unwrap()["m"].clone())
        .filter(|m| m["t"] == "api")
        .collect();
    assert_eq!(samples.len(), 27, "26 operations, `startMix` twice");
    for sample in &samples {
        island.send(sample.clone()).await;
        let (ok, value) = island.result(sample["id"].as_u64().unwrap()).await;
        let op = sample["op"].as_str().unwrap();
        if !ok {
            assert_eq!(value["kind"], "module", "{op}: {value}");
            assert_ne!(value["message"], "unsupported", "{op}");
        }
    }
    island.quit().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn operations_on_an_empty_library() {
    let data = tempfile::tempdir().unwrap();
    let (mut island, _) = Island::start(data.path(), &[], false).await;
    island.status_of("idle").await;
    assert_eq!(island.api("phoneNow", json!({})).await, (true, json!(null)));
    assert_eq!(island.api("lyrics", json!({})).await, (true, json!(null)));
    assert_eq!(island.api("playlists", json!({})).await, (true, json!([])));
    assert_eq!(
        island.api("like", json!({"on": true})).await,
        refused("music.error.nothing")
    );
    assert_eq!(
        island
            .api("playlistCreate", json!({"title": "  ", "trackId": "a1"}))
            .await,
        refused("music.error.title")
    );
    for (url, kind) in [
        ("mixtape://play?ids=dQw4w9WgXcQ", "track"),
        ("mixtape://x", "page"),
    ] {
        assert_eq!(
            island.api("linkKind", json!({"url": url})).await,
            (true, json!(kind))
        );
    }
    assert_eq!(
        island.api("linkReady", json!({})).await,
        (true, json!(null))
    );
    // Not signed in: the sign-in opens, with its card.
    assert_eq!(island.api("startMix", json!({})).await, (true, json!(null)));
    island
        .wait(|m| *m == json!({"t": "show_ui", "screen": "login"}))
        .await;
    island
        .wait(|m| *m == json!({"t": "notice", "kind": "signIn"}))
        .await;
    assert_eq!(
        island.api("showStandalone", json!({})).await,
        refused("music.error.standalone"),
        "nothing is linked"
    );

    // Volume, shuffle and repeat are the user's: the engine starts, the owner is `playing`.
    assert_eq!(
        island.api("volume", json!({"volume": 7.5})).await,
        (true, json!(null))
    );
    island.status_of("playing").await;
    assert_eq!(
        island.api("shuffle", json!({"on": true})).await,
        (true, json!(null))
    );
    assert_eq!(
        island.api("repeat", json!({"mode": "all"})).await,
        (true, json!(null))
    );
    let (ok, status) = island.api("status", json!({})).await;
    assert!(ok);
    assert_eq!(status["volume"], json!(1.0));
    assert_eq!(
        (&status["shuffle"], &status["repeat"]),
        (&json!(true), &json!("all"))
    );
    let (ok, queue) = island.api("queue", json!({})).await;
    assert!(ok, "{queue}");
    assert_eq!(queue["items"], json!([]));
    // An unknown entry and an index past the end change nothing.
    for (op, args) in [
        ("jump", json!({"uid": 999})),
        ("remove", json!({"uid": 999})),
        ("move", json!({"uid": 999, "to": 4_000_000_000u32})),
    ] {
        island.api(op, args).await;
    }
    assert_eq!(island.api("queue", json!({})).await.1["items"], json!([]));
    island.quit().await;
}

/// An old Mixtape (its media session, no channel): the island's buttons go through SMTC and
/// nothing opens the library; once it is gone the engine takes over.
#[tokio::test(flavor = "multi_thread")]
async fn beside_an_old_mixtape_nothing_plays_until_it_goes() {
    let data = tempfile::tempdir().unwrap();
    let (mut island, ready) = Island::start(data.path(), &[], true).await;
    assert_eq!(ready, json!({"t": "ready"}));
    island.status_of("legacy").await;
    for (cmd, args) in [
        ("play", json!({"source": {"type": "tracks"}})),
        ("player_toggle", json!({})),
        ("library_view", json!({"kind": "tracks"})),
    ] {
        assert_eq!(
            island.call(cmd, args).await,
            refused("music.error.legacy"),
            "{cmd}"
        );
    }
    for op in [
        "toggle",
        "volume",
        "queue",
        "playlists",
        "linkReady",
        "showStandalone",
    ] {
        let (ok, value) = island.api(op, json!({"volume": 0.5})).await;
        assert_eq!((ok, value), refused("music.error.legacy"), "{op}");
    }
    assert_eq!(island.api("phoneNow", json!({})).await, (true, json!(null)));
    assert!(
        !data.path().join("covers").exists(),
        "no session was opened"
    );

    island.send(json!({"t": "peers", "smtc": false})).await;
    island.status_of("idle").await;
    assert!(
        island
            .call("library_view", json!({"kind": "tracks"}))
            .await
            .0
    );
    island.quit().await;
}

/// The standalone Mixtape serves its pipe before the engine starts: the playback is its own;
/// after its `bye` the engine takes over.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn beside_a_linked_mixtape_sound_waits_for_its_bye() {
    let data = tempfile::tempdir().unwrap();
    let (island_pipe, app_pipe) = link_names();
    let got: Arc<Mutex<Option<Link>>> = Arc::default();
    let slot = got.clone();
    let rt = tokio::runtime::Handle::current();
    let _mixtape = Server::serve(&rt, &app_pipe, Side::App, move |link| {
        *slot.lock().unwrap() = Some(link);
    })
    .unwrap();
    let env = [("MIXTAPE_ENGINE_LINK", format!("{island_pipe}|{app_pipe}"))];
    let (mut island, ready) = Island::start(data.path(), &env, false).await;
    assert_eq!(ready, json!({"t": "ready"}));
    island.status_of("standalone").await;
    assert_eq!(
        island.call("queue_get", json!({})).await,
        refused("music.error.standalone")
    );
    assert_eq!(
        island.api("next", json!({})).await,
        refused("music.error.standalone")
    );

    let mut link = got.lock().unwrap().take().expect("the engine linked");
    // A button with no SMTC verb runs in Mixtape, which answers.
    island
        .send(json!({"t": "api", "id": 500, "op": "jump", "args": {"uid": 3}}))
        .await;
    match link.recv_timeout(Duration::from_secs(5)).await.unwrap() {
        Msg::Cmd { cmd } => assert_eq!(cmd, mixtape_session::handoff::Command::Jump { uid: 3 }),
        other => panic!("{other:?}"),
    }
    link.send(&Msg::Ack {
        ok: true,
        reason: None,
    })
    .await
    .unwrap();
    assert_eq!(island.result(500).await, (true, json!(null)));

    link.send(&Msg::Bye { state: None }).await.unwrap();
    island.status_of("idle").await;
    assert!(
        island
            .call("library_view", json!({"kind": "tracks"}))
            .await
            .0
    );

    // A Mixtape that starts later claims the playback; with nothing playing the engine says so.
    let mut link = Link::connect(&island_pipe, Side::App)
        .await
        .expect("the engine serves");
    assert_eq!(link.request(&Msg::Claim).await.unwrap(), Msg::Idle);
    island.status_of("standalone").await;
    island
        .wait(|m| *m == json!({"t": "notice", "kind": "handoff", "toMixtape": true}))
        .await;
    assert_eq!(
        island.call("player_toggle", json!({})).await,
        refused("music.error.standalone")
    );
    assert_eq!(
        island
            .call("player_subscribe", json!({"channel": "__CHANNEL__:4"}))
            .await,
        (true, json!(null)),
        "the page's updates wait for the playback"
    );
    island.quit().await;
}

/// A library moved on by a newer Mixtape: `failed`, the process stays, the file is untouched.
#[tokio::test(flavor = "multi_thread")]
async fn a_newer_library_fails_the_session_and_stays_as_it_is() {
    let data = tempfile::tempdir().unwrap();
    let db_path = mixtape_library::paths::DataPaths::at(data.path())
        .unwrap()
        .db;
    {
        let db = mixtape_library::db::open_writer(&db_path).unwrap();
        // Everything into the file itself, as a Mixtape that was closed leaves it.
        db.execute_batch(
            "PRAGMA user_version = 9999; UPDATE schema_compat SET min_known = 9999;
             PRAGMA wal_checkpoint(TRUNCATE);",
        )
        .unwrap();
    }
    let before = std::fs::read(&db_path).unwrap();
    let (mut island, answer) = Island::start(data.path(), &[], false).await;
    assert_eq!(answer, json!({"t": "failed", "code": "music.error.update"}));
    assert_eq!(
        island.call("library_view", json!({"kind": "tracks"})).await,
        refused("music.error.update")
    );
    assert_eq!(
        island.api("toggle", json!({})).await,
        refused("music.error.update")
    );
    island.send(json!({"t": "ping", "n": 1})).await;
    island.wait(|m| *m == json!({"t": "pong", "n": 1})).await;
    island.quit().await;
    assert_eq!(std::fs::read(&db_path).unwrap(), before);
}

/// The version before this one raised the library past it and failed: the island starts this one with
/// `--after-rollback`, and it takes back the copy made before that migration.
#[tokio::test(flavor = "multi_thread")]
async fn after_a_rollback_the_library_comes_back_from_its_copy() {
    let data = tempfile::tempdir().unwrap();
    let db_path = mixtape_library::paths::DataPaths::at(data.path())
        .unwrap()
        .db;
    drop(mixtape_library::db::open_writer(&db_path).unwrap());
    std::fs::copy(&db_path, data.path().join("mixtape.db.schema-16.bak")).unwrap();
    {
        let db = mixtape_library::db::open_writer(&db_path).unwrap();
        db.execute_batch("PRAGMA user_version = 9999; UPDATE schema_compat SET min_known = 9999;")
            .unwrap();
    }
    let mut island = Island::connect_with(data.path(), &[], &["--after-rollback"]).await;
    island.hello(false).await;
    assert_eq!(island.next().await["t"], "hello");
    assert_eq!(island.next().await, json!({"t": "ready"}));
    island.quit().await;
    assert!(data.path().join("mixtape.db.newer.bak").is_file());
}
