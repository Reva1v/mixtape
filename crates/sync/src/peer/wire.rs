//! Frames, handshake and encryption of the peer protocol.
//!
//! Every frame is a big-endian `u32` length and that many bytes. The two `Hello`s go in the
//! clear (JSON); after them both sides derive two keys,
//! `HKDF-SHA256(psk, salt = nonce_c ‖ nonce_s, info = "mixtape-peer-1")` → 64 bytes, the first
//! half for client → server and the second for server → client. Every later frame is
//! `nonce (12) ‖ ChaCha20-Poly1305 ciphertext` of a JSON [`Msg`]; the nonce is a per-direction
//! counter, so a replayed, dropped or reordered frame fails like a wrong key does.
//!
//! A session can be [`Session::split`] into a sending and a receiving half for a live
//! connection (revision 2), where both sides talk whenever they like; each half keeps the
//! counter of its direction.

use super::PeerError;
use super::carry::{PlayState, TransferResult};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use chacha20poly1305::aead::{Aead, KeyInit};
use chacha20poly1305::{ChaCha20Poly1305, Key, Nonce};
use hkdf::Hkdf;
use mixtape_core::TrackId;
use mixtape_library::discover_store::PeerVerdict;
use mixtape_library::peer_store::{Cursors, PeerEvent};
use mixtape_library::recent::Snapshot;
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, ReadHalf, WriteHalf};

/// Protocol version in `Hello`. An app that doesn't know the version refuses the connection,
/// so it stays 1 for every build that can still talk to the first ones; what a later build
/// adds is announced by [`REV`].
pub const VERSION: u32 = 1;
/// Revision of the additions to version 1, in `Hello.rev` (absent = 0). A step is used only
/// when both sides announce it ([`Session::rev`] is the lower of the two):
/// 1 = the `Recent` snapshot (recent searches) after the plays;
/// 2 = the live connection and transfers of the playing queue (`Watch` and what follows);
/// 3 = discovery verdicts (`Verdicts`) after `Recent` (specs/012-discovery-game, plan D6);
/// 4 = a track's audio file from the PC (`Fetch` and the answer, specs/017-unplayable-tracks, plan D8).
pub const REV: u32 = 4;
/// The largest frame accepted: a batch of 1 000 events is ~300 KB.
pub const MAX_FRAME: usize = 8 << 20;
const INFO: &[u8] = b"mixtape-peer-1";

/// What a stream needs to carry a session.
pub trait Stream: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> Stream for T {}

/// The handshake frames, in the clear.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "camelCase")]
pub enum Clear {
    Hello {
        v: u32,
        /// The sender's `settings.device_id`.
        device: String,
        /// 32 random bytes, base64url.
        nonce: String,
        /// The client pairs with the one-time code key instead of exchanging.
        #[serde(default)]
        pair: bool,
        /// Additions to `v` the sender understands ([`REV`]); old builds don't send it.
        #[serde(default, skip_serializing_if = "is_zero")]
        rev: u32,
    },
    /// The server's answer instead of `Hello` when it won't talk.
    Refused { reason: Refusal },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Refusal {
    /// Not paired with this device (it was unpaired on the PC).
    UnknownDevice,
    /// A pairing attempt while no code is shown.
    NoCode,
    /// A pairing attempt with a code past its time.
    Expired,
    /// Another protocol version.
    Version,
}

/// The encrypted messages.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "camelCase")]
pub enum Msg {
    /// Client → server while pairing: who is asking.
    Pair { device: String, name: String },
    /// Server → client: the pairing is stored.
    Paired { device: String, name: String },
    /// Client → server: what the client has.
    Cursors { cursors: Cursors },
    /// Up to [`mixtape_library::peer_store::BATCH`] plays.
    Events { events: Vec<PeerEvent> },
    /// The sender has sent all it had. The server's carries its cursors, for the client's half.
    Done {
        #[serde(default)]
        cursors: Option<Cursors>,
    },
    /// Revision 1, after the plays: the client sends its recent searches, the server answers
    /// with the merged list (both then hold the same one).
    Recent { snapshot: Snapshot },
    /// Revision 3, after `Recent`, three frames in an exchange: the client sends its verdicts
    /// changed since the last exchange; the server merges them and answers with its own; the
    /// client merges those and sends one last `Verdicts` with no rows and the server's `upto`
    /// back, which is what lets the server move its cursor (it knows then that the answer was
    /// applied). `upto` is the sender's change number the rows run up to, the value the
    /// receiver of the answer stores as its cursor; a frame without rows still carries it.
    Verdicts {
        rows: Vec<PeerVerdict>,
        upto: i64,
    },
    /// Server → client: the client's plays are stored (or the pairing removed).
    Ack,
    /// Client → server: forget the pairing.
    Unpair,
    /// Revision 2, client → server, first frame instead of `Cursors`: open a live connection.
    /// Carries the client's play state, if it has one.
    Watch {
        #[serde(default)]
        state: Option<PlayState>,
    },
    /// Revision 2, server → client: the live connection is open; the server's play state.
    Watching {
        #[serde(default)]
        state: Option<PlayState>,
    },
    /// Revision 2, both ways: the sender's play state changed.
    State { state: PlayState },
    /// Revision 2, both ways, after 30 s of silence. `at` is the live position, ms.
    Ping {
        #[serde(default)]
        at: Option<u64>,
    },
    /// Revision 2: answers `Ping`.
    Pong,
    /// Revision 2, both ways: take over this state and play it.
    Transfer { id: u64, state: PlayState },
    /// Revision 2: the answer to `Transfer` with the same `id`.
    TransferDone { id: u64, result: TransferResult },
    /// Revision 4, client → server, first frame instead of `Cursors`: give me this track's audio
    /// file. The client names only the track; the server finds the file itself (`super::fetch`).
    Fetch { track: TrackId },
    /// Revision 4, server → client: the file follows as `FileChunk`s (together exactly `size`
    /// bytes) and a closing `FileEnd`. `lufs`/`true_peak` are the sender's measured loudness,
    /// `source_id` the video the file was taken from when it is not the track itself.
    #[serde(rename_all = "camelCase")]
    FileHead {
        container: String,
        size: u64,
        #[serde(default)]
        lufs: Option<f64>,
        #[serde(default)]
        true_peak: Option<f64>,
        #[serde(default)]
        source_id: Option<String>,
    },
    /// Revision 4, server → client: the next piece of the file, base64url, at most
    /// [`super::fetch::FETCH_CHUNK`] raw bytes.
    FileChunk { data: String },
    /// Revision 4, server → client: the file is complete; the SHA-256 of all its bytes, hex.
    FileEnd { sha256: String },
    /// Revision 4, server → client: the answer to `Fetch` when there is no file to send.
    NoFile { why: NoFile },
    /// A message this build doesn't know (a later revision's). A live connection ignores it;
    /// where a specific answer is expected it is a protocol error like any other wrong frame.
    #[serde(other)]
    Unknown,
}

/// Why the PC sends no file for a `Fetch`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum NoFile {
    /// The PC has no servable file for the track (not downloaded, missing, refused by a check).
    /// One answer for all of them: the PC logs which, the phone learns nothing about its disk.
    NotHere,
    /// Two files are being sent already; try again later.
    Busy,
}

/// An encrypted connection after the handshake.
pub struct Session<S> {
    stream: S,
    send: ChaCha20Poly1305,
    recv: ChaCha20Poly1305,
    sent: u64,
    received: u64,
    /// The additions both sides understand: the lower of the two `Hello.rev`s.
    rev: u32,
    /// The revision the other side announced.
    peer_rev: u32,
    /// The other side's device id, from its `Hello`.
    pub peer_device: String,
}

/// The sending half of a split [`Session`]: owns the send key and its counter.
pub struct SessionTx<W> {
    stream: W,
    key: ChaCha20Poly1305,
    sent: u64,
    rev: u32,
    /// The other side's device id.
    pub peer_device: String,
}

/// The receiving half of a split [`Session`]: owns the receive key and its counter.
pub struct SessionRx<R> {
    stream: R,
    key: ChaCha20Poly1305,
    received: u64,
    /// Bytes read but not yet a whole frame, so a cancelled `recv` loses nothing.
    buf: Vec<u8>,
    rev: u32,
    /// The other side's device id.
    pub peer_device: String,
}

impl<S: Stream> Session<S> {
    /// Opens a session from the client side: sends `Hello`, reads the answer.
    pub async fn client(stream: S, device: &str, psk: &[u8; 32], pair: bool) -> Result<Self, PeerError> {
        Self::client_rev(stream, device, psk, pair, REV).await
    }

    /// [`Self::client`] announcing `rev` instead of [`REV`] (`0` is how a build from before
    /// the revisions talks).
    pub(super) async fn client_rev(mut stream: S, device: &str, psk: &[u8; 32], pair: bool, rev: u32) -> Result<Self, PeerError> {
        let nonce_c = random32()?;
        write_clear(&mut stream, &hello(device, &nonce_c, pair, rev)).await?;
        match read_clear(&mut stream).await? {
            Clear::Hello { v, device: peer, nonce, rev: peer_rev, .. } => {
                if v != VERSION {
                    return Err(PeerError::Refused(Refusal::Version));
                }
                let nonce_s = decode_nonce(&nonce)?;
                let (c2s, s2c) = derive(psk, &nonce_c, &nonce_s);
                Ok(Self::new(stream, c2s, s2c, peer, rev.min(peer_rev), peer_rev))
            }
            Clear::Refused { reason } => Err(PeerError::Refused(reason)),
        }
    }

    /// Answers the client's `hello` (read with [`read_hello`]) and opens the session.
    pub async fn server(stream: S, hello_c: &Hello, device: &str, psk: &[u8; 32]) -> Result<Self, PeerError> {
        Self::server_rev(stream, hello_c, device, psk, REV).await
    }

    /// [`Self::server`] announcing `rev` instead of [`REV`].
    pub(super) async fn server_rev(mut stream: S, hello_c: &Hello, device: &str, psk: &[u8; 32], rev: u32) -> Result<Self, PeerError> {
        let nonce_s = random32()?;
        write_clear(&mut stream, &hello(device, &nonce_s, hello_c.pair, rev)).await?;
        let (c2s, s2c) = derive(psk, &hello_c.nonce, &nonce_s);
        Ok(Self::new(stream, s2c, c2s, hello_c.device.clone(), rev.min(hello_c.rev), hello_c.rev))
    }

    /// The additions both sides understand (see [`REV`]).
    pub fn rev(&self) -> u32 {
        self.rev
    }

    /// The revision the other side announced (0 from builds that predate them), whatever ours
    /// is: what the app remembers to say "update Mixtape over there".
    pub fn peer_rev(&self) -> u32 {
        self.peer_rev
    }

    /// Splits the session into a sending and a receiving half, each with the counter of its
    /// direction, for a connection where both sides talk at any time.
    pub fn split(self) -> (SessionTx<WriteHalf<S>>, SessionRx<ReadHalf<S>>) {
        let (r, w) = tokio::io::split(self.stream);
        let tx = SessionTx { stream: w, key: self.send, sent: self.sent, rev: self.rev, peer_device: self.peer_device.clone() };
        let rx = SessionRx {
            stream: r,
            key: self.recv,
            received: self.received,
            buf: Vec::new(),
            rev: self.rev,
            peer_device: self.peer_device,
        };
        (tx, rx)
    }

    fn new(stream: S, send: [u8; 32], recv: [u8; 32], peer_device: String, rev: u32, peer_rev: u32) -> Self {
        Self {
            stream,
            send: ChaCha20Poly1305::new(Key::from_slice(&send)),
            recv: ChaCha20Poly1305::new(Key::from_slice(&recv)),
            sent: 0,
            received: 0,
            rev,
            peer_rev,
            peer_device,
        }
    }

    pub async fn send(&mut self, msg: &Msg) -> Result<(), PeerError> {
        let frame = seal(&self.send, self.sent, msg)?;
        self.sent += 1;
        write_frame(&mut self.stream, &frame).await?;
        Ok(())
    }

    /// The next message. A frame that doesn't open with the expected key and counter is
    /// [`PeerError::BadKey`].
    pub async fn recv(&mut self) -> Result<Msg, PeerError> {
        let frame = read_frame(&mut self.stream).await?;
        open(&self.recv, &mut self.received, &frame)
    }
}

impl<W: AsyncWrite + Unpin> SessionTx<W> {
    /// The additions both sides understand (see [`REV`]).
    pub fn rev(&self) -> u32 {
        self.rev
    }

    /// Sends one message. Not cancel-safe: don't drop the future half way (the stream would
    /// hold a partial frame); finish it or close the connection.
    pub async fn send(&mut self, msg: &Msg) -> Result<(), PeerError> {
        let frame = seal(&self.key, self.sent, msg)?;
        self.sent += 1;
        write_frame(&mut self.stream, &frame).await?;
        Ok(())
    }
}

impl<R: AsyncRead + Unpin> SessionRx<R> {
    /// The additions both sides understand (see [`REV`]).
    pub fn rev(&self) -> u32 {
        self.rev
    }

    /// The next message. Cancel-safe, so it may sit in a `select!` next to a timer: what was
    /// read of a frame stays buffered for the next call. A frame that doesn't open with the
    /// expected key and counter (a replay included) is [`PeerError::BadKey`].
    pub async fn recv(&mut self) -> Result<Msg, PeerError> {
        loop {
            if let Some(frame) = take_frame(&mut self.buf)? {
                return open(&self.key, &mut self.received, &frame);
            }
            if self.stream.read_buf(&mut self.buf).await? == 0 {
                return Err(PeerError::Closed);
            }
        }
    }
}

/// Seals `msg` with the key and send counter `n`: the frame body `nonce ‖ ciphertext`.
fn seal(key: &ChaCha20Poly1305, n: u64, msg: &Msg) -> Result<Vec<u8>, PeerError> {
    let plain = serde_json::to_vec(msg).map_err(|e| PeerError::Protocol(e.to_string()))?;
    let nonce = counter_nonce(n);
    let sealed = key
        .encrypt(Nonce::from_slice(&nonce), plain.as_slice())
        .map_err(|_| PeerError::Protocol("encryption failed".into()))?;
    let mut frame = Vec::with_capacity(12 + sealed.len());
    frame.extend_from_slice(&nonce);
    frame.extend_from_slice(&sealed);
    Ok(frame)
}

/// Opens a frame body that must carry counter `*received`, moving the counter on success.
fn open(key: &ChaCha20Poly1305, received: &mut u64, frame: &[u8]) -> Result<Msg, PeerError> {
    let expected = counter_nonce(*received);
    if frame.len() < 12 + 16 || frame[..12] != expected {
        return Err(PeerError::BadKey);
    }
    let plain = key
        .decrypt(Nonce::from_slice(&expected), &frame[12..])
        .map_err(|_| PeerError::BadKey)?;
    *received += 1;
    serde_json::from_slice(&plain).map_err(|e| PeerError::Protocol(e.to_string()))
}

/// Takes the first whole frame (length prefix and body) off `buf`, if it is all there.
fn take_frame(buf: &mut Vec<u8>) -> Result<Option<Vec<u8>>, PeerError> {
    let Some(head) = buf.first_chunk::<4>() else { return Ok(None) };
    let len = u32::from_be_bytes(*head) as usize;
    if len > MAX_FRAME {
        return Err(PeerError::Protocol("frame too large".into()));
    }
    if buf.len() < 4 + len {
        buf.reserve(4 + len - buf.len());
        return Ok(None);
    }
    let frame = buf[4..4 + len].to_vec();
    buf.drain(..4 + len);
    Ok(Some(frame))
}

/// A client's `Hello` as the server sees it.
#[derive(Debug, Clone)]
pub struct Hello {
    pub device: String,
    pub nonce: [u8; 32],
    pub pair: bool,
    /// The additions to version 1 the client understands; 0 from builds that predate them.
    pub rev: u32,
}

/// Reads the client's `Hello`; the server then picks the key and calls [`Session::server`]
/// or [`refuse`].
pub async fn read_hello<S: Stream>(stream: &mut S) -> Result<Hello, PeerError> {
    match read_clear(stream).await? {
        Clear::Hello { v, device, nonce, pair, rev } => {
            if v != VERSION {
                refuse(stream, Refusal::Version).await?;
                return Err(PeerError::Refused(Refusal::Version));
            }
            Ok(Hello { device, nonce: decode_nonce(&nonce)?, pair, rev })
        }
        Clear::Refused { .. } => Err(PeerError::Protocol("a refusal from the client".into())),
    }
}

/// Answers `Refused` and flushes.
pub async fn refuse<S: Stream>(stream: &mut S, reason: Refusal) -> Result<(), PeerError> {
    write_clear(stream, &Clear::Refused { reason }).await
}

fn is_zero(n: &u32) -> bool {
    *n == 0
}

fn hello(device: &str, nonce: &[u8; 32], pair: bool, rev: u32) -> Clear {
    Clear::Hello {
        v: VERSION,
        rev,
        device: device.to_owned(),
        nonce: URL_SAFE_NO_PAD.encode(nonce),
        pair,
    }
}

/// The client → server and server → client keys.
fn derive(psk: &[u8; 32], nonce_c: &[u8; 32], nonce_s: &[u8; 32]) -> ([u8; 32], [u8; 32]) {
    let mut salt = [0u8; 64];
    salt[..32].copy_from_slice(nonce_c);
    salt[32..].copy_from_slice(nonce_s);
    let mut okm = [0u8; 64];
    Hkdf::<Sha256>::new(Some(&salt), psk)
        .expand(INFO, &mut okm)
        .expect("64 bytes is a valid HKDF-SHA256 length");
    let (mut c2s, mut s2c) = ([0u8; 32], [0u8; 32]);
    c2s.copy_from_slice(&okm[..32]);
    s2c.copy_from_slice(&okm[32..]);
    (c2s, s2c)
}

fn counter_nonce(n: u64) -> [u8; 12] {
    let mut nonce = [0u8; 12];
    nonce[4..].copy_from_slice(&n.to_be_bytes());
    nonce
}

/// 32 bytes from the system's random source.
pub fn random32() -> Result<[u8; 32], PeerError> {
    let mut b = [0u8; 32];
    getrandom::fill(&mut b).map_err(|e| PeerError::Io(std::io::Error::other(e.to_string())))?;
    Ok(b)
}

fn decode_nonce(s: &str) -> Result<[u8; 32], PeerError> {
    URL_SAFE_NO_PAD
        .decode(s)
        .ok()
        .and_then(|v| <[u8; 32]>::try_from(v).ok())
        .ok_or_else(|| PeerError::Protocol("bad handshake nonce".into()))
}

async fn write_clear<S: Stream>(stream: &mut S, msg: &Clear) -> Result<(), PeerError> {
    let bytes = serde_json::to_vec(msg).map_err(|e| PeerError::Protocol(e.to_string()))?;
    write_frame(stream, &bytes).await
}

async fn read_clear<S: Stream>(stream: &mut S) -> Result<Clear, PeerError> {
    let frame = read_frame(stream).await?;
    serde_json::from_slice(&frame).map_err(|e| PeerError::Protocol(e.to_string()))
}

async fn write_frame<W: AsyncWrite + Unpin>(w: &mut W, bytes: &[u8]) -> Result<(), PeerError> {
    if bytes.len() > MAX_FRAME {
        return Err(PeerError::Protocol("frame too large".into()));
    }
    w.write_all(&(bytes.len() as u32).to_be_bytes()).await?;
    w.write_all(bytes).await?;
    w.flush().await?;
    Ok(())
}

async fn read_frame<R: AsyncRead + Unpin>(r: &mut R) -> Result<Vec<u8>, PeerError> {
    let mut len = [0u8; 4];
    r.read_exact(&mut len).await?;
    let len = u32::from_be_bytes(len) as usize;
    if len > MAX_FRAME {
        return Err(PeerError::Protocol("frame too large".into()));
    }
    let mut buf = vec![0u8; len];
    r.read_exact(&mut buf).await?;
    Ok(buf)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn messages_roundtrip_with_a_key_per_direction() {
        let (a, b) = tokio::io::duplex(1 << 16);
        let psk = [7u8; 32];
        let server = async move {
            let mut b = b;
            let h = read_hello(&mut b).await?;
            assert_eq!(h.device, "phone");
            let mut s = Session::server(b, &h, "pc", &psk).await?;
            let m = s.recv().await?;
            s.send(&Msg::Ack).await?;
            Ok::<_, PeerError>((m, s.peer_device))
        };
        let client = async move {
            let mut c = Session::client(a, "phone", &psk, false).await?;
            c.send(&Msg::Done { cursors: None }).await?;
            let m = c.recv().await?;
            Ok::<_, PeerError>((m, c.peer_device))
        };
        let (s, c) = tokio::join!(server, client);
        assert_eq!(s.unwrap(), (Msg::Done { cursors: None }, "phone".to_owned()));
        assert_eq!(c.unwrap(), (Msg::Ack, "pc".to_owned()));

        // Different directions use different keys.
        let (c2s, s2c) = derive(&psk, &[1; 32], &[2; 32]);
        assert_ne!(c2s, s2c);
        assert_ne!(derive(&psk, &[1; 32], &[3; 32]).0, c2s);
    }

    #[test]
    fn hello_of_a_build_without_revisions_still_parses_and_looks_the_same() {
        // What the first builds send, byte for byte in shape: no `rev`.
        let old = r#"{"t":"hello","v":1,"device":"d","nonce":"n","pair":false}"#;
        let parsed: Clear = serde_json::from_str(old).unwrap();
        assert_eq!(parsed, Clear::Hello { v: 1, device: "d".into(), nonce: "n".into(), pair: false, rev: 0 });
        // A rev-0 hello of ours is that same JSON again; a newer one adds only the field.
        assert!(!serde_json::to_string(&hello("d", &[0; 32], false, 0)).unwrap().contains("rev"));
        assert!(serde_json::to_string(&hello("d", &[0; 32], false, REV)).unwrap().contains(&format!(r#""rev":{REV}"#)));
        // And the first builds ignore the field they don't know: a v1 reader is a struct without it.
        #[derive(Deserialize)]
        #[serde(tag = "t", rename_all = "camelCase")]
        enum OldClear {
            #[allow(dead_code)]
            Hello { v: u32, device: String, nonce: String, #[serde(default)] pair: bool },
        }
        let new = serde_json::to_string(&hello("d", &[0; 32], false, REV)).unwrap();
        assert!(serde_json::from_str::<OldClear>(&new).is_ok());
    }

    #[tokio::test]
    async fn the_session_revision_is_the_lower_of_the_two() {
        for (client_rev, server_rev, want) in [(3, 3, 3), (3, 2, 2), (2, 3, 2), (2, 2, 2), (3, 1, 1), (1, 3, 1), (2, 1, 1), (1, 2, 1), (1, 1, 1), (1, 0, 0), (0, 1, 0), (0, 2, 0), (2, 0, 0), (3, 0, 0), (0, 3, 0), (0, 0, 0)] {
            let (a, b) = tokio::io::duplex(1 << 16);
            let psk = [9u8; 32];
            let server = async move {
                let mut b = b;
                let h = read_hello(&mut b).await?;
                assert_eq!(h.rev, client_rev);
                Session::server_rev(b, &h, "pc", &psk, server_rev).await.map(|s| s.rev())
            };
            let client = async move { Session::client_rev(a, "phone", &psk, false, client_rev).await.map(|s| s.rev()) };
            let (s, c) = tokio::join!(server, client);
            assert_eq!((s.unwrap(), c.unwrap()), (want, want), "{client_rev}/{server_rev}");
        }
    }

    #[tokio::test]
    async fn each_side_knows_the_revision_the_other_announced() {
        for (client_rev, server_rev) in [(2, 1), (1, 2), (2, 2), (0, 2), (2, 0), (3, 2), (2, 3), (3, 3)] {
            let (a, b) = tokio::io::duplex(1 << 16);
            let psk = [4u8; 32];
            let server = async move {
                let mut b = b;
                let h = read_hello(&mut b).await?;
                Session::server_rev(b, &h, "pc", &psk, server_rev).await.map(|s| s.peer_rev())
            };
            let client = async move { Session::client_rev(a, "phone", &psk, false, client_rev).await.map(|s| s.peer_rev()) };
            let (s, c) = tokio::join!(server, client);
            assert_eq!((s.unwrap(), c.unwrap()), (client_rev, server_rev), "{client_rev}/{server_rev}");
        }
    }

    // ---------- revision 2 messages ----------

    use super::super::carry::{CarryItem, Refuse, Status};
    use mixtape_core::{AlbumId, AlbumRef, ArtistId, ArtistRef, TrackId};
    use mixtape_library::peer_store::PeerTrack;
    use mixtape_player::{MixPage, MixSession, Origin, QueueContext, Repeat};

    fn peer_track(id: &str) -> PeerTrack {
        PeerTrack {
            id: TrackId::from(id),
            title: format!("Song {id}"),
            artists: vec![ArtistRef { id: Some(ArtistId::from("UCa")), name: "Artist".into() }],
            album: Some(AlbumRef { id: AlbumId::from("MPREa"), title: "Album".into() }),
            duration_ms: 200_000,
        }
    }

    fn play_state() -> PlayState {
        let (mix, _) = MixSession::start(TrackId::from("a"), MixPage { tracks: vec![TrackId::from("a")], ..Default::default() });
        PlayState {
            v: 1,
            stamp: 1_733_750_000_123,
            status: Status::Playing,
            played_ago_ms: 0,
            items: vec![
                CarryItem { track: peer_track("a"), origin: Origin::Context },
                CarryItem { track: peer_track("b"), origin: Origin::User },
                CarryItem { track: peer_track("c"), origin: Origin::Mix },
            ],
            current: Some(1),
            position_ms: 90_500,
            repeat: Repeat::All,
            shuffle: true,
            original_order: Some(vec![0, 2, 1]),
            context: QueueContext::Album(AlbumId::from("MPREa")),
            mix: Some(mix),
        }
    }

    fn new_messages() -> Vec<Msg> {
        let s = play_state();
        vec![
            Msg::Watch { state: Some(s.clone()) },
            Msg::Watch { state: None },
            Msg::Watching { state: Some(s.clone()) },
            Msg::Watching { state: None },
            Msg::State { state: s.clone() },
            Msg::Ping { at: Some(31_000) },
            Msg::Ping { at: None },
            Msg::Pong,
            Msg::Transfer { id: u64::MAX, state: s },
            Msg::TransferDone { id: 7, result: TransferResult::Ok },
            Msg::TransferDone { id: 8, result: TransferResult::Refused(Refuse::Nothing) },
            Msg::TransferDone { id: 9, result: TransferResult::Refused(Refuse::Busy) },
            Msg::TransferDone { id: 10, result: TransferResult::Refused(Refuse::Invalid) },
            Msg::TransferDone { id: 11, result: TransferResult::Refused(Refuse::Failed("нет места".into())) },
        ]
    }

    #[test]
    fn every_new_message_roundtrips_through_json() {
        for m in new_messages() {
            let json = serde_json::to_string(&m).unwrap();
            assert_eq!(serde_json::from_str::<Msg>(&json).unwrap(), m, "{json}");
        }
    }

    #[test]
    fn the_new_messages_use_the_contract_tags_and_fields() {
        let tag = |m: &Msg| serde_json::to_value(m).unwrap()["t"].as_str().unwrap().to_owned();
        let tags: Vec<String> = new_messages().iter().map(tag).collect();
        assert_eq!(
            tags,
            ["watch", "watch", "watching", "watching", "state", "ping", "ping", "pong", "transfer", "transferDone", "transferDone", "transferDone", "transferDone", "transferDone"]
        );
        let v = serde_json::to_value(&new_messages()[8]).unwrap();
        assert_eq!(v["id"], u64::MAX);
        assert_eq!(v["state"]["positionMs"], 90_500);
        assert_eq!(v["state"]["originalOrder"], serde_json::json!([0, 2, 1]));
        assert_eq!(v["state"]["items"][1]["origin"], "user");
        assert_eq!(v["state"]["items"][0]["track"]["durationMs"], 200_000);
        // The optional fields may be left out.
        assert_eq!(serde_json::from_str::<Msg>(r#"{"t":"watch"}"#).unwrap(), Msg::Watch { state: None });
        assert_eq!(serde_json::from_str::<Msg>(r#"{"t":"ping"}"#).unwrap(), Msg::Ping { at: None });
    }

    #[test]
    fn an_unknown_message_is_unknown_and_known_ones_with_extra_fields_still_parse() {
        for json in [r#"{"t":"fromTheFuture","x":[1,2]}"#, r#"{"t":"seekTo","ms":5}"#, r#"{"t":"unknown"}"#] {
            assert_eq!(serde_json::from_str::<Msg>(json).unwrap(), Msg::Unknown, "{json}");
        }
        assert_eq!(serde_json::from_str::<Msg>(r#"{"t":"pong","extra":1}"#).unwrap(), Msg::Pong);
        assert_eq!(serde_json::from_str::<Msg>(r#"{"t":"ack"}"#).unwrap(), Msg::Ack);
        // No tag at all is still broken.
        assert!(serde_json::from_str::<Msg>(r#"{"x":1}"#).is_err());
    }

    // ---------- revision 3 messages ----------

    use mixtape_library::discover_store::Verdict;

    fn verdict_row(id: &str, verdict: Verdict, at: i64) -> PeerVerdict {
        PeerVerdict { id: TrackId::from(id), verdict, at, title: format!("Song {id}"), artist: "Artist".into(), duration_ms: 213_000 }
    }

    #[test]
    fn verdicts_roundtrip_through_json_with_the_contract_shape() {
        let rows = vec![verdict_row("a", Verdict::Find, 1_800_000_000_123), verdict_row("b", Verdict::Skip, 5)];
        for m in [Msg::Verdicts { rows: rows.clone(), upto: 42 }, Msg::Verdicts { rows: Vec::new(), upto: 0 }, Msg::Verdicts { rows: Vec::new(), upto: i64::MAX }] {
            let json = serde_json::to_string(&m).unwrap();
            assert_eq!(serde_json::from_str::<Msg>(&json).unwrap(), m, "{json}");
        }
        // The phone side reads these names: tag, camelCase fields, lower-case verdicts.
        let v = serde_json::to_value(Msg::Verdicts { rows, upto: 42 }).unwrap();
        assert_eq!(v["t"], "verdicts");
        assert_eq!(v["upto"], 42);
        assert_eq!(v["rows"][0]["id"], "a");
        assert_eq!(v["rows"][0]["verdict"], "find");
        assert_eq!(v["rows"][1]["verdict"], "skip");
        assert_eq!(v["rows"][0]["durationMs"], 213_000);
        assert_eq!(v["rows"][0]["at"], 1_800_000_000_123_i64);
    }

    #[tokio::test]
    async fn verdicts_travel_sealed_between_two_sessions() {
        let (mut client, mut server) = pair_of_sessions().await;
        let msg = Msg::Verdicts { rows: vec![verdict_row("a", Verdict::Find, 9)], upto: 3 };
        client.send(&msg).await.unwrap();
        assert_eq!(server.recv().await.unwrap(), msg);
    }

    #[test]
    fn a_revision_2_build_reads_verdicts_as_an_unknown_message() {
        // The `Msg` of a revision 2 build ends in `#[serde(other)]`; that is why it is enough that
        // the new frame is never sent to it (the revision gate), and what a stray one would be.
        #[derive(Debug, PartialEq, Deserialize)]
        #[serde(tag = "t", rename_all = "camelCase")]
        enum Rev2Msg {
            Ack,
            #[serde(other)]
            Unknown,
        }
        let json = serde_json::to_string(&Msg::Verdicts { rows: Vec::new(), upto: 1 }).unwrap();
        assert_eq!(serde_json::from_str::<Rev2Msg>(&json).unwrap(), Rev2Msg::Unknown);
    }

    // ---------- revision 4 messages ----------

    fn fetch_messages() -> Vec<Msg> {
        vec![
            Msg::Fetch { track: TrackId::from("baAsUR851Eg") },
            Msg::FileHead { container: "webm".into(), size: u64::MAX, lufs: Some(-13.370000000000001), true_peak: Some(-0.8123456789), source_id: Some("audioBBBBBB".into()) },
            Msg::FileHead { container: "m4a".into(), size: 1, lufs: None, true_peak: None, source_id: None },
            Msg::FileChunk { data: "AAEC_w".into() },
            Msg::FileEnd { sha256: "ab".repeat(32) },
            Msg::NoFile { why: NoFile::NotHere },
            Msg::NoFile { why: NoFile::Busy },
        ]
    }

    #[test]
    fn the_fetch_messages_roundtrip_with_the_contract_tags_and_fields() {
        for m in fetch_messages() {
            let json = serde_json::to_string(&m).unwrap();
            assert_eq!(serde_json::from_str::<Msg>(&json).unwrap(), m, "{json}");
        }
        let tags: Vec<String> = fetch_messages().iter().map(|m| serde_json::to_value(m).unwrap()["t"].as_str().unwrap().to_owned()).collect();
        assert_eq!(tags, ["fetch", "fileHead", "fileHead", "fileChunk", "fileEnd", "noFile", "noFile"]);
        let v = serde_json::to_value(&fetch_messages()[1]).unwrap();
        assert_eq!((v["container"].as_str(), v["size"].as_u64()), (Some("webm"), Some(u64::MAX)));
        assert_eq!((v["lufs"].as_f64(), v["truePeak"].as_f64(), v["sourceId"].as_str()), (Some(-13.370000000000001), Some(-0.8123456789), Some("audioBBBBBB")));
        assert_eq!(serde_json::to_value(&fetch_messages()[5]).unwrap()["why"], "notHere");
        assert_eq!(serde_json::to_value(&fetch_messages()[6]).unwrap()["why"], "busy");
        // The optional fields may be left out.
        assert_eq!(
            serde_json::from_str::<Msg>(r#"{"t":"fileHead","container":"webm","size":5}"#).unwrap(),
            Msg::FileHead { container: "webm".into(), size: 5, lufs: None, true_peak: None, source_id: None }
        );
    }

    #[test]
    fn a_fetch_with_an_unsafe_track_id_does_not_parse() {
        for id in ["../x", "library/x", "", "a b", "x\\y"] {
            let json = serde_json::json!({ "t": "fetch", "track": id }).to_string();
            assert!(serde_json::from_str::<Msg>(&json).is_err(), "{json}");
        }
    }

    #[test]
    fn a_revision_3_build_reads_the_fetch_messages_as_unknown() {
        // The `Msg` of a revision 3 build ends in `#[serde(other)]`: a stray fetch frame is
        // `Unknown` there, which is why `Fetch` is only ever sent to a peer that announced 4.
        #[derive(Debug, PartialEq, Deserialize)]
        #[serde(tag = "t", rename_all = "camelCase")]
        enum Rev3Msg {
            Ack,
            Verdicts { upto: i64 },
            #[serde(other)]
            Unknown,
        }
        for m in fetch_messages() {
            let json = serde_json::to_string(&m).unwrap();
            assert_eq!(serde_json::from_str::<Rev3Msg>(&json).unwrap(), Rev3Msg::Unknown, "{json}");
        }
    }

    #[tokio::test]
    async fn revision_4_is_used_only_when_both_sides_announce_it() {
        assert_eq!(REV, 4);
        for (client_rev, server_rev, want) in [(4, 4, 4), (4, 3, 3), (3, 4, 3), (5, 4, 4), (4, 5, 4), (0, 4, 0)] {
            let (a, b) = tokio::io::duplex(1 << 16);
            let psk = [4u8; 32];
            let server = async move {
                let mut b = b;
                let h = read_hello(&mut b).await?;
                Session::server_rev(b, &h, "pc", &psk, server_rev).await.map(|s| s.rev())
            };
            let client = async move { Session::client_rev(a, "phone", &psk, false, client_rev).await.map(|s| s.rev()) };
            let (s, c) = tokio::join!(server, client);
            assert_eq!((s.unwrap(), c.unwrap()), (want, want), "{client_rev}/{server_rev}");
        }
    }

    /// The `Msg` enum of a revision 1 build, as it was.
    #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
    #[serde(tag = "t", rename_all = "camelCase")]
    enum Rev1Msg {
        Pair { device: String, name: String },
        Paired { device: String, name: String },
        Cursors { cursors: Cursors },
        Events { events: Vec<PeerEvent> },
        Done {
            #[serde(default)]
            cursors: Option<Cursors>,
        },
        Recent { snapshot: Snapshot },
        Ack,
        Unpair,
    }

    fn rev1_frames() -> Vec<(Rev1Msg, Msg)> {
        let cursors: Cursors = [("pc".to_owned(), 5), ("phone".to_owned(), 9)].into_iter().collect();
        let event = PeerEvent { device: "pc".into(), seq: 5, started_at: 1_000, listened_ms: 60_000, track: peer_track("a") };
        let snapshot = Snapshot { cleared_at: 3, records: Vec::new() };
        vec![
            (Rev1Msg::Pair { device: "d".into(), name: "Phone".into() }, Msg::Pair { device: "d".into(), name: "Phone".into() }),
            (Rev1Msg::Paired { device: "d".into(), name: "PC".into() }, Msg::Paired { device: "d".into(), name: "PC".into() }),
            (Rev1Msg::Cursors { cursors: cursors.clone() }, Msg::Cursors { cursors: cursors.clone() }),
            (Rev1Msg::Events { events: vec![event.clone()] }, Msg::Events { events: vec![event] }),
            (Rev1Msg::Done { cursors: Some(cursors.clone()) }, Msg::Done { cursors: Some(cursors) }),
            (Rev1Msg::Done { cursors: None }, Msg::Done { cursors: None }),
            (Rev1Msg::Recent { snapshot: snapshot.clone() }, Msg::Recent { snapshot }),
            (Rev1Msg::Ack, Msg::Ack),
            (Rev1Msg::Unpair, Msg::Unpair),
        ]
    }

    #[test]
    fn a_revision_1_build_and_this_one_read_each_others_old_frames() {
        for (old, new) in rev1_frames() {
            // What this build sends in a rev-1 session is parsed by a rev-1 build, and back.
            let from_new = serde_json::to_string(&new).unwrap();
            assert_eq!(serde_json::from_str::<Rev1Msg>(&from_new).unwrap(), old, "{from_new}");
            let from_old = serde_json::to_string(&old).unwrap();
            assert_eq!(serde_json::from_str::<Msg>(&from_old).unwrap(), new, "{from_old}");
            assert_eq!(from_new, from_old, "byte for byte the same frame");
        }
    }

    #[test]
    fn a_revision_1_build_cannot_read_the_new_frames_so_they_are_gated_by_the_revision() {
        // Documents why every new message waits for `rev() >= 2`.
        for m in new_messages() {
            let json = serde_json::to_string(&m).unwrap();
            assert!(serde_json::from_str::<Rev1Msg>(&json).is_err(), "{json}");
        }
    }

    // ---------- split sessions ----------

    /// A connected client and server session over an in-memory pipe.
    async fn pair_of_sessions() -> (Session<tokio::io::DuplexStream>, Session<tokio::io::DuplexStream>) {
        let (a, b) = tokio::io::duplex(1 << 20);
        let psk = [3u8; 32];
        let server = async move {
            let mut b = b;
            let h = read_hello(&mut b).await?;
            Session::server(b, &h, "pc", &psk).await
        };
        let client = Session::client(a, "phone", &psk, false);
        let (s, c) = tokio::join!(server, client);
        (c.unwrap(), s.unwrap())
    }

    #[tokio::test]
    async fn split_halves_talk_both_ways_at_once() {
        let (client, server) = pair_of_sessions().await;
        assert_eq!((client.rev(), client.peer_device.as_str()), (REV, "pc"));
        let (mut ctx, mut crx) = client.split();
        let (mut stx, mut srx) = server.split();
        assert_eq!((ctx.rev(), crx.rev(), stx.peer_device.as_str(), srx.peer_device.as_str()), (REV, REV, "phone", "phone"));
        let state = play_state();
        let n = 50;
        let client_side = async {
            let send = async {
                for i in 0..n {
                    ctx.send(&Msg::Ping { at: Some(i) }).await.unwrap();
                }
                ctx.send(&Msg::State { state: state.clone() }).await.unwrap();
            };
            let recv = async {
                for i in 0..n {
                    assert_eq!(crx.recv().await.unwrap(), Msg::Ping { at: Some(1000 + i) });
                }
                assert_eq!(crx.recv().await.unwrap(), Msg::Pong);
            };
            tokio::join!(send, recv);
        };
        let server_side = async {
            let send = async {
                for i in 0..n {
                    stx.send(&Msg::Ping { at: Some(1000 + i) }).await.unwrap();
                }
                stx.send(&Msg::Pong).await.unwrap();
            };
            let recv = async {
                for i in 0..n {
                    assert_eq!(srx.recv().await.unwrap(), Msg::Ping { at: Some(i) });
                }
                assert_eq!(srx.recv().await.unwrap(), Msg::State { state: state.clone() });
            };
            tokio::join!(send, recv);
        };
        tokio::join!(client_side, server_side);
    }

    #[tokio::test]
    async fn a_session_that_already_talked_splits_with_its_counters() {
        let (mut client, mut server) = pair_of_sessions().await;
        client.send(&Msg::Unpair).await.unwrap();
        assert_eq!(server.recv().await.unwrap(), Msg::Unpair);
        server.send(&Msg::Ack).await.unwrap();
        assert_eq!(client.recv().await.unwrap(), Msg::Ack);
        let (mut ctx, mut crx) = client.split();
        let (mut stx, mut srx) = server.split();
        ctx.send(&Msg::Pong).await.unwrap();
        assert_eq!(srx.recv().await.unwrap(), Msg::Pong);
        stx.send(&Msg::Pong).await.unwrap();
        assert_eq!(crx.recv().await.unwrap(), Msg::Pong);
    }

    #[tokio::test]
    async fn a_frame_replayed_on_a_split_half_is_a_bad_key() {
        let (a, b) = tokio::io::duplex(1 << 16);
        let psk = [8u8; 32];
        let server = async move {
            let mut b = b;
            let h = read_hello(&mut b).await?;
            Session::server(b, &h, "pc", &psk).await
        };
        let (c, s) = tokio::join!(Session::client(a, "phone", &psk, false), server);
        let (mut ctx, _crx) = c.unwrap().split();
        let (_stx, mut srx) = s.unwrap().split();
        ctx.send(&Msg::Pong).await.unwrap();
        assert_eq!(srx.recv().await.unwrap(), Msg::Pong);
        // The same sealed bytes again: counter 0, which the receiver has used.
        let replay = seal(&ctx.key, 0, &Msg::Pong).unwrap();
        let mut wire = (replay.len() as u32).to_be_bytes().to_vec();
        wire.extend_from_slice(&replay);
        ctx.stream.write_all(&wire).await.unwrap();
        assert!(matches!(srx.recv().await, Err(PeerError::BadKey)));
    }

    #[tokio::test]
    async fn a_split_half_with_the_wrong_key_is_a_bad_key() {
        let (mut client, server) = pair_of_sessions().await;
        let (_stx, mut srx) = server.split();
        client.send(&Msg::Pong).await.unwrap();
        srx.key = ChaCha20Poly1305::new(Key::from_slice(&[1u8; 32]));
        assert!(matches!(srx.recv().await, Err(PeerError::BadKey)));
    }

    #[tokio::test]
    async fn a_split_receiver_survives_being_cancelled_mid_frame() {
        let (mut client, server) = pair_of_sessions().await;
        let (_stx, mut srx) = server.split();
        // The client's frame, written in two pieces by hand.
        let frame = seal(&client.send, client.sent, &Msg::Ping { at: Some(1) }).unwrap();
        client.sent += 1;
        let mut wire = (frame.len() as u32).to_be_bytes().to_vec();
        wire.extend_from_slice(&frame);
        let (head, tail) = wire.split_at(7);
        client.stream.write_all(head).await.unwrap();
        let cancelled = tokio::time::timeout(std::time::Duration::from_millis(50), srx.recv()).await;
        assert!(cancelled.is_err(), "nothing whole yet: the future was dropped");
        client.stream.write_all(tail).await.unwrap();
        client.send(&Msg::Pong).await.unwrap();
        assert_eq!(srx.recv().await.unwrap(), Msg::Ping { at: Some(1) });
        assert_eq!(srx.recv().await.unwrap(), Msg::Pong);
    }

    #[tokio::test]
    async fn a_split_receiver_reports_a_closed_peer_and_a_cut_frame_as_closed() {
        let (client, server) = pair_of_sessions().await;
        let (_stx, mut srx) = server.split();
        drop(client);
        assert!(matches!(srx.recv().await, Err(PeerError::Closed)));

        let (mut client, server) = pair_of_sessions().await;
        let (_stx, mut srx) = server.split();
        client.stream.write_all(&[0, 0, 0, 40, 1, 2, 3]).await.unwrap();
        drop(client);
        assert!(matches!(srx.recv().await, Err(PeerError::Closed)), "a frame cut off by the close");
    }

    #[tokio::test]
    async fn a_split_receiver_refuses_a_frame_over_the_limit() {
        let (mut client, server) = pair_of_sessions().await;
        let (_stx, mut srx) = server.split();
        client.stream.write_all(&((MAX_FRAME as u32) + 1).to_be_bytes()).await.unwrap();
        assert!(matches!(srx.recv().await, Err(PeerError::Protocol(_))));
    }
}
