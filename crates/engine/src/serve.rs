//! The pipe to the island: the engine is the server, one client, one JSON object per line
//! each way. Here are the handshake, the limits, `ping`, `quit` and the end of the channel;
//! everything else goes to the [`Backend`].

use crate::calls::Sink;
use crate::proto::{
    After, FromEngine, FromIsland, MAX_LINE, MAX_QUEUE, PROTOCOL, Peers, Versions, agree,
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::os::windows::io::AsRawHandle;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::net::windows::named_pipe::NamedPipeServer;
use tokio::sync::{Notify, mpsc};
use windows::Win32::Foundation::HANDLE;
use windows::Win32::System::Pipes::GetNamedPipeClientProcessId;

/// Asked to leave, or the channel closed.
pub const EXIT_OK: i32 = 0;
/// Bad arguments.
pub const EXIT_ARGS: i32 = 3;
/// Nobody came, or somebody who is not the parent.
pub const EXIT_CLIENT: i32 = 4;
/// The pipe could not be made.
pub const EXIT_PIPE: i32 = 5;

pub struct Options {
    /// The only process that may connect.
    pub parent: u32,
    /// Mixtape's version, for `hello`.
    pub version: String,
    /// How long to wait for the client.
    pub connect_timeout: Duration,
    /// How long [`Backend::stop`] may take before the engine leaves anyway.
    pub stop_timeout: Duration,
}

impl Options {
    pub fn new(parent: u32) -> Self {
        Self {
            parent,
            version: env!("CARGO_PKG_VERSION").to_owned(),
            connect_timeout: Duration::from_secs(30),
            stop_timeout: Duration::from_millis(2500),
        }
    }
}

/// What the island's `hello` said.
#[derive(Debug, Clone, PartialEq)]
pub struct Hello {
    pub island: String,
    pub after: After,
    pub peers: Peers,
}

pub trait Backend: Send + Sync + 'static {
    /// The versions agreed: answer `ready` or `failed` through `out`, and keep it for the
    /// messages the engine sends by itself.
    fn start(self: Arc<Self>, hello: Hello, out: Outbox);
    /// `call`, `listen`, `unlisten`, `api`, `cover`, `ui`, `settings` or `peers`. Must not
    /// block: the same task answers `ping`.
    fn handle(self: Arc<Self>, msg: FromIsland);
    /// Saves the queue before the engine leaves.
    fn stop(self: Arc<Self>);
}

/// The messages waiting to be written: at most [`MAX_QUEUE`], one more closes the channel.
#[derive(Clone)]
pub struct Outbox {
    /// `None` ends the writer after everything before it.
    tx: mpsc::Sender<Option<String>>,
    full: Arc<AtomicBool>,
    overflow: Arc<Notify>,
}

impl Outbox {
    pub fn new() -> (Self, mpsc::Receiver<Option<String>>) {
        let (tx, rx) = mpsc::channel(MAX_QUEUE);
        let out = Self {
            tx,
            full: Arc::default(),
            overflow: Arc::default(),
        };
        (out, rx)
    }

    pub fn send(&self, msg: FromEngine) {
        if self.full.load(Ordering::SeqCst) {
            return;
        }
        let Some(line) = encode(msg) else { return };
        if let Err(mpsc::error::TrySendError::Full(_)) = self.tx.try_send(Some(line)) {
            self.full.store(true, Ordering::SeqCst);
            self.overflow.notify_one();
        }
    }

    pub fn sink(&self) -> Sink {
        let out = self.clone();
        Arc::new(move |msg| out.send(msg))
    }

    /// Resolves once the queue has overflowed.
    pub async fn overflowed(&self) {
        self.overflow.notified().await;
    }
}

/// A line the island would refuse is not sent: an answer becomes an error, the rest is lost.
fn encode(msg: FromEngine) -> Option<String> {
    let line = serde_json::to_string(&msg).ok()?;
    if line.len() <= MAX_LINE {
        return Some(line);
    }
    tracing::warn!(bytes = line.len(), "engine: a message over the line limit");
    match msg {
        FromEngine::Result { id, .. } => serde_json::to_string(&FromEngine::Result {
            id,
            ok: false,
            value: json!("the answer is too large"),
        })
        .ok(),
        FromEngine::Cover { id, .. } => serde_json::to_string(&FromEngine::Cover {
            id,
            status: 500,
            kind: None,
            body: String::new(),
        })
        .ok(),
        _ => None,
    }
}

/// Serves the one client of `server` to the end; the answer is the process's exit code.
pub async fn serve(server: NamedPipeServer, opts: Options, backend: Arc<dyn Backend>) -> i32 {
    match tokio::time::timeout(opts.connect_timeout, server.connect()).await {
        Ok(Ok(())) => {}
        _ => return EXIT_CLIENT,
    }
    if client_pid(&server) != Some(opts.parent) {
        tracing::warn!("engine: the client is not the parent");
        return EXIT_CLIENT;
    }
    let (read, write) = tokio::io::split(server);
    let (out, rx) = Outbox::new();
    let mut writer = tokio::spawn(write_lines(write, rx));
    let mut reader = BufReader::with_capacity(64 * 1024, read);
    let mut started = false;
    let end = tokio::select! {
        end = read_messages(&mut reader, &opts, &backend, &out, &mut started) => end,
        () = out.overflowed() => End::Overflow,
    };
    if started {
        let backend = backend.clone();
        let stop = tokio::task::spawn_blocking(move || backend.stop());
        if tokio::time::timeout(opts.stop_timeout, stop).await.is_err() {
            tracing::warn!("engine: stopping took too long");
        }
    }
    let flushed = match end {
        End::Quit | End::Incompatible => {
            if matches!(end, End::Quit) {
                out.send(FromEngine::Bye);
            }
            let last = async {
                let _ = out.tx.send(None).await;
                let _ = (&mut writer).await;
            };
            tokio::time::timeout(Duration::from_millis(400), last)
                .await
                .is_ok()
        }
        End::Broken | End::Overflow => false,
    };
    if !flushed {
        writer.abort();
        let _ = writer.await;
    }
    EXIT_OK
}

enum End {
    Quit,
    Incompatible,
    /// End of file, a read error, a line too long or not a JSON object, or a message
    /// before `hello`.
    Broken,
    Overflow,
}

async fn read_messages<R: AsyncBufRead + Unpin>(
    reader: &mut R,
    opts: &Options,
    backend: &Arc<dyn Backend>,
    out: &Outbox,
    started: &mut bool,
) -> End {
    let mut line = Vec::new();
    loop {
        match read_line(reader, &mut line).await {
            Ok(true) => {}
            Ok(false) => return End::Broken,
            Err(e) => {
                tracing::warn!(error = %e, "engine: reading the pipe failed");
                return End::Broken;
            }
        }
        let Ok(value @ Value::Object(_)) = serde_json::from_slice::<Value>(&line) else {
            tracing::warn!("engine: a line that is not a JSON object");
            return End::Broken;
        };
        // An unknown `t` (or a message that does not fit its `t`) is skipped.
        let Ok(msg) = FromIsland::deserialize(value) else {
            tracing::debug!("engine: a message skipped");
            continue;
        };
        match msg {
            FromIsland::Ping { n } => out.send(FromEngine::Pong { n }),
            FromIsland::Quit => return End::Quit,
            FromIsland::Hello {
                v,
                island,
                after,
                peers,
            } => {
                if *started {
                    continue;
                }
                if !greet(v, opts, out) {
                    return End::Incompatible;
                }
                *started = true;
                backend.clone().start(
                    Hello {
                        island,
                        after,
                        peers,
                    },
                    out.clone(),
                );
            }
            _ if !*started => return End::Broken,
            msg => backend.clone().handle(msg),
        }
    }
}

/// Answers `hello`; false when the two sides share no version.
fn greet(island: Versions, opts: &Options, out: &Outbox) -> bool {
    out.send(FromEngine::Hello {
        v: PROTOCOL,
        mixtape: opts.version.clone(),
        pid: std::process::id(),
    });
    agree(island, PROTOCOL).is_some()
}

/// The next line without its end; false at the end of the stream (a half line is dropped).
async fn read_line<R: AsyncBufRead + Unpin>(
    reader: &mut R,
    line: &mut Vec<u8>,
) -> std::io::Result<bool> {
    line.clear();
    loop {
        let chunk = reader.fill_buf().await?;
        if chunk.is_empty() {
            return Ok(false);
        }
        let end = chunk.iter().position(|b| *b == b'\n');
        let take = end.unwrap_or(chunk.len());
        if line.len() + take > MAX_LINE {
            return Err(std::io::Error::other("a line over the limit"));
        }
        line.extend_from_slice(&chunk[..take]);
        reader.consume(take + usize::from(end.is_some()));
        if end.is_some() {
            return Ok(true);
        }
    }
}

async fn write_lines<W: AsyncWrite + Unpin>(mut write: W, mut rx: mpsc::Receiver<Option<String>>) {
    while let Some(Some(mut line)) = rx.recv().await {
        line.push('\n');
        if write.write_all(line.as_bytes()).await.is_err() {
            return;
        }
    }
    // The last overlapped write may still be pending: an empty one is taken only after it,
    // so closing the pipe then loses nothing.
    let _ = write.write(&[]).await;
}

fn client_pid(server: &NamedPipeServer) -> Option<u32> {
    let mut pid = 0;
    // SAFETY: the handle is the server's own and lives for the call.
    unsafe { GetNamedPipeClientProcessId(HANDLE(server.as_raw_handle()), &mut pid) }.ok()?;
    Some(pid)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pong(n: u64) -> FromEngine {
        FromEngine::Pong { n }
    }

    #[tokio::test]
    async fn the_4097th_waiting_message_gives_the_channel_up() {
        let (out, mut rx) = Outbox::new();
        for n in 0..MAX_QUEUE as u64 {
            out.send(pong(n));
        }
        assert!(
            tokio::time::timeout(Duration::from_millis(20), out.overflowed())
                .await
                .is_err(),
            "4096 may wait"
        );
        out.send(pong(9999));
        tokio::time::timeout(Duration::from_secs(1), out.overflowed())
            .await
            .unwrap();
        // Nothing is queued after the overflow, even once there is room.
        assert!(rx.recv().await.is_some());
        out.send(pong(10_000));
        let mut left = 0;
        while rx.try_recv().is_ok() {
            left += 1;
        }
        assert_eq!(left, MAX_QUEUE - 1);
    }

    #[test]
    fn an_answer_over_the_line_limit_becomes_an_error() {
        let big = "x".repeat(MAX_LINE);
        let line = encode(FromEngine::Result {
            id: 4,
            ok: true,
            value: json!(big),
        })
        .unwrap();
        assert_eq!(
            serde_json::from_str::<Value>(&line).unwrap(),
            json!({"t": "result", "id": 4, "ok": false, "value": "the answer is too large"})
        );
        let event = FromEngine::Event {
            event: "e".into(),
            payload: json!("x".repeat(MAX_LINE)),
        };
        assert_eq!(encode(event), None);
    }

    #[tokio::test]
    async fn a_line_of_the_limit_passes_and_one_byte_more_does_not() {
        for (len, ok) in [(MAX_LINE, true), (MAX_LINE + 1, false)] {
            let mut data = vec![b'a'; len];
            data.push(b'\n');
            let mut reader = BufReader::new(data.as_slice());
            let mut line = Vec::new();
            let read = read_line(&mut reader, &mut line).await;
            assert_eq!(read.is_ok(), ok, "{len}");
            if ok {
                assert_eq!(line.len(), len);
                assert!(
                    !read_line(&mut reader, &mut line).await.unwrap(),
                    "then the end"
                );
            }
        }
    }
}
