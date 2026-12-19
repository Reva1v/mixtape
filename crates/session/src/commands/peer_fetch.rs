//! The PC side of a phone's file fetch (spec 017, plan D8): `serve` hands over a
//! `Served::Fetch`, this decides whether there is room for it (at most [`FETCH_SLOTS`] at a
//! time), runs it under [`FETCH_TIMEOUT`] and logs how it ended. Nothing here touches the
//! app, so it is tested over in-memory streams.

use mixtape_library::Db;
use mixtape_sync::peer::wire::Stream;
use mixtape_sync::peer::{FetchRequest, NoFile, PeerError};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

/// One transfer gets this long, end to end (the connection has no other limit).
pub const FETCH_TIMEOUT: Duration = Duration::from_secs(5 * 60);
/// At most this many transfers run at once; the next one is told "busy".
pub const FETCH_SLOTS: usize = 2;

/// The room for transfers, shared by every connection.
#[derive(Clone)]
pub struct FetchGate(Arc<Semaphore>);

impl FetchGate {
    pub fn new(slots: usize) -> Self {
        Self(Arc::new(Semaphore::new(slots)))
    }

    /// A slot, or `None` when all are taken (the caller answers "busy").
    pub fn take(&self) -> Option<OwnedSemaphorePermit> {
        self.0.clone().try_acquire_owned().ok()
    }

    /// Slots free right now.
    pub fn free(&self) -> usize {
        self.0.available_permits()
    }
}

impl Default for FetchGate {
    fn default() -> Self {
        Self::new(FETCH_SLOTS)
    }
}

/// The decision for one request, apart from the I/O: a slot to run in, or "busy".
pub fn admit(gate: &FetchGate) -> Result<OwnedSemaphorePermit, NoFile> {
    gate.take().ok_or(NoFile::Busy)
}

/// How a fetch ended, for the log and the tests.
#[derive(Debug)]
pub enum FetchEnd {
    /// The file went out: its size in bytes.
    Sent(u64),
    /// Nothing to send (not here, or not allowed) and the phone was told so.
    NotSent,
    /// All slots were taken and the phone was told "busy".
    Busy,
    /// The time ran out; the connection was dropped.
    TimedOut,
    /// The connection failed.
    Failed(PeerError),
}

/// Runs one fetch: takes a slot (else answers busy), then serves the file within `limit`.
/// The slot is held until the transfer ends, however it ends.
pub async fn run_fetch<S: Stream>(
    gate: &FetchGate,
    mut req: Box<FetchRequest<S>>,
    db: &Db,
    root: &Path,
    limit: Duration,
) -> FetchEnd {
    let permit = match admit(gate) {
        Ok(p) => p,
        Err(why) => {
            return match req.refuse(why).await {
                Ok(()) => FetchEnd::Busy,
                Err(e) => FetchEnd::Failed(e),
            };
        }
    };
    let end = match tokio::time::timeout(limit, req.serve(db, root)).await {
        Ok(Ok(0)) => FetchEnd::NotSent,
        Ok(Ok(bytes)) => FetchEnd::Sent(bytes),
        Ok(Err(e)) => FetchEnd::Failed(e),
        Err(_) => FetchEnd::TimedOut,
    };
    drop(permit);
    end
}

/// The log line for how a fetch ended.
pub fn log_end(end: &FetchEnd, track: &str, peer: &str, from: impl std::fmt::Display) {
    match end {
        FetchEnd::Sent(bytes) => {
            tracing::info!(%from, peer, track, bytes, "phone fetched a track file")
        }
        FetchEnd::NotSent => {
            tracing::info!(%from, peer, track, "phone asked for a file that is not served")
        }
        FetchEnd::Busy => tracing::info!(%from, peer, track, "phone fetch turned away: busy"),
        FetchEnd::TimedOut => tracing::info!(%from, peer, track, "phone fetch timed out"),
        FetchEnd::Failed(e) => tracing::info!(%from, peer, track, error = %e, "phone fetch failed"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mixtape_core::{ArtistRef, TrackId};
    use mixtape_library::repo::{FileLocation, MediaFile, TrackMeta, put_media_file, upsert_track};
    use mixtape_sync::peer::{FetchFailure, PairCode, Served, fetch_into_library, pair, serve};
    use tokio::io::DuplexStream;

    const ID: &str = "baAsUR851Eg";

    struct Dev {
        _db_dir: tempfile::TempDir,
        db: Db,
        root: tempfile::TempDir,
    }

    fn dev() -> Dev {
        let db_dir = tempfile::tempdir().unwrap();
        let db = Db::open(&db_dir.path().join("t.db")).unwrap();
        Dev {
            _db_dir: db_dir,
            db,
            root: tempfile::tempdir().unwrap(),
        }
    }

    fn add_track(db: &Db) {
        let meta = TrackMeta {
            id: TrackId::new(ID),
            title: "Song".into(),
            artists: vec![ArtistRef {
                id: None,
                name: "Artist".into(),
            }],
            album: None,
            track_no: None,
            duration_ms: 1000,
            cover_key: None,
        };
        db.write(move |t| upsert_track(t, &meta)).unwrap();
    }

    fn body(n: usize) -> Vec<u8> {
        (0..n).map(|i| (i * 7 % 253) as u8).collect()
    }

    /// A paired PC and phone; the PC has the track's file.
    async fn rig(content: &[u8]) -> (Dev, Dev) {
        let (pc, phone) = (dev(), dev());
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64;
        let code = PairCode::new("PC", 47821, vec!["127.0.0.1".into()], now).unwrap();
        let (a, b) = tokio::io::duplex(1 << 16);
        let (served, paired) =
            tokio::join!(serve(b, &pc.db, Some(&code)), pair(a, &phone.db, &code));
        assert!(matches!(served.unwrap(), Served::Paired(_)));
        paired.unwrap();

        let rel = format!("library/{ID}.webm");
        std::fs::create_dir_all(pc.root.path().join("library")).unwrap();
        std::fs::write(pc.root.path().join(&rel), content).unwrap();
        add_track(&pc.db);
        let media = MediaFile {
            track_id: TrackId::new(ID),
            path: rel,
            container: "webm".into(),
            itag: Some(251),
            size_bytes: content.len() as u64,
            sample_rate: None,
            location: FileLocation::Library,
        };
        pc.db.write(move |t| put_media_file(t, &media)).unwrap();
        add_track(&phone.db);
        (pc, phone)
    }

    async fn request(pc: &Dev, b: DuplexStream) -> Box<FetchRequest<DuplexStream>> {
        match serve(b, &pc.db, None).await.unwrap() {
            Served::Fetch(req) => req,
            other => panic!("not a fetch: {other:?}"),
        }
    }

    async fn phone_fetch(
        a: DuplexStream,
        phone: &Dev,
    ) -> Result<mixtape_sync::peer::Fetched, FetchFailure> {
        fetch_into_library(a, &phone.db, phone.root.path(), &TrackId::new(ID)).await
    }

    #[test]
    fn the_third_request_is_busy_and_a_finished_one_frees_its_slot() {
        let gate = FetchGate::default();
        assert_eq!(gate.free(), 2);
        let first = admit(&gate).unwrap();
        let second = admit(&gate).unwrap();
        assert_eq!(admit(&gate).unwrap_err(), NoFile::Busy);
        assert_eq!(gate.free(), 0);
        drop(first);
        assert_eq!(gate.free(), 1);
        let third = admit(&gate).unwrap();
        assert_eq!(admit(&gate).unwrap_err(), NoFile::Busy);
        drop((second, third));
        assert_eq!(gate.free(), 2);
        // A clone shares the slots (every connection gets the same gate).
        let other = gate.clone();
        let held = (other.take().unwrap(), other.take().unwrap());
        assert!(gate.take().is_none());
        drop(held);
        assert!(gate.take().is_some());
        assert_eq!((FETCH_SLOTS, FETCH_TIMEOUT), (2, Duration::from_secs(300)));
    }

    #[tokio::test]
    async fn a_served_fetch_delivers_the_file_and_gives_the_slot_back() {
        let content = body(2_500_000);
        let (pc, phone) = rig(&content).await;
        let gate = FetchGate::default();
        let (a, b) = tokio::io::duplex(1 << 16);
        let host = async {
            let req = request(&pc, b).await;
            assert_eq!(req.track.as_str(), ID);
            run_fetch(&gate, req, &pc.db, pc.root.path(), FETCH_TIMEOUT).await
        };
        let (end, got) = tokio::join!(host, phone_fetch(a, &phone));
        assert!(
            matches!(end, FetchEnd::Sent(n) if n == content.len() as u64),
            "{end:?}"
        );
        let got = got.unwrap();
        assert_eq!(
            std::fs::read(phone.root.path().join(got.path)).unwrap(),
            content
        );
        assert_eq!(gate.free(), FETCH_SLOTS);
    }

    #[tokio::test]
    async fn a_request_with_no_slot_is_answered_busy_and_writes_nothing() {
        let (pc, phone) = rig(&body(1000)).await;
        let gate = FetchGate::new(1);
        let _taken = gate.take().unwrap();
        let (a, b) = tokio::io::duplex(1 << 16);
        let host = async {
            let req = request(&pc, b).await;
            run_fetch(&gate, req, &pc.db, pc.root.path(), FETCH_TIMEOUT).await
        };
        let (end, got) = tokio::join!(host, phone_fetch(a, &phone));
        assert!(matches!(end, FetchEnd::Busy), "{end:?}");
        assert!(matches!(got, Err(FetchFailure::Busy)), "{got:?}");
        assert!(!phone.root.path().join("library").exists());
        assert_eq!(gate.free(), 0, "the slot that was taken is still taken");
    }

    #[tokio::test]
    async fn a_missing_file_is_not_sent_and_the_slot_is_free_again() {
        let (pc, phone) = rig(&body(1000)).await;
        std::fs::remove_file(pc.root.path().join(format!("library/{ID}.webm"))).unwrap();
        let gate = FetchGate::default();
        let (a, b) = tokio::io::duplex(1 << 16);
        let host = async {
            let req = request(&pc, b).await;
            run_fetch(&gate, req, &pc.db, pc.root.path(), FETCH_TIMEOUT).await
        };
        let (end, got) = tokio::join!(host, phone_fetch(a, &phone));
        assert!(matches!(end, FetchEnd::NotSent), "{end:?}");
        assert!(matches!(got, Err(FetchFailure::NotHere)), "{got:?}");
        assert_eq!(gate.free(), FETCH_SLOTS);
    }

    #[tokio::test]
    async fn a_stalled_transfer_times_out_and_releases_its_slot() {
        // A file larger than the pipe, and a phone that never reads: the sender blocks.
        let (pc, phone) = rig(&body(3_000_000)).await;
        let gate = FetchGate::default();
        let (a, b) = tokio::io::duplex(4096);
        let host = async {
            let req = request(&pc, b).await;
            run_fetch(
                &gate,
                req,
                &pc.db,
                pc.root.path(),
                Duration::from_millis(300),
            )
            .await
        };
        // The phone side asks, then goes silent (keeps `a` open without reading).
        let client = async {
            let (key, me) = phone
                .db
                .read(|c| {
                    Ok((
                        mixtape_library::peer_store::pairing(c)?.unwrap().key,
                        mixtape_library::settings::device_id(c)?,
                    ))
                })
                .unwrap();
            let mut s = mixtape_sync::peer::Session::client(a, &me, &key, false)
                .await
                .unwrap();
            s.send(&mixtape_sync::peer::wire::Msg::Fetch {
                track: TrackId::new(ID),
            })
            .await
            .unwrap();
            s
        };
        let (end, _held) = tokio::join!(host, client);
        assert!(matches!(end, FetchEnd::TimedOut), "{end:?}");
        assert_eq!(
            gate.free(),
            FETCH_SLOTS,
            "the slot is back after the timeout"
        );
    }

    #[tokio::test]
    async fn a_dropped_connection_is_a_failure_and_releases_its_slot() {
        let (pc, phone) = rig(&body(3_000_000)).await;
        let gate = FetchGate::default();
        let (a, b) = tokio::io::duplex(4096);
        let host = async {
            let req = request(&pc, b).await;
            run_fetch(&gate, req, &pc.db, pc.root.path(), FETCH_TIMEOUT).await
        };
        // The phone gives up after a moment.
        let client = tokio::time::timeout(Duration::from_millis(200), phone_fetch(a, &phone));
        let (end, gave_up) = tokio::join!(host, client);
        assert!(gave_up.is_err());
        assert!(matches!(end, FetchEnd::Failed(_)), "{end:?}");
        assert_eq!(gate.free(), FETCH_SLOTS);
        assert!(
            !phone
                .root
                .path()
                .join("library")
                .join(format!("{ID}.webm"))
                .exists()
        );
    }

    #[test]
    fn every_outcome_has_a_log_line() {
        for end in [
            FetchEnd::Sent(5),
            FetchEnd::NotSent,
            FetchEnd::Busy,
            FetchEnd::TimedOut,
            FetchEnd::Failed(PeerError::Closed),
        ] {
            log_end(&end, ID, "phone", "127.0.0.1:1");
        }
    }
}
