//! The server side of the channel on a real named pipe, with this test process as the
//! island (specs/054 `contracts/engine-protocol.md`). Every pipe has its own name.

#![cfg(windows)]

use mixtape_engine::proto::{FromEngine, FromIsland, MAX_LINE, MAX_QUEUE};
use mixtape_engine::serve::{Backend, EXIT_CLIENT, EXIT_OK, Hello, Options, Outbox, serve};
use mixtape_session::handoff::pipe::create_single;
use serde_json::{Value, json};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, Lines, ReadHalf, WriteHalf};
use tokio::net::windows::named_pipe::{ClientOptions, NamedPipeClient};
use tokio::task::JoinHandle;

const SAMPLES: &str = include_str!("engine-v1.jsonl");

fn samples(from: &str) -> Vec<Value> {
    SAMPLES
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| serde_json::from_str::<Value>(l).unwrap())
        .filter(|s| s["from"] == from)
        .map(|s| s["m"].clone())
        .collect()
}

#[derive(Default)]
struct Fake {
    hello: Mutex<Option<Hello>>,
    out: Mutex<Option<Outbox>>,
    handled: Mutex<Vec<FromIsland>>,
    stopped: AtomicU32,
    /// How long `stop` takes.
    slow_stop: Duration,
}

impl Fake {
    fn out(&self) -> Outbox {
        self.out.lock().unwrap().clone().expect("started")
    }
}

impl Backend for Fake {
    fn start(self: Arc<Self>, hello: Hello, out: Outbox) {
        *self.hello.lock().unwrap() = Some(hello);
        out.send(FromEngine::Ready);
        *self.out.lock().unwrap() = Some(out);
    }

    fn handle(self: Arc<Self>, msg: FromIsland) {
        if let FromIsland::Call { id, cmd, .. } = &msg {
            match cmd.as_str() {
                // A call that does not come back.
                "slow" => {
                    tokio::spawn(tokio::time::sleep(Duration::from_secs(600)));
                }
                "echo" => self.out().send(FromEngine::Result {
                    id: *id,
                    ok: true,
                    value: json!(id),
                }),
                "samples" => {
                    for m in samples("engine") {
                        self.out().send(serde_json::from_value(m).unwrap());
                    }
                }
                "flood" => {
                    let text = "x".repeat(1024);
                    for _ in 0..MAX_QUEUE + 500 {
                        self.out().send(FromEngine::Event {
                            event: "flood".into(),
                            payload: json!(text),
                        });
                    }
                }
                _ => {}
            }
        }
        self.handled.lock().unwrap().push(msg);
    }

    fn stop(self: Arc<Self>) {
        std::thread::sleep(self.slow_stop);
        self.stopped.fetch_add(1, Ordering::SeqCst);
    }
}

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

struct Rig {
    name: String,
    engine: JoinHandle<i32>,
    fake: Arc<Fake>,
}

impl Rig {
    fn start(fake: Fake, options: Options) -> Self {
        let name = pipe_name();
        let server = create_single(&name).unwrap();
        let fake = Arc::new(fake);
        let engine = tokio::spawn(serve(server, options, fake.clone()));
        Self { name, engine, fake }
    }

    fn new() -> Self {
        Self::start(Fake::default(), Options::new(std::process::id()))
    }

    fn client(&self) -> Client {
        let pipe = ClientOptions::new().open(&self.name).unwrap();
        let (read, write) = tokio::io::split(pipe);
        Client {
            lines: BufReader::new(read).lines(),
            write,
        }
    }

    /// A connected client whose `hello` was answered.
    async fn greeted(&self) -> Client {
        let mut c = self.client();
        c.send(&hello(1, 1)).await;
        assert_eq!(c.recv().await.unwrap()["t"], "hello");
        assert_eq!(c.recv().await.unwrap(), json!({"t": "ready"}));
        c
    }

    async fn exit(self) -> (i32, Arc<Fake>) {
        let code = tokio::time::timeout(Duration::from_secs(5), self.engine)
            .await
            .expect("the engine does not leave")
            .unwrap();
        (code, self.fake)
    }
}

struct Client {
    lines: Lines<BufReader<ReadHalf<NamedPipeClient>>>,
    write: WriteHalf<NamedPipeClient>,
}

impl Client {
    async fn send(&mut self, m: &Value) {
        self.raw(format!("{m}\n").as_bytes()).await.unwrap();
    }

    async fn raw(&mut self, bytes: &[u8]) -> std::io::Result<()> {
        self.write.write_all(bytes).await?;
        self.write.flush().await
    }

    /// The next message; `None` when the engine closed the pipe.
    async fn recv(&mut self) -> Option<Value> {
        let line = tokio::time::timeout(Duration::from_secs(10), self.lines.next_line())
            .await
            .expect("nothing from the engine");
        line.ok()
            .flatten()
            .map(|l| serde_json::from_str(&l).unwrap())
    }
}

fn hello(min: u32, max: u32) -> Value {
    json!({"t": "hello", "v": {"min": min, "max": max}, "island": "1.25.0", "after": "keep", "peers": {"smtc": true}})
}

#[tokio::test(flavor = "multi_thread")]
async fn the_samples_go_both_ways() {
    let rig = Rig::new();
    let mut c = rig.client();
    let island = samples("island");
    let (quit, rest) = island.split_last().unwrap();
    assert_eq!(quit["t"], "quit");
    for m in rest {
        c.send(m).await;
    }
    let ours = c.recv().await.unwrap();
    assert_eq!(ours["t"], "hello");
    assert_eq!(ours["v"], json!({"min": 1, "max": 1}));
    assert_eq!(ours["mixtape"], env!("CARGO_PKG_VERSION"));
    assert_eq!(ours["pid"], std::process::id());
    assert_eq!(c.recv().await.unwrap(), json!({"t": "ready"}));
    assert_eq!(c.recv().await.unwrap(), json!({"t": "pong", "n": 1}));
    c.send(&json!({"t": "call", "id": 99, "cmd": "samples"}))
        .await;
    for expected in samples("engine") {
        assert_eq!(c.recv().await.unwrap(), expected);
    }
    c.send(quit).await;
    assert_eq!(c.recv().await.unwrap(), json!({"t": "bye"}));
    assert_eq!(c.recv().await, None);
    let (code, fake) = rig.exit().await;
    assert_eq!(code, EXIT_OK);
    assert_eq!(fake.stopped.load(Ordering::SeqCst), 1);
    assert_eq!(
        fake.hello.lock().unwrap().as_ref().unwrap().island,
        "1.25.0"
    );
    // Everything but `hello`, `ping` and `quit` reaches the backend, in order.
    let expected: Vec<Value> = rest
        .iter()
        .filter(|m| !matches!(m["t"].as_str(), Some("hello" | "ping")))
        .cloned()
        .collect();
    let handled = fake.handled.lock().unwrap();
    let got: Vec<Value> = handled
        .iter()
        .map(|m| serde_json::to_value(m).unwrap())
        .collect();
    assert_eq!(got[..expected.len()], expected[..]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_client_that_is_not_the_parent_is_dropped() {
    let rig = Rig::start(Fake::default(), Options::new(std::process::id() + 4));
    let mut c = rig.client();
    let _ = c.raw(format!("{}\n", hello(1, 1)).as_bytes()).await;
    assert_eq!(c.recv().await, None);
    let (code, fake) = rig.exit().await;
    assert_eq!(code, EXIT_CLIENT);
    assert!(fake.hello.lock().unwrap().is_none());
}

#[tokio::test(flavor = "multi_thread")]
async fn nobody_comes() {
    let mut options = Options::new(std::process::id());
    options.connect_timeout = Duration::from_millis(100);
    let (code, _) = Rig::start(Fake::default(), options).exit().await;
    assert_eq!(code, EXIT_CLIENT);
}

#[tokio::test(flavor = "multi_thread")]
async fn there_is_room_for_one_client_and_one_server() {
    let rig = Rig::new();
    let _first = rig.greeted().await;
    let busy = ClientOptions::new()
        .open(&rig.name)
        .expect_err("a second client got in");
    assert_eq!(busy.raw_os_error(), Some(231), "ERROR_PIPE_BUSY: {busy}");
    assert!(
        create_single(&rig.name).is_err(),
        "a second server took the name"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn versions_without_a_common_one_end_the_channel_after_hello() {
    let rig = Rig::new();
    let mut c = rig.client();
    c.send(&hello(2, 3)).await;
    assert_eq!(c.recv().await.unwrap()["v"], json!({"min": 1, "max": 1}));
    assert_eq!(c.recv().await, None);
    let (code, fake) = rig.exit().await;
    assert_eq!(code, EXIT_OK);
    assert!(fake.hello.lock().unwrap().is_none());
    assert_eq!(fake.stopped.load(Ordering::SeqCst), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn hello_comes_first() {
    let rig = Rig::new();
    let mut c = rig.client();
    c.send(&json!({"t": "call", "id": 1, "cmd": "echo"})).await;
    assert_eq!(c.recv().await, None);
    let (_, fake) = rig.exit().await;
    assert!(fake.handled.lock().unwrap().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn unknown_messages_and_fields_are_skipped() {
    let rig = Rig::new();
    let mut c = rig.greeted().await;
    c.send(&json!({"t": "dance", "id": 1})).await;
    c.send(&json!({"t": "call"})).await;
    c.send(&hello(1, 1)).await;
    c.send(&json!({"t": "ping", "n": 7, "later": [1]})).await;
    assert_eq!(c.recv().await.unwrap(), json!({"t": "pong", "n": 7}));
    assert!(rig.fake.handled.lock().unwrap().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn garbage_closes_the_channel_and_saves_the_queue() {
    for bad in [
        &b"not json\n"[..],
        b"[1,2]\n",
        b"\n",
        b"{\"t\":\"ping\",\"n\":\xff}\n",
    ] {
        let rig = Rig::new();
        let mut c = rig.greeted().await;
        c.raw(bad).await.unwrap();
        assert_eq!(c.recv().await, None, "{bad:?}");
        let (code, fake) = rig.exit().await;
        assert_eq!(code, EXIT_OK);
        assert_eq!(fake.stopped.load(Ordering::SeqCst), 1);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_line_of_16_mib_passes_and_a_longer_one_closes_the_channel() {
    let rig = Rig::new();
    let mut c = rig.greeted().await;
    let line = |len: usize| {
        let empty = r#"{"t":"call","id":1,"cmd":"x","args":""}"#;
        let fill = "a".repeat(len - empty.len());
        format!("{}{fill}\"}}\n", &empty[..empty.len() - 2])
    };
    assert_eq!(line(MAX_LINE).len(), MAX_LINE + 1);
    c.raw(line(MAX_LINE).as_bytes()).await.unwrap();
    c.send(&json!({"t": "ping", "n": 1})).await;
    assert_eq!(c.recv().await.unwrap(), json!({"t": "pong", "n": 1}));
    assert_eq!(rig.fake.handled.lock().unwrap().len(), 1);
    // The engine may close while this is still being written.
    let _ = c.raw(line(MAX_LINE + 1).as_bytes()).await;
    assert_eq!(c.recv().await, None);
    let (code, fake) = rig.exit().await;
    assert_eq!(code, EXIT_OK);
    assert_eq!(fake.handled.lock().unwrap().len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_client_that_does_not_read_loses_the_channel() {
    let rig = Rig::new();
    let mut c = rig.greeted().await;
    c.send(&json!({"t": "call", "id": 1, "cmd": "flood"})).await;
    // Only now, with the engine gone, is anything read.
    let fake = rig.fake.clone();
    let (code, _) = rig.exit().await;
    assert_eq!(code, EXIT_OK);
    assert_eq!(fake.stopped.load(Ordering::SeqCst), 1);
    let mut got = 0;
    while c.recv().await.is_some() {
        got += 1;
    }
    assert!(got < MAX_QUEUE + 500, "{got}");
}

#[tokio::test(flavor = "multi_thread")]
async fn ping_is_answered_during_a_long_call() {
    let rig = Rig::new();
    let mut c = rig.greeted().await;
    c.send(&json!({"t": "call", "id": 1, "cmd": "slow"})).await;
    let asked = Instant::now();
    c.send(&json!({"t": "ping", "n": 3})).await;
    assert_eq!(c.recv().await.unwrap(), json!({"t": "pong", "n": 3}));
    assert!(asked.elapsed() < Duration::from_secs(10));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_broken_channel_saves_the_queue_and_ends_the_engine_in_time() {
    for slow_stop in [Duration::ZERO, Duration::from_secs(4)] {
        let fake = Fake {
            slow_stop,
            ..Fake::default()
        };
        let rig = Rig::start(fake, Options::new(std::process::id()));
        let c = rig.greeted().await;
        let broke = Instant::now();
        drop(c);
        let (code, fake) = rig.exit().await;
        assert_eq!(code, EXIT_OK);
        assert!(
            broke.elapsed() < Duration::from_secs(3),
            "{:?}",
            broke.elapsed()
        );
        if slow_stop.is_zero() {
            assert_eq!(fake.stopped.load(Ordering::SeqCst), 1);
        }
    }
}
