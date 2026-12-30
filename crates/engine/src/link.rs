//! The island's side of the hand-off channel (contracts/handoff.md, T030): it serves `-island`
//! while the module runs and connects to `-app` when it starts. One link at a time; when both
//! directions open (both apps started together) the one mixtape opened stays.
//!
//! Spike 052: copied from the island (src-tauri/src/music/link.rs), unchanged below this header.
//!
//! No Tauri here: the module answers through [`Handler`], so `tests/music_link.rs` drives it
//! with a fake mixtape on a real pipe.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use mixtape_library::views::ViewKind;
use mixtape_session::handoff::{
    Command, Handoff, Link, LinkError, LinkRx, LinkTx, Msg, Peer, Server, Side, keep_new,
};
use tokio::sync::oneshot;

/// How long mixtape may take to start playing what it was handed (its `ack`).
pub const ACK_WAIT: Duration = Duration::from_secs(5);

/// What the module does when mixtape talks. Called on the async runtime; may block briefly.
pub trait Handler: Send + Sync + 'static {
    /// A link is up (the island connected, or mixtape did).
    fn connected(&self, peer: &Peer);
    /// mixtape asks for the playback: the services go off, the player pauses and its state
    /// comes back to be handed over (`None`: nothing to give, answer `idle`).
    fn claimed(&self) -> Option<Handoff>;
    /// mixtape answered the hand-off (`ok`: it plays): the engine may go.
    fn gave(&self, ok: bool);
    /// mixtape quits with its state.
    fn bye(&self, state: Option<Handoff>);
    /// The link broke without `bye`.
    fn lost(&self);
    /// mixtape's library changed.
    fn changed(&self, kinds: Vec<ViewKind>);
}

/// Why the first connection to `-app` gave no link.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Probe {
    /// Linked: mixtape with the channel runs.
    Linked,
    /// Nobody serves `-app`.
    NoPeer,
    /// Something answered but not as `proto 1` (or not in time): an old or foreign mixtape.
    Failed(String),
}

struct Current {
    id: u64,
    opened_by: Side,
    tx: LinkTx,
    /// An island `cmd` waiting for its `ack`.
    pending: Option<oneshot::Sender<Result<(), String>>>,
}

struct Inner {
    handler: Arc<dyn Handler>,
    rt: tokio::runtime::Handle,
    cur: Mutex<Option<Current>>,
    next: AtomicU64,
    /// mixtape's pipe (`-app`).
    app_name: String,
}

/// The running channel; [`Channel::close`] (or drop) stops the server and the link.
pub struct Channel {
    inner: Arc<Inner>,
    server: Option<Server>,
}

impl Inner {
    fn cur(&self) -> MutexGuard<'_, Option<Current>> {
        self.cur.lock().unwrap_or_else(|e| e.into_inner())
    }
}

impl Channel {
    /// Serves `island_name` on `rt`. `app_name` is mixtape's pipe, for [`Channel::probe`].
    pub fn start(
        rt: &tokio::runtime::Handle,
        island_name: &str,
        app_name: &str,
        handler: Arc<dyn Handler>,
    ) -> std::io::Result<Channel> {
        let inner = Arc::new(Inner {
            handler,
            rt: rt.clone(),
            cur: Mutex::new(None),
            next: AtomicU64::new(1),
            app_name: app_name.to_owned(),
        });
        let i = inner.clone();
        let server = Server::serve(rt, island_name, Side::Island, move |link| adopt(&i, link))?;
        Ok(Channel {
            inner,
            server: Some(server),
        })
    }

    /// The pipe names of this user.
    pub fn names() -> std::io::Result<(String, String)> {
        Ok((
            mixtape_session::handoff::pipe_name(Side::Island)?,
            mixtape_session::handoff::pipe_name(Side::App)?,
        ))
    }

    /// Connects to mixtape's `-app` (sequence 3): linked, nobody there, or a failure.
    pub async fn probe(&self) -> Probe {
        match Link::connect(&self.inner.app_name, Side::Island).await {
            Ok(link) => {
                adopt(&self.inner, link);
                Probe::Linked
            }
            Err(LinkError::NoPeer) => Probe::NoPeer,
            // mixtape is linked already (to our own server): that link serves.
            Err(LinkError::Busy) if self.linked() => Probe::Linked,
            Err(e) => Probe::Failed(e.to_string()),
        }
    }

    pub fn linked(&self) -> bool {
        self.inner.cur().is_some()
    }

    /// Runs a button in mixtape (sequence 7) and waits for its `ack`.
    pub async fn cmd(&self, cmd: Command) -> Result<(), String> {
        let (tx, rx) = oneshot::channel();
        let link = {
            let mut cur = self.inner.cur();
            let Some(c) = cur.as_mut() else {
                return Err("Mixtape is not linked".into());
            };
            c.pending = Some(tx);
            c.tx.clone()
        };
        link.send(&Msg::Cmd { cmd })
            .await
            .map_err(|e| e.to_string())?;
        match tokio::time::timeout(ACK_WAIT, rx).await {
            Ok(Ok(r)) => r,
            Ok(Err(_)) => Err("the link closed".into()),
            Err(_) => Err("Mixtape did not answer".into()),
        }
    }

    /// The island changed the library: mixtape drops these cached views.
    pub fn changed(&self, kinds: &[ViewKind]) {
        let Some(tx) = self.inner.cur().as_ref().map(|c| c.tx.clone()) else {
            return;
        };
        let msg = Msg::Changed {
            kinds: kinds.to_vec(),
        };
        self.inner.rt.spawn(async move {
            let _ = tx.send(&msg).await;
        });
    }

    /// Stops serving and closes the link (mixtape sees the end of the stream).
    pub fn close(mut self) {
        self.shut();
    }

    fn shut(&mut self) {
        self.server.take();
        if let Some(c) = self.inner.cur().take() {
            self.inner.rt.spawn(async move { c.tx.close().await });
        }
    }
}

impl Drop for Channel {
    fn drop(&mut self) {
        self.shut();
    }
}

fn adopt(inner: &Arc<Inner>, link: Link) {
    let opened_by = link.opened_by();
    let peer = link.peer().clone();
    let id = inner.next.fetch_add(1, Ordering::Relaxed);
    let (tx, rx) = link.split();
    let old = {
        let mut cur = inner.cur();
        if let Some(c) = cur.as_ref()
            && !keep_new(c.opened_by, opened_by)
        {
            drop(cur);
            inner.rt.spawn(async move { tx.close().await });
            return;
        }
        cur.replace(Current {
            id,
            opened_by,
            tx,
            pending: None,
        })
    };
    if let Some(old) = old {
        inner.rt.spawn(async move { old.tx.close().await });
    }
    inner.handler.connected(&peer);
    let i = inner.clone();
    inner.rt.spawn(async move { listen(i, id, rx).await });
}

fn tx_of(inner: &Inner, id: u64) -> Option<LinkTx> {
    inner
        .cur()
        .as_ref()
        .filter(|c| c.id == id)
        .map(|c| c.tx.clone())
}

async fn listen(inner: Arc<Inner>, id: u64, mut rx: LinkRx) {
    loop {
        let msg = rx.recv().await;
        match msg {
            Ok(Msg::Claim) => {
                let h = inner.handler.clone();
                let state = tokio::task::spawn_blocking(move || h.claimed())
                    .await
                    .ok()
                    .flatten();
                let Some(tx) = tx_of(&inner, id) else { return };
                match state {
                    None => {
                        let _ = tx.send(&Msg::Idle).await;
                    }
                    Some(state) => {
                        if tx.send(&Msg::Handoff { state }).await.is_err() {
                            inner.handler.gave(false);
                            continue;
                        }
                        // The next message is the `ack`.
                        match rx.recv_timeout(ACK_WAIT).await {
                            Ok(Msg::Ack { ok, reason }) => {
                                if !ok {
                                    tracing::info!(?reason, "hand-off: mixtape did not take it");
                                }
                                inner.handler.gave(ok);
                            }
                            Ok(other) => {
                                tracing::info!(?other, "hand-off: no ack");
                                inner.handler.gave(false);
                            }
                            Err(e) => {
                                tracing::info!(error = %e, "hand-off: no ack");
                                inner.handler.gave(false);
                                if !matches!(e, LinkError::Timeout) {
                                    end(&inner, id);
                                    return;
                                }
                            }
                        }
                    }
                }
            }
            Ok(Msg::Ack { ok, reason }) => {
                let pending = inner
                    .cur()
                    .as_mut()
                    .filter(|c| c.id == id)
                    .and_then(|c| c.pending.take());
                if let Some(p) = pending {
                    let _ = p.send(if ok {
                        Ok(())
                    } else {
                        Err(reason.unwrap_or_default())
                    });
                }
            }
            Ok(Msg::Bye { state }) => {
                let was = end(&inner, id);
                if was {
                    let h = inner.handler.clone();
                    let _ = tokio::task::spawn_blocking(move || h.bye(state)).await;
                }
                return;
            }
            Ok(Msg::Changed { kinds }) => inner.handler.changed(kinds),
            Ok(other) => tracing::debug!(?other, "hand-off: ignored"),
            Err(e) => {
                tracing::info!(error = %e, "hand-off: mixtape's link ended");
                if end(&inner, id) {
                    let h = inner.handler.clone();
                    let _ = tokio::task::spawn_blocking(move || h.lost()).await;
                }
                return;
            }
        }
    }
}

/// Drops the link `id` if it is the current one; true when it was.
fn end(inner: &Inner, id: u64) -> bool {
    let mut cur = inner.cur();
    if cur.as_ref().is_some_and(|c| c.id == id) {
        if let Some(c) = cur.take()
            && let Some(p) = c.pending
        {
            let _ = p.send(Err("the link closed".into()));
        }
        true
    } else {
        false
    }
}
