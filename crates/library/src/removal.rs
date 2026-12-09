//! «Remove from library» (spec 008, US2): the track's file goes to `trash/` for the undo
//! window, the file record goes, the track becomes `remote`, and a tombstone keeps every
//! passive path (sync, autosave) from bringing it back. The track row, like, playlists, plays
//! and analysis stay. Only an explicit user action clears the tombstone: `jobs::enqueue` with
//! source `manual`, `cache_lru::promote_for` with `Manual` or `Like`, or [`clear`] for a
//! collection download.
//!
//! Files are only ever touched under the data root's `library/`, `cache/` and `trash/`: a path
//! in a record that points anywhere else is left alone.

use crate::{Error, Result};
use mixtape_core::TrackId;
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::path::{Component, Path};

/// How long a removed track's file stays recoverable in `trash/`.
pub const UNDO_WINDOW_MS: i64 = 10 * 60 * 1000;

const TRASH: &str = "trash";

/// What the caller must still do after a removal.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Removed {
    /// A download job of the track that is running: its id, to cancel (its row stays until
    /// the downloader finishes it). Queued, paused and failed jobs are already dropped.
    pub running_job: Option<i64>,
}

/// The `media_files` row, kept for undo.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct SavedMedia {
    path: String,
    container: String,
    itag: Option<i64>,
    size_bytes: i64,
    sample_rate: Option<i64>,
    loudness_db: Option<f64>,
    lufs: Option<f64>,
    true_peak: Option<f64>,
    last_access: i64,
    location: String,
    source_id: Option<String>,
}

/// `path` is a plain relative path `<dir>/<name>…` with `<dir>` one of `dirs`: no `..`, no
/// drive, not absolute.
pub(crate) fn safe_relative(path: &str, dirs: &[&str]) -> bool {
    let mut parts = Path::new(path).components();
    let Some(Component::Normal(first)) = parts.next() else {
        return false;
    };
    if !dirs.iter().any(|d| first == std::ffi::OsStr::new(d)) {
        return false;
    }
    let mut rest = 0;
    for part in parts {
        if !matches!(part, Component::Normal(_)) {
            return false;
        }
        rest += 1;
    }
    rest > 0
}

/// Whether the track has a tombstone.
pub fn is_removed(conn: &Connection, id: &TrackId) -> Result<bool> {
    let mut stmt = conn.prepare_cached("SELECT 1 FROM removed_tracks WHERE track_id = ?1")?;
    Ok(stmt.exists([id.as_str()])?)
}

/// «Remove from library» is offered: the track is `downloaded` or `broken` and is not a local
/// import (`local…`; those files are the user's own).
pub fn can_remove(conn: &Connection, id: &TrackId) -> Result<bool> {
    if id.as_str().starts_with("local") {
        return Ok(false);
    }
    let state: Option<String> = conn
        .query_row(
            "SELECT state FROM tracks WHERE id = ?1",
            [id.as_str()],
            |r| r.get(0),
        )
        .optional()?;
    Ok(matches!(state.as_deref(), Some("downloaded" | "broken")))
}

/// Deletes the tombstones of `ids` (collection download, a fresh like). Returns how many there
/// were. A trash file left behind is deleted by the next [`purge_trash`].
pub fn clear(conn: &Connection, ids: &[TrackId]) -> Result<usize> {
    let mut stmt = conn.prepare_cached("DELETE FROM removed_tracks WHERE track_id = ?1")?;
    let mut n = 0;
    for id in ids {
        n += stmt.execute([id.as_str()])?;
    }
    Ok(n)
}

fn move_file(from: &Path, to: &Path) -> std::io::Result<()> {
    if std::fs::rename(from, to).is_ok() {
        return Ok(());
    }
    std::fs::copy(from, to)?;
    if let Err(e) = std::fs::remove_file(from) {
        tracing::warn!(from = %from.display(), error = %e, "source file left behind after a move");
    }
    Ok(())
}

/// Runs `f` inside a savepoint, so it is all or nothing whether or not the caller is already
/// in a transaction.
fn atomically<T>(conn: &Connection, f: impl FnOnce() -> Result<T>) -> Result<T> {
    conn.execute_batch("SAVEPOINT removal")?;
    match f() {
        Ok(v) => {
            conn.execute_batch("RELEASE removal")?;
            Ok(v)
        }
        Err(e) => {
            let _ = conn.execute_batch("ROLLBACK TO removal; RELEASE removal");
            Err(e)
        }
    }
}

/// Removes the track from the library: file to `trash/<name>` (only a file under `library/` or
/// `cache/`; a missing file is fine), file record deleted, state `remote`, queued, paused and
/// failed download jobs dropped, tombstone written with what undo needs. The file moves first;
/// if the database part fails it is moved back and the error returned. Errors for a track that
/// is not [`can_remove`].
pub fn remove(conn: &Connection, root: &Path, id: &TrackId, now: i64) -> Result<Removed> {
    if !can_remove(conn, id)? {
        return Err(Error::Other(format!(
            "track {id} cannot be removed from the library"
        )));
    }
    let saved: Option<SavedMedia> = conn
        .query_row(
            "SELECT path, container, itag, size_bytes, sample_rate, loudness_db, lufs, true_peak,
                    last_access, location, source_id FROM media_files WHERE track_id = ?1",
            [id.as_str()],
            |r| {
                Ok(SavedMedia {
                    path: r.get(0)?,
                    container: r.get(1)?,
                    itag: r.get(2)?,
                    size_bytes: r.get(3)?,
                    sample_rate: r.get(4)?,
                    loudness_db: r.get(5)?,
                    lufs: r.get(6)?,
                    true_peak: r.get(7)?,
                    last_access: r.get(8)?,
                    location: r.get(9)?,
                    source_id: r.get(10)?,
                })
            },
        )
        .optional()?;

    // (original path, trash path, relative trash path)
    let mut moved = None;
    if let Some(m) = &saved {
        if !safe_relative(&m.path, &["library", "cache"]) {
            tracing::warn!(%id, path = %m.path, "media path outside library/ and cache/: file left alone");
        } else if root.join(&m.path).is_file() {
            let name = Path::new(&m.path)
                .file_name()
                .map(|n| n.to_string_lossy().into_owned());
            let name = name.unwrap_or_else(|| id.as_str().to_owned());
            let rel = format!("{TRASH}/{name}");
            let (from, to) = (root.join(&m.path), root.join(&rel));
            std::fs::create_dir_all(root.join(TRASH))?;
            if to.exists() {
                std::fs::remove_file(&to)?;
            }
            move_file(&from, &to)?;
            moved = Some((from, to, rel));
        }
    }

    let trash_path = moved.as_ref().map(|(_, _, rel)| rel.clone());
    let media_json = match (&saved, &trash_path) {
        (Some(m), Some(_)) => Some(serde_json::to_string(m)?),
        _ => None,
    };
    let db_part = atomically(conn, || {
        let running_job: Option<i64> = conn
            .query_row(
                "SELECT id FROM download_jobs WHERE track_id = ?1 AND status = 'running' ORDER BY id LIMIT 1",
                [id.as_str()],
                |r| r.get(0),
            )
            .optional()?;
        conn.execute("DELETE FROM media_files WHERE track_id = ?1", [id.as_str()])?;
        conn.execute(
            "UPDATE tracks SET state = 'remote' WHERE id = ?1",
            [id.as_str()],
        )?;
        conn.execute(
            "DELETE FROM download_jobs WHERE track_id = ?1 AND status IN ('queued', 'paused', 'failed')",
            [id.as_str()],
        )?;
        conn.execute(
            "INSERT INTO removed_tracks(track_id, removed_at, trash_path, media) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(track_id) DO UPDATE SET removed_at = excluded.removed_at,
                trash_path = excluded.trash_path, media = excluded.media",
            params![id.as_str(), now, trash_path, media_json],
        )?;
        Ok(Removed { running_job })
    });
    match db_part {
        Ok(removed) => Ok(removed),
        Err(e) => {
            if let Some((from, to, _)) = &moved
                && let Err(back) = move_file(to, from)
            {
                tracing::error!(%id, error = %back, "removed file could not be moved back");
            }
            Err(e)
        }
    }
}

/// Undo: moves the trash file back, re-inserts the file record (loudness and all), makes the
/// track `downloaded` again and deletes the tombstone. `false` (nothing changed) when it cannot
/// be undone: no trash file (purged, never had one), no tombstone (a download cleared it), the
/// track no longer `remote` or already has a file again, or the old path is taken.
pub fn restore(conn: &Connection, root: &Path, id: &TrackId) -> Result<bool> {
    let row: Option<(Option<String>, Option<String>)> = conn
        .query_row(
            "SELECT trash_path, media FROM removed_tracks WHERE track_id = ?1",
            [id.as_str()],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let Some((Some(trash), Some(media))) = row else {
        return Ok(false);
    };
    let m: SavedMedia = serde_json::from_str(&media)?;
    if !safe_relative(&trash, &[TRASH]) || !safe_relative(&m.path, &["library", "cache"]) {
        return Ok(false);
    }
    let state: Option<String> = conn
        .query_row(
            "SELECT state FROM tracks WHERE id = ?1",
            [id.as_str()],
            |r| r.get(0),
        )
        .optional()?;
    let has_file: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM media_files WHERE track_id = ?1)",
        [id.as_str()],
        |r| r.get(0),
    )?;
    if state.as_deref() != Some("remote") || has_file {
        return Ok(false);
    }
    let (from, to) = (root.join(&trash), root.join(&m.path));
    if !from.is_file() || to.exists() {
        return Ok(false);
    }
    if let Some(dir) = to.parent() {
        std::fs::create_dir_all(dir)?;
    }
    move_file(&from, &to)?;
    let db_part = atomically(conn, || {
        conn.execute(
            "INSERT INTO media_files(track_id, path, container, itag, size_bytes, sample_rate, loudness_db,
                                     lufs, true_peak, last_access, location, source_id)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
            params![
                id.as_str(),
                m.path,
                m.container,
                m.itag,
                m.size_bytes,
                m.sample_rate,
                m.loudness_db,
                m.lufs,
                m.true_peak,
                m.last_access,
                m.location,
                m.source_id
            ],
        )?;
        let state = if m.location == "library" {
            "downloaded"
        } else {
            "cached"
        };
        conn.execute(
            "UPDATE tracks SET state = ?2, added_at = COALESCE(added_at, ?3) WHERE id = ?1",
            params![id.as_str(), state, crate::repo::now_ms()],
        )?;
        conn.execute(
            "DELETE FROM removed_tracks WHERE track_id = ?1",
            [id.as_str()],
        )?;
        Ok(())
    });
    if let Err(e) = db_part {
        if let Err(back) = move_file(&to, &from) {
            tracing::error!(%id, error = %back, "restored file could not be moved back to the trash");
        }
        return Err(e);
    }
    Ok(true)
}

/// Deletes the trash files of tombstones older than `older_than_ms` (`0` or less: all) and any
/// file in `trash/` no tombstone points to, and clears the tombstones' `trash_path` and
/// `media`; the tombstones themselves stay. Returns how many files were deleted. A file that
/// cannot be deleted stays referenced and is tried again next time.
pub fn purge_trash(conn: &Connection, root: &Path, older_than_ms: i64, now: i64) -> Result<usize> {
    let due: Vec<(String, String)> = conn
        .prepare(
            "SELECT track_id, trash_path FROM removed_tracks
             WHERE trash_path IS NOT NULL AND (?2 <= 0 OR removed_at <= ?1 - ?2)",
        )?
        .query_map(params![now, older_than_ms], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    let mut deleted = 0;
    for (track, trash) in due {
        if safe_relative(&trash, &[TRASH]) {
            match std::fs::remove_file(root.join(&trash)) {
                Ok(()) => deleted += 1,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => {
                    tracing::warn!(%track, %trash, error = %e, "trash file not deleted");
                    continue;
                }
            }
        }
        conn.execute(
            "UPDATE removed_tracks SET trash_path = NULL, media = NULL WHERE track_id = ?1",
            [&track],
        )?;
    }
    let referenced: HashSet<std::ffi::OsString> = conn
        .prepare("SELECT trash_path FROM removed_tracks WHERE trash_path IS NOT NULL")?
        .query_map([], |r| r.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?
        .iter()
        .filter_map(|p| Path::new(p).file_name().map(|n| n.to_owned()))
        .collect();
    if let Ok(entries) = std::fs::read_dir(root.join(TRASH)) {
        for entry in entries.filter_map(|e| e.ok()) {
            if entry.file_type().is_ok_and(|t| t.is_file())
                && !referenced.contains(&entry.file_name())
            {
                match std::fs::remove_file(entry.path()) {
                    Ok(()) => deleted += 1,
                    Err(e) => {
                        tracing::warn!(file = %entry.path().display(), error = %e, "orphan trash file not deleted")
                    }
                }
            }
        }
    }
    Ok(deleted)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Db;
    use crate::audio_source;
    use crate::cache_lru::{self, Promote};
    use crate::jobs::{self, JobStatus};
    use crate::repo::tests::{db as new_db, meta};
    use crate::repo::{
        FileLocation, MediaFile, media_file, put_media_file, set_liked, set_loudness, track,
        upsert_track,
    };
    use mixtape_core::TrackState;

    const NOW: i64 = 1_000_000_000;
    const A: &str = "trackAAAAAA";
    const B: &str = "trackBBBBBB";

    fn id(s: &str) -> TrackId {
        TrackId::from(s)
    }

    /// A downloaded, liked, analysed track with a file in `library/` and a playlist entry.
    fn downloaded(dir: &Path, db: &Db, track_id: &str) {
        let rel = format!("library/{track_id}.webm");
        std::fs::create_dir_all(dir.join("library")).unwrap();
        std::fs::write(dir.join(&rel), b"audio-bytes").unwrap();
        let tid = track_id.to_owned();
        db.write(move |t| {
            upsert_track(t, &meta(&tid, "Song", ("UCa", "Band"), None))?;
            set_liked(t, &id(&tid), true)?;
            put_media_file(
                t,
                &MediaFile {
                    track_id: id(&tid),
                    path: rel,
                    container: "webm".into(),
                    itag: Some(251),
                    size_bytes: 11,
                    sample_rate: Some(48_000),
                    location: FileLocation::Library,
                },
            )?;
            set_loudness(t, &id(&tid), -9.5, -0.4)?;
            t.execute(
                "INSERT INTO track_analysis(track_id, version, bpm, beat_ms, start_ms, end_ms, intro_end_ms,
                    outro_start_ms, analyzed_at) VALUES (?1, 1, 120, 500, 0, 1000, 100, 900, 1)",
                [&tid],
            )?;
            t.execute("INSERT OR IGNORE INTO playlists(id, title, origin) VALUES ('pl', 'P', 'local')", [])?;
            t.execute("INSERT INTO playlist_items(playlist_id, position, track_id) SELECT 'pl', COALESCE(MAX(position) + 1, 0), ?1 FROM playlist_items WHERE playlist_id = 'pl'", [&tid])?;
            Ok(())
        })
        .unwrap();
    }

    fn state(db: &Db, i: &str) -> TrackState {
        db.read(|c| track(c, &id(i))).unwrap().unwrap().state
    }

    fn rm(db: &Db, root: &Path, i: &str) -> Result<Removed> {
        let (root, i) = (root.to_owned(), id(i));
        db.write(move |t| remove(t, &root, &i, NOW))
    }

    fn restore_(db: &Db, root: &Path, i: &str) -> Result<bool> {
        let (root, i) = (root.to_owned(), id(i));
        db.write(move |t| restore(t, &root, &i))
    }

    fn purge(db: &Db, root: &Path, older: i64, now: i64) -> Result<usize> {
        let root = root.to_owned();
        db.write(move |t| purge_trash(t, &root, older, now))
    }

    fn count(db: &Db, q: &'static str) -> i64 {
        db.read(move |c| Ok(c.query_row(q, [], |r| r.get(0))?))
            .unwrap()
    }

    #[test]
    fn remove_downloaded_moves_the_file_and_keeps_the_rest() {
        let (dir, db) = new_db();
        let root = dir.path();
        downloaded(root, &db, A);
        // A replacement download is running for it.
        let running = db
            .write(|t| {
                let job = jobs::enqueue_replace(t, &id(A), "audio")?.unwrap();
                jobs::mark_running(t, job)?;
                Ok(job)
            })
            .unwrap();

        let removed = rm(&db, root, A).unwrap();
        assert_eq!(
            removed,
            Removed {
                running_job: Some(running)
            }
        );
        assert!(!root.join("library/trackAAAAAA.webm").exists());
        assert_eq!(
            std::fs::read(root.join("trash/trackAAAAAA.webm")).unwrap(),
            b"audio-bytes"
        );
        assert!(db.read(|c| media_file(c, &id(A))).unwrap().is_none());
        assert_eq!(state(&db, A), TrackState::Remote);
        assert!(db.read(|c| is_removed(c, &id(A))).unwrap());
        // Kept: the track, like, playlist entry, analysis. The running job's row stays for the caller.
        let t = db.read(|c| track(c, &id(A))).unwrap().unwrap();
        assert!(t.liked);
        assert_eq!(count(&db, "SELECT COUNT(*) FROM playlist_items"), 1);
        assert_eq!(count(&db, "SELECT COUNT(*) FROM track_analysis"), 1);
        assert_eq!(
            count(
                &db,
                "SELECT COUNT(*) FROM download_jobs WHERE status = 'running'"
            ),
            1
        );
        let (trash, media): (Option<String>, Option<String>) = db
            .read(|c| {
                Ok(c.query_row(
                    "SELECT trash_path, media FROM removed_tracks WHERE track_id = ?1",
                    [A],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )?)
            })
            .unwrap();
        assert_eq!(trash.as_deref(), Some("trash/trackAAAAAA.webm"));
        assert!(media.unwrap().contains("library/trackAAAAAA.webm"));
        // No longer removable, and a second removal is refused.
        assert!(!db.read(|c| can_remove(c, &id(A))).unwrap());
        assert!(rm(&db, root, A).is_err());
    }

    #[test]
    fn queued_paused_and_failed_jobs_are_dropped() {
        let (dir, db) = new_db();
        for (n, status) in ["queued", "paused", "failed"].into_iter().enumerate() {
            let tid = format!("trackJOB{n:04}");
            downloaded(dir.path(), &db, &tid);
            db.write(move |t| {
                t.execute(
                    "INSERT INTO download_jobs(track_id, source, status, updated_at) VALUES (?1, 's', ?2, 1)",
                    params![tid, status],
                )?;
                Ok(())
            })
            .unwrap();
        }
        // A done job is history and stays.
        downloaded(dir.path(), &db, B);
        db.write(|t| {
            t.execute("INSERT INTO download_jobs(track_id, source, status, updated_at) VALUES (?1, 's', 'done', 1)", [B])?;
            Ok(())
        })
        .unwrap();
        for n in 0..3 {
            let removed = rm(&db, dir.path(), &format!("trackJOB{n:04}")).unwrap();
            assert_eq!(removed.running_job, None);
        }
        rm(&db, dir.path(), B).unwrap();
        assert_eq!(
            count(
                &db,
                "SELECT COUNT(*) FROM download_jobs WHERE status != 'done'"
            ),
            0
        );
        assert_eq!(
            count(
                &db,
                "SELECT COUNT(*) FROM download_jobs WHERE status = 'done'"
            ),
            1
        );
    }

    #[test]
    fn remove_broken_has_nothing_to_delete() {
        let (dir, db) = new_db();
        let root = dir.path();
        downloaded(root, &db, A);
        std::fs::remove_file(root.join("library/trackAAAAAA.webm")).unwrap();
        db.write(|t| crate::repo::set_state(t, &id(A), TrackState::Broken))
            .unwrap();
        assert!(db.read(|c| can_remove(c, &id(A))).unwrap());
        rm(&db, root, A).unwrap();
        assert_eq!(state(&db, A), TrackState::Remote);
        assert!(db.read(|c| media_file(c, &id(A))).unwrap().is_none());
        let trash: Option<String> = db
            .read(|c| {
                Ok(c.query_row(
                    "SELECT trash_path FROM removed_tracks WHERE track_id = ?1",
                    [A],
                    |r| r.get(0),
                )?)
            })
            .unwrap();
        assert_eq!(trash, None);
        assert!(
            !root.join("trash").exists()
                || std::fs::read_dir(root.join("trash"))
                    .unwrap()
                    .next()
                    .is_none()
        );
        // Nothing to undo.
        assert!(!restore_(&db, root, A).unwrap());
        // A broken track without any record at all is fine too.
        downloaded(root, &db, B);
        db.write(|t| {
            t.execute("DELETE FROM media_files WHERE track_id = ?1", [B])?;
            crate::repo::set_state(t, &id(B), TrackState::Broken)
        })
        .unwrap();
        rm(&db, root, B).unwrap();
        assert!(db.read(|c| is_removed(c, &id(B))).unwrap());
    }

    #[test]
    fn local_imports_and_other_states_are_refused() {
        let (dir, db) = new_db();
        let root = dir.path();
        let local = "local0123456789ab";
        downloaded(root, &db, local);
        assert!(!db.read(|c| can_remove(c, &id(local))).unwrap());
        assert!(rm(&db, root, local).is_err());
        // Nothing changed: the file, the record, the state.
        assert!(root.join(format!("library/{local}.webm")).is_file());
        assert!(db.read(|c| media_file(c, &id(local))).unwrap().is_some());
        assert_eq!(state(&db, local), TrackState::Downloaded);
        assert!(!db.read(|c| is_removed(c, &id(local))).unwrap());
        // A remote or cached track and an unknown one are not removable.
        db.write(|t| upsert_track(t, &meta(A, "S", ("UCa", "B"), None)))
            .unwrap();
        assert!(!db.read(|c| can_remove(c, &id(A))).unwrap());
        db.write(|t| crate::repo::set_state(t, &id(A), TrackState::Cached))
            .unwrap();
        assert!(!db.read(|c| can_remove(c, &id(A))).unwrap());
        assert!(!db.read(|c| can_remove(c, &id("nothere0000"))).unwrap());
        // An SoundCloud-style id (not local) can be removed.
        let sc = "sc0123456789abcdef";
        downloaded(root, &db, sc);
        assert!(db.read(|c| can_remove(c, &id(sc))).unwrap());
    }

    #[test]
    fn a_file_outside_the_data_folder_is_never_moved() {
        let (dir, db) = new_db();
        let root = dir.path().join("data");
        std::fs::create_dir_all(&root).unwrap();
        let outside = dir.path().join("precious.webm");
        std::fs::write(&outside, b"mine").unwrap();
        std::fs::create_dir_all(root.join("covers")).unwrap();
        std::fs::write(root.join("covers/c.webm"), b"cover").unwrap();
        let abs = outside.to_string_lossy().into_owned();
        let paths = [
            ("trackOUT0001", "../precious.webm".to_owned()),
            ("trackOUT0002", abs),
            ("trackOUT0003", "covers/c.webm".to_owned()),
            ("trackOUT0004", "library/../../precious.webm".to_owned()),
            ("trackOUT0005", "library".to_owned()),
            ("trackOUT0006", "trash/x.webm".to_owned()),
        ];
        for (tid, path) in &paths {
            let (tid, path) = (tid.to_string(), path.clone());
            db.write(move |t| {
                upsert_track(t, &meta(&tid, "S", ("UCa", "B"), None))?;
                t.execute(
                    "INSERT INTO media_files(track_id, path, container, size_bytes, last_access, location)
                     VALUES (?1, ?2, 'webm', 4, 1, 'library')",
                    params![tid, path],
                )?;
                crate::repo::set_state(t, &id(&tid), TrackState::Downloaded)
            })
            .unwrap();
        }
        for (tid, _) in &paths {
            rm(&db, &root, tid).unwrap();
            assert_eq!(state(&db, tid), TrackState::Remote, "{tid}");
            assert!(db.read(|c| is_removed(c, &id(tid))).unwrap());
        }
        assert_eq!(std::fs::read(&outside).unwrap(), b"mine");
        assert_eq!(std::fs::read(root.join("covers/c.webm")).unwrap(), b"cover");
        assert!(
            !root.join("trash").exists()
                || std::fs::read_dir(root.join("trash"))
                    .unwrap()
                    .next()
                    .is_none()
        );
        // Nothing to undo for them.
        assert!(
            !restore_(&db, &root, "trackOUT0001")
                .unwrap()
        );
    }

    #[test]
    fn restore_brings_everything_back_within_the_window() {
        let (dir, db) = new_db();
        let root = dir.path();
        downloaded(root, &db, A);
        let before = db.read(|c| media_file(c, &id(A))).unwrap().unwrap();
        rm(&db, root, A).unwrap();

        let r = restore_(&db, root, A).unwrap();
        assert!(r);
        assert_eq!(
            std::fs::read(root.join("library/trackAAAAAA.webm")).unwrap(),
            b"audio-bytes"
        );
        assert!(!root.join("trash/trackAAAAAA.webm").exists());
        let after = db.read(|c| media_file(c, &id(A))).unwrap().unwrap();
        assert_eq!(
            (after.path, after.container, after.location),
            (before.path, before.container, before.location)
        );
        assert_eq!((after.lufs, after.true_peak), (Some(-9.5), Some(-0.4)));
        assert_eq!(state(&db, A), TrackState::Downloaded);
        assert!(!db.read(|c| is_removed(c, &id(A))).unwrap());
        assert_eq!(count(&db, "SELECT COUNT(*) FROM track_analysis"), 1);
        assert_eq!(count(&db, "SELECT sample_rate FROM media_files"), 48_000);
        assert_eq!(count(&db, "SELECT itag FROM media_files"), 251);
        // Undone once: nothing more to undo.
        assert!(!restore_(&db, root, A).unwrap());
        // And it can be removed again.
        rm(&db, root, A).unwrap();
        assert!(root.join("trash/trackAAAAAA.webm").is_file());
    }

    #[test]
    fn restore_keeps_the_file_source() {
        let (dir, db) = new_db();
        let root = dir.path();
        downloaded(root, &db, A);
        db.write(|t| upsert_track(t, &meta(B, "S", ("UCa", "B"), None)))
            .unwrap();
        db.write(|t| audio_source::set_file_source(t, &id(A), &id(B)))
            .unwrap();
        rm(&db, root, A).unwrap();
        assert!(restore_(&db, root, A).unwrap());
        assert_eq!(
            db.read(|c| audio_source::file_source(c, &id(A))).unwrap(),
            Some(id(B))
        );
    }

    #[test]
    fn restore_after_purge_is_refused_and_the_tombstone_stays() {
        let (dir, db) = new_db();
        let root = dir.path();
        downloaded(root, &db, A);
        rm(&db, root, A).unwrap();
        let n = purge(&db, root, 0, NOW + 1).unwrap();
        assert_eq!(n, 1);
        assert!(!root.join("trash/trackAAAAAA.webm").exists());
        assert!(!restore_(&db, root, A).unwrap());
        // The tombstone stays, without trash path and media.
        assert!(db.read(|c| is_removed(c, &id(A))).unwrap());
        let (trash, media): (Option<String>, Option<String>) = db
            .read(|c| {
                Ok(c.query_row(
                    "SELECT trash_path, media FROM removed_tracks WHERE track_id = ?1",
                    [A],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )?)
            })
            .unwrap();
        assert_eq!((trash, media), (None, None));
        assert_eq!(state(&db, A), TrackState::Remote);
        // It still blocks the sync.
        assert_eq!(
            db.write(|t| jobs::enqueue(t, &id(A), "liked")).unwrap(),
            None
        );
    }

    #[test]
    fn restore_after_a_redownload_is_refused() {
        let (dir, db) = new_db();
        let root = dir.path();
        downloaded(root, &db, A);
        rm(&db, root, A).unwrap();
        // «Download» clears the tombstone: nothing to restore, the trash file is an orphan.
        assert!(
            db.write(|t| jobs::enqueue(t, &id(A), "manual"))
                .unwrap()
                .is_some()
        );
        assert!(!db.read(|c| is_removed(c, &id(A))).unwrap());
        assert!(!restore_(&db, root, A).unwrap());
        assert!(
            root.join("trash/trackAAAAAA.webm").is_file(),
            "left for the purge"
        );
        assert_eq!(purge(&db, root, 0, NOW).unwrap(), 1);
        assert!(!root.join("trash/trackAAAAAA.webm").exists());

        // The download finished before the user pressed Undo: a file record exists again.
        let (dir2, db2) = new_db();
        let root2 = dir2.path();
        downloaded(root2, &db2, A);
        rm(&db2, root2, A).unwrap();
        std::fs::write(root2.join("library/trackAAAAAA.webm"), b"new").unwrap();
        db2.write(|t| {
            put_media_file(
                t,
                &MediaFile {
                    track_id: id(A),
                    path: "library/trackAAAAAA.webm".into(),
                    container: "webm".into(),
                    itag: None,
                    size_bytes: 3,
                    sample_rate: None,
                    location: FileLocation::Library,
                },
            )
        })
        .unwrap();
        assert!(!restore_(&db2, root2, A).unwrap());
        assert_eq!(
            std::fs::read(root2.join("library/trackAAAAAA.webm")).unwrap(),
            b"new"
        );
        assert!(
            root2.join("trash/trackAAAAAA.webm").is_file(),
            "trash file untouched"
        );
        // Same for a stray file at the old path without a record: nothing is overwritten.
        let (dir3, db3) = new_db();
        downloaded(dir3.path(), &db3, A);
        rm(&db3, dir3.path(), A).unwrap();
        std::fs::write(dir3.path().join("library/trackAAAAAA.webm"), b"stray").unwrap();
        assert!(!restore_(&db3, dir3.path(), A).unwrap());
        assert_eq!(
            std::fs::read(dir3.path().join("library/trackAAAAAA.webm")).unwrap(),
            b"stray"
        );
    }

    #[test]
    fn purge_respects_the_window_and_sweeps_orphans() {
        let (dir, db) = new_db();
        let root = dir.path();
        downloaded(root, &db, A);
        downloaded(root, &db, B);
        rm(&db, root, A).unwrap(); // removed at NOW
        let r = root.to_owned();
        db.write(move |t| remove(t, &r, &id(B), NOW + UNDO_WINDOW_MS))
            .unwrap();
        std::fs::write(root.join("trash/stray.bin"), b"x").unwrap();

        // Just inside A's window: A's file stays, the stray file goes.
        let n = purge(&db, root, UNDO_WINDOW_MS, NOW + UNDO_WINDOW_MS - 1)
            .unwrap();
        assert_eq!(n, 1);
        assert!(root.join("trash/trackAAAAAA.webm").is_file());
        assert!(!root.join("trash/stray.bin").exists());
        // A restore still works there.
        assert!(restore_(&db, root, A).unwrap());
        assert_eq!(state(&db, A), TrackState::Downloaded);
        // B (removed later) is still in its window.
        assert!(root.join("trash/trackBBBBBB.webm").is_file());
    }

    #[test]
    fn purge_by_age_deletes_only_old_files() {
        let (dir, db) = new_db();
        let root = dir.path();
        downloaded(root, &db, A);
        downloaded(root, &db, B);
        let r = root.to_owned();
        db.write(move |t| {
            remove(t, &r, &id(A), 1_000)?;
            remove(t, &r, &id(B), 1_000 + UNDO_WINDOW_MS)?;
            Ok(())
        })
        .unwrap();
        let now = 1_000 + UNDO_WINDOW_MS;
        // A has been in the trash exactly the window: due. B just arrived.
        assert_eq!(
            purge(&db, root, UNDO_WINDOW_MS, now)
                .unwrap(),
            1
        );
        assert!(!root.join("trash/trackAAAAAA.webm").exists());
        assert!(root.join("trash/trackBBBBBB.webm").is_file());
        assert!(db.read(|c| is_removed(c, &id(A))).unwrap());
        // Startup: everything goes, tombstones stay.
        assert_eq!(purge(&db, root, 0, now).unwrap(), 1);
        assert!(!root.join("trash/trackBBBBBB.webm").exists());
        assert!(db.read(|c| is_removed(c, &id(B))).unwrap());
        // Nothing left to do, and no trash folder is fine.
        assert_eq!(purge(&db, root, 0, now).unwrap(), 0);
        let (dir2, db2) = new_db();
        assert_eq!(
            purge(&db2, dir2.path(), 0, now).unwrap(),
            0
        );
    }

    #[test]
    fn a_failed_transaction_moves_the_file_back() {
        let (dir, db) = new_db();
        let root = dir.path();
        downloaded(root, &db, A);
        db.write(|t| {
            t.execute_batch(
                "CREATE TRIGGER boom BEFORE INSERT ON removed_tracks BEGIN SELECT RAISE(ABORT, 'boom'); END;",
            )?;
            Ok(())
        })
        .unwrap();
        let r = rm(&db, root, A);
        assert!(r.is_err());
        assert_eq!(
            std::fs::read(root.join("library/trackAAAAAA.webm")).unwrap(),
            b"audio-bytes"
        );
        assert!(!root.join("trash/trackAAAAAA.webm").exists());
        // The savepoint rolled everything back.
        assert_eq!(state(&db, A), TrackState::Downloaded);
        assert!(db.read(|c| media_file(c, &id(A))).unwrap().is_some());
        assert!(!db.read(|c| is_removed(c, &id(A))).unwrap());
    }

    #[test]
    fn a_failed_restore_puts_the_file_back_in_the_trash() {
        let (dir, db) = new_db();
        let root = dir.path();
        downloaded(root, &db, A);
        rm(&db, root, A).unwrap();
        db.write(|t| {
            t.execute_batch(
                "CREATE TRIGGER boom BEFORE DELETE ON removed_tracks BEGIN SELECT RAISE(ABORT, 'boom'); END;",
            )?;
            Ok(())
        })
        .unwrap();
        assert!(restore_(&db, root, A).is_err());
        assert!(root.join("trash/trackAAAAAA.webm").is_file());
        assert!(!root.join("library/trackAAAAAA.webm").exists());
        assert!(db.read(|c| media_file(c, &id(A))).unwrap().is_none());
        assert_eq!(state(&db, A), TrackState::Remote);
    }

    #[test]
    fn remove_inside_an_outer_transaction_rolls_back_with_it() {
        let (dir, db) = new_db();
        let root = dir.path();
        downloaded(root, &db, A);
        let r = root.to_owned();
        let res: Result<()> = db.write(move |t| {
            remove(t, &r, &id(A), NOW)?;
            Err(Error::Other("later step failed".into()))
        });
        assert!(res.is_err());
        // The database rolled back; the file was moved (the caller's error handling owns that).
        assert_eq!(state(&db, A), TrackState::Downloaded);
        assert!(!db.read(|c| is_removed(c, &id(A))).unwrap());
    }

    #[test]
    fn clear_deletes_tombstones() {
        let (dir, db) = new_db();
        let root = dir.path();
        downloaded(root, &db, A);
        downloaded(root, &db, B);
        rm(&db, root, A).unwrap();
        rm(&db, root, B).unwrap();
        let n = db.write(|t| clear(t, &[id(A), id("nothere0000")])).unwrap();
        assert_eq!(n, 1);
        assert!(!db.read(|c| is_removed(c, &id(A))).unwrap());
        assert!(db.read(|c| is_removed(c, &id(B))).unwrap());
        assert_eq!(db.write(|t| clear(t, &[])).unwrap(), 0);
        // A cleared track queues for the sync again; the other still does not.
        assert!(
            db.write(|t| jobs::enqueue(t, &id(A), "liked"))
                .unwrap()
                .is_some()
        );
        assert_eq!(
            db.write(|t| jobs::enqueue(t, &id(B), "liked")).unwrap(),
            None
        );
    }

    #[test]
    fn tombstone_blocks_every_source_but_manual() {
        let (dir, db) = new_db();
        let root = dir.path();
        downloaded(root, &db, A);
        rm(&db, root, A).unwrap();
        for source in [
            "liked", "playlist", "album", "artist", "url", "sync", "autosave", "user", "audio",
        ] {
            assert_eq!(
                db.write(|t| jobs::enqueue(t, &id(A), source)).unwrap(),
                None,
                "{source}"
            );
        }
        assert_eq!(count(&db, "SELECT COUNT(*) FROM download_jobs"), 0);
        assert!(db.read(|c| is_removed(c, &id(A))).unwrap());
        // Manual goes through and clears the tombstone.
        let job = db.write(|t| jobs::enqueue(t, &id(A), "manual")).unwrap();
        assert!(job.is_some());
        assert!(!db.read(|c| is_removed(c, &id(A))).unwrap());
        // Another track is unaffected.
        downloaded(root, &db, B);
        db.write(|t| crate::repo::set_state(t, &id(B), TrackState::Remote))
            .unwrap();
        assert!(
            db.write(|t| jobs::enqueue(t, &id(B), "liked"))
                .unwrap()
                .is_some()
        );
    }

    #[test]
    fn enqueue_replace_for_downloaded_tracks_only_when_not_removed() {
        let (dir, db) = new_db();
        let root = dir.path();
        downloaded(root, &db, A);
        downloaded(root, &db, B);
        // A plain enqueue skips a downloaded track; a replacement is allowed.
        assert_eq!(
            db.write(|t| jobs::enqueue(t, &id(A), "audio")).unwrap(),
            None
        );
        let job = db
            .write(|t| jobs::enqueue_replace(t, &id(A), "audio"))
            .unwrap()
            .unwrap();
        assert_eq!(
            db.read(|c| jobs::get(c, job)).unwrap().unwrap().status,
            JobStatus::Queued
        );
        // Not twice.
        assert_eq!(
            db.write(|t| jobs::enqueue_replace(t, &id(A), "audio"))
                .unwrap(),
            None
        );
        // A failed replacement is revived instead of doubled.
        db.write(move |t| {
            jobs::mark_running(t, job)?;
            jobs::mark_failed(t, job, "no network")?;
            Ok(())
        })
        .unwrap();
        assert_eq!(
            db.write(|t| jobs::enqueue_replace(t, &id(A), "audio"))
                .unwrap(),
            Some(job)
        );
        // A removed track: refused, even for source `manual`, and the tombstone stays.
        rm(&db, root, B).unwrap();
        assert_eq!(
            db.write(|t| jobs::enqueue_replace(t, &id(B), "audio"))
                .unwrap(),
            None
        );
        assert_eq!(
            db.write(|t| jobs::enqueue_replace(t, &id(B), "manual"))
                .unwrap(),
            None
        );
        assert!(db.read(|c| is_removed(c, &id(B))).unwrap());
    }

    fn cached(dir: &Path, db: &Db, tid: &str, source: Option<&str>) {
        let rel = format!("cache/{tid}.webm");
        std::fs::create_dir_all(dir.join("cache")).unwrap();
        std::fs::write(dir.join(&rel), b"streamed").unwrap();
        let (tid, source) = (tid.to_owned(), source.map(str::to_owned));
        db.write(move |t| {
            upsert_track(t, &meta(&tid, "S", ("UCa", "B"), None))?;
            cache_lru::register_cached(t, &id(&tid), &rel, "webm", Some(251), 8)?;
            if let Some(s) = &source {
                audio_source::set_file_source(t, &id(&tid), &id(s))?;
            }
            Ok(())
        })
        .unwrap();
    }

    fn promote(db: &Db, root: &Path, tid: &str, why: Promote) -> bool {
        let (root, tid) = (root.to_owned(), id(tid));
        db.write(move |t| cache_lru::promote_for(t, &root, &tid, why))
            .unwrap()
    }

    #[test]
    fn promote_for_respects_the_tombstone() {
        for (why, moves, clears) in [
            (Promote::Autosave, false, false),
            (Promote::Download, false, false),
            (Promote::Manual, true, true),
            (Promote::Like, true, true),
        ] {
            let (dir, db) = new_db();
            let root = dir.path();
            downloaded(root, &db, A);
            rm(&db, root, A).unwrap();
            // The track was streamed again after the removal.
            std::fs::create_dir_all(root.join("cache")).unwrap();
            std::fs::write(root.join("cache/trackAAAAAA.webm"), b"streamed").unwrap();
            db.write(|t| {
                cache_lru::register_cached(t, &id(A), "cache/trackAAAAAA.webm", "webm", None, 8)?;
                Ok(())
            })
            .unwrap();
            assert_eq!(state(&db, A), TrackState::Cached);
            assert_eq!(promote(&db, root, A, why), moves, "{why:?}");
            assert_eq!(
                !db.read(|c| is_removed(c, &id(A))).unwrap(),
                clears,
                "{why:?} clears"
            );
            let want = if moves {
                TrackState::Downloaded
            } else {
                TrackState::Cached
            };
            assert_eq!(state(&db, A), want, "{why:?}");
            assert_eq!(
                root.join("library/trackAAAAAA.webm").is_file(),
                moves,
                "{why:?}"
            );
        }
    }

    #[test]
    fn promote_for_clears_the_tombstone_even_without_a_cache_file() {
        let (dir, db) = new_db();
        let root = dir.path();
        downloaded(root, &db, A);
        rm(&db, root, A).unwrap();
        assert!(!promote(&db, root, A, Promote::Like));
        assert!(!db.read(|c| is_removed(c, &id(A))).unwrap());
    }

    #[test]
    fn promote_for_refuses_a_wrong_source_for_every_reason() {
        for why in [
            Promote::Manual,
            Promote::Like,
            Promote::Autosave,
            Promote::Download,
        ] {
            let (dir, db) = new_db();
            let root = dir.path();
            // The cached file was streamed as the clip; the audio version is now the source.
            cached(root, &db, A, None);
            db.write(|t| {
                upsert_track(t, &meta(B, "S", ("UCa", "B"), None))?;
                audio_source::set_found(t, &id(A), &id(B))?;
                Ok(())
            })
            .unwrap();
            assert!(!promote(&db, root, A, why), "{why:?}");
            assert!(!root.join("library/trackAAAAAA.webm").exists(), "{why:?}");
            // Forgotten: the record and the file are gone, the track is remote.
            assert!(
                db.read(|c| media_file(c, &id(A))).unwrap().is_none(),
                "{why:?}"
            );
            assert!(!root.join("cache/trackAAAAAA.webm").exists(), "{why:?}");
            assert_eq!(state(&db, A), TrackState::Remote);
        }
        // A cache file of the right source is promoted.
        let (dir, db) = new_db();
        let root = dir.path();
        cached(root, &db, A, Some(B));
        db.write(|t| {
            upsert_track(t, &meta(B, "S", ("UCa", "B"), None))?;
            audio_source::set_found(t, &id(A), &id(B))?;
            Ok(())
        })
        .unwrap();
        assert!(promote(&db, root, A, Promote::Autosave));
        assert_eq!(state(&db, A), TrackState::Downloaded);
        assert_eq!(
            db.read(|c| audio_source::file_source(c, &id(A))).unwrap(),
            Some(id(B)),
            "the file keeps its source"
        );
    }
}
