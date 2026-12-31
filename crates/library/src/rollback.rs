//! Bringing the library back after a version of the engine was taken back (Droplet Island starts the
//! previous one with `--after-rollback`). The failed version may have raised the compatibility floor,
//! and then this build refuses the library. Its copy from right before that migration lies beside it
//! (`db::copy_before_raising_floor`): it takes the library's place, and the newer library is kept.

use crate::{Result, db};
use rusqlite::{Connection, OpenFlags};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

/// An older copy is not of this update: what was listened to since would be lost with it.
const FRESH: Duration = Duration::from_secs(7 * 24 * 3600);

#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    /// This build can open the library as it is (or there is none).
    NotNeeded,
    /// The library cannot be opened and no fresh copy fits: nothing was touched.
    NoCopy,
    /// The copy is in place; the newer library was moved to `aside`.
    Restored { aside: PathBuf },
}

/// Puts the copy back when this build cannot open the library at `path`. Never deletes anything. An error
/// (another Mixtape has the library open, a full disk) leaves the library where it was.
pub fn restore(path: &Path) -> Result<Outcome> {
    restore_at(path, SystemTime::now())
}

fn restore_at(path: &Path, now: SystemTime) -> Result<Outcome> {
    if !path.exists() {
        return Ok(Outcome::NotNeeded);
    }
    {
        let conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
        conn.busy_timeout(Duration::from_secs(5))?;
        match db::is_newer(&conn) {
            Err(crate::Error::TooNew { .. }) => {}
            Err(e) => return Err(e),
            Ok(_) => return Ok(Outcome::NotNeeded),
        }
        // What is still in the WAL goes into the file; closing the last connection removes the WAL.
        conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))?;
    }
    let Some(copy) = newest_copy(path, now)? else {
        return Ok(Outcome::NoCopy);
    };
    // Made whole beside the library first, so that only renames are left.
    let ready = with_suffix(path, ".restoring");
    std::fs::copy(&copy, &ready)?;
    let aside = free_name(path);
    // Refused by Windows while another process has the library open.
    if let Err(e) = std::fs::rename(path, &aside) {
        let _ = std::fs::remove_file(&ready);
        return Err(e.into());
    }
    if let Err(e) = std::fs::rename(&ready, path) {
        std::fs::rename(&aside, path)?;
        return Err(e.into());
    }
    Ok(Outcome::Restored { aside })
}

fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(suffix);
    name.into()
}

/// `<name>.newer.bak`, `<name>.newer-2.bak`…: never over an earlier one.
fn free_name(path: &Path) -> PathBuf {
    let mut name = with_suffix(path, ".newer.bak");
    for n in 2.. {
        if !name.exists() {
            break;
        }
        name = with_suffix(path, &format!(".newer-{n}.bak"));
    }
    name
}

/// The last fresh `<name>.schema-<version>[-<n>].bak` this build can open.
fn newest_copy(path: &Path, now: SystemTime) -> Result<Option<PathBuf>> {
    let (Some(dir), Some(name)) = (path.parent(), path.file_name().and_then(|n| n.to_str())) else {
        return Ok(None);
    };
    let prefix = format!("{name}.schema-");
    let mut found: Vec<(SystemTime, PathBuf)> = Vec::new();
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let file = entry.file_name();
        let is_copy = file.to_str().is_some_and(|f| f.starts_with(&prefix) && f.ends_with(".bak"));
        let made = entry.metadata()?.modified()?;
        // A time ahead of the clock counts as now.
        if is_copy && now.duration_since(made).unwrap_or_default() <= FRESH {
            found.push((made, entry.path()));
        }
    }
    found.sort();
    Ok(found.into_iter().rev().map(|(_, copy)| copy).find(|copy| opens(copy)))
}

/// Whole, and with a schema this build works with.
fn opens(copy: &Path) -> bool {
    let check = || -> Result<bool> {
        let conn = Connection::open_with_flags(copy, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        let version: u32 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        let whole: String = conn.query_row("PRAGMA quick_check(1)", [], |r| r.get(0))?;
        Ok(version > 0 && whole == "ok" && db::is_newer(&conn).is_ok())
    };
    check().unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set(path: &Path, value: &str) {
        let c = Connection::open(path).unwrap();
        c.execute("INSERT OR REPLACE INTO settings(key, value) VALUES ('mark', ?1)", [value]).unwrap();
    }

    fn mark(path: &Path) -> String {
        let c = Connection::open(path).unwrap();
        c.query_row("SELECT value FROM settings WHERE key = 'mark'", [], |r| r.get(0)).unwrap()
    }

    /// Makes the library one of a build that this one refuses.
    fn raise(path: &Path) {
        let c = Connection::open(path).unwrap();
        c.pragma_update(None, "user_version", 1000).unwrap();
        c.execute_batch("UPDATE schema_compat SET min_known = 1000").unwrap();
    }

    /// A library a newer build has migrated, its copy from before, and what was changed after that.
    fn migrated(dir: &Path) -> PathBuf {
        let path = dir.join("t.db");
        drop(db::open_writer(&path).unwrap());
        set(&path, "before");
        let c = Connection::open(&path).unwrap();
        c.execute("VACUUM INTO ?1", [dir.join("t.db.schema-16.bak").to_str().unwrap()]).unwrap();
        drop(c);
        raise(&path);
        set(&path, "after");
        path
    }

    fn names(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> =
            std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
        names.sort();
        names
    }

    #[test]
    fn the_copy_takes_the_place_and_the_newer_library_is_kept() {
        let dir = tempfile::tempdir().unwrap();
        let path = migrated(dir.path());
        assert!(matches!(db::open_writer(&path).unwrap_err(), crate::Error::TooNew { .. }));
        let aside = dir.path().join("t.db.newer.bak");
        assert_eq!(restore(&path).unwrap(), Outcome::Restored { aside: aside.clone() });
        assert_eq!((mark(&path), mark(&aside)), ("before".into(), "after".into()));
        drop(db::open_writer(&path).unwrap());
        // The flag comes with every start until a good run: the second one changes nothing.
        assert_eq!(restore(&path).unwrap(), Outcome::NotNeeded);
        assert_eq!(names(dir.path()), ["t.db", "t.db.newer.bak", "t.db.schema-16.bak"]);
        // A second rollback keeps both.
        raise(&path);
        assert_eq!(restore(&path).unwrap(), Outcome::Restored { aside: dir.path().join("t.db.newer-2.bak") });
        assert_eq!(mark(&aside), "after");
    }

    #[test]
    fn a_library_this_build_opens_is_left_alone() {
        let dir = tempfile::tempdir().unwrap();
        let path = migrated(dir.path());
        // Newer, but only with additions: the floor is known.
        let c = Connection::open(&path).unwrap();
        c.execute_batch("UPDATE schema_compat SET min_known = 11").unwrap();
        drop(c);
        assert_eq!(restore(&path).unwrap(), Outcome::NotNeeded);
        assert_eq!(mark(&path), "after");
        assert_eq!(restore(&dir.path().join("none.db")).unwrap(), Outcome::NotNeeded);
        assert!(!dir.path().join("none.db").exists());
    }

    #[test]
    fn an_old_a_broken_or_a_too_new_copy_is_not_used() {
        let dir = tempfile::tempdir().unwrap();
        let path = migrated(dir.path());
        let day = Duration::from_secs(24 * 3600);
        assert_eq!(restore_at(&path, SystemTime::now() + 8 * day).unwrap(), Outcome::NoCopy);
        // The newest two are no good; the one before them is.
        std::fs::write(dir.path().join("t.db.schema-16-2.bak"), "not a database").unwrap();
        std::fs::copy(&path, dir.path().join("t.db.schema-1000.bak")).unwrap();
        std::fs::write(dir.path().join("other.db.schema-16.bak"), "someone else's").unwrap();
        assert!(matches!(restore_at(&path, SystemTime::now() + 6 * day).unwrap(), Outcome::Restored { .. }));
        assert_eq!(mark(&path), "before");
        std::fs::remove_file(dir.path().join("t.db.schema-16.bak")).unwrap();
        raise(&path);
        assert_eq!(restore(&path).unwrap(), Outcome::NoCopy);
        assert_eq!(mark(&path), "before", "nothing was touched");
    }

    #[test]
    #[cfg(windows)]
    fn a_library_in_use_stays_where_it_is() {
        let dir = tempfile::tempdir().unwrap();
        let path = migrated(dir.path());
        let other = Connection::open(&path).unwrap();
        let _: i64 = other.query_row("SELECT count(*) FROM settings", [], |r| r.get(0)).unwrap();
        assert!(restore(&path).is_err());
        drop(other);
        assert_eq!(mark(&path), "after");
        assert!(!dir.path().join("t.db.newer.bak").exists() && !dir.path().join("t.db.restoring").exists());
    }
}
