//! T033: the island's side of the hand-off channel against a fake Mixtape on a real named pipe
//! (contracts/handoff.md): start beside a live Mixtape, `claim` while playing and while idle,
//! `bye`, a break without `bye`, and a Mixtape of another protocol.

#![cfg(windows)]

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use mixtape_engine::link::{Channel, Handler, Probe};
use mixtape_library::views::ViewKind;
use mixtape_player::Queue;
use mixtape_session::handoff::{Handoff, Link, Msg, Peer, Server, Side};

static NEXT: AtomicU32 = AtomicU32::new(1);

fn names() -> (String, String) {
    let n = NEXT.fetch_add(1, Ordering::SeqCst);
    let base = format!(r"\\.\pipe\island-music-test-{}-{n}", std::process::id());
    (format!("{base}-island"), format!("{base}-app"))
}

fn state(playing: bool) -> Handoff {
    Handoff {
        queue: Queue::default(),
        position_ms: 42_000,
        playing,
        volume: 0.5,
        mix: None,
    }
}

#[derive(Default)]
struct Fake {
    log: Mutex<Vec<String>>,
    /// What `claimed` hands over (the island plays).
    give: Mutex<Option<Handoff>>,
}

impl Fake {
    fn push(&self, s: impl Into<String>) {
        self.log.lock().unwrap().push(s.into());
    }
    fn has(&self, s: &str) -> bool {
        self.log.lock().unwrap().iter().any(|l| l == s)
    }
    async fn wait(&self, s: &str) {
        for _ in 0..300 {
            if self.has(s) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("no {s:?} in {:?}", self.log.lock().unwrap());
    }
}

impl Handler for Fake {
    fn connected(&self, peer: &Peer) {
        self.push(format!("connected:{:?}", peer.side));
    }
    fn claimed(&self) -> Option<Handoff> {
        self.push("claimed");
        self.give.lock().unwrap().take()
    }
    fn gave(&self, ok: bool) {
        self.push(format!("gave:{ok}"));
    }
    fn bye(&self, state: Option<Handoff>) {
        self.push(format!("bye:{}", state.map(|s| s.position_ms).unwrap_or(0)));
    }
    fn lost(&self) {
        self.push("lost");
    }
    fn changed(&self, kinds: Vec<ViewKind>) {
        self.push(format!("changed:{}", kinds.len()));
    }
}

fn island(fake: &Arc<Fake>) -> (Channel, String, String) {
    let (i, a) = names();
    let ch =
        Channel::start(&tokio::runtime::Handle::current(), &i, &a, fake.clone()).expect("serve");
    (ch, i, a)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn nobody_there_is_no_peer() {
    let fake = Arc::new(Fake::default());
    let (ch, _, _) = island(&fake);
    assert_eq!(ch.probe().await, Probe::NoPeer);
    assert!(!ch.linked());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn starting_beside_a_live_mixtape_links_and_its_claim_takes_the_playback() {
    let fake = Arc::new(Fake::default());
    let (ch, _, app) = island(&fake);
    // The fake Mixtape serves `-app` and keeps the link the island opens.
    let got: Arc<Mutex<Option<Link>>> = Arc::default();
    let g = got.clone();
    let _server = Server::serve(
        &tokio::runtime::Handle::current(),
        &app,
        Side::App,
        move |l| {
            *g.lock().unwrap() = Some(l);
        },
    )
    .unwrap();
    assert_eq!(ch.probe().await, Probe::Linked);
    fake.wait("connected:App").await;
    assert!(ch.linked());
    let mut link = loop {
        if let Some(l) = got.lock().unwrap().take() {
            break l;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    };
    assert_eq!(link.peer().side, Side::Island);

    // Playing: the island hands its state over, then hears the ack.
    *fake.give.lock().unwrap() = Some(state(true));
    match link.request(&Msg::Claim).await.unwrap() {
        Msg::Handoff { state } => assert_eq!((state.position_ms, state.playing), (42_000, true)),
        other => panic!("{other:?}"),
    }
    link.send(&Msg::Ack {
        ok: true,
        reason: None,
    })
    .await
    .unwrap();
    fake.wait("gave:true").await;

    // Library changes come through; then the app quits with `bye`.
    link.send(&Msg::Changed {
        kinds: vec![ViewKind::Liked],
    })
    .await
    .unwrap();
    fake.wait("changed:1").await;
    link.send(&Msg::Bye {
        state: Some(state(false)),
    })
    .await
    .unwrap();
    fake.wait("bye:42000").await;
    assert!(!ch.linked());
    assert!(!fake.has("lost"), "a bye is not a break");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_mixtape_starting_later_claims_and_an_idle_island_says_idle() {
    let fake = Arc::new(Fake::default());
    let (ch, island_pipe, _) = island(&fake);
    let mut link = Link::connect(&island_pipe, Side::App)
        .await
        .expect("the island serves");
    fake.wait("connected:App").await;
    assert_eq!(link.request(&Msg::Claim).await.unwrap(), Msg::Idle);
    assert!(
        fake.has("claimed")
            && !fake
                .log
                .lock()
                .unwrap()
                .iter()
                .any(|l| l.starts_with("gave"))
    );

    // A second Mixtape is turned away while the link lives.
    assert!(Link::connect(&island_pipe, Side::App).await.is_err());

    // Gone without `bye`: a break.
    drop(link);
    fake.wait("lost").await;
    assert!(!ch.linked());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_island_button_runs_in_mixtape_and_waits_for_its_ack() {
    let fake = Arc::new(Fake::default());
    let (ch, island_pipe, _) = island(&fake);
    let mut link = Link::connect(&island_pipe, Side::App).await.unwrap();
    fake.wait("connected:App").await;
    let ch = Arc::new(ch);
    let c = ch.clone();
    let pressed = tokio::spawn(async move {
        c.cmd(mixtape_session::handoff::Command::StartMix { seed: None })
            .await
    });
    match link.recv_timeout(Duration::from_secs(2)).await.unwrap() {
        Msg::Cmd { cmd } => assert_eq!(
            cmd,
            mixtape_session::handoff::Command::StartMix { seed: None }
        ),
        other => panic!("{other:?}"),
    }
    link.send(&Msg::Ack {
        ok: false,
        reason: Some("not signed in".into()),
    })
    .await
    .unwrap();
    assert_eq!(pressed.await.unwrap(), Err("not signed in".to_string()));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_mixtape_of_another_protocol_is_a_failure_not_a_link() {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    use tokio::net::windows::named_pipe::ServerOptions;
    let fake = Arc::new(Fake::default());
    let (ch, _, app) = island(&fake);
    let mut server = ServerOptions::new()
        .first_pipe_instance(true)
        .create(&app)
        .unwrap();
    let old = tokio::spawn(async move {
        server.connect().await.unwrap();
        server.write_all(b"{\"t\":\"hello\",\"proto\":2,\"app\":\"mixtape\",\"pid\":1,\"version\":\"9.0.0\"}\n").await.unwrap();
        let mut lines = BufReader::new(server).lines();
        let mut seen = Vec::new();
        while let Ok(Ok(Some(l))) =
            tokio::time::timeout(Duration::from_secs(2), lines.next_line()).await
        {
            seen.push(l);
        }
        seen
    });
    match ch.probe().await {
        Probe::Failed(why) => assert!(why.contains('2'), "{why}"),
        other => panic!("{other:?}"),
    }
    assert!(!ch.linked());
    let seen = old.await.unwrap();
    assert!(seen.iter().any(|l| l.contains("incompatible")), "{seen:?}");
}
