//! The two sides of a session: the PC [`serve`]s, the phone [`pair`]s, [`exchange`]s and
//! [`unpair`]s.
//!
//! An exchange: client → `Cursors`; server → `Events`… `Done {cursors}`; client → `Events`…
//! `Done`; server → `Ack`. Each received batch is merged in its own transaction, so a cut
//! connection keeps what arrived, and the next exchange starts from the new cursors.
//!
//! When both sides announce revision 1 ([`super::wire::REV`]) the recent searches go between
//! the client's `Done` and the `Ack`: client → `Recent {snapshot}`; the server merges it and
//! answers `Recent {snapshot}` with the merged list, which the client merges too. Against a
//! build without the revision that step is left out and the exchange is the one above.
//!
//! Revision 3 adds the discovery verdicts after `Recent` (specs/012-discovery-game, plan D6):
//! client → `Verdicts {rows, upto}`; the server merges them and answers `Verdicts` with its own
//! changes; the client merges those and closes with a row-less `Verdicts` echoing the server's
//! `upto`. Each side stores its cursor for the other only once the other has the rows: the client
//! when the answer arrives (the server merged before answering), the server when the closing
//! frame arrives (the client applied the answer). A cut anywhere in between leaves the cursor
//! behind, the next exchange resends, and the merge, being idempotent, makes that harmless.
//!
//! Revision 4 adds a third: `Fetch { track }` as the first frame ([`serve_with`] returns
//! [`Served::Fetch`]) asks for a track's audio file; `super::fetch` answers and receives it.
//!
//! Revision 2 adds a second kind of connection: the client opens it with `Watch` instead of
//! `Cursors` ([`watch`]), the server answers `Watching` ([`serve_with`] returns
//! [`Served::Live`]), and the session is then the caller's to run (`super::carry`). Both kinds
//! store the other side's announced revision (`peer_rev`) after the handshake.

use super::carry::PlayState;
use super::fetch::FetchRequest;
use super::wire::{Msg, REV, Refusal, Session, Stream, read_hello, refuse};
use super::{PairCode, PeerError, now_s};
use mixtape_library::Db;
use mixtape_library::discover_store::{self, PeerVerdict};
use mixtape_library::peer_store::{self, BATCH, Cursors, Pairing};
use mixtape_library::recent::{self, MAX_LIVE, MAX_TOMBSTONES};
use mixtape_library::repo::now_ms;
use mixtape_library::settings;

/// What an exchange moved.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Report {
    /// New plays stored here.
    pub received: usize,
    /// Plays sent to the other side.
    pub sent: usize,
    /// The other side's recent searches changed the list stored here (always `false`
    /// against a build without them).
    pub recent: bool,
    /// Verdicts from the other side that changed something here (always 0 against a build
    /// older than revision 3).
    pub verdicts: usize,
}

/// Most verdict rows in one frame; a longer backlog goes over in the next exchanges (the cursor
/// stops at the last row sent), so a frame stays far below `MAX_FRAME` (a row is ~200 bytes).
pub const MAX_VERDICTS: usize = 2_000;

/// The most records of a recent searches snapshot accepted: each side keeps at most
/// `MAX_LIVE + MAX_TOMBSTONES`, so more than a few times that is not a Mixtape.
const MAX_RECENT_RECORDS: usize = 5 * (MAX_LIVE + MAX_TOMBSTONES);

/// A live connection (revision 2): the session after `Watch` / `Watching`, left open for
/// the caller to run.
pub struct Live<S> {
    /// The encrypted session; [`Session::split`] it to talk both ways at once.
    pub session: Session<S>,
    /// The play state the other side sent with `Watch` / `Watching`, if it had one.
    pub peer_state: Option<PlayState>,
}

impl<S> std::fmt::Debug for Live<S> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Live").field("peer_state", &self.peer_state.is_some()).finish_non_exhaustive()
    }
}

/// How a served connection ended.
#[derive(Debug)]
pub enum Served<S> {
    /// A phone paired with the shown code; the code is spent.
    Paired(Pairing),
    Exchanged(Report),
    /// The phone unpaired; the pairing is removed here too.
    Unpaired,
    /// The phone opened a live connection (revision 2); it is the caller's to run, with no
    /// time limit of its own.
    Live(Box<Live<S>>),
    /// The phone asked for a track's file (revision 4); the paired device is known and the
    /// session open, the host answers it ([`FetchRequest::serve`]) under its own time limit.
    Fetch(Box<FetchRequest<S>>),
}

/// Answers one connection on the PC. `code` is the pairing code on screen, if any; a
/// pairing replaces the stored one. A live connection is answered with no play state; use
/// [`serve_with`] to give one.
pub async fn serve<S: Stream>(stream: S, db: &Db, code: Option<&PairCode>) -> Result<Served<S>, PeerError> {
    serve_with(stream, db, code, || None).await
}

/// [`serve`] where `state` gives this device's play state for the `Watching` answer when
/// the connection turns out to be a live one (it is called only then).
pub async fn serve_with<S, F>(stream: S, db: &Db, code: Option<&PairCode>, state: F) -> Result<Served<S>, PeerError>
where
    S: Stream,
    F: FnOnce() -> Option<PlayState> + Send,
{
    serve_rev(stream, db, code, REV, state).await
}

/// [`serve_with`] announcing revision `rev` (tests play a build without the revisions).
pub(super) async fn serve_rev<S, F>(mut stream: S, db: &Db, code: Option<&PairCode>, rev: u32, state: F) -> Result<Served<S>, PeerError>
where
    S: Stream,
    F: FnOnce() -> Option<PlayState> + Send,
{
    let hello = read_hello(&mut stream).await?;
    let (me, my_name) = blocking(db, |c| Ok((settings::device_id(c)?, settings::device_name(c)?))).await?;
    if hello.pair {
        let Some(code) = code else {
            refuse(&mut stream, Refusal::NoCode).await?;
            return Err(PeerError::Refused(Refusal::NoCode));
        };
        if code.is_expired(now_s()) {
            refuse(&mut stream, Refusal::Expired).await?;
            return Err(PeerError::Expired);
        }
        let mut s = Session::server_rev(stream, &hello, &me, &code.key, rev).await?;
        let Msg::Pair { device, name } = s.recv().await? else {
            return Err(PeerError::Protocol("expected Pair".into()));
        };
        if device != s.peer_device {
            return Err(PeerError::Protocol("Pair from another device than Hello".into()));
        }
        let pairing = Pairing {
            peer_device: device,
            peer_name: name,
            key: code.key,
            addresses: Vec::new(),
            last_address: None,
            paired_at: now_ms(),
            last_exchange: None,
        };
        let (p, peer_rev) = (pairing.clone(), s.peer_rev());
        db_write(db, move |t| save_new_pairing(t, &p, peer_rev)).await?;
        s.send(&Msg::Paired { device: me, name: my_name }).await?;
        return Ok(Served::Paired(pairing));
    }

    let pairing = blocking(db, peer_store::pairing).await?;
    let Some(pairing) = pairing.filter(|p| p.peer_device == hello.device) else {
        refuse(&mut stream, Refusal::UnknownDevice).await?;
        return Err(PeerError::NotPaired);
    };
    let mut s = Session::server_rev(stream, &hello, &me, &pairing.key, rev).await?;
    let theirs = match s.recv().await? {
        Msg::Cursors { cursors } => cursors,
        Msg::Unpair => {
            db_write(db, |t| peer_store::remove_pairing(t)).await?;
            s.send(&Msg::Ack).await?;
            return Ok(Served::Unpaired);
        }
        Msg::Watch { state: theirs } if s.rev() >= 2 => {
            note_peer_rev(db, s.peer_rev()).await?;
            s.send(&Msg::Watching { state: state() }).await?;
            return Ok(Served::Live(Box::new(Live { session: s, peer_state: theirs })));
        }
        Msg::Fetch { track } if s.rev() >= 4 => {
            note_peer_rev(db, s.peer_rev()).await?;
            return Ok(Served::Fetch(Box::new(FetchRequest { session: s, track, peer_name: pairing.peer_name })));
        }
        _ => return Err(PeerError::Protocol("expected Cursors".into())),
    };
    note_peer_rev(db, s.peer_rev()).await?;
    let mine = blocking(db, peer_store::cursors).await?;
    let sent = send_events(&mut s, db, theirs).await?;
    s.send(&Msg::Done { cursors: Some(mine) }).await?;
    let received = receive_events(&mut s, db).await?.0;
    let recent = if s.rev() >= 1 { serve_recent(&mut s, db).await? } else { false };
    let verdicts = if s.rev() >= 3 { serve_verdicts(&mut s, db).await? } else { 0 };
    s.send(&Msg::Ack).await?;
    db_write(db, |t| peer_store::note_exchange(t, None, now_ms())).await?;
    Ok(Served::Exchanged(Report { received, sent, recent, verdicts }))
}

/// Server side of the recent searches step: merges the client's list, answers with the
/// merged one. Returns whether the list here changed.
async fn serve_recent<S: Stream>(s: &mut Session<S>, db: &Db) -> Result<bool, PeerError> {
    let Msg::Recent { snapshot } = s.recv().await? else {
        return Err(PeerError::Protocol("expected Recent".into()));
    };
    let changed = merge_recent(db, snapshot).await?;
    let mine = blocking(db, recent::snapshot).await?;
    s.send(&Msg::Recent { snapshot: mine }).await?;
    Ok(changed)
}

/// Server side of the verdicts step (revision 3); returns how many of the client's changed
/// anything here.
async fn serve_verdicts<S: Stream>(s: &mut Session<S>, db: &Db) -> Result<usize, PeerError> {
    let Msg::Verdicts { rows, .. } = s.recv().await? else {
        return Err(PeerError::Protocol("expected Verdicts".into()));
    };
    // Our delta is read before the client's rows go in: they get new change numbers here, and
    // answering after the merge would send each one straight back (harmless, but a waste).
    let (mine, upto) = verdicts_delta(db, &s.peer_device).await?;
    let merged = merge_verdicts(db, rows).await?;
    s.send(&Msg::Verdicts { rows: mine, upto }).await?;
    // The closing frame says the client applied the answer; only then does our cursor move.
    match s.recv().await? {
        Msg::Verdicts { rows, upto: echoed } if rows.is_empty() && echoed == upto => {}
        _ => return Err(PeerError::Protocol("expected the closing Verdicts".into())),
    }
    store_verdicts_cursor(db, &s.peer_device, upto).await?;
    Ok(merged)
}

/// Client side of the verdicts step (revision 3); returns how many of the server's changed
/// anything here.
async fn exchange_verdicts<S: Stream>(s: &mut Session<S>, db: &Db) -> Result<usize, PeerError> {
    let (mine, upto) = verdicts_delta(db, &s.peer_device).await?;
    s.send(&Msg::Verdicts { rows: mine, upto }).await?;
    let Msg::Verdicts { rows, upto: theirs } = s.recv().await? else {
        return Err(PeerError::Protocol("expected Verdicts".into()));
    };
    let merged = merge_verdicts(db, rows).await?;
    // The server merged our rows before it answered, and its rows are applied: move on.
    store_verdicts_cursor(db, &s.peer_device, upto).await?;
    s.send(&Msg::Verdicts { rows: Vec::new(), upto: theirs }).await?;
    Ok(merged)
}

/// The verdicts `peer` has not got yet (at most [`MAX_VERDICTS`]) and the cursor they lead to.
async fn verdicts_delta(db: &Db, peer: &str) -> Result<(Vec<PeerVerdict>, i64), PeerError> {
    let peer = peer.to_owned();
    blocking(db, move |c| {
        let from = discover_store::peer_cursor(c, &peer)?;
        discover_store::changed_since(c, from, MAX_VERDICTS)
    })
    .await
}

async fn store_verdicts_cursor(db: &Db, peer: &str, upto: i64) -> Result<(), PeerError> {
    let peer = peer.to_owned();
    db_write(db, move |t| discover_store::set_peer_cursor(t, &peer, upto)).await
}

/// Merges a peer's verdicts in one transaction; how many changed anything here.
async fn merge_verdicts(db: &Db, rows: Vec<PeerVerdict>) -> Result<usize, PeerError> {
    if rows.len() > MAX_VERDICTS {
        return Err(PeerError::Protocol("too many verdicts".into()));
    }
    let title = crate::discover::finds_title();
    db_write(db, move |t| discover_store::merge(t, &rows, title)).await.map(|n| n as usize)
}

/// Merges a peer's recent searches into the stored list; whether the list changed.
async fn merge_recent(db: &Db, snapshot: recent::Snapshot) -> Result<bool, PeerError> {
    if snapshot.records.len() > MAX_RECENT_RECORDS {
        return Err(PeerError::Protocol("recent searches too large".into()));
    }
    db_write(db, move |t| recent::merge_remote(t, &snapshot, now_ms())).await
}

/// Pairs this device (the phone) with the PC whose `code` was scanned and stores the
/// pairing, replacing any earlier one. `stream` is connected to one of the code's addresses.
pub async fn pair<S: Stream>(stream: S, db: &Db, code: &PairCode) -> Result<Pairing, PeerError> {
    code.check(now_s())?;
    let (me, my_name) = blocking(db, |c| Ok((settings::device_id(c)?, settings::device_name(c)?))).await?;
    let mut s = Session::client(stream, &me, &code.key, true).await?;
    s.send(&Msg::Pair { device: me, name: my_name }).await?;
    let Msg::Paired { device, name } = first_answer(&mut s).await? else {
        return Err(PeerError::Protocol("expected Paired".into()));
    };
    if device != s.peer_device {
        return Err(PeerError::Protocol("Paired from another device than Hello".into()));
    }
    let pairing = Pairing {
        peer_device: device,
        peer_name: if name.is_empty() { code.name.clone() } else { name },
        key: code.key,
        addresses: code.socket_addrs(),
        last_address: None,
        paired_at: now_ms(),
        last_exchange: None,
    };
    let (p, peer_rev) = (pairing.clone(), s.peer_rev());
    db_write(db, move |t| save_new_pairing(t, &p, peer_rev)).await?;
    Ok(pairing)
}

/// Stores a new pairing: nothing remembered of an earlier peer survives it.
fn save_new_pairing(t: &rusqlite::Transaction<'_>, p: &Pairing, peer_rev: u32) -> mixtape_library::Result<()> {
    peer_store::save_pairing(t, p)?;
    peer_store::clear_play_state(t)?;
    peer_store::set_peer_rev(t, peer_rev)
}

/// Remembers the revision the other side announced.
pub(super) async fn note_peer_rev(db: &Db, rev: u32) -> Result<(), PeerError> {
    db_write(db, move |t| peer_store::set_peer_rev(t, rev)).await
}

/// Opens a live connection to the paired PC (client side, revision 2): `Watch` with this
/// device's play state, answered by `Watching` with the PC's. `address` is the one `stream`
/// was dialled to, remembered as the last good one. [`PeerError::Outdated`] when the PC
/// announced no revision 2, before any revision 2 frame was sent.
pub async fn watch<S: Stream>(stream: S, db: &Db, address: Option<&str>, state: Option<PlayState>) -> Result<Live<S>, PeerError> {
    watch_rev(stream, db, address, state, REV).await
}

/// [`watch`] announcing revision `rev` (tests play a build without the revisions).
async fn watch_rev<S: Stream>(stream: S, db: &Db, address: Option<&str>, state: Option<PlayState>, rev: u32) -> Result<Live<S>, PeerError> {
    let (me, pairing) = blocking(db, |c| Ok((settings::device_id(c)?, peer_store::pairing(c)?))).await?;
    let pairing = pairing.ok_or(PeerError::NotPaired)?;
    let mut s = Session::client_rev(stream, &me, &pairing.key, false, rev).await?;
    if s.peer_device != pairing.peer_device {
        return Err(PeerError::Protocol("another PC answered".into()));
    }
    note_peer_rev(db, s.peer_rev()).await?;
    if s.rev() < 2 {
        return Err(PeerError::Outdated);
    }
    s.send(&Msg::Watch { state }).await?;
    let Msg::Watching { state: theirs } = first_answer(&mut s).await? else {
        return Err(PeerError::Protocol("expected Watching".into()));
    };
    if let Some(address) = address.map(str::to_owned) {
        db_write(db, move |t| peer_store::note_address(t, &address)).await?;
    }
    Ok(Live { session: s, peer_state: theirs })
}

/// Exchanges plays with the paired PC (client side). `address` is the one `stream` was
/// dialled to, remembered as the last good one.
pub async fn exchange<S: Stream>(stream: S, db: &Db, address: Option<&str>) -> Result<Report, PeerError> {
    exchange_rev(stream, db, address, REV).await
}

/// [`exchange`] announcing revision `rev` (tests play a build without the revisions).
async fn exchange_rev<S: Stream>(stream: S, db: &Db, address: Option<&str>, rev: u32) -> Result<Report, PeerError> {
    let (me, pairing, mine) = blocking(db, |c| {
        Ok((settings::device_id(c)?, peer_store::pairing(c)?, peer_store::cursors(c)?))
    })
    .await?;
    let pairing = pairing.ok_or(PeerError::NotPaired)?;
    let mut s = Session::client_rev(stream, &me, &pairing.key, false, rev).await?;
    if s.peer_device != pairing.peer_device {
        return Err(PeerError::Protocol("another PC answered".into()));
    }
    note_peer_rev(db, s.peer_rev()).await?;
    s.send(&Msg::Cursors { cursors: mine }).await?;
    let (received, theirs) = match first_answer(&mut s).await? {
        Msg::Events { events } => {
            let n = merge(db, events).await?;
            let (more, theirs) = receive_events(&mut s, db).await?;
            (n + more, theirs)
        }
        Msg::Done { cursors } => (0, cursors),
        _ => return Err(PeerError::Protocol("expected Events".into())),
    };
    let theirs = theirs.ok_or_else(|| PeerError::Protocol("Done without cursors".into()))?;
    let sent = send_events(&mut s, db, theirs).await?;
    s.send(&Msg::Done { cursors: None }).await?;
    let mut recent = false;
    if s.rev() >= 1 {
        let mine = blocking(db, recent::snapshot).await?;
        s.send(&Msg::Recent { snapshot: mine }).await?;
        let Msg::Recent { snapshot } = s.recv().await? else {
            return Err(PeerError::Protocol("expected Recent".into()));
        };
        recent = merge_recent(db, snapshot).await?;
    }
    let verdicts = if s.rev() >= 3 { exchange_verdicts(&mut s, db).await? } else { 0 };
    if s.recv().await? != Msg::Ack {
        return Err(PeerError::Protocol("expected Ack".into()));
    }
    let address = address.map(str::to_owned);
    db_write(db, move |t| peer_store::note_exchange(t, address.as_deref(), now_ms())).await?;
    Ok(Report { received, sent, recent, verdicts })
}

/// Tells the paired PC to forget this device, then forgets the pairing here. When the PC
/// can't be reached the caller removes the pairing itself
/// ([`peer_store::remove_pairing`]); the PC then refuses the next connection.
pub async fn unpair<S: Stream>(stream: S, db: &Db) -> Result<(), PeerError> {
    let (me, pairing) = blocking(db, |c| Ok((settings::device_id(c)?, peer_store::pairing(c)?))).await?;
    let pairing = pairing.ok_or(PeerError::NotPaired)?;
    let mut s = Session::client(stream, &me, &pairing.key, false).await?;
    s.send(&Msg::Unpair).await?;
    if first_answer(&mut s).await? != Msg::Ack {
        return Err(PeerError::Protocol("expected Ack".into()));
    }
    db_write(db, |t| peer_store::remove_pairing(t)).await?;
    Ok(())
}

/// The server's first encrypted frame. It hangs up without one when our first frame didn't
/// open with its key: that is a key mismatch, not a network fault.
async fn first_answer<S: Stream>(s: &mut Session<S>) -> Result<Msg, PeerError> {
    match s.recv().await {
        Err(PeerError::Closed) => Err(PeerError::BadKey),
        r => r,
    }
}

/// Sends what `theirs` lacks in batches; returns how many.
async fn send_events<S: Stream>(s: &mut Session<S>, db: &Db, mut theirs: Cursors) -> Result<usize, PeerError> {
    let mut sent = 0;
    loop {
        let from = theirs.clone();
        let events = blocking(db, move |c| peer_store::events_after(c, &from, BATCH)).await?;
        if events.is_empty() {
            return Ok(sent);
        }
        peer_store::advance(&mut theirs, &events);
        sent += events.len();
        s.send(&Msg::Events { events }).await?;
    }
}

/// Merges `Events` until `Done`; returns the new plays and the cursors `Done` carried.
async fn receive_events<S: Stream>(s: &mut Session<S>, db: &Db) -> Result<(usize, Option<Cursors>), PeerError> {
    let mut n = 0;
    loop {
        match s.recv().await? {
            Msg::Events { events } => n += merge(db, events).await?,
            Msg::Done { cursors } => return Ok((n, cursors)),
            _ => return Err(PeerError::Protocol("expected Events or Done".into())),
        }
    }
}

async fn merge(db: &Db, events: Vec<mixtape_library::peer_store::PeerEvent>) -> Result<usize, PeerError> {
    if events.len() > BATCH {
        return Err(PeerError::Protocol("batch too large".into()));
    }
    db_write(db, move |t| peer_store::merge_events(t, &events)).await
}

/// Runs a read off the async threads.
pub(super) async fn blocking<R, F>(db: &Db, f: F) -> Result<R, PeerError>
where
    R: Send + 'static,
    F: FnOnce(&rusqlite::Connection) -> mixtape_library::Result<R> + Send + 'static,
{
    let db = db.clone();
    tokio::task::spawn_blocking(move || db.read(f))
        .await
        .map_err(|e| PeerError::Io(std::io::Error::other(e.to_string())))?
        .map_err(Into::into)
}

/// Runs a write transaction off the async threads.
pub(super) async fn db_write<R, F>(db: &Db, f: F) -> Result<R, PeerError>
where
    R: Send + 'static,
    F: FnOnce(&rusqlite::Transaction<'_>) -> mixtape_library::Result<R> + Send + 'static,
{
    let db = db.clone();
    tokio::task::spawn_blocking(move || db.write(f))
        .await
        .map_err(|e| PeerError::Io(std::io::Error::other(e.to_string())))?
        .map_err(Into::into)
}

#[cfg(test)]
mod tests {
    use super::*;
    use mixtape_core::{AlbumId, AlbumRef, ArtistId, ArtistRef, TrackId};
    use mixtape_library::repo::{TrackMeta, upsert_track};
    use mixtape_library::stats;
    use std::pin::Pin;
    use std::task::{Context, Poll};
    use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};

    fn open() -> (tempfile::TempDir, Db) {
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open(&dir.path().join("t.db")).unwrap();
        (dir, db)
    }

    /// `n` plays of tracks `prefix0..prefix9`.
    fn seed(db: &Db, prefix: &str, n: usize) {
        let prefix = prefix.to_owned();
        db.write(move |t| {
            for i in 0..10 {
                upsert_track(
                    t,
                    &TrackMeta {
                        id: TrackId::from(format!("{prefix}{i}").as_str()),
                        title: format!("{prefix} song {i}"),
                        artists: vec![ArtistRef { id: Some(ArtistId::from("UCa")), name: "Artist".into() }],
                        album: Some(AlbumRef { id: AlbumId::from("MPREa"), title: "Album".into() }),
                        track_no: None,
                        duration_ms: 200_000,
                        cover_key: None,
                    },
                )?;
            }
            for i in 0..n {
                stats::record(t, &TrackId::from(format!("{prefix}{}", i % 10).as_str()), i as i64 * 1000, 60_000)?;
            }
            Ok(())
        })
        .unwrap();
    }

    fn plays(db: &Db) -> i64 {
        db.read(|c| Ok(c.query_row("SELECT COUNT(*) FROM play_events", [], |r| r.get(0))?)).unwrap()
    }

    fn origins(db: &Db) -> Vec<(String, i64)> {
        db.read(|c| {
            let mut stmt = c.prepare("SELECT device, seq FROM play_events ORDER BY device, seq")?;
            let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
            Ok(rows.collect::<rusqlite::Result<_>>()?)
        })
        .unwrap()
    }

    /// Pairs `phone` with `pc` over an in-memory pipe.
    async fn paired(pc: &Db, phone: &Db) {
        let code = PairCode::new("PC", super::super::PORT, vec!["127.0.0.1".into()], now_s()).unwrap();
        let (a, b) = tokio::io::duplex(1 << 16);
        let (served, paired) = tokio::join!(serve(b, pc, Some(&code)), pair(a, phone, &code));
        let Served::Paired(on_pc) = served.unwrap() else { panic!("not paired") };
        let on_phone = paired.unwrap();
        assert_eq!(on_pc.key, on_phone.key);
        assert_eq!(on_phone.addresses, ["127.0.0.1:47821"]);
        assert_eq!(on_pc.peer_device, phone.read(settings::device_id).unwrap());
        assert_eq!(on_phone.peer_device, pc.read(settings::device_id).unwrap());
    }

    async fn sync(pc: &Db, phone: &Db) -> Result<(Report, Served<tokio::io::DuplexStream>), PeerError> {
        let (a, b) = tokio::io::duplex(1 << 16);
        let (served, report) = tokio::join!(serve(b, pc, None), exchange(a, phone, Some("127.0.0.1:47821")));
        Ok((report?, served?))
    }

    #[tokio::test]
    async fn exchange_both_ways_then_nothing() {
        let (_a, pc) = open();
        let (_b, phone) = open();
        paired(&pc, &phone).await;
        seed(&pc, "p", 2);
        seed(&phone, "m", 3);
        let (report, s) = sync(&pc, &phone).await.unwrap();
        assert_eq!(report, Report { received: 2, sent: 3, recent: false, verdicts: 0 });
        assert_eq!(served(s), Report { received: 3, sent: 2, recent: false, verdicts: 0 });
        assert_eq!((plays(&pc), plays(&phone)), (5, 5));
        assert_eq!(origins(&pc), origins(&phone));
        // The phone got stubs of the PC's tracks, with names.
        let t = phone.read(|c| mixtape_library::repo::track(c, &TrackId::from("p0"))).unwrap().unwrap();
        assert_eq!((t.title.as_str(), t.artists[0].name.as_str()), ("p song 0", "Artist"));
        let p = phone.read(peer_store::pairing).unwrap().unwrap();
        assert_eq!(p.last_address.as_deref(), Some("127.0.0.1:47821"));
        assert!(p.last_exchange.is_some());
        assert!(pc.read(peer_store::pairing).unwrap().unwrap().last_exchange.is_some());

        let (report, s) = sync(&pc, &phone).await.unwrap();
        assert_eq!(report, Report::default());
        assert_eq!(served(s), Report::default());
        assert_eq!((plays(&pc), plays(&phone)), (5, 5));
        // Totals agree on both sides.
        let total = |db: &Db| db.read(|c| stats::listening(c, i64::MIN, 0)).unwrap().listened_ms;
        assert_eq!(total(&pc), total(&phone));
    }

    /// Fails writes after `left` bytes, like a dropped Wi-Fi.
    struct Cut<S> {
        inner: S,
        left: usize,
    }

    impl<S: AsyncRead + Unpin> AsyncRead for Cut<S> {
        fn poll_read(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<std::io::Result<()>> {
            Pin::new(&mut self.inner).poll_read(cx, buf)
        }
    }

    impl<S: AsyncWrite + Unpin> AsyncWrite for Cut<S> {
        fn poll_write(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &[u8]) -> Poll<std::io::Result<usize>> {
            if self.left == 0 {
                return Poll::Ready(Err(std::io::ErrorKind::BrokenPipe.into()));
            }
            let n = buf.len().min(self.left);
            let r = Pin::new(&mut self.inner).poll_write(cx, &buf[..n]);
            if let Poll::Ready(Ok(w)) = r {
                self.left -= w;
            }
            r
        }
        fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
            Pin::new(&mut self.inner).poll_flush(cx)
        }
        fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
            Pin::new(&mut self.inner).poll_shutdown(cx)
        }
    }

    #[tokio::test]
    async fn a_cut_exchange_resumes_without_duplicates() {
        let (_a, pc) = open();
        let (_b, phone) = open();
        paired(&pc, &phone).await;
        seed(&pc, "p", 2_500);
        seed(&phone, "m", 40);
        // The PC's line drops in the middle of its second batch.
        let (a, b) = tokio::io::duplex(1 << 16);
        let one_batch = 1000 * 200;
        let cut = Cut { inner: b, left: one_batch * 3 / 2 };
        let (served, report) = tokio::join!(serve(cut, &pc, None), exchange(a, &phone, None));
        assert!(served.is_err() && report.is_err());
        let got = plays(&phone);
        assert!((1040..2540).contains(&got), "the first batch stayed: {got}");
        assert_eq!(plays(&pc), 2_500);

        let (report, _) = sync(&pc, &phone).await.unwrap();
        assert_eq!(report, Report { received: (2540 - got) as usize, sent: 40, recent: false, verdicts: 0 });
        assert_eq!((plays(&pc), plays(&phone)), (2_540, 2_540));
        assert_eq!(origins(&pc), origins(&phone));
        let (report, _) = sync(&pc, &phone).await.unwrap();
        assert_eq!(report, Report::default());
    }

    #[tokio::test]
    async fn a_wrong_key_gets_nothing() {
        let (_a, pc) = open();
        let (_b, phone) = open();
        paired(&pc, &phone).await;
        seed(&pc, "p", 5);
        seed(&phone, "m", 5);
        // Someone with the right device id but another key.
        phone
            .write(|t| {
                let mut p = peer_store::pairing(t)?.unwrap();
                p.key[0] ^= 1;
                peer_store::save_pairing(t, &p)
            })
            .unwrap();
        let err = sync(&pc, &phone).await.unwrap_err();
        assert!(err.needs_pairing(), "{err:?}");
        let (a, b) = tokio::io::duplex(1 << 16);
        let (served, report) = tokio::join!(serve(b, &pc, None), exchange(a, &phone, None));
        assert!(matches!(served, Err(PeerError::BadKey)), "{served:?}");
        assert!(matches!(report, Err(PeerError::BadKey)), "{report:?}");
        assert_eq!((plays(&pc), plays(&phone)), (5, 5));

        // An unknown device is refused before any key is used.
        let (_c, stranger) = open();
        let p = phone.read(peer_store::pairing).unwrap().unwrap();
        stranger.write(move |t| peer_store::save_pairing(t, &p)).unwrap();
        let (a, b) = tokio::io::duplex(1 << 16);
        let (served, report) = tokio::join!(serve(b, &pc, None), exchange(a, &stranger, None));
        assert!(matches!(served, Err(PeerError::NotPaired)));
        assert!(matches!(report, Err(PeerError::Refused(Refusal::UnknownDevice))), "{report:?}");
    }

    #[tokio::test]
    async fn expired_or_missing_codes_dont_pair() {
        let (_a, pc) = open();
        let (_b, phone) = open();
        let mut code = PairCode::new("PC", 47821, Vec::new(), now_s()).unwrap();
        // The PC is not showing a code.
        let (a, b) = tokio::io::duplex(1 << 16);
        let (served, paired) = tokio::join!(serve(b, &pc, None), pair(a, &phone, &code));
        assert!(served.is_err());
        assert!(matches!(paired, Err(PeerError::Refused(Refusal::NoCode))), "{paired:?}");
        // The phone checks the time before dialling.
        code.expires_at = now_s() - 1;
        let (a, _b) = tokio::io::duplex(1 << 16);
        assert!(matches!(pair(a, &phone, &code).await, Err(PeerError::Expired)));
        // And the PC checks it too.
        let (a, b) = tokio::io::duplex(1 << 16);
        let live = PairCode { expires_at: now_s() + 60, ..code.clone() };
        let (served, paired) = tokio::join!(serve(b, &pc, Some(&code)), pair(a, &phone, &live));
        assert!(matches!(served, Err(PeerError::Expired)));
        assert!(matches!(paired, Err(PeerError::Refused(Refusal::Expired))), "{paired:?}");
        assert_eq!((pc.read(peer_store::pairing).unwrap(), phone.read(peer_store::pairing).unwrap()), (None, None));
    }

    #[tokio::test]
    async fn unpair_removes_both_sides() {
        let (_a, pc) = open();
        let (_b, phone) = open();
        paired(&pc, &phone).await;
        let (a, b) = tokio::io::duplex(1 << 16);
        let (served, done) = tokio::join!(serve(b, &pc, None), unpair(a, &phone));
        done.unwrap();
        assert!(matches!(served.unwrap(), Served::Unpaired));
        assert_eq!((pc.read(peer_store::pairing).unwrap(), phone.read(peer_store::pairing).unwrap()), (None, None));
    }

    // ---- Recent searches ----

    use mixtape_library::recent::{RecentItem, Snapshot};

    fn recent_add(db: &Db, text: &str, at: i64) {
        let text = text.to_owned();
        db.write(move |t| recent::add(t, RecentItem::query(text), at).map(drop)).unwrap();
    }

    fn recent_remove(db: &Db, text: &str, at: i64) {
        let text = text.to_owned();
        db.write(move |t| recent::remove(t, &RecentItem::query(text), at).map(drop)).unwrap();
    }

    fn recent_texts(db: &Db) -> Vec<String> {
        db.read(recent::list)
            .unwrap()
            .into_iter()
            .map(|i| match i {
                RecentItem::Query { text } => text,
                other => other.key(),
            })
            .collect()
    }

    /// One exchange where the PC and the phone announce the given revisions.
    async fn sync_rev(pc: &Db, phone: &Db, pc_rev: u32, phone_rev: u32) -> Result<(Report, Served<tokio::io::DuplexStream>), PeerError> {
        let (a, b) = tokio::io::duplex(1 << 16);
        let (served, report) = tokio::join!(serve_rev(b, pc, None, pc_rev, || None), exchange_rev(a, phone, None, phone_rev));
        Ok((report?, served?))
    }

    fn served(s: Served<tokio::io::DuplexStream>) -> Report {
        let Served::Exchanged(r) = s else { panic!("not an exchange") };
        r
    }

    #[tokio::test]
    async fn recent_searches_meet_in_the_middle_both_ways() {
        let (_a, pc) = open();
        let (_b, phone) = open();
        paired(&pc, &phone).await;
        let now = now_ms();
        recent_add(&phone, "Loser", now - 3000);
        recent_add(&pc, "Beck", now - 2000);
        recent_add(&phone, "loser ", now - 1000);

        let (report, s) = sync(&pc, &phone).await.unwrap();
        assert!(report.recent && served(s).recent);
        // The phone's "Loser" shows on the PC and the PC's "Beck" on the phone, the newest first.
        assert_eq!(recent_texts(&pc), ["loser", "Beck"]);
        assert_eq!(recent_texts(&phone), ["loser", "Beck"]);
        assert_eq!(pc.read(recent::snapshot).unwrap().records.len(), 2);

        // Nothing changed since: no news for either side, plays untouched.
        let (report, s) = sync(&pc, &phone).await.unwrap();
        assert_eq!((report, served(s)), (Report::default(), Report::default()));
        assert_eq!(recent_texts(&pc), recent_texts(&phone));
    }

    #[tokio::test]
    async fn a_removal_and_a_clear_on_one_device_reach_the_other() {
        let (_a, pc) = open();
        let (_b, phone) = open();
        paired(&pc, &phone).await;
        let now = now_ms();
        recent_add(&pc, "keep", now - 5000);
        recent_add(&pc, "drop", now - 4000);
        sync(&pc, &phone).await.unwrap();
        assert_eq!(recent_texts(&phone), ["drop", "keep"]);

        // Removed on the phone: gone from the PC after the next exchange, not brought back by it.
        recent_remove(&phone, "drop", now - 3000);
        sync(&pc, &phone).await.unwrap();
        assert_eq!(recent_texts(&pc), ["keep"]);
        assert_eq!(recent_texts(&phone), ["keep"]);

        // Searched again on the PC afterwards: the newer use beats the removal.
        recent_add(&pc, "drop", now - 2000);
        sync(&pc, &phone).await.unwrap();
        assert_eq!(recent_texts(&phone), ["drop", "keep"]);

        // Cleared on the PC, with something new on the phone that the PC never saw.
        recent_add(&phone, "unseen", now - 1500);
        pc.write(move |t| recent::clear(t, now - 1000).map(drop)).unwrap();
        sync(&pc, &phone).await.unwrap();
        assert!(recent_texts(&pc).is_empty() && recent_texts(&phone).is_empty());
        // And a search after the clear is listed on both.
        recent_add(&phone, "fresh", now);
        sync(&pc, &phone).await.unwrap();
        assert_eq!((recent_texts(&pc), recent_texts(&phone)), (vec!["fresh".to_owned()], vec!["fresh".to_owned()]));
    }

    #[tokio::test]
    async fn a_build_without_revisions_still_exchanges_plays_but_not_searches() {
        let now = now_ms();
        // The phone is old, the PC new; then the other way round; then both old.
        for (pc_rev, phone_rev) in [(REV, 0), (0, REV), (0, 0)] {
            let (_a, pc) = open();
            let (_b, phone) = open();
            paired(&pc, &phone).await;
            seed(&pc, "p", 2);
            seed(&phone, "m", 3);
            recent_add(&phone, "from phone", now - 2000);
            recent_add(&pc, "from pc", now - 1000);

            let (report, s) = sync_rev(&pc, &phone, pc_rev, phone_rev).await.unwrap();
            assert_eq!(report, Report { received: 2, sent: 3, recent: false, verdicts: 0 }, "{pc_rev}/{phone_rev}");
            assert_eq!(served(s), Report { received: 3, sent: 2, recent: false, verdicts: 0 });
            assert_eq!((plays(&pc), plays(&phone)), (5, 5));
            assert_eq!(recent_texts(&pc), ["from pc"], "{pc_rev}/{phone_rev}");
            assert_eq!(recent_texts(&phone), ["from phone"]);
            assert!(pc.read(peer_store::pairing).unwrap().unwrap().last_exchange.is_some());

            // Once the old side is updated the lists meet.
            let (report, s) = sync(&pc, &phone).await.unwrap();
            assert!(report.recent && served(s).recent);
            assert_eq!(recent_texts(&pc), ["from pc", "from phone"]);
            assert_eq!(recent_texts(&phone), recent_texts(&pc));
        }
    }

    // ---- Revision 2: live connection ----

    type Duplex = tokio::io::DuplexStream;

    fn state(stamp: u64) -> PlayState {
        serde_json::from_str(&format!(r#"{{"stamp":{stamp},"status":"paused"}}"#)).unwrap()
    }

    fn rev_of(db: &Db) -> Option<u32> {
        db.read(peer_store::peer_rev).unwrap()
    }

    /// One live connection where the PC and the phone announce the given revisions; each
    /// side offers its own play state.
    async fn watch_rev_pair(
        pc: &Db,
        phone: &Db,
        pc_rev: u32,
        phone_rev: u32,
    ) -> (Result<Served<Duplex>, PeerError>, Result<Live<Duplex>, PeerError>) {
        let (a, b) = tokio::io::duplex(1 << 16);
        tokio::join!(
            serve_rev(b, pc, None, pc_rev, || Some(state(100))),
            watch_rev(a, phone, Some("127.0.0.1:47821"), Some(state(200)), phone_rev)
        )
    }

    #[tokio::test]
    async fn a_watch_opens_a_live_connection_that_carries_states_both_ways() {
        let (_a, pc) = open();
        let (_b, phone) = open();
        paired(&pc, &phone).await;
        let (served, live) = watch_rev_pair(&pc, &phone, REV, REV).await;
        let Served::Live(on_pc) = served.unwrap() else { panic!("not live") };
        let on_phone = live.unwrap();
        assert_eq!(on_pc.peer_state.as_ref().map(|s| s.stamp), Some(200), "the PC saw the phone's state");
        assert_eq!(on_phone.peer_state.as_ref().map(|s| s.stamp), Some(100), "the phone saw the PC's state");
        assert_eq!((on_pc.session.rev(), on_phone.session.rev()), (REV, REV));

        // The sessions stay open and keep their counters: talk both ways, in any order.
        let (mut pc_tx, mut pc_rx) = on_pc.session.split();
        let (mut phone_tx, mut phone_rx) = on_phone.session.split();
        phone_tx.send(&Msg::State { state: state(201) }).await.unwrap();
        pc_tx.send(&Msg::Ping { at: Some(5) }).await.unwrap();
        assert_eq!(pc_rx.recv().await.unwrap(), Msg::State { state: state(201) });
        assert_eq!(phone_rx.recv().await.unwrap(), Msg::Ping { at: Some(5) });
        // Nothing of the plays was exchanged, and the address was remembered.
        assert_eq!(pc.read(peer_store::pairing).unwrap().unwrap().last_exchange, None);
        let p = phone.read(peer_store::pairing).unwrap().unwrap();
        assert_eq!((p.last_address.as_deref(), p.last_exchange), (Some("127.0.0.1:47821"), None));
    }

    #[tokio::test]
    async fn a_watch_without_states_still_opens() {
        let (_a, pc) = open();
        let (_b, phone) = open();
        paired(&pc, &phone).await;
        let (a, b) = tokio::io::duplex(1 << 16);
        let (served, live) = tokio::join!(serve(b, &pc, None), watch(a, &phone, None, None));
        let Served::Live(on_pc) = served.unwrap() else { panic!("not live") };
        assert!(on_pc.peer_state.is_none() && live.unwrap().peer_state.is_none());
    }

    #[tokio::test]
    async fn the_state_callback_runs_only_for_a_live_connection() {
        let (_a, pc) = open();
        let (_b, phone) = open();
        paired(&pc, &phone).await;
        let called = std::sync::atomic::AtomicBool::new(false);
        let (a, b) = tokio::io::duplex(1 << 16);
        let cb = || {
            called.store(true, std::sync::atomic::Ordering::SeqCst);
            None
        };
        let (served, report) = tokio::join!(serve_with(b, &pc, None, cb), exchange(a, &phone, None));
        report.unwrap();
        assert!(matches!(served.unwrap(), Served::Exchanged(_)));
        assert!(!called.load(std::sync::atomic::Ordering::SeqCst), "an exchange never asks for a state");
    }

    #[tokio::test]
    async fn watching_a_revision_1_pc_is_outdated_before_any_new_frame() {
        let (_a, pc) = open();
        let (_b, phone) = open();
        paired(&pc, &phone).await;
        let (served, live) = watch_rev_pair(&pc, &phone, 1, REV).await;
        assert!(matches!(live, Err(PeerError::Outdated)), "{live:?}");
        // The old PC saw the connection close before a first frame: no unknown message, no
        // protocol error.
        assert!(matches!(served, Err(PeerError::Closed)), "{served:?}");
        assert_eq!(rev_of(&phone), Some(1), "the phone remembers that the PC is old");
        assert_eq!(rev_of(&pc), Some(REV), "no frame arrived, so nothing was noted");

        // A PC with no revisions at all.
        let (_served, live) = watch_rev_pair(&pc, &phone, 0, REV).await;
        assert!(matches!(live, Err(PeerError::Outdated)));
        assert_eq!(rev_of(&phone), Some(0));
        // Updated: the same pairing watches fine, and the phone's note moves on.
        let (served, live) = watch_rev_pair(&pc, &phone, REV, REV).await;
        assert!(matches!(served.unwrap(), Served::Live(_)) && live.is_ok());
        assert_eq!(rev_of(&phone), Some(REV));
    }

    #[test]
    fn an_outdated_error_stands_on_its_own_and_asks_for_no_repairing() {
        let e = PeerError::Outdated;
        assert!(!e.needs_pairing());
        assert!(e.to_string().contains("Mixtape"));
        let app: mixtape_core::AppError = e.into();
        assert_eq!(app.kind, mixtape_core::ErrorKind::Invalid);
        assert!(!app.message.contains("failed"), "the message is the PC-version one only: {}", app.message);
    }

    #[tokio::test]
    async fn a_revision_1_client_cannot_open_a_live_connection() {
        // A build that announced revision 1 and sends `Watch` anyway is a protocol error, not
        // a live connection.
        let (_a, pc) = open();
        let (_b, phone) = open();
        paired(&pc, &phone).await;
        let (key, me) = phone.read(|c| Ok((peer_store::pairing(c)?.unwrap().key, settings::device_id(c)?))).unwrap();
        let (a, b) = tokio::io::duplex(1 << 16);
        let client = async move {
            let mut s = Session::client_rev(a, &me, &key, false, 1).await?;
            s.send(&Msg::Watch { state: None }).await?;
            s.recv().await.map(drop)
        };
        let (served, client) = tokio::join!(serve(b, &pc, None), client);
        assert!(matches!(served, Err(PeerError::Protocol(_))), "{served:?}");
        assert!(client.is_err());
    }

    #[tokio::test]
    async fn an_unknown_first_frame_is_a_protocol_error() {
        let (_a, pc) = open();
        let (_b, phone) = open();
        paired(&pc, &phone).await;
        let (key, me) = phone.read(|c| Ok((peer_store::pairing(c)?.unwrap().key, settings::device_id(c)?))).unwrap();
        let (a, b) = tokio::io::duplex(1 << 16);
        let client = async move {
            let mut s = Session::client(a, &me, &key, false).await?;
            s.send(&Msg::Unknown).await?;
            s.recv().await.map(drop)
        };
        let (served, _client) = tokio::join!(serve(b, &pc, None), client);
        assert!(matches!(served, Err(PeerError::Protocol(_))), "{served:?}");
    }

    #[tokio::test]
    async fn watching_from_an_unpaired_device_is_refused_as_unknown() {
        let (_a, pc) = open();
        let (_b, phone) = open();
        paired(&pc, &phone).await;
        // The PC forgot the phone; the phone still holds its half.
        pc.write(|t| peer_store::remove_pairing(t)).unwrap();
        let (served, live) = watch_rev_pair(&pc, &phone, REV, REV).await;
        assert!(matches!(served, Err(PeerError::NotPaired)), "{served:?}");
        let e = live.unwrap_err();
        assert!(matches!(e, PeerError::Refused(Refusal::UnknownDevice)), "{e:?}");
        assert!(e.needs_pairing());
        // And a phone with no pairing at all doesn't even dial.
        let (_c, lonely) = open();
        let (a, _b) = tokio::io::duplex(1 << 16);
        assert!(matches!(watch(a, &lonely, None, None).await, Err(PeerError::NotPaired)));
    }

    #[tokio::test]
    async fn watching_with_the_wrong_key_is_a_bad_key() {
        let (_a, pc) = open();
        let (_b, phone) = open();
        paired(&pc, &phone).await;
        phone
            .write(|t| {
                let mut p = peer_store::pairing(t)?.unwrap();
                p.key = [0x55; 32];
                peer_store::save_pairing(t, &p)
            })
            .unwrap();
        let (served, live) = watch_rev_pair(&pc, &phone, REV, REV).await;
        assert!(matches!(served, Err(PeerError::BadKey)), "{served:?}");
        let e = live.unwrap_err();
        assert!(matches!(e, PeerError::BadKey), "{e:?}");
        assert!(e.needs_pairing());
        assert_eq!(rev_of(&pc), Some(REV), "from pairing; a bad frame does not change it");
    }

    #[tokio::test]
    async fn every_handshake_stores_the_revision_the_other_side_announced() {
        let (_a, pc) = open();
        let (_b, phone) = open();
        paired(&pc, &phone).await;
        assert_eq!((rev_of(&pc), rev_of(&phone)), (Some(REV), Some(REV)), "pairing");
        for (pc_rev, phone_rev) in [(1, 0), (0, 1), (REV, 1), (1, REV), (REV, REV)] {
            sync_rev(&pc, &phone, pc_rev, phone_rev).await.unwrap();
            // The PC holds the phone's revision and the phone the PC's.
            assert_eq!((rev_of(&pc), rev_of(&phone)), (Some(phone_rev), Some(pc_rev)), "exchange {pc_rev}/{phone_rev}");
        }
        for (pc_rev, phone_rev) in [(REV, REV), (REV, 5)] {
            let (served, live) = watch_rev_pair(&pc, &phone, pc_rev, phone_rev).await;
            assert!(matches!(served.unwrap(), Served::Live(_)) && live.is_ok());
            assert_eq!((rev_of(&pc), rev_of(&phone)), (Some(phone_rev), Some(pc_rev)), "watch {pc_rev}/{phone_rev}");
        }
        // Pairing again with an old build records its revision too (a new pairing starts over).
        let code = PairCode::new("PC", super::super::PORT, vec!["127.0.0.1".into()], now_s()).unwrap();
        let (a, b) = tokio::io::duplex(1 << 16);
        let (served, paired) = tokio::join!(
            serve_rev(b, &pc, Some(&code), 1, || None),
            async {
                let mut s = Session::client_rev(a, "x", &code.key, true, 0).await?;
                s.send(&Msg::Pair { device: "x".into(), name: "Old".into() }).await?;
                s.recv().await
            }
        );
        assert!(matches!(served.unwrap(), Served::Paired(_)));
        assert!(matches!(paired.unwrap(), Msg::Paired { .. }));
        assert_eq!(rev_of(&pc), Some(0));
    }

    #[tokio::test]
    async fn unpairing_clears_the_remembered_state_on_both_sides() {
        let (_a, pc) = open();
        let (_b, phone) = open();
        paired(&pc, &phone).await;
        for db in [&pc, &phone] {
            settings::set(db, peer_store::PLAY_STATE_KEY, &state(7)).unwrap();
            assert!(settings::get::<PlayState>(db, peer_store::PLAY_STATE_KEY).unwrap().is_some());
        }
        let (a, b) = tokio::io::duplex(1 << 16);
        let (served, done) = tokio::join!(serve(b, &pc, None), unpair(a, &phone));
        done.unwrap();
        assert!(matches!(served.unwrap(), Served::Unpaired));
        for db in [&pc, &phone] {
            assert!(settings::get::<PlayState>(db, peer_store::PLAY_STATE_KEY).unwrap().is_none());
            assert_eq!(rev_of(db), None);
        }
    }

    #[tokio::test]
    async fn pairing_again_forgets_the_state_remembered_of_the_old_peer() {
        let (_a, pc) = open();
        let (_b, phone) = open();
        paired(&pc, &phone).await;
        for db in [&pc, &phone] {
            settings::set(db, peer_store::PLAY_STATE_KEY, &state(7)).unwrap();
        }
        paired(&pc, &phone).await;
        for db in [&pc, &phone] {
            assert!(settings::get::<PlayState>(db, peer_store::PLAY_STATE_KEY).unwrap().is_none());
        }
    }

    #[tokio::test]
    async fn revision_1_and_2_builds_exchange_plays_and_searches_in_every_pairing() {
        let now = now_ms();
        // Each way round, and with the new build on both sides: nothing but the revision changes.
        for (pc_rev, phone_rev) in [(REV, 1), (1, REV), (REV, REV)] {
            let (_a, pc) = open();
            let (_b, phone) = open();
            paired(&pc, &phone).await;
            seed(&pc, "p", 2);
            seed(&phone, "m", 3);
            recent_add(&phone, "from phone", now - 2000);
            recent_add(&pc, "from pc", now - 1000);
            let (report, s) = sync_rev(&pc, &phone, pc_rev, phone_rev).await.unwrap();
            assert_eq!(report, Report { received: 2, sent: 3, recent: true, verdicts: 0 }, "{pc_rev}/{phone_rev}");
            assert_eq!(served(s), Report { received: 3, sent: 2, recent: true, verdicts: 0 });
            assert_eq!((plays(&pc), plays(&phone)), (5, 5));
            assert_eq!(recent_texts(&pc), ["from pc", "from phone"]);
            assert_eq!(recent_texts(&phone), recent_texts(&pc));
        }
    }

    #[tokio::test]
    async fn an_oversized_snapshot_is_refused_and_keeps_the_plays() {
        let (_a, pc) = open();
        let (_b, phone) = open();
        paired(&pc, &phone).await;
        seed(&phone, "m", 3);
        // A hand-made client: a valid exchange of plays, then too many records.
        let (key, me, cursors) = phone
            .read(|c| Ok((peer_store::pairing(c)?.unwrap().key, settings::device_id(c)?, peer_store::cursors(c)?)))
            .unwrap();
        let (a, b) = tokio::io::duplex(1 << 16);
        let client = async move {
            let mut s = Session::client(a, &me, &key, false).await?;
            s.send(&Msg::Cursors { cursors }).await?;
            while !matches!(s.recv().await?, Msg::Done { .. }) {}
            s.send(&Msg::Done { cursors: None }).await?;
            let records = (0..MAX_RECENT_RECORDS + 1)
                .map(|i| recent::Record { key: format!("q:{i}"), at: 1, item: None })
                .collect();
            s.send(&Msg::Recent { snapshot: Snapshot { cleared_at: 0, records } }).await?;
            s.recv().await.map(drop)
        };
        let (served, client) = tokio::join!(serve(b, &pc, None), client);
        assert!(matches!(served, Err(PeerError::Protocol(_))), "{served:?}");
        assert!(client.is_err());
        assert!(pc.read(recent::snapshot).unwrap().records.is_empty());
    }

    // ---- Revision 3: discovery verdicts ----

    use mixtape_library::discover_store::Verdict;

    /// A YouTube-shaped id (11 characters) from a number.
    fn vid(n: u32) -> TrackId {
        TrackId::from(format!("vid{n:08}").as_str())
    }

    fn add_track(db: &Db, n: u32) {
        db.write(move |t| {
            upsert_track(
                t,
                &TrackMeta {
                    id: vid(n),
                    title: format!("Song {n}"),
                    artists: vec![ArtistRef { id: None, name: format!("Artist {n}") }],
                    album: None,
                    track_no: None,
                    duration_ms: 200_000,
                    cover_key: None,
                },
            )
        })
        .unwrap();
    }

    /// The owner's verdict on song `n` at `at`; the track is made first, and a find goes into
    /// «Находки» as the game does it.
    fn judge(db: &Db, n: u32, verdict: Verdict, at: i64) {
        add_track(db, n);
        db.write(move |t| {
            discover_store::judge(t, &vid(n), verdict, at, "test")?;
            if verdict == Verdict::Find {
                discover_store::add_find(t, &vid(n), "Finds")?;
            }
            Ok(())
        })
        .unwrap();
    }

    fn verdict_of(db: &Db, n: u32) -> Option<(Verdict, i64)> {
        db.read(|c| discover_store::verdict(c, &vid(n))).unwrap()
    }

    /// The ids in «Находки», sorted; creates the playlist when there is none.
    fn finds(db: &Db) -> Vec<String> {
        let mut ids: Vec<String> = db
            .write(|t| {
                let id = discover_store::finds_playlist(t, "Finds")?;
                Ok(mixtape_library::repo::playlist_track_ids(t, &id)?.into_iter().map(|i| i.as_str().to_owned()).collect())
            })
            .unwrap();
        ids.sort();
        ids
    }

    fn cursor(db: &Db, peer: &Db) -> i64 {
        let peer = peer.read(settings::device_id).unwrap();
        db.read(move |c| discover_store::peer_cursor(c, &peer)).unwrap()
    }

    fn verdicts_of(report: Report) -> usize {
        report.verdicts
    }

    #[tokio::test]
    async fn verdicts_meet_in_the_middle_both_ways_and_both_find_lists_agree() {
        let (_a, pc) = open();
        let (_b, phone) = open();
        paired(&pc, &phone).await;
        judge(&pc, 1, Verdict::Find, 1_000);
        judge(&pc, 2, Verdict::Skip, 2_000);
        judge(&phone, 3, Verdict::Find, 3_000);

        let (report, s) = sync(&pc, &phone).await.unwrap();
        assert_eq!((verdicts_of(report), verdicts_of(served(s))), (2, 1), "(phone got 2 from the PC, the PC 1)");
        for db in [&pc, &phone] {
            assert_eq!(verdict_of(db, 1), Some((Verdict::Find, 1_000)));
            assert_eq!(verdict_of(db, 2), Some((Verdict::Skip, 2_000)));
            assert_eq!(verdict_of(db, 3), Some((Verdict::Find, 3_000)));
            assert_eq!(finds(db), [vid(1).as_str(), vid(3).as_str()]);
        }
        // A find that came over is a real track here, with its names.
        let t = phone.read(|c| mixtape_library::repo::track(c, &vid(1))).unwrap().unwrap();
        assert_eq!((t.title.as_str(), t.artists[0].name.as_str()), ("Song 1", "Artist 1"));

        // Nothing new: nothing moves, however often it runs (what was merged here goes back once
        // as an echo and changes nothing there).
        for _ in 0..3 {
            let (report, s) = sync(&pc, &phone).await.unwrap();
            assert_eq!((verdicts_of(report), verdicts_of(served(s))), (0, 0));
        }
        assert_eq!(finds(&pc), finds(&phone));
    }

    #[tokio::test]
    async fn the_newer_verdict_wins_and_a_tie_goes_to_the_find() {
        let (_a, pc) = open();
        let (_b, phone) = open();
        paired(&pc, &phone).await;
        // 1: the phone's skip is later. 2: same moment, the find wins. 3: a later skip beats a find.
        judge(&pc, 1, Verdict::Find, 100);
        judge(&phone, 1, Verdict::Skip, 200);
        judge(&pc, 2, Verdict::Skip, 300);
        judge(&phone, 2, Verdict::Find, 300);
        judge(&pc, 3, Verdict::Skip, 500);
        judge(&phone, 3, Verdict::Find, 400);
        sync(&pc, &phone).await.unwrap();
        for db in [&pc, &phone] {
            assert_eq!(verdict_of(db, 1), Some((Verdict::Skip, 200)));
            assert_eq!(verdict_of(db, 2), Some((Verdict::Find, 300)));
            assert_eq!(verdict_of(db, 3), Some((Verdict::Skip, 500)));
        }
        // Whichever side holds the tie's skip: the result is the same.
        let (_c, pc) = open();
        let (_d, phone) = open();
        paired(&pc, &phone).await;
        judge(&pc, 2, Verdict::Find, 300);
        judge(&phone, 2, Verdict::Skip, 300);
        sync(&pc, &phone).await.unwrap();
        assert_eq!((verdict_of(&pc, 2), verdict_of(&phone, 2)), (Some((Verdict::Find, 300)), Some((Verdict::Find, 300))));
    }

    #[tokio::test]
    async fn a_revision_2_peer_gets_no_verdicts_and_its_plays_and_searches_still_sync() {
        let now = now_ms();
        for (pc_rev, phone_rev) in [(3, 2), (2, 3), (2, 2), (3, 1), (3, 0), (1, 3)] {
            let (_a, pc) = open();
            let (_b, phone) = open();
            paired(&pc, &phone).await;
            seed(&pc, "p", 2);
            seed(&phone, "m", 3);
            recent_add(&phone, "from phone", now - 2000);
            recent_add(&pc, "from pc", now - 1000);
            judge(&pc, 1, Verdict::Find, 10);
            judge(&phone, 2, Verdict::Find, 20);

            let (report, s) = sync_rev(&pc, &phone, pc_rev, phone_rev).await.unwrap();
            let recent = pc_rev.min(phone_rev) >= 1;
            assert_eq!(report, Report { received: 2, sent: 3, recent, verdicts: 0 }, "{pc_rev}/{phone_rev}");
            assert_eq!(served(s), Report { received: 3, sent: 2, recent, verdicts: 0 });
            assert_eq!((plays(&pc), plays(&phone)), (5, 5));
            assert_eq!((verdict_of(&pc, 2), verdict_of(&phone, 1)), (None, None), "{pc_rev}/{phone_rev}");
            assert_eq!((cursor(&pc, &phone), cursor(&phone, &pc)), (0, 0), "no cursor moves");

            // Once both are updated the verdicts that waited meet; nothing was lost.
            sync(&pc, &phone).await.unwrap();
            for db in [&pc, &phone] {
                assert_eq!(finds(db), [vid(1).as_str(), vid(2).as_str()], "{pc_rev}/{phone_rev}");
            }
        }
    }

    #[tokio::test]
    async fn a_revision_3_peer_still_syncs_plays_searches_and_verdicts_with_a_revision_4_one() {
        let now = now_ms();
        for (pc_rev, phone_rev) in [(3, 4), (4, 3), (3, 3), (4, 4)] {
            let (_a, pc) = open();
            let (_b, phone) = open();
            paired(&pc, &phone).await;
            seed(&pc, "p", 2);
            seed(&phone, "m", 3);
            recent_add(&phone, "from phone", now - 2000);
            recent_add(&pc, "from pc", now - 1000);
            judge(&pc, 1, Verdict::Find, 10);
            judge(&phone, 2, Verdict::Find, 20);

            let (report, s) = sync_rev(&pc, &phone, pc_rev, phone_rev).await.unwrap();
            assert_eq!((report.received, report.sent, report.recent), (2, 3, true), "{pc_rev}/{phone_rev}");
            assert_eq!((served(s).received, recent_texts(&pc).len(), recent_texts(&phone).len()), (3, 2, 2));
            assert_eq!((plays(&pc), plays(&phone)), (5, 5));
            assert_eq!((verdict_of(&pc, 2).map(|v| v.0), verdict_of(&phone, 1).map(|v| v.0)), (Some(Verdict::Find), Some(Verdict::Find)));
        }
    }

    /// The first two parts of an exchange spoken by hand as a client of revision `rev`, up to the
    /// point where `Recent` has been answered; returns the session.
    async fn hand_client(phone: &Db, a: tokio::io::DuplexStream, rev: u32) -> Result<Session<tokio::io::DuplexStream>, PeerError> {
        let (key, me, cursors) = phone.read(|c| Ok((peer_store::pairing(c)?.unwrap().key, settings::device_id(c)?, peer_store::cursors(c)?))).unwrap();
        let mut s = Session::client_rev(a, &me, &key, false, rev).await?;
        s.send(&Msg::Cursors { cursors }).await?;
        while !matches!(s.recv().await?, Msg::Done { .. }) {}
        s.send(&Msg::Done { cursors: None }).await?;
        let mine = phone.read(recent::snapshot).unwrap();
        s.send(&Msg::Recent { snapshot: mine }).await?;
        let Msg::Recent { .. } = s.recv().await? else { return Err(PeerError::Protocol("no Recent".into())) };
        Ok(s)
    }

    #[tokio::test]
    async fn a_revision_2_client_is_answered_with_the_ack_and_never_with_verdicts() {
        let (_a, pc) = open();
        let (_b, phone) = open();
        paired(&pc, &phone).await;
        judge(&pc, 1, Verdict::Find, 10);
        let (a, b) = tokio::io::duplex(1 << 16);
        let client = async {
            let mut s = hand_client(&phone, a, 2).await?;
            // The frame right after `Recent` is the `Ack`: a `Verdicts` here would be a frame a
            // revision 2 build cannot read.
            s.recv().await
        };
        let (answered, last) = tokio::join!(serve(b, &pc, None), client);
        assert_eq!(last.unwrap(), Msg::Ack);
        assert_eq!(verdicts_of(served(answered.unwrap())), 0);
    }

    #[tokio::test]
    async fn a_cut_after_the_clients_frame_resends_and_makes_no_duplicates() {
        let (_a, pc) = open();
        let (_b, phone) = open();
        paired(&pc, &phone).await;
        judge(&pc, 1, Verdict::Find, 10);
        judge(&phone, 2, Verdict::Find, 20);
        let (a, b) = tokio::io::duplex(1 << 16);
        let rows = phone.read(|c| discover_store::changed_since(c, 0, MAX_VERDICTS)).unwrap();
        let client = async {
            let mut s = hand_client(&phone, a, REV).await?;
            s.send(&Msg::Verdicts { rows: rows.0.clone(), upto: rows.1 }).await?;
            // The connection drops before the answer is read.
            Ok::<_, PeerError>(())
        };
        let (answered, client) = tokio::join!(serve(b, &pc, None), client);
        client.unwrap();
        assert!(answered.is_err(), "no closing frame");
        // The PC merged what it was sent (that part is in its own transaction) but kept its
        // cursor, and the phone has nothing of the PC's yet.
        assert_eq!(verdict_of(&pc, 2), Some((Verdict::Find, 20)));
        assert_eq!(cursor(&pc, &phone), 0);
        assert_eq!(verdict_of(&phone, 1), None);

        // The next exchange resends both ways; nothing is stored twice.
        let (report, s) = sync(&pc, &phone).await.unwrap();
        assert_eq!((verdicts_of(report), verdicts_of(served(s))), (1, 0), "the PC's find is new to the phone, the phone's is not new to the PC");
        assert_eq!(finds(&pc), [vid(1).as_str(), vid(2).as_str()]);
        assert_eq!(finds(&phone), finds(&pc));
        assert!(cursor(&pc, &phone) > 0 && cursor(&phone, &pc) > 0);
    }

    #[tokio::test]
    async fn the_servers_cursor_moves_only_after_the_client_applied_the_answer() {
        let (_a, pc) = open();
        let (_b, phone) = open();
        paired(&pc, &phone).await;
        judge(&pc, 1, Verdict::Find, 10);
        let (a, b) = tokio::io::duplex(1 << 16);
        let client = async {
            let mut s = hand_client(&phone, a, REV).await?;
            s.send(&Msg::Verdicts { rows: Vec::new(), upto: 0 }).await?;
            let Msg::Verdicts { rows, .. } = s.recv().await? else { return Err(PeerError::Protocol("no answer".into())) };
            assert_eq!(rows.len(), 1, "the PC's find is on its way");
            // The client dies here, with the rows read but not applied and no closing frame.
            Ok::<_, PeerError>(())
        };
        let (answered, client) = tokio::join!(serve(b, &pc, None), client);
        client.unwrap();
        assert!(answered.is_err());
        assert_eq!(cursor(&pc, &phone), 0, "not confirmed, so not moved");
        assert_eq!(verdict_of(&phone, 1), None);

        // A real exchange delivers it, and only then does the PC move on.
        let (report, _) = sync(&pc, &phone).await.unwrap();
        assert_eq!(verdicts_of(report), 1);
        assert!(cursor(&pc, &phone) > 0);
        assert_eq!(finds(&phone), [vid(1).as_str()]);
    }

    #[tokio::test]
    async fn the_clients_cursor_moves_only_after_the_answer_was_applied() {
        let (_a, pc) = open();
        let (_b, phone) = open();
        paired(&pc, &phone).await;
        judge(&phone, 2, Verdict::Find, 20);
        // A hand-made server: reads the client's `Verdicts`, then dies without answering.
        let (key, pc_id) = pc.read(|c| Ok((peer_store::pairing(c)?.unwrap().key, settings::device_id(c)?))).unwrap();
        let (a, b) = tokio::io::duplex(1 << 16);
        let server = async move {
            let mut b = b;
            let h = read_hello(&mut b).await?;
            let mut s = Session::server(b, &h, &pc_id, &key).await?;
            let Msg::Cursors { .. } = s.recv().await? else { return Err(PeerError::Protocol("x".into())) };
            s.send(&Msg::Done { cursors: Some(Cursors::new()) }).await?;
            while !matches!(s.recv().await?, Msg::Done { .. }) {}
            let Msg::Recent { snapshot } = s.recv().await? else { return Err(PeerError::Protocol("x".into())) };
            s.send(&Msg::Recent { snapshot }).await?;
            let Msg::Verdicts { rows, .. } = s.recv().await? else { return Err(PeerError::Protocol("x".into())) };
            assert_eq!(rows.len(), 1);
            Ok::<_, PeerError>(())
        };
        let (client, server) = tokio::join!(exchange(a, &phone, None), server);
        server.unwrap();
        assert!(client.is_err());
        assert_eq!(cursor(&phone, &pc), 0, "the phone never saw an answer");
        // The real PC still gets the find, as often as needed, once.
        sync(&pc, &phone).await.unwrap();
        sync(&pc, &phone).await.unwrap();
        assert_eq!(finds(&pc), [vid(2).as_str()]);
    }

    #[tokio::test]
    async fn two_and_a_half_thousand_changed_rows_take_two_exchanges() {
        let (_a, pc) = open();
        let (_b, phone) = open();
        paired(&pc, &phone).await;
        pc.write(|t| {
            for n in 0..2_500u32 {
                upsert_track(
                    t,
                    &TrackMeta {
                        id: vid(n),
                        title: format!("Song {n}"),
                        artists: vec![ArtistRef { id: None, name: format!("Artist {n}") }],
                        album: None,
                        track_no: None,
                        duration_ms: 200_000,
                        cover_key: None,
                    },
                )?;
                discover_store::judge(t, &vid(n), Verdict::Skip, 1_000 + i64::from(n), "test")?;
            }
            Ok(())
        })
        .unwrap();
        let count = |db: &Db| db.read(|c| Ok(c.query_row("SELECT COUNT(*) FROM discover_verdicts", [], |r| r.get::<_, i64>(0))?)).unwrap();

        let (report, _) = sync(&pc, &phone).await.unwrap();
        assert_eq!((verdicts_of(report), count(&phone)), (MAX_VERDICTS, MAX_VERDICTS as i64));
        let (report, _) = sync(&pc, &phone).await.unwrap();
        assert_eq!((verdicts_of(report), count(&phone)), (500, 2_500));
        let (report, s) = sync(&pc, &phone).await.unwrap();
        assert_eq!((verdicts_of(report), verdicts_of(served(s)), count(&pc)), (0, 0, 2_500));
    }

    #[tokio::test]
    async fn more_verdicts_than_a_frame_may_hold_are_refused_and_nothing_is_merged() {
        let (_a, pc) = open();
        let (_b, phone) = open();
        paired(&pc, &phone).await;
        let row = |n: u32| mixtape_library::discover_store::PeerVerdict {
            id: vid(n),
            verdict: Verdict::Find,
            at: 5,
            title: "t".into(),
            artist: "a".into(),
            duration_ms: 1,
        };
        let (a, b) = tokio::io::duplex(1 << 22);
        let client = async {
            let mut s = hand_client(&phone, a, REV).await?;
            s.send(&Msg::Verdicts { rows: (0..MAX_VERDICTS as u32 + 1).map(row).collect(), upto: 1 }).await?;
            s.recv().await.map(drop)
        };
        let (answered, client) = tokio::join!(serve(b, &pc, None), client);
        assert!(matches!(answered, Err(PeerError::Protocol(_))), "{answered:?}");
        assert!(client.is_err());
        assert_eq!(pc.read(|c| Ok(c.query_row("SELECT COUNT(*) FROM discover_verdicts", [], |r| r.get::<_, i64>(0))?)).unwrap(), 0);
    }

    #[tokio::test]
    async fn a_verdict_sent_with_the_wrong_closing_frame_is_a_protocol_error() {
        let (_a, pc) = open();
        let (_b, phone) = open();
        paired(&pc, &phone).await;
        judge(&pc, 1, Verdict::Find, 10);
        let (a, b) = tokio::io::duplex(1 << 16);
        let client = async {
            let mut s = hand_client(&phone, a, REV).await?;
            s.send(&Msg::Verdicts { rows: Vec::new(), upto: 0 }).await?;
            let Msg::Verdicts { upto, .. } = s.recv().await? else { return Err(PeerError::Protocol("no answer".into())) };
            // Echoes the wrong number: the PC cannot tell what was applied.
            s.send(&Msg::Verdicts { rows: Vec::new(), upto: upto + 1 }).await?;
            Ok::<_, PeerError>(())
        };
        let (answered, client) = tokio::join!(serve(b, &pc, None), client);
        client.unwrap();
        assert!(matches!(answered, Err(PeerError::Protocol(_))), "{answered:?}");
        assert_eq!(cursor(&pc, &phone), 0);
    }

    #[tokio::test]
    async fn a_find_removed_from_the_list_by_hand_is_not_put_back_by_the_same_verdict() {
        let (_a, pc) = open();
        let (_b, phone) = open();
        paired(&pc, &phone).await;
        judge(&pc, 1, Verdict::Find, 10);
        sync(&pc, &phone).await.unwrap();
        assert_eq!(finds(&phone), [vid(1).as_str()]);
        // Taken out of the list on the phone, the verdict stays; later exchanges bring it back as
        // an echo only, which is not newer than the held one.
        phone.write(|t| discover_store::remove_find(t, &vid(1)).map(drop)).unwrap();
        sync(&pc, &phone).await.unwrap();
        sync(&pc, &phone).await.unwrap();
        assert!(finds(&phone).is_empty());
        assert_eq!(verdict_of(&phone, 1), Some((Verdict::Find, 10)));
    }
}
