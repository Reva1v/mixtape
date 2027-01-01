//! The connection of a room: an iroh endpoint for the host and for a guest, one framed two-way
//! stream per member, and what is known about the path (direct or through a relay, round trip).
//!
//! Spike of spec 019. Addresses of the members never leave this crate: callers get
//! [`PathKind`] only.

use std::fmt;
use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use iroh::endpoint::{Connection, RecvStream, SendStream, presets};
use iroh::{Endpoint, EndpointAddr, PublicKey, RelayMode, RelayUrl, SecretKey, TransportAddr};

/// The protocol of Mixtape's rooms.
pub const MIXTAPE_ALPN: &[u8] = b"mixtape/room/0";
/// The largest frame either side accepts (design.md, section 5).
pub const MAX_FRAME: usize = 64 * 1024;
/// What one connection may have on the way to us: a few of the largest frames.
const WINDOW: u32 = 4 * MAX_FRAME as u32;
/// A stranger has this long to finish the handshake and to open his stream.
const HANDSHAKE: Duration = Duration::from_secs(10);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LinkError {
    /// The endpoint could not start.
    Start(String),
    /// No relay answered: no network, or the relays are blocked.
    NoRelay,
    /// The host's key or relay address cannot be used.
    BadAddress,
    /// The other side was not reached in time.
    Unreachable(String),
    /// The connection is over.
    Closed(String),
    /// The other side announced a frame over [`MAX_FRAME`], or we were asked to send one.
    TooLarge(usize),
}

impl fmt::Display for LinkError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Start(e) => write!(f, "endpoint did not start: {e}"),
            Self::NoRelay => write!(f, "no relay answered"),
            Self::BadAddress => write!(f, "bad key or relay address"),
            Self::Unreachable(e) => write!(f, "not reached: {e}"),
            Self::Closed(e) => write!(f, "closed: {e}"),
            Self::TooLarge(n) => write!(f, "frame of {n} bytes"),
        }
    }
}

impl std::error::Error for LinkError {}

type Result<T> = std::result::Result<T, LinkError>;

#[derive(Debug, Clone, Default)]
pub struct Options {
    /// Another relay than n0's.
    pub relay: Option<String>,
    /// Never use a direct path (hides the members' addresses from each other).
    pub relay_only: bool,
    /// Ask the router to open a port. Needs the `portmapper` feature.
    pub portmap: bool,
    /// Tests: one machine, this address, no relay and no lookup service.
    pub local: Option<SocketAddr>,
    /// Who this endpoint is to the others; a new stranger each time without it.
    pub identity: Option<Identity>,
    /// The protocol's name; the rooms of two apps never meet. `None`: [`MIXTAPE_ALPN`].
    pub alpn: Option<Vec<u8>>,
}

impl Options {
    fn protocol(&self) -> Vec<u8> {
        self.alpn.clone().unwrap_or_else(|| MIXTAPE_ALPN.to_vec())
    }
}

/// The secret key of an endpoint. Never shown by `Debug`.
#[derive(Clone)]
pub struct Identity(pub [u8; 32]);

impl fmt::Debug for Identity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Identity(..)")
    }
}

async fn bind(o: &Options) -> Result<Endpoint> {
    let start = |e: String| LinkError::Start(e);
    let mut b = if o.local.is_some() {
        Endpoint::builder(presets::Minimal).relay_mode(RelayMode::Disabled)
    } else {
        Endpoint::builder(presets::N0)
    };
    // The key is new for every room; a guest who comes again to the same room has the same one.
    let key = o.identity.as_ref().map_or_else(SecretKey::generate, |i| SecretKey::from_bytes(&i.0));
    b = b
        .secret_key(key)
        .alpns(vec![o.protocol()])
        // One stream of small messages: nobody makes this side hold more.
        .transport_config(
            iroh::endpoint::QuicTransportConfig::builder()
                .max_concurrent_bidi_streams(1u8.into())
                .max_concurrent_uni_streams(0u8.into())
                .stream_receive_window(WINDOW.into())
                .receive_window(WINDOW.into())
                .build(),
        );
    if let Some(relay) = &o.relay {
        let url: RelayUrl = relay.parse().map_err(|_| LinkError::BadAddress)?;
        b = b.relay_mode(RelayMode::custom([url]));
    }
    if o.relay_only {
        b = b.clear_ip_transports();
    }
    if let Some(addr) = o.local {
        b = b
            .clear_ip_transports()
            .bind_addr(addr)
            .map_err(|e| start(e.to_string()))?;
    }
    #[cfg(feature = "portmapper")]
    if !o.portmap {
        b = b.portmapper_config(iroh::endpoint::PortmapperConfig::Disabled);
    }
    b.bind().await.map_err(|e| start(e.to_string()))
}

/// The host's side: exists only while the room is open.
pub struct Host {
    ep: Endpoint,
    changes: Arc<AtomicUsize>,
}

impl Host {
    pub async fn open(o: &Options) -> Result<Self> {
        let ep = bind(o).await?;
        if o.local.is_none()
            && tokio::time::timeout(Duration::from_secs(20), ep.online())
                .await
                .is_err()
        {
            ep.close().await;
            return Err(LinkError::NoRelay);
        }
        Ok(Self { ep, changes: Arc::default() })
    }

    pub fn key(&self) -> [u8; 32] {
        *self.ep.id().as_bytes()
    }

    pub fn relay(&self) -> Option<String> {
        self.ep.addr().relay_urls().next().map(|r| r.to_string())
    }

    /// The next guest that finished the handshake and opened his stream, `None` when the room is
    /// closed. One bad connection never ends the loop.
    pub async fn accept(&self) -> Option<Link> {
        loop {
            if let Some(link) = self.knock().await?.finish().await {
                return Some(link);
            }
        }
    }

    /// Somebody at the door; `None` when the room is closed. For letting in several at once.
    pub async fn knock(&self) -> Option<Knock> {
        self.ep.accept().await.map(Knock)
    }

    pub async fn network_change(&self) {
        self.ep.network_change().await;
        self.changes.fetch_add(1, Ordering::SeqCst);
    }

    /// Tests: how often [`network_change`](Self::network_change) ran.
    #[doc(hidden)]
    pub fn network_changes(&self) -> Arc<AtomicUsize> {
        self.changes.clone()
    }

    pub async fn close(self) {
        self.ep.close().await;
    }

    /// Where a room opened with [`Options::local`] listens.
    pub fn local_addr(&self) -> Option<SocketAddr> {
        self.ep.addr().ip_addrs().next().copied()
    }
}

/// A connection that has yet to finish the handshake and open its stream.
pub struct Knock(iroh::endpoint::Incoming);

impl Knock {
    /// `None` when it failed or took too long.
    pub async fn finish(self) -> Option<Link> {
        let link = tokio::time::timeout(HANDSHAKE, async {
            let conn = self.0.accept().ok()?.await.ok()?;
            let (send, recv) = conn.accept_bi().await.ok()?;
            Some(Link { conn, send, recv })
        })
        .await
        .ok()
        .flatten();
        if link.is_none() {
            tracing::debug!("a guest did not finish the handshake");
        }
        link
    }
}

/// The guest's side.
pub struct Guest {
    ep: Endpoint,
    alpn: Vec<u8>,
    changes: Arc<AtomicUsize>,
}

impl Guest {
    pub async fn open(o: &Options) -> Result<Self> {
        Ok(Self { ep: bind(o).await?, alpn: o.protocol(), changes: Arc::default() })
    }

    /// `hello` goes with the stream: the host learns of the stream from its first bytes.
    pub async fn connect(
        &self,
        key: &[u8; 32],
        relay: Option<&str>,
        hello: &[u8],
        limit: Duration,
    ) -> Result<Link> {
        let id = PublicKey::from_bytes(key).map_err(|_| LinkError::BadAddress)?;
        let mut addr = EndpointAddr::new(id);
        if let Some(r) = relay {
            addr = addr.with_relay_url(r.parse().map_err(|_| LinkError::BadAddress)?);
        }
        self.connect_to(addr, hello, limit).await
    }

    /// Tests on one machine: the host's address instead of a relay.
    pub async fn connect_local(
        &self,
        key: &[u8; 32],
        at: SocketAddr,
        hello: &[u8],
        limit: Duration,
    ) -> Result<Link> {
        let id = PublicKey::from_bytes(key).map_err(|_| LinkError::BadAddress)?;
        self.connect_to(EndpointAddr::new(id).with_ip_addr(at), hello, limit).await
    }

    async fn connect_to(&self, addr: EndpointAddr, hello: &[u8], limit: Duration) -> Result<Link> {
        tokio::time::timeout(limit, async {
            let conn = self
                .ep
                .connect(addr, &self.alpn)
                .await
                .map_err(|e| LinkError::Unreachable(e.to_string()))?;
            let (send, recv) = conn
                .open_bi()
                .await
                .map_err(|e| LinkError::Closed(e.to_string()))?;
            let mut link = Link { conn, send, recv };
            link.send(hello).await?;
            Ok(link)
        })
        .await
        .map_err(|_| LinkError::Unreachable("timeout".into()))?
    }

    pub async fn network_change(&self) {
        self.ep.network_change().await;
        self.changes.fetch_add(1, Ordering::SeqCst);
    }

    /// Tests: how often [`network_change`](Self::network_change) ran.
    #[doc(hidden)]
    pub fn network_changes(&self) -> Arc<AtomicUsize> {
        self.changes.clone()
    }

    pub async fn close(self) {
        self.ep.close().await;
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PathKind {
    Direct,
    Relay,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PathState {
    pub kind: PathKind,
    pub rtt: Duration,
}

/// One member's connection.
pub struct Link {
    conn: Connection,
    send: SendStream,
    recv: RecvStream,
}

impl Link {
    pub async fn send(&mut self, frame: &[u8]) -> Result<()> {
        write_frame(&mut self.send, frame).await
    }

    /// The length is checked before memory is taken. Not cancel-safe: a dropped call may lose
    /// half a frame, so give up on the link after a timeout.
    pub async fn recv(&mut self) -> Result<Vec<u8>> {
        read_frame(&self.conn, &mut self.recv).await
    }

    /// The path in use now; `None` while nothing is selected.
    pub fn path(&self) -> Option<PathState> {
        path_of(&self.conn)
    }
    pub fn close(self) {
        self.conn.close(0u8.into(), b"bye");
    }

    /// The other side's key, proved by the handshake.
    pub fn peer(&self) -> [u8; 32] {
        *self.conn.remote_id().as_bytes()
    }

    /// For a reader and a writer that work at the same time.
    pub fn split(self) -> (Sender, Receiver) {
        (
            Sender { conn: self.conn.clone(), send: self.send },
            Receiver { conn: self.conn, recv: self.recv },
        )
    }

    /// Waits until the other side has closed.
    pub async fn closed(&self) {
        self.conn.closed().await;
    }
}

/// The writing half of a [`Link`].
pub struct Sender {
    conn: Connection,
    send: SendStream,
}

impl Sender {
    pub async fn send(&mut self, frame: &[u8]) -> Result<()> {
        write_frame(&mut self.send, frame).await
    }

    pub fn path(&self) -> Option<PathState> {
        path_of(&self.conn)
    }

    /// Ends the connection once the other side has read what was sent, or after `limit`.
    pub async fn finish(mut self, limit: Duration) {
        if self.send.finish().is_ok() {
            let _ = tokio::time::timeout(limit, self.send.stopped()).await;
        }
        self.conn.close(0u8.into(), b"bye");
    }
}

/// The reading half of a [`Link`].
pub struct Receiver {
    conn: Connection,
    recv: RecvStream,
}

impl Receiver {
    /// As [`Link::recv`].
    pub async fn recv(&mut self) -> Result<Vec<u8>> {
        read_frame(&self.conn, &mut self.recv).await
    }
}

async fn write_frame(to: &mut SendStream, frame: &[u8]) -> Result<()> {
    let len = u32::try_from(frame.len())
        .ok()
        .filter(|_| frame.len() <= MAX_FRAME)
        .ok_or(LinkError::TooLarge(frame.len()))?;
    let mut buf = Vec::with_capacity(4 + frame.len());
    buf.extend_from_slice(&len.to_be_bytes());
    buf.extend_from_slice(frame);
    to.write_all(&buf)
        .await
        .map_err(|e| LinkError::Closed(e.to_string()))
}

async fn read_frame(conn: &Connection, from: &mut RecvStream) -> Result<Vec<u8>> {
    let closed = |e: iroh::endpoint::ReadExactError| LinkError::Closed(e.to_string());
    let mut len = [0; 4];
    from.read_exact(&mut len).await.map_err(closed)?;
    let len = u32::from_be_bytes(len) as usize;
    if len > MAX_FRAME {
        conn.close(1u8.into(), b"frame");
        return Err(LinkError::TooLarge(len));
    }
    let mut buf = vec![0; len];
    from.read_exact(&mut buf).await.map_err(closed)?;
    Ok(buf)
}

fn path_of(conn: &Connection) -> Option<PathState> {
    let paths = conn.paths();
    let p = paths.iter().find(|p| p.is_selected())?;
    Some(PathState {
        kind: match p.remote_addr() {
            TransportAddr::Relay(_) => PathKind::Relay,
            _ => PathKind::Direct,
        },
        rtt: p.rtt(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIMIT: Duration = Duration::from_secs(10);

    fn local() -> Options {
        Options {
            local: Some(([127, 0, 0, 1], 0).into()),
            ..Default::default()
        }
    }

    fn hidden() -> Options {
        Options { relay_only: true, ..Default::default() }
    }

    /// No socket for a direct path and no address to tell: nothing another member could learn.
    #[tokio::test]
    async fn a_hidden_endpoint_has_no_address_of_its_own() {
        let relay = Some("https://relay.invalid".to_owned());
        let ep = bind(&Options { relay: relay.clone(), ..hidden() }).await.unwrap();
        assert_eq!(ep.bound_sockets(), []);
        assert_eq!(ep.addr().ip_addrs().count(), 0);
        ep.close().await;
        let ep = bind(&Options { relay, ..Default::default() }).await.unwrap();
        assert!(!ep.bound_sockets().is_empty(), "a direct one has");
        ep.close().await;
    }

    fn addresses(conn: &Connection) -> Vec<TransportAddr> {
        conn.paths().iter().map(|p| p.remote_addr().clone()).collect()
    }

    /// Over n0's relays: `cargo test -p mixtape-room-link -- --ignored --nocapture`.
    #[tokio::test]
    #[ignore = "needs the internet"]
    async fn members_of_a_hidden_room_never_see_an_address() {
        // The second guest allows direct paths: the host's side alone must hide the host.
        for guest in [hidden(), Options::default()] {
            let host = Host::open(&hidden()).await.unwrap();
            let relay = host.relay().unwrap();
            let guest = Guest::open(&guest).await.unwrap();
            let key = host.key();
            let (h, g) = tokio::join!(
                host.accept(),
                guest.connect(&key, Some(&relay), b"hello", Duration::from_secs(20))
            );
            let (mut h, mut g) = (h.unwrap(), g.unwrap());
            assert_eq!(h.recv().await.unwrap(), b"hello");
            let mut trips = Vec::new();
            // Long enough for iroh to look for a direct path, were there one.
            for _ in 0..40 {
                let at = std::time::Instant::now();
                g.send(b"ping").await.unwrap();
                h.recv().await.unwrap();
                h.send(b"pong").await.unwrap();
                g.recv().await.unwrap();
                trips.push(at.elapsed());
                for conn in [&h.conn, &g.conn] {
                    let seen = addresses(conn);
                    assert!(seen.iter().all(|a| matches!(a, TransportAddr::Relay(_))), "{seen:?}");
                }
                tokio::time::sleep(Duration::from_millis(250)).await;
            }
            trips.sort();
            println!("round trip: median {:?}, worst {:?}", trips[20], trips[39]);
            guest.close().await;
            host.close().await;
        }
    }

    #[tokio::test]
    async fn an_identity_is_kept_over_endpoints_and_is_not_printed() {
        let (host, _guest, addr) = pair().await;
        let mine = Options { identity: Some(Identity([7; 32])), ..local() };
        assert!(format!("{mine:?}").contains("Identity(..)"));
        let mut keys = Vec::new();
        for o in [&mine, &mine, &local(), &local()] {
            let guest = Guest::open(o).await.unwrap();
            let (h, g) = tokio::join!(host.accept(), guest.connect_to(addr.clone(), b"x", LIMIT));
            keys.push(h.unwrap().peer());
            g.unwrap().close();
            guest.close().await;
        }
        assert_eq!(keys[0], keys[1]);
        assert!(keys[1] != keys[2] && keys[2] != keys[3], "strangers without one");
    }

    /// A phone whose app was killed and started again: nobody said goodbye.
    /// `cargo test -p mixtape-room-link same_identity -- --ignored --nocapture`.
    #[tokio::test]
    #[ignore = "needs the internet"]
    async fn the_same_identity_comes_again_through_the_relay_though_its_old_link_looks_alive() {
        let host = Arc::new(Host::open(&hidden()).await.unwrap());
        let (key, relay) = (host.key(), host.relay());
        let (told, mut peers) = tokio::sync::mpsc::unbounded_channel();
        let door = host.clone();
        tokio::spawn(async move {
            while let Some(k) = door.knock().await {
                let told = told.clone();
                tokio::spawn(async move {
                    let Some(mut link) = k.finish().await else { return };
                    told.send(link.peer()).unwrap();
                    while let Ok(b) = link.recv().await {
                        if link.send(&b).await.is_err() {
                            break;
                        }
                    }
                });
            }
        });
        let mine = Options { identity: Some(Identity([9; 32])), ..hidden() };
        let mut alive = Vec::new();
        for round in 0..6 {
            let at = std::time::Instant::now();
            let guest = Guest::open(&mine).await.unwrap();
            let mut link = guest.connect(&key, relay.as_deref(), b"hello", LIMIT).await.unwrap();
            assert_eq!(link.recv().await.unwrap(), b"hello");
            println!("round {round}: {:?}", at.elapsed());
            // Every other one is still there when the next comes, the rest vanish.
            if round % 2 == 0 { alive.push((guest, link)) } else { std::mem::forget(link) }
        }
        let first = peers.recv().await.unwrap();
        for _ in 1..6 {
            assert_eq!(peers.recv().await.unwrap(), first);
        }
    }

    async fn pair() -> (Host, Guest, EndpointAddr) {
        let host = Host::open(&local()).await.unwrap();
        let guest = Guest::open(&local()).await.unwrap();
        let addr = EndpointAddr::new(PublicKey::from_bytes(&host.key()).unwrap())
            .with_ip_addr(host.local_addr().unwrap());
        (host, guest, addr)
    }

    #[tokio::test]
    async fn frames_go_both_ways_and_keep_their_borders() {
        let (host, guest, addr) = pair().await;
        let (h, g) = tokio::join!(host.accept(), guest.connect_to(addr, b"hello", LIMIT));
        let (mut h, mut g) = (h.unwrap(), g.unwrap());
        assert_eq!(h.recv().await.unwrap(), b"hello");
        g.send(b"").await.unwrap();
        g.send(&vec![7; MAX_FRAME]).await.unwrap();
        g.send(b"last").await.unwrap();
        assert_eq!(h.recv().await.unwrap(), b"");
        assert_eq!(h.recv().await.unwrap(), vec![7; MAX_FRAME]);
        assert_eq!(h.recv().await.unwrap(), b"last");
        h.send(b"back").await.unwrap();
        assert_eq!(g.recv().await.unwrap(), b"back");
        assert_eq!(g.path().unwrap().kind, PathKind::Direct);
    }

    #[tokio::test]
    async fn a_large_frame_is_refused_on_both_sides() {
        let (host, guest, addr) = pair().await;
        let (h, g) = tokio::join!(host.accept(), guest.connect_to(addr, b"x", LIMIT));
        let (mut h, mut g) = (h.unwrap(), g.unwrap());
        h.recv().await.unwrap();
        assert_eq!(
            g.send(&vec![0; MAX_FRAME + 1]).await,
            Err(LinkError::TooLarge(MAX_FRAME + 1))
        );
        // A dishonest guest writes the length by himself.
        g.send
            .write_all(&(MAX_FRAME as u32 + 1).to_be_bytes())
            .await
            .unwrap();
        assert_eq!(h.recv().await, Err(LinkError::TooLarge(MAX_FRAME + 1)));
        assert!(matches!(g.recv().await, Err(LinkError::Closed(_))));
    }

    #[tokio::test]
    async fn a_closed_link_ends_the_other_side_and_the_host_takes_the_next_guest() {
        let (host, guest, addr) = pair().await;
        let (h, g) = tokio::join!(host.accept(), guest.connect_to(addr.clone(), b"1", LIMIT));
        let mut h = h.unwrap();
        h.recv().await.unwrap();
        g.unwrap().close();
        assert!(matches!(h.recv().await, Err(LinkError::Closed(_))));
        let (h, g) = tokio::join!(host.accept(), guest.connect_to(addr, b"2", LIMIT));
        assert_eq!(h.unwrap().recv().await.unwrap(), b"2");
        g.unwrap();
    }

    #[tokio::test]
    async fn another_key_at_the_hosts_address_is_not_the_host() {
        let (_host, guest, addr) = pair().await;
        let wrong = EndpointAddr::new(SecretKey::generate().public())
            .with_ip_addr(*addr.ip_addrs().next().unwrap());
        let r = guest.connect_to(wrong, b"x", Duration::from_secs(3)).await;
        assert!(matches!(r, Err(LinkError::Unreachable(_))));
    }

    #[tokio::test]
    async fn the_rooms_of_two_apps_never_meet() {
        let other = || Options { alpn: Some(b"other/room/0".to_vec()), ..local() };
        for (host, guest, meet) in [(other(), other(), true), (other(), local(), false), (local(), other(), false)] {
            let host = Host::open(&host).await.unwrap();
            let guest = Guest::open(&guest).await.unwrap();
            let addr = EndpointAddr::new(PublicKey::from_bytes(&host.key()).unwrap())
                .with_ip_addr(host.local_addr().unwrap());
            let (_, g) = tokio::join!(
                tokio::time::timeout(Duration::from_secs(2), host.accept()),
                guest.connect_to(addr, b"hello", Duration::from_secs(2))
            );
            assert_eq!(g.is_ok(), meet);
            guest.close().await;
        }
    }

    #[tokio::test]
    async fn bad_addresses_are_errors() {
        let guest = Guest::open(&local()).await.unwrap();
        let r = guest.connect(&[1; 32], Some("not a url"), b"", LIMIT).await;
        assert_eq!(r.err(), Some(LinkError::BadAddress));
        let o = Options {
            relay: Some("::".into()),
            ..Default::default()
        };
        assert_eq!(Host::open(&o).await.err(), Some(LinkError::BadAddress));
    }

    #[tokio::test]
    async fn halves_work_at_once_and_the_last_words_arrive() {
        let (host, guest, addr) = pair().await;
        let (h, g) = tokio::join!(host.accept(), guest.connect_to(addr, b"hi", LIMIT));
        let (h, g) = (h.unwrap(), g.unwrap());
        assert_ne!(h.peer(), host.key());
        assert_eq!(g.peer(), host.key());
        let ((mut htx, mut hrx), (gtx, mut grx)) = (h.split(), g.split());
        assert_eq!(hrx.recv().await.unwrap(), b"hi");
        assert_eq!(gtx.path().unwrap().kind, PathKind::Direct);
        // More than fits on the way: the writer waits for the reader.
        let end = tokio::spawn(async move {
            for _ in 0..50 {
                htx.send(&vec![3; 40_000]).await.unwrap();
            }
            htx.send(b"bye").await.unwrap();
            htx.finish(LIMIT).await;
        });
        for _ in 0..50 {
            assert_eq!(grx.recv().await.unwrap().len(), 40_000);
        }
        assert_eq!(grx.recv().await.unwrap(), b"bye");
        assert!(matches!(grx.recv().await, Err(LinkError::Closed(_))));
        end.await.unwrap();
    }
}
