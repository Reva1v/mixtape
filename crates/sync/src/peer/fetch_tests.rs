//! Tests of the file fetch: what the PC may serve, what crosses the wire, and what the phone
//! keeps. Loopback duplex streams and temp directories only.

use super::super::exchange::{Served, pair, serve, serve_rev};
use super::super::wire::read_hello;
use super::super::{PairCode, now_s};
use super::*;
use mixtape_core::{ArtistId, ArtistRef, TrackState, Unplayable, UnplayableKind};
use mixtape_library::repo::{TrackMeta, put_media_file, set_state, upsert_track};
use mixtape_library::unplayable;
use std::time::Duration;
use tokio::io::DuplexStream;

const ID: &str = "baAsUR851Eg";

/// One device: a database and a data directory (separate, so the directory holds files only).
struct Side {
    _db_dir: tempfile::TempDir,
    db: Db,
    root: tempfile::TempDir,
}

fn side() -> Side {
    let db_dir = tempfile::tempdir().unwrap();
    let db = Db::open(&db_dir.path().join("t.db")).unwrap();
    Side {
        _db_dir: db_dir,
        db,
        root: tempfile::tempdir().unwrap(),
    }
}

fn tid(s: &str) -> TrackId {
    TrackId::from(s)
}

fn add_track(db: &Db, id: &str) {
    let id = tid(id);
    db.write(move |t| {
        upsert_track(
            t,
            &TrackMeta {
                id,
                title: "ural mountains".into(),
                artists: vec![ArtistRef {
                    id: Some(ArtistId::from("UCa")),
                    name: "fvvk".into(),
                }],
                album: None,
                track_no: None,
                duration_ms: 200_000,
                cover_key: None,
            },
        )
    })
    .unwrap();
}

fn bytes(n: usize) -> Vec<u8> {
    (0..n).map(|i| (i * 31 % 251) as u8).collect()
}

fn media(id: &str, path: &str, size: u64, location: FileLocation) -> MediaFile {
    MediaFile {
        track_id: tid(id),
        path: path.to_owned(),
        container: "webm".into(),
        itag: Some(251),
        size_bytes: size,
        sample_rate: None,
        location,
    }
}

/// Writes `body` at `rel` under the side's root and records it as the track's media file.
fn put_file(s: &Side, id: &str, rel: &str, location: FileLocation, body: &[u8]) {
    let path = s.root.path().join(rel);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, body).unwrap();
    add_track(&s.db, id);
    let m = media(id, rel, body.len() as u64, location);
    s.db.write(move |t| put_media_file(t, &m)).unwrap();
}

fn row(db: &Db, id: &str) -> Option<repo::MediaInfo> {
    let id = tid(id);
    db.read(move |c| repo::media_file(c, &id)).unwrap()
}

/// Every file under `dir`, relative.
fn files(dir: &Path) -> Vec<String> {
    fn walk(dir: &Path, base: &Path, out: &mut Vec<String>) {
        for e in std::fs::read_dir(dir).unwrap() {
            let p = e.unwrap().path();
            if p.is_dir() {
                walk(&p, base, out);
            } else {
                out.push(
                    p.strip_prefix(base)
                        .unwrap()
                        .to_string_lossy()
                        .replace('\\', "/"),
                );
            }
        }
    }
    let mut out = Vec::new();
    walk(dir, dir, &mut out);
    out.sort();
    out
}

/// The device holds nothing of a failed fetch: no file anywhere, no media row.
fn assert_nothing(phone: &Side, id: &str) {
    assert_eq!(files(phone.root.path()), Vec::<String>::new());
    assert!(row(&phone.db, id).is_none());
}

async fn pair_up(pc: &Side, phone: &Side) {
    let code = PairCode::new("PC", super::super::PORT, vec!["127.0.0.1".into()], now_s()).unwrap();
    let (a, b) = tokio::io::duplex(1 << 16);
    let (served, paired) = tokio::join!(serve(b, &pc.db, Some(&code)), pair(a, &phone.db, &code));
    assert!(matches!(served.unwrap(), Served::Paired(_)));
    paired.unwrap();
}

/// A PC and a phone, paired; the phone knows the track (no audio), the PC has its file.
async fn rig(body: &[u8]) -> (Side, Side) {
    let (pc, phone) = (side(), side());
    pair_up(&pc, &phone).await;
    put_file(
        &pc,
        ID,
        &format!("library/{ID}.webm"),
        FileLocation::Library,
        body,
    );
    add_track(&phone.db, ID);
    (pc, phone)
}

/// What the PC app does with a `Served::Fetch`, without the time limit and the gate.
async fn serve_fetch(pc: &Side, b: DuplexStream) -> Result<u64, PeerError> {
    match serve(b, &pc.db, None).await? {
        Served::Fetch(mut req) => req.serve(&pc.db, pc.root.path()).await,
        other => panic!("not a fetch: {other:?}"),
    }
}

async fn run(
    pc: &Side,
    phone: &Side,
    id: &str,
) -> (Result<u64, PeerError>, Result<Fetched, FetchFailure>) {
    let (a, b) = tokio::io::duplex(1 << 16);
    tokio::join!(
        serve_fetch(pc, b),
        fetch(a, phone, id)
    )
}

async fn fetch(a: DuplexStream, s: &Side, id: &str) -> Result<Fetched, FetchFailure> {
    fetch_into_library(a, &s.db, s.root.path(), &tid(id)).await
}

fn sha(body: &[u8]) -> String {
    hex(&Sha256::digest(body))
}

fn set_path(s: &Side, path: &str) {
    let p = path.to_owned();
    s.db.write(move |t| {
        t.execute(
            "UPDATE media_files SET path = ?2 WHERE track_id = ?1",
            rusqlite::params![ID, p],
        )?;
        Ok(())
    })
    .unwrap();
}

// ---------- servable_file (plan D9) ----------

/// A data directory with a track whose media row says `path`.
fn with_row(path: &str, location: FileLocation) -> Side {
    let s = side();
    add_track(&s.db, ID);
    let m = media(ID, path, 5, location);
    s.db.write(move |t| put_media_file(t, &m)).unwrap();
    s
}

fn judged(s: &Side, max: u64) -> Result<ServedFile, Refused> {
    s.db.read(|c| judge(c, s.root.path(), &tid(ID), max))
        .unwrap()
}

fn write(s: &Side, rel: &str, body: &[u8]) {
    let p = s.root.path().join(rel);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, body).unwrap();
}

#[test]
fn a_file_under_library_or_cache_is_servable_with_its_facts() {
    for (rel, loc) in [
        ("library/baAsUR851Eg.webm", FileLocation::Library),
        ("cache/baAsUR851Eg.webm", FileLocation::Cache),
    ] {
        let s = with_row(rel, loc);
        write(&s, rel, b"12345");
        s.db.write(|t| repo::set_loudness(t, &tid(ID), -13.5, -0.25))
            .unwrap();
        s.db.write(|t| audio_source::set_file_source(t, &tid(ID), &tid("audioBBBBBB")))
            .unwrap();
        let f = judged(&s, MAX_FETCH_BYTES).unwrap();
        assert_eq!(
            (f.size, f.container.as_str(), f.lufs, f.true_peak),
            (5, "webm", Some(-13.5), Some(-0.25)),
            "{rel}"
        );
        assert_eq!(f.source_id, Some(tid("audioBBBBBB")));
        assert_eq!(
            f.file,
            std::fs::canonicalize(s.root.path().join(rel)).unwrap()
        );
        // The public entry point agrees.
        let again =
            s.db.read(|c| servable_file(c, s.root.path(), &tid(ID)))
                .unwrap();
        assert_eq!(again, Some(f));
    }
}

#[test]
fn the_limits_are_512_mib_and_1_mib() {
    assert_eq!(MAX_FETCH_BYTES, 512 * 1024 * 1024);
    assert_eq!(FETCH_CHUNK, 1024 * 1024);
}

#[test]
fn stored_paths_that_are_not_plain_relative_paths_under_library_or_cache_are_refused() {
    let s = with_row("library/placeholder.webm", FileLocation::Library);
    for rel in [
        "library/a.webm",
        "cache/a.webm",
        "secret.webm",
        "other/a.webm",
        "libraryX/a.webm",
    ] {
        write(&s, rel, b"12345");
    }
    let absolute = s
        .root
        .path()
        .join("library/a.webm")
        .to_string_lossy()
        .into_owned();
    let cases = [
        (absolute.as_str(), "absolute path to a real file in library"),
        ("/library/a.webm", "rooted path"),
        ("library/../secret.webm", "dot-dot out of the library"),
        ("library/../library/a.webm", "dot-dot that comes back in"),
        ("cache/../library/a.webm", "dot-dot from cache into library"),
        ("../secret.webm", "dot-dot first"),
        ("other/a.webm", "another top folder"),
        ("libraryX/a.webm", "a folder that only starts like library"),
        ("a.webm", "no folder"),
        ("library", "the folder itself"),
        ("library/", "the folder with a slash"),
        ("", "empty"),
        ("C:/Windows/win.ini", "a drive path"),
    ];
    for (path, what) in cases {
        // Stored raw, as a damaged or hand-edited row would be.
        set_path(&s, path);
        assert_eq!(
            judged(&s, MAX_FETCH_BYTES),
            Err(Refused::Path),
            "{what}: {path:?}"
        );
        let served =
            s.db.read(|c| servable_file(c, s.root.path(), &tid(ID)))
                .unwrap();
        assert_eq!(served, None, "{what}");
    }
    // The same files through proper paths are fine: the refusals above are about the path.
    for ok in ["library/a.webm", "cache/a.webm"] {
        set_path(&s, ok);
        assert!(judged(&s, MAX_FETCH_BYTES).is_ok(), "{ok}");
    }
}

#[test]
fn missing_empty_oversized_and_non_regular_files_are_refused() {
    let s = with_row("library/a.webm", FileLocation::Library);
    assert_eq!(judged(&s, 10), Err(Refused::Missing));
    write(&s, "library/a.webm", b"");
    assert_eq!(judged(&s, 10), Err(Refused::Empty));
    write(&s, "library/a.webm", &[7; 10]);
    assert_eq!(judged(&s, 10).map(|f| f.size), Ok(10), "exactly the limit");
    write(&s, "library/a.webm", &[7; 11]);
    assert_eq!(judged(&s, 10), Err(Refused::TooBig), "one over");
    assert_eq!(judged(&s, MAX_FETCH_BYTES).map(|f| f.size), Ok(11));
    // A directory where the file should be.
    let d = with_row("library/dir", FileLocation::Library);
    std::fs::create_dir_all(d.root.path().join("library/dir")).unwrap();
    assert_eq!(judged(&d, 10), Err(Refused::NotAFile));
    // A data directory that is gone.
    let gone = with_row("library/a.webm", FileLocation::Library);
    let r = gone
        .db
        .read(|c| judge(c, &gone.root.path().join("nowhere"), &tid(ID), 10))
        .unwrap();
    assert_eq!(r, Err(Refused::Missing));
}

#[test]
fn a_track_that_is_not_downloaded_or_cached_is_not_served() {
    let s = with_row("library/a.webm", FileLocation::Library);
    write(&s, "library/a.webm", b"12345");
    assert!(judged(&s, 10).is_ok());
    for state in [TrackState::Remote, TrackState::Broken] {
        s.db.write(move |t| set_state(t, &tid(ID), state)).unwrap();
        assert_eq!(judged(&s, 10), Err(Refused::State), "{state:?}");
    }
    s.db.write(|t| set_state(t, &tid(ID), TrackState::Cached))
        .unwrap();
    assert!(judged(&s, 10).is_ok(), "cached counts");
    // No media row at all, and a track nobody knows.
    let none = side();
    add_track(&none.db, ID);
    assert_eq!(
        none.db
            .read(|c| judge(c, none.root.path(), &tid(ID), 10))
            .unwrap(),
        Err(Refused::NoMediaRow)
    );
    assert_eq!(
        none.db
            .read(|c| judge(c, none.root.path(), &tid("zzzzzzzzzzz"), 10))
            .unwrap(),
        Err(Refused::NoMediaRow)
    );
}

#[test]
fn an_unsafe_track_id_is_refused_before_the_database_is_asked() {
    let s = with_row("library/a.webm", FileLocation::Library);
    write(&s, "library/a.webm", b"12345");
    for bad in ["../x", "library/a", "", "a b", "x\\y", &"a".repeat(65)] {
        let r =
            s.db.read(|c| judge(c, s.root.path(), &TrackId(bad.to_owned()), 10))
                .unwrap();
        assert_eq!(r, Err(Refused::UnsafeId), "{bad:?}");
    }
}

#[test]
fn an_unknown_container_or_a_bad_source_in_the_row_is_refused() {
    let root = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(root.path().join("library")).unwrap();
    std::fs::write(root.path().join("library/a.webm"), b"12345").unwrap();
    let check = |container: &str, source: Option<&str>, state: &str| {
        check_row(
            root.path(),
            "library/a.webm",
            container,
            None,
            None,
            source.map(str::to_owned),
            state,
            10,
        )
    };
    assert!(check("webm", None, "downloaded").is_ok());
    assert!(check("m4a", Some("audioBBBBBB"), "cached").is_ok());
    assert_eq!(check("exe", None, "downloaded"), Err(Refused::Container));
    assert_eq!(check("../x", None, "downloaded"), Err(Refused::Container));
    assert_eq!(
        check("webm", Some("../x"), "downloaded"),
        Err(Refused::UnsafeSource)
    );
    assert_eq!(
        check("webm", Some(""), "downloaded"),
        Err(Refused::UnsafeSource)
    );
    assert_eq!(check("webm", None, "remote"), Err(Refused::State));
}

/// Makes `link` point to `target`; `false` when the system does not allow it (Windows without
/// developer mode or the privilege).
fn symlink(target: &Path, link: &Path) -> bool {
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(target, link).is_ok()
    }
    #[cfg(windows)]
    {
        if target.is_dir() {
            std::os::windows::fs::symlink_dir(target, link).is_ok()
        } else {
            std::os::windows::fs::symlink_file(target, link).is_ok()
        }
    }
}

#[test]
fn a_symlink_out_of_the_data_directory_is_refused() {
    let outside = tempfile::tempdir().unwrap();
    std::fs::write(outside.path().join("secret.webm"), b"top secret").unwrap();
    let s = with_row("library/a.webm", FileLocation::Library);
    std::fs::create_dir_all(s.root.path().join("library")).unwrap();
    if !symlink(
        &outside.path().join("secret.webm"),
        &s.root.path().join("library/a.webm"),
    ) {
        eprintln!("skipped: this system does not let the test create symlinks");
        return;
    }
    assert_eq!(
        judged(&s, 100),
        Err(Refused::Outside),
        "a file link to outside"
    );
    // The library folder itself linked elsewhere.
    let t = with_row("library/secret.webm", FileLocation::Library);
    assert!(symlink(outside.path(), &t.root.path().join("library")));
    assert_eq!(
        judged(&t, 100),
        Err(Refused::Outside),
        "a folder link to outside"
    );
    // A link that stays inside library/ is fine (it resolves to a file there).
    let u = with_row("library/link.webm", FileLocation::Library);
    write(&u, "library/real.webm", b"12345");
    assert!(symlink(
        &u.root.path().join("library/real.webm"),
        &u.root.path().join("library/link.webm")
    ));
    assert!(judged(&u, 100).is_ok());
    // A link from library/ to the data directory's other folders is not.
    let v = with_row("library/link.webm", FileLocation::Library);
    write(&v, "covers/c.webm", b"12345");
    assert!(symlink(
        &v.root.path().join("covers/c.webm"),
        &v.root.path().join("library/link.webm")
    ));
    assert_eq!(judged(&v, 100), Err(Refused::Outside));
}

// ---------- send_file ----------

/// A server and a client session over a roomy pipe, to read what `send_file` sends.
async fn sessions() -> (Session<DuplexStream>, Session<DuplexStream>) {
    let (a, b) = tokio::io::duplex(1 << 22);
    let psk = [9u8; 32];
    let server = async move {
        let mut b = b;
        let h = read_hello(&mut b).await?;
        Session::server(b, &h, "pc", &psk).await
    };
    let (s, c) = tokio::join!(server, Session::client(a, "phone", &psk, false));
    (s.unwrap(), c.unwrap())
}

fn served(path: &Path, size: u64) -> ServedFile {
    ServedFile {
        file: path.to_owned(),
        size,
        container: "webm".into(),
        lufs: Some(-9.5),
        true_peak: None,
        source_id: None,
    }
}

#[tokio::test]
async fn a_file_goes_as_head_chunks_up_to_a_mebibyte_and_the_right_checksum() {
    let dir = tempfile::tempdir().unwrap();
    let body = bytes(FETCH_CHUNK * 2 + 12_345);
    let path = dir.path().join("a.webm");
    std::fs::write(&path, &body).unwrap();
    let (mut server, mut client) = sessions().await;
    let send = send_file(&mut server, Some(served(&path, body.len() as u64)));
    let read = async {
        let Msg::FileHead {
            container,
            size,
            lufs,
            true_peak,
            source_id,
        } = client.recv().await.unwrap()
        else {
            panic!("no head")
        };
        assert_eq!(
            (container.as_str(), size, lufs, true_peak, source_id),
            ("webm", body.len() as u64, Some(-9.5), None, None)
        );
        let (mut got, mut sizes) = (Vec::new(), Vec::new());
        loop {
            match client.recv().await.unwrap() {
                Msg::FileChunk { data } => {
                    let raw = URL_SAFE_NO_PAD.decode(data).unwrap();
                    sizes.push(raw.len());
                    got.extend(raw);
                }
                Msg::FileEnd { sha256 } => break (got, sizes, sha256),
                other => panic!("{other:?}"),
            }
        }
    };
    let (sent, (got, sizes, sum)) = tokio::join!(send, read);
    assert_eq!(sent.unwrap(), body.len() as u64);
    assert_eq!(got, body);
    assert_eq!(sizes, [FETCH_CHUNK, FETCH_CHUNK, 12_345]);
    assert_eq!(sum, sha(&body));
}

#[tokio::test]
async fn chunk_counts_at_the_boundaries_are_exact() {
    for (n, chunks) in [
        (1, 1),
        (FETCH_CHUNK - 1, 1),
        (FETCH_CHUNK, 1),
        (FETCH_CHUNK + 1, 2),
        (2 * FETCH_CHUNK, 2),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.webm");
        std::fs::write(&path, bytes(n)).unwrap();
        let (mut server, mut client) = sessions().await;
        let (sent, count) = tokio::join!(
            send_file(&mut server, Some(served(&path, n as u64))),
            async {
                let mut count = 0;
                loop {
                    match client.recv().await.unwrap() {
                        Msg::FileHead { .. } => {}
                        Msg::FileChunk { .. } => count += 1,
                        Msg::FileEnd { .. } => break count,
                        other => panic!("{other:?}"),
                    }
                }
            }
        );
        assert_eq!((sent.unwrap(), count), (n as u64, chunks), "{n} bytes");
    }
}

#[tokio::test]
async fn no_file_is_answered_not_here() {
    let (mut server, mut client) = sessions().await;
    assert_eq!(send_file(&mut server, None).await.unwrap(), 0);
    assert_eq!(
        client.recv().await.unwrap(),
        Msg::NoFile {
            why: NoFile::NotHere
        }
    );
}

#[tokio::test]
async fn a_file_that_changed_after_the_check_is_not_sent_as_complete() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.webm");
    // Emptied after the check: refused at the open handle.
    std::fs::write(&path, b"").unwrap();
    let (mut server, mut client) = sessions().await;
    assert_eq!(
        send_file(&mut server, Some(served(&path, 100)))
            .await
            .unwrap(),
        0
    );
    assert_eq!(
        client.recv().await.unwrap(),
        Msg::NoFile {
            why: NoFile::NotHere
        }
    );
    // Deleted: an error, nothing sent.
    std::fs::remove_file(&path).unwrap();
    let (mut server, _client) = sessions().await;
    assert!(
        send_file(&mut server, Some(served(&path, 100)))
            .await
            .is_err()
    );
}

// ---------- fetch_into_library over the real handshake ----------

#[tokio::test]
async fn the_phone_gets_an_identical_file_as_its_own_download_with_the_pcs_loudness_and_no_mark() {
    let body = bytes(1_500_000);
    let (pc, phone) = rig(&body).await;
    pc.db
        .write(|t| repo::set_loudness(t, &tid(ID), -13.370000000000001, -0.8123456789))
        .unwrap();
    pc.db
        .write(|t| audio_source::set_file_source(t, &tid(ID), &tid("audioBBBBBB")))
        .unwrap();
    // The phone had marked the track and has no audio for it.
    let mark = Unplayable {
        kind: UnplayableKind::Copyright,
        reason: "removed after a copyright request".into(),
    };
    assert!(
        phone
            .db
            .write({ let m = mark.clone(); move |t| unplayable::mark(t, &tid(ID), &m, repo::now_ms()) })
            .unwrap()
    );
    let before = phone
        .db
        .read(|c| repo::track(c, &tid(ID)))
        .unwrap()
        .unwrap();
    assert_eq!(before.unplayable, Some(mark));

    let (sent, got) = run(&pc, &phone, ID).await;
    assert_eq!(sent.unwrap(), body.len() as u64);
    let got = got.unwrap();
    assert_eq!(
        got,
        Fetched {
            path: format!("library/{ID}~audioBBBBBB.webm"),
            size: body.len() as u64,
            sha256: sha(&body)
        }
    );
    assert_eq!(
        std::fs::read(phone.root.path().join(&got.path)).unwrap(),
        body
    );
    assert_eq!(
        files(phone.root.path()),
        std::slice::from_ref(&got.path),
        "no part file is left"
    );

    let info = row(&phone.db, ID).unwrap();
    assert_eq!(
        (info.path.as_str(), info.container.as_str(), info.location),
        (got.path.as_str(), "webm", FileLocation::Library)
    );
    assert_eq!(
        (info.lufs, info.true_peak),
        (Some(-13.370000000000001), Some(-0.8123456789))
    );
    let t = phone
        .db
        .read(|c| repo::track(c, &tid(ID)))
        .unwrap()
        .unwrap();
    assert_eq!(t.state, TrackState::Downloaded);
    assert_eq!(
        phone
            .db
            .read(|c| audio_source::file_source(c, &tid(ID)))
            .unwrap(),
        Some(tid("audioBBBBBB"))
    );
    assert_eq!(
        phone
            .db
            .read(|c| unplayable::get(c, &tid(ID), repo::now_ms()))
            .unwrap(),
        None,
        "the mark is cleared"
    );
    assert_eq!(t.unplayable, None);
}

#[tokio::test]
async fn a_file_without_a_source_or_loudness_is_stored_as_the_tracks_own() {
    let body = bytes(777);
    let (pc, phone) = rig(&body).await;
    let (sent, got) = run(&pc, &phone, ID).await;
    sent.unwrap();
    assert_eq!(got.unwrap().path, format!("library/{ID}.webm"));
    let info = row(&phone.db, ID).unwrap();
    assert_eq!((info.lufs, info.true_peak), (None, None));
    assert_eq!(
        phone
            .db
            .read(|c| audio_source::file_source(c, &tid(ID)))
            .unwrap(),
        Some(tid(ID))
    );
}

#[tokio::test]
async fn sizes_around_one_chunk_and_a_cache_file_on_the_pc_cross_intact() {
    for n in [1, FETCH_CHUNK - 1, FETCH_CHUNK, FETCH_CHUNK + 1] {
        let body = bytes(n);
        let (pc, phone) = rig(&body).await;
        // The PC holds it as a cache file instead of a download.
        std::fs::remove_file(pc.root.path().join(format!("library/{ID}.webm"))).unwrap();
        put_file(
            &pc,
            ID,
            &format!("cache/{ID}.webm"),
            FileLocation::Cache,
            &body,
        );
        let (sent, got) = run(&pc, &phone, ID).await;
        assert_eq!(sent.unwrap(), n as u64, "{n}");
        let got = got.unwrap();
        assert_eq!(
            std::fs::read(phone.root.path().join(got.path)).unwrap(),
            body,
            "{n}"
        );
    }
}

#[tokio::test]
async fn a_cached_copy_on_the_phone_is_replaced_and_its_file_deleted() {
    let body = bytes(5000);
    let (pc, phone) = rig(&body).await;
    put_file(
        &phone,
        ID,
        &format!("cache/{ID}.webm"),
        FileLocation::Cache,
        b"old cached audio",
    );
    assert_eq!(files(phone.root.path()), [format!("cache/{ID}.webm")]);
    let (sent, got) = run(&pc, &phone, ID).await;
    sent.unwrap();
    let got = got.unwrap();
    assert_eq!(
        files(phone.root.path()),
        std::slice::from_ref(&got.path),
        "the cache file is gone"
    );
    assert_eq!(row(&phone.db, ID).unwrap().path, got.path);
    // Fetching again over the same library file keeps it.
    let (sent, again) = run(&pc, &phone, ID).await;
    sent.unwrap();
    assert_eq!(again.unwrap().path, got.path);
    assert_eq!(files(phone.root.path()), [got.path]);
}

#[tokio::test]
async fn a_pc_without_the_file_answers_not_here_and_nothing_is_written() {
    let body = bytes(100);
    let (pc, phone) = rig(&body).await;
    let mark = Unplayable {
        kind: UnplayableKind::Removed,
        reason: "gone".into(),
    };
    phone
        .db
        .write({ let m = mark.clone(); move |t| unplayable::mark(t, &tid(ID), &m, repo::now_ms()).map(drop) })
        .unwrap();
    // Remote on the PC; broken; a track the PC does not know; the file deleted from disk.
    pc.db
        .write(|t| set_state(t, &tid(ID), TrackState::Remote))
        .unwrap();
    let (sent, got) = run(&pc, &phone, ID).await;
    assert_eq!(sent.unwrap(), 0);
    assert!(matches!(got, Err(FetchFailure::NotHere)), "{got:?}");
    pc.db
        .write(|t| set_state(t, &tid(ID), TrackState::Broken))
        .unwrap();
    assert!(matches!(
        run(&pc, &phone, ID).await.1,
        Err(FetchFailure::NotHere)
    ));
    assert!(matches!(
        run(&pc, &phone, "zzzzzzzzzzz").await.1,
        Err(FetchFailure::NotHere)
    ));
    pc.db
        .write(|t| set_state(t, &tid(ID), TrackState::Downloaded))
        .unwrap();
    std::fs::remove_file(pc.root.path().join(format!("library/{ID}.webm"))).unwrap();
    assert!(matches!(
        run(&pc, &phone, ID).await.1,
        Err(FetchFailure::NotHere)
    ));
    assert_nothing(&phone, ID);
    assert!(
        phone
            .db
            .read(|c| unplayable::get(c, &tid(ID), repo::now_ms()))
            .unwrap()
            .is_some(),
        "the mark stays"
    );
}

#[tokio::test]
async fn an_empty_file_on_the_pc_is_not_sent() {
    let (pc, phone) = rig(b"").await;
    let (sent, got) = run(&pc, &phone, ID).await;
    assert_eq!(sent.unwrap(), 0);
    assert!(matches!(got, Err(FetchFailure::NotHere)), "{got:?}");
    assert_nothing(&phone, ID);
}

#[tokio::test]
async fn a_busy_pc_says_so() {
    let (pc, phone) = rig(&bytes(10)).await;
    let (a, b) = tokio::io::duplex(1 << 16);
    let host = async {
        let Served::Fetch(mut req) = serve(b, &pc.db, None).await.unwrap() else {
            panic!("not a fetch")
        };
        assert_eq!((req.track.as_str(), req.peer_name.is_empty()), (ID, false));
        req.refuse(NoFile::Busy).await
    };
    let (host, got) = tokio::join!(
        host,
        fetch(a, &phone, ID)
    );
    host.unwrap();
    assert!(matches!(got, Err(FetchFailure::Busy)), "{got:?}");
    assert_nothing(&phone, ID);
}

// ---------- a server that misbehaves ----------

/// A PC that, after the handshake, reads `Fetch`, sends `script` and hangs up (or, with `hold`,
/// keeps the line open forever).
async fn scripted(pc: Db, b: DuplexStream, script: Vec<Msg>, hold: bool) -> Result<(), PeerError> {
    let mut b = b;
    let hello = read_hello(&mut b).await?;
    let (key, me) = pc
        .read(|c| {
            Ok((
                peer_store::pairing(c)?.unwrap().key,
                settings::device_id(c)?,
            ))
        })
        .unwrap();
    let mut s = Session::server(b, &hello, &me, &key).await?;
    assert!(matches!(s.recv().await?, Msg::Fetch { .. }));
    for m in script {
        s.send(&m).await?;
    }
    if hold {
        std::future::pending::<()>().await;
    }
    Ok(())
}

fn head(size: u64) -> Msg {
    Msg::FileHead {
        container: "webm".into(),
        size,
        lufs: None,
        true_peak: None,
        source_id: None,
    }
}

fn chunk(raw: &[u8]) -> Msg {
    Msg::FileChunk {
        data: URL_SAFE_NO_PAD.encode(raw),
    }
}

fn end(body: &[u8]) -> Msg {
    Msg::FileEnd { sha256: sha(body) }
}

async fn against(script: Vec<Msg>) -> (Side, Result<Fetched, FetchFailure>) {
    let (pc, phone) = (side(), side());
    pair_up(&pc, &phone).await;
    add_track(&phone.db, ID);
    let (a, b) = tokio::io::duplex(1 << 22);
    let server = tokio::spawn(scripted(pc.db.clone(), b, script, false));
    let got = fetch(a, &phone, ID).await;
    let _ = server.await;
    (phone, got)
}

#[tokio::test]
async fn the_scripted_server_works_when_it_behaves() {
    let body = bytes(3000);
    let (phone, got) = against(vec![
        head(3000),
        chunk(&body[..1000]),
        chunk(&body[1000..]),
        end(&body),
    ])
    .await;
    assert_eq!(got.unwrap().size, 3000);
    assert_eq!(
        std::fs::read(phone.root.path().join(format!("library/{ID}.webm"))).unwrap(),
        body
    );
}

#[tokio::test]
async fn a_wrong_checksum_leaves_no_file_and_no_row() {
    let body = bytes(3000);
    let (phone, got) = against(vec![
        head(3000),
        chunk(&body),
        Msg::FileEnd {
            sha256: sha(b"something else"),
        },
    ])
    .await;
    assert!(
        matches!(got, Err(FetchFailure::Peer(PeerError::Protocol(_)))),
        "{got:?}"
    );
    assert_nothing(&phone, ID);
}

#[tokio::test]
async fn a_corrupt_chunk_leaves_nothing() {
    let body = bytes(3000);
    let mut bad = body.clone();
    bad[1500] ^= 0xff;
    let (phone, got) = against(vec![head(3000), chunk(&bad), end(&body)]).await;
    assert!(got.is_err());
    assert_nothing(&phone, ID);
}

#[tokio::test]
async fn a_short_stream_leaves_nothing() {
    let body = bytes(3000);
    // The checksum is right for what was sent, the length is not what the head said.
    let (phone, got) = against(vec![head(3000), chunk(&body[..2999]), end(&body[..2999])]).await;
    assert!(got.is_err(), "{got:?}");
    assert_nothing(&phone, ID);
}

#[tokio::test]
async fn a_dropped_connection_leaves_nothing() {
    let body = bytes(3000);
    let (phone, got) = against(vec![head(3000), chunk(&body[..1000])]).await;
    assert!(
        matches!(got, Err(FetchFailure::Peer(PeerError::Closed))),
        "{got:?}"
    );
    assert_nothing(&phone, ID);
    let (phone, got) = against(vec![]).await;
    assert!(got.is_err());
    assert_nothing(&phone, ID);
}

#[tokio::test]
async fn more_data_than_announced_or_a_giant_chunk_is_refused() {
    let body = bytes(3000);
    let (phone, got) = against(vec![head(1000), chunk(&body), end(&body)]).await;
    assert!(got.is_err());
    assert_nothing(&phone, ID);
    let big = vec![1u8; FETCH_CHUNK + 1];
    let (phone, got) = against(vec![head(big.len() as u64), chunk(&big), end(&big)]).await;
    assert!(got.is_err(), "a chunk over 1 MiB");
    assert_nothing(&phone, ID);
    let (phone, got) = against(vec![
        head(10),
        Msg::FileChunk {
            data: "!!not base64!!".into(),
        },
    ])
    .await;
    assert!(got.is_err());
    assert_nothing(&phone, ID);
}

#[tokio::test]
async fn an_unexpected_frame_in_the_middle_leaves_nothing() {
    let body = bytes(3000);
    for odd in [
        Msg::Pong,
        Msg::Ack,
        Msg::Unknown,
        head(5),
        Msg::NoFile { why: NoFile::Busy },
    ] {
        let (phone, got) = against(vec![head(3000), chunk(&body[..1000]), odd, end(&body)]).await;
        assert!(got.is_err());
        assert_nothing(&phone, ID);
    }
    let (phone, got) = against(vec![Msg::Pong]).await;
    assert!(got.is_err(), "not a head");
    assert_nothing(&phone, ID);
}

#[tokio::test]
async fn heads_that_would_write_somewhere_else_or_too_much_are_refused() {
    let body = bytes(100);
    let evil = |container: &str, size: u64, source: Option<&str>| Msg::FileHead {
        container: container.into(),
        size,
        lufs: None,
        true_peak: None,
        source_id: source.map(str::to_owned),
    };
    for bad in [
        evil("../../evil", 100, None),
        evil("webm/../../x", 100, None),
        evil("exe", 100, None),
        evil("", 100, None),
        evil("webm", 100, Some("../../x")),
        evil("webm", 100, Some("a/b")),
        evil("webm", 0, None),
        evil("webm", MAX_FETCH_BYTES + 1, None),
        evil("webm", u64::MAX, None),
    ] {
        let (phone, got) = against(vec![bad.clone(), chunk(&body), end(&body)]).await;
        assert!(
            matches!(got, Err(FetchFailure::Peer(PeerError::Protocol(_)))),
            "{bad:?}: {got:?}"
        );
        assert_nothing(&phone, ID);
    }
}

#[tokio::test]
async fn a_track_the_phone_does_not_have_gets_no_file() {
    let body = bytes(100);
    let (pc, phone) = (side(), side());
    pair_up(&pc, &phone).await;
    let (a, b) = tokio::io::duplex(1 << 20);
    let server = tokio::spawn(scripted(
        pc.db.clone(),
        b,
        vec![head(100), chunk(&body), end(&body)],
        false,
    ));
    let got = fetch(a, &phone, ID).await;
    let _ = server.await;
    assert!(
        matches!(got, Err(FetchFailure::Peer(PeerError::Library(_)))),
        "{got:?}"
    );
    assert_nothing(&phone, ID);
}

#[tokio::test]
async fn a_fetch_that_is_given_up_halfway_cleans_up_its_part_file() {
    let body = bytes(3000);
    let (pc, phone) = (side(), side());
    pair_up(&pc, &phone).await;
    add_track(&phone.db, ID);
    let (a, b) = tokio::io::duplex(1 << 20);
    let server = tokio::spawn(scripted(
        pc.db.clone(),
        b,
        vec![head(3000), chunk(&body[..1000])],
        true,
    ));
    let got = tokio::time::timeout(
        Duration::from_millis(500),
        fetch(a, &phone, ID),
    )
    .await;
    assert!(
        got.is_err(),
        "the PC went quiet: the caller's timeout fires"
    );
    server.abort();
    assert_nothing(&phone, ID);
}

// ---------- who may ask, and what the PC reads ----------

#[tokio::test]
async fn an_unpaired_device_is_refused_before_any_request_is_read() {
    let (pc, phone) = rig(&bytes(100)).await;
    // A stranger with the right key material but a device id the PC does not know.
    let stranger = side();
    let p = phone.db.read(peer_store::pairing).unwrap().unwrap();
    stranger
        .db
        .write(move |t| peer_store::save_pairing(t, &p))
        .unwrap();
    add_track(&stranger.db, ID);
    let (a, b) = tokio::io::duplex(1 << 16);
    let (served, got) = tokio::join!(
        serve(b, &pc.db, None),
        fetch(a, &stranger, ID)
    );
    assert!(matches!(served, Err(PeerError::NotPaired)), "{served:?}");
    assert!(
        matches!(
            got,
            Err(FetchFailure::Peer(PeerError::Refused(
                super::super::Refusal::UnknownDevice
            )))
        ),
        "{got:?}"
    );
    assert_nothing(&stranger, ID);
    // Nobody is paired at all (the PC was unpaired): the same.
    pc.db.write(|t| peer_store::remove_pairing(t)).unwrap();
    let (a, b) = tokio::io::duplex(1 << 16);
    let (served, got) = tokio::join!(
        serve(b, &pc.db, None),
        fetch(a, &phone, ID)
    );
    assert!(matches!(served, Err(PeerError::NotPaired)));
    assert!(got.is_err());
    assert_nothing(&phone, ID);
}

#[tokio::test]
async fn a_device_with_the_wrong_key_never_gets_a_fetch_through() {
    let (pc, phone) = rig(&bytes(100)).await;
    phone
        .db
        .write(|t| {
            let mut p = peer_store::pairing(t)?.unwrap();
            p.key[0] ^= 1;
            peer_store::save_pairing(t, &p)
        })
        .unwrap();
    let (a, b) = tokio::io::duplex(1 << 16);
    let (served, got) = tokio::join!(
        serve(b, &pc.db, None),
        fetch(a, &phone, ID)
    );
    assert!(matches!(served, Err(PeerError::BadKey)), "{served:?}");
    assert!(got.is_err());
    assert_nothing(&phone, ID);
}

#[tokio::test]
async fn an_old_pc_is_outdated_before_anything_is_sent() {
    let (pc, phone) = rig(&bytes(100)).await;
    let (a, b) = tokio::io::duplex(1 << 16);
    let (served, got) = tokio::join!(
        serve_rev(b, &pc.db, None, 3, || None),
        fetch(a, &phone, ID)
    );
    assert!(matches!(got, Err(FetchFailure::Outdated)), "{got:?}");
    // The old PC saw a connection that closed after the handshake, not a request.
    assert!(matches!(served, Err(PeerError::Closed)), "{served:?}");
    assert_nothing(&phone, ID);
    let err: AppError = got.unwrap_err().into();
    assert_eq!(err.kind, ErrorKind::Invalid);
}

#[tokio::test]
async fn a_fetch_below_revision_4_is_a_protocol_error() {
    let (pc, phone) = rig(&bytes(100)).await;
    let (key, me) = phone
        .db
        .read(|c| {
            Ok((
                peer_store::pairing(c)?.unwrap().key,
                settings::device_id(c)?,
            ))
        })
        .unwrap();
    let (a, b) = tokio::io::duplex(1 << 16);
    let client = async {
        let mut s = Session::client_rev(a, &me, &key, false, 3).await.unwrap();
        s.send(&Msg::Fetch { track: tid(ID) }).await.unwrap();
    };
    let (served, ()) = tokio::join!(serve(b, &pc.db, None), client);
    assert!(matches!(served, Err(PeerError::Protocol(_))), "{served:?}");
}

#[tokio::test]
async fn a_fetch_naming_a_path_instead_of_an_id_never_reaches_the_host() {
    let (pc, phone) = rig(&bytes(100)).await;
    let (key, me) = phone
        .db
        .read(|c| {
            Ok((
                peer_store::pairing(c)?.unwrap().key,
                settings::device_id(c)?,
            ))
        })
        .unwrap();
    for bad in [
        "../mixtape.db",
        "library/baAsUR851Eg.webm",
        "C:\\Windows\\win.ini",
        "/etc/passwd",
        "",
    ] {
        let (a, b) = tokio::io::duplex(1 << 16);
        let client = async {
            let mut s = Session::client_rev(a, &me, &key, false, REV).await.unwrap();
            s.send(&Msg::Fetch {
                track: TrackId(bad.to_owned()),
            })
            .await
            .unwrap();
        };
        let (served, ()) = tokio::join!(serve(b, &pc.db, None), client);
        assert!(
            matches!(served, Err(PeerError::Protocol(_))),
            "{bad:?}: {served:?}"
        );
    }
}

#[tokio::test]
async fn a_bad_track_id_on_the_client_is_refused_before_dialling() {
    let phone = side();
    let (a, _b) = tokio::io::duplex(1 << 16);
    let got = fetch_into_library(a, &phone.db, phone.root.path(), &TrackId("../x".into())).await;
    assert!(
        matches!(got, Err(FetchFailure::Peer(PeerError::Protocol(_)))),
        "{got:?}"
    );
    assert_nothing(&phone, ID);
}

#[tokio::test]
async fn an_unpaired_phone_gets_not_paired_without_dialling() {
    let phone = side();
    let (a, _b) = tokio::io::duplex(1 << 16);
    let got = fetch(a, &phone, ID).await;
    assert!(
        matches!(got, Err(FetchFailure::Peer(PeerError::NotPaired))),
        "{got:?}"
    );
}

#[tokio::test]
async fn a_pc_row_that_points_outside_is_not_sent_end_to_end() {
    let (pc, phone) = rig(&bytes(100)).await;
    write(&pc, "secret.webm", b"top secret");
    for path in ["../secret.webm", "secret.webm", "library/../secret.webm"] {
        set_path(&pc, path);
        let (sent, got) = run(&pc, &phone, ID).await;
        assert_eq!(sent.unwrap(), 0, "{path}");
        assert!(matches!(got, Err(FetchFailure::NotHere)), "{path}: {got:?}");
    }
    assert_nothing(&phone, ID);
}

#[test]
fn failures_have_texts_and_app_error_kinds() {
    for (f, kind) in [
        (FetchFailure::NotHere, ErrorKind::NotFound),
        (FetchFailure::Busy, ErrorKind::Invalid),
        (FetchFailure::Outdated, ErrorKind::Invalid),
        (
            FetchFailure::Io(std::io::Error::other("disk")),
            ErrorKind::Storage,
        ),
        (FetchFailure::Peer(PeerError::Closed), ErrorKind::Network),
    ] {
        let text = f.to_string();
        assert!(!text.is_empty());
        let e: AppError = f.into();
        assert_eq!(e.kind, kind, "{text}");
    }
    assert!(matches!(
        FetchFailure::from(PeerError::Outdated),
        FetchFailure::Outdated
    ));
}

/// Windows without the symlink privilege still has directory junctions (`mklink /J`), which
/// resolve like a folder link: the library folder pointing outside must be refused.
#[cfg(windows)]
#[test]
fn a_junction_out_of_the_data_directory_is_refused() {
    let outside = tempfile::tempdir().unwrap();
    std::fs::write(outside.path().join("secret.webm"), b"top secret").unwrap();
    let s = with_row("library/secret.webm", FileLocation::Library);
    let link = s.root.path().join("library");
    let made = std::process::Command::new("cmd")
        .args(["/C", "mklink", "/J"])
        .arg(&link)
        .arg(outside.path())
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false);
    assert!(made, "mklink /J needs no privilege");
    assert_eq!(judged(&s, 100), Err(Refused::Outside));
    // The same row through a real folder is served: only the link made the difference.
    let t = with_row("library/secret.webm", FileLocation::Library);
    write(&t, "library/secret.webm", b"top secret");
    assert!(judged(&t, 100).is_ok());
}

// ---------- gaps found by mutation checks (spec 017) ----------

/// A directory link that needs no privilege: a symlink on Unix, a junction on Windows.
fn link_dir(target: &Path, link: &Path) -> bool {
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(target, link).is_ok()
    }
    #[cfg(windows)]
    {
        std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(link)
            .arg(target)
            .output()
            .is_ok_and(|o| o.status.success())
    }
}

#[test]
fn a_library_folder_linked_to_another_folder_of_the_data_directory_is_refused() {
    // `library` points at `covers`: the file is inside the data directory, but not in `library/`.
    let s = with_row("library/c.webm", FileLocation::Library);
    write(&s, "covers/c.webm", b"12345");
    if !link_dir(&s.root.path().join("covers"), &s.root.path().join("library")) {
        eprintln!("skipped: this system does not let the test create directory links");
        return;
    }
    assert_eq!(judged(&s, 100), Err(Refused::Outside));
    // The cache folder linked to library/ does not make a library file servable as cache either.
    let t = with_row("cache/a.webm", FileLocation::Cache);
    write(&t, "library/a.webm", b"12345");
    if link_dir(&t.root.path().join("library"), &t.root.path().join("cache")) {
        assert_eq!(judged(&t, 100), Err(Refused::Outside));
    }
}

#[test]
fn a_head_is_checked_at_its_edges_and_loudness_must_be_finite() {
    let head = |size: u64, lufs: Option<f64>, peak: Option<f64>| Head {
        container: "webm".into(),
        size,
        lufs,
        true_peak: peak,
        source_id: None,
    };
    let id = tid(ID);
    assert!(head(0, None, None).checked(&id).is_err(), "empty");
    assert_eq!(head(1, None, None).checked(&id).unwrap().size, 1);
    assert_eq!(
        head(MAX_FETCH_BYTES, None, None).checked(&id).unwrap().size,
        MAX_FETCH_BYTES,
        "exactly the limit"
    );
    assert!(head(MAX_FETCH_BYTES + 1, None, None).checked(&id).is_err());
    let ok = head(5, Some(-9.0), Some(-1.0)).checked(&id).unwrap();
    assert_eq!((ok.lufs, ok.true_peak), (Some(-9.0), Some(-1.0)));
    let bad = head(5, Some(f64::NAN), Some(f64::INFINITY)).checked(&id).unwrap();
    assert_eq!((bad.lufs, bad.true_peak), (None, None), "not finite: dropped");
}

#[tokio::test]
async fn an_empty_file_announced_and_ended_leaves_nothing() {
    // A head of size 0 with a matching empty checksum is consistent, and still not a file.
    let (phone, got) = against(vec![head(0), end(&[])]).await;
    assert!(
        matches!(got, Err(FetchFailure::Peer(PeerError::Protocol(_)))),
        "{got:?}"
    );
    assert_nothing(&phone, ID);
}

#[tokio::test]
async fn another_pc_answering_is_refused() {
    let (pc, phone) = (side(), side());
    pair_up(&pc, &phone).await;
    add_track(&phone.db, ID);
    let body = bytes(100);
    let (a, mut b) = tokio::io::duplex(1 << 20);
    // The right key (a PC that knows the secret) but another device id.
    let db = pc.db.clone();
    let server = tokio::spawn(async move {
        let hello = read_hello(&mut b).await?;
        let key = db.read(|c| Ok(peer_store::pairing(c)?.unwrap().key)).unwrap();
        let mut s = Session::server(b, &hello, "some-other-pc", &key).await?;
        let _ = s.recv().await?;
        for m in [head(100), chunk(&body), end(&body)] {
            s.send(&m).await?;
        }
        Ok::<(), PeerError>(())
    });
    let got = fetch(a, &phone, ID).await;
    let _ = server.await;
    assert!(
        matches!(got, Err(FetchFailure::Peer(PeerError::Protocol(_)))),
        "{got:?}"
    );
    assert_nothing(&phone, ID);
}

#[tokio::test]
async fn a_replaced_copy_with_a_path_that_leaves_the_data_directory_is_not_deleted() {
    let body = bytes(2000);
    let (pc, phone) = rig(&body).await;
    put_file(
        &phone,
        ID,
        &format!("cache/{ID}.webm"),
        FileLocation::Cache,
        b"old cached audio",
    );
    // A damaged row: the path climbs out of `cache/` to a file that is not the track's.
    std::fs::write(phone.root.path().join("victim.webm"), b"not yours").unwrap();
    set_path(&phone, "cache/../victim.webm");
    let (sent, got) = run(&pc, &phone, ID).await;
    sent.unwrap();
    got.unwrap();
    assert_eq!(
        std::fs::read(phone.root.path().join("victim.webm")).unwrap(),
        b"not yours"
    );
}
