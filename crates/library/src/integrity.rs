//! Startup check: library tracks whose file is gone become `broken`; cache entries whose
//! file is gone are forgotten.

use crate::repo::{FileLocation, MediaInfo, media_file, set_state};
use crate::{Db, Result};
use mixtape_core::{TrackId, TrackState};
use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::path::{Path, PathBuf};

#[derive(Debug, Default, PartialEq, Eq)]
pub struct IntegrityReport {
    pub broken: usize,
    pub dropped_cache: usize,
}

pub fn check(db: &Db, data_root: &Path) -> Result<IntegrityReport> {
    let files: Vec<(String, String, String)> = db.read(|c| {
        let mut stmt = c.prepare("SELECT track_id, path, location FROM media_files")?;
        let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    })?;
    // One directory listing per folder instead of a `stat` per file: with 20k tracks that is
    // the difference between ~1.3 s and a few ms of startup.
    // `None`: the folder could not be listed (locked, no access, a drive not ready) —
    // unknown is not missing, so its files are asked about one by one.
    let mut listed: HashMap<PathBuf, Option<HashSet<OsString>>> = HashMap::new();
    let mut exists = |full: &Path| -> bool {
        let (Some(dir), Some(name)) = (full.parent(), full.file_name()) else { return false };
        let names = listed.entry(dir.to_path_buf()).or_insert_with(|| list_files(dir));
        match names {
            Some(names) => names.contains(name) || !full.try_exists().is_ok_and(|e| !e),
            None => !matches!(full.try_exists(), Ok(false)),
        }
    };
    let missing: Vec<(String, String)> = files
        .into_iter()
        .filter(|(_, path, _)| !exists(&data_root.join(path)))
        .map(|(id, _, loc)| (id, loc))
        .collect();
    if missing.is_empty() {
        return Ok(IntegrityReport::default());
    }
    db.write(move |t| {
        let mut report = IntegrityReport::default();
        for (id, loc) in &missing {
            let id = TrackId(id.clone());
            if loc == "library" {
                set_state(t, &id, TrackState::Broken)?;
                report.broken += 1;
            } else {
                t.execute("DELETE FROM media_files WHERE track_id = ?1", [id.as_str()])?;
                set_state(t, &id, TrackState::Remote)?;
                report.dropped_cache += 1;
            }
        }
        Ok(report)
    })
}

/// Whether the file is surely not there. What cannot be told (a locked folder, a drive not
/// ready) is not missing.
pub fn is_gone(full: &Path) -> bool {
    matches!(full.try_exists(), Ok(false))
}

/// The audio file of `id`, if it is there. A record whose file is gone is put right as
/// [`check`] does at the start, so the track can be streamed instead of failing for good.
pub fn present_file(db: &Db, data_root: &Path, id: &TrackId) -> Result<Option<MediaInfo>> {
    match db.read(|c| media_file(c, id))? {
        Some(m) if is_gone(&data_root.join(&m.path)) => {}
        found => return Ok(found),
    }
    let (id, root) = (id.clone(), data_root.to_path_buf());
    db.write(move |t| {
        // Looked at again inside the transaction: the file may just have moved into the library.
        let Some(m) = media_file(t, &id)? else { return Ok(None) };
        if !is_gone(&root.join(&m.path)) {
            return Ok(Some(m));
        }
        tracing::warn!(%id, path = %m.path, "the audio file is gone");
        if m.location == FileLocation::Library {
            set_state(t, &id, TrackState::Broken)?;
        } else {
            crate::cache_lru::forget_cached(t, id.as_str())?;
        }
        Ok(None)
    })
}

/// File names in `dir`; empty when it does not exist, `None` when it cannot be read.
fn list_files(dir: &Path) -> Option<HashSet<OsString>> {
    match std::fs::read_dir(dir) {
        Ok(rd) => Some(
            rd.filter_map(|e| e.ok())
                .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
                .map(|e| e.file_name())
                .collect(),
        ),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Some(HashSet::new()),
        Err(e) => {
            tracing::warn!(dir = %dir.display(), error = %e, "couldn't list a media folder");
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::repo::tests::{db, meta};
    use crate::repo::{FileLocation, MediaFile, put_media_file, track, upsert_track};

    #[test]
    fn an_unreadable_folder_is_not_an_empty_one() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("f");
        std::fs::write(&file, b"x").unwrap();
        assert_eq!(list_files(&dir.path().join("none")), Some(HashSet::new()));
        // Listing a file fails with something other than "not found".
        assert_eq!(list_files(&file), None);
        assert!(list_files(dir.path()).unwrap().contains(std::ffi::OsStr::new("f")));
    }

    #[test]
    fn a_record_without_its_file_is_put_right_when_it_is_asked_for() {
        let (dir, db) = db();
        std::fs::write(dir.path().join("ok.webm"), b"x").unwrap();
        std::fs::write(dir.path().join("plain"), b"x").unwrap();
        db.write(|t| {
            for (id, path, location) in [
                ("ok", "ok.webm", FileLocation::Cache),
                ("lib", "gone.webm", FileLocation::Library),
                ("cache", "gone2.webm", FileLocation::Cache),
            ] {
                upsert_track(t, &meta(id, id, ("UC1", "X"), None))?;
                let (track_id, path, container) = (TrackId::from(id), path.into(), "webm".into());
                put_media_file(t, &MediaFile { track_id, path, container, itag: None, size_bytes: 1, sample_rate: None, location })?;
            }
            Ok(())
        })
        .unwrap();
        let file = |id: &str| present_file(&db, dir.path(), &TrackId::from(id)).unwrap().map(|m| m.path);
        let state = |id: &str| db.read(|c| track(c, &TrackId::from(id))).unwrap().unwrap().state;
        let row = |id: &str| db.read(|c| media_file(c, &TrackId::from(id))).unwrap().is_some();
        assert_eq!(file("ok"), Some("ok.webm".into()));
        assert!(row("ok"));
        assert_eq!(file("none"), None);
        assert_eq!((file("cache"), row("cache"), state("cache")), (None, false, TrackState::Remote));
        // The library's track stays the library's, as after the check at the start.
        assert_eq!((file("lib"), row("lib"), state("lib")), (None, true, TrackState::Broken));
        // The file is back: it plays again.
        std::fs::write(dir.path().join("gone.webm"), b"x").unwrap();
        assert_eq!(file("lib"), Some("gone.webm".into()));
    }

    #[test]
    fn marks_missing_files() {
        let (dir, db) = db();
        std::fs::write(dir.path().join("ok.webm"), b"x").unwrap();
        db.write(|t| {
            for (id, path, loc) in [
                ("a", "ok.webm", FileLocation::Library),
                ("b", "gone.webm", FileLocation::Library),
                ("c", "gone2.webm", FileLocation::Cache),
            ] {
                upsert_track(t, &meta(id, id, ("UC1", "X"), None))?;
                put_media_file(
                    t,
                    &MediaFile {
                        track_id: TrackId::from(id),
                        path: path.into(),
                        container: "webm".into(),
                        itag: None,
                        size_bytes: 1,
                        sample_rate: None,
                        location: loc,
                    },
                )?;
            }
            Ok(())
        })
        .unwrap();
        let r = check(&db, dir.path()).unwrap();
        assert_eq!(r, IntegrityReport { broken: 1, dropped_cache: 1 });
        let state = |id: &str| db.read(|c| track(c, &TrackId::from(id))).unwrap().unwrap().state;
        assert_eq!(state("a"), TrackState::Downloaded);
        assert_eq!(state("b"), TrackState::Broken);
        assert_eq!(state("c"), TrackState::Remote);
    }
}
