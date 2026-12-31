//! Opening connections and applying migrations.

use crate::Result;
use rusqlite::{Connection, OpenFlags};
use rusqlite_migration::{M, Migrations};
use std::path::{Path, PathBuf};
use std::time::Duration;

const MIGRATIONS_SLICE: &[M<'static>] = &[
    M::up(include_str!("../migrations/001_init.sql")),
    M::up(include_str!("../migrations/002_artist_palette.sql")),
    M::up(include_str!("../migrations/003_artist_image_checked.sql")),
    M::up(include_str!("../migrations/004_play_events.sql")),
    M::up(include_str!("../migrations/005_scrobble_outbox.sql")),
    M::up(include_str!("../migrations/006_track_loudness.sql")),
    M::up(include_str!("../migrations/007_track_analysis.sql")),
    M::up(include_str!("../migrations/008_media_containers.sql")),
    M::up(include_str!("../migrations/009_play_events_device.sql")),
    M::up(include_str!("../migrations/010_recent_search.sql")),
    M::up(include_str!("../migrations/011_audio_source_and_tombstones.sql")),
    M::up(include_str!("../migrations/012_discover.sql")),
    M::up(include_str!("../migrations/013_yt_plays.sql")),
    // The 14th migration; its file is numbered 015, there is no 014 (the number was kept for
    // specs/014, which merged later as the 15th). Positions count, not names.
    M::up(include_str!("../migrations/015_track_unplayable.sql")),
    M::up(include_str!("../migrations/016_live_tracks.sql")),
    M::up(include_str!("../migrations/017_liked_titles.sql")),
];

/// For every migration, in the same order as [`MIGRATIONS_SLICE`]: the oldest schema version an
/// app must know to work on a database that has this migration (and every one before it).
/// `open_writer` stores the last entry in `schema_compat`; an app that finds a schema newer
/// than it knows opens it as it is when it knows at least that floor, and refuses otherwise.
///
/// The rule for a new migration: add the entry in the same commit as the migration. A migration
/// that only ADDs (a nullable or defaulted column, a table nothing else needs) repeats the
/// previous entry. Anything else (a rebuilt table, a changed meaning of existing rows, a NOT
/// NULL column without a default, a new rule the sync depends on) gets its own number. This list
/// is a promise: marking a breaking migration as compatible lets old builds open the database
/// and corrupt data. When unsure, use the migration's own number.
///
/// Why each floor (an app below it would lose or garble data):
/// - 1: the initial schema. 2, 3: nullable columns.
/// - 4: `play_events` cascades with `tracks` and twin merges move its rows; an app that does not
///   know the table drops them. 5 (outbox), 6 (nullable column), 7 (derived analysis): ADD only.
/// - 8: `media_files` rebuilt with wider CHECKs; older code cannot read the new containers.
/// - 9: `play_events` rebuilt with NOT NULL `device` and `seq`; older inserts fail. 10: ADD only.
/// - 11: tombstones and the audio version: sync carries removals, so an app that does not know
///   them would bring removed tracks back. 12, 13, 14, 15, 16: ADD only (14: a per-device table older
///   builds never read; 15: the `live_tracks` hint table; 16: an index).
///
/// Only a build with the floor check (this one and later) can open a newer schema at all: the
/// builds shipped before it refuse any version above their own, whatever the floor says.
const SCHEMA_FLOORS: &[u32] = &[1, 1, 1, 4, 4, 4, 4, 8, 9, 9, 11, 11, 11, 11, 11, 11];

/// The floor stored in a database that has every migration of this build.
fn newest_floor() -> u32 {
    *SCHEMA_FLOORS.last().expect("at least one migration")
}

/// Creates `settings.device_id` (a random UUID v4, as JSON) when it is missing. Migration 009
/// makes it the same way; this covers a row deleted by hand.
const ENSURE_DEVICE_ID: &str = "INSERT OR IGNORE INTO settings(key, value) VALUES ('device_id', '\"' ||
    lower(hex(randomblob(4))) || '-' || lower(hex(randomblob(2))) || '-4' ||
    substr(lower(hex(randomblob(2))), 2) || '-' || substr('89ab', 1 + (abs(random()) % 4), 1) ||
    substr(lower(hex(randomblob(2))), 2) || '-' || lower(hex(randomblob(6))) || '\"')";

fn migrations() -> Migrations<'static> {
    Migrations::from_slice(MIGRATIONS_SLICE)
}

/// Opens the writer connection and brings the schema up to date.
pub fn open_writer(path: &Path) -> Result<Connection> {
    let mut conn = Connection::open(path)?;
    conn.pragma_update(None, "journal_mode", "WAL")?;
    // After a checkpoint the WAL file shrinks back to 1 MB instead of staying at its
    // high-water mark (a sync can grow it to several MB).
    conn.pragma_update(None, "journal_size_limit", 1_048_576)?;
    conn.pragma_update(None, "synchronous", "NORMAL")?;
    conn.pragma_update(None, "foreign_keys", "ON")?;
    conn.pragma_update(None, "temp_store", "MEMORY")?;
    conn.pragma_update(None, "cache_size", -16_000)?; // ~16 MB
    conn.busy_timeout(Duration::from_secs(5))?;
    // A schema past the last migration this build knows comes from a newer Mixtape (another
    // app sharing the database, or a downgrade). Compatible: use it as it is, with no migration
    // (they would fail on a version ahead anyway). Not compatible: leave it alone and say so.
    if !is_newer(&conn)? {
        copy_before_raising_floor(&conn, path)?;
        migrations().to_latest(&mut conn)?;
        store_floor(&conn)?;
    }
    conn.execute(ENSURE_DEVICE_ID, [])?;
    crate::recent::import_legacy_queries(&mut conn)?;
    Ok(conn)
}

/// Before migrations that raise the compatibility floor (builds that open the database now
/// could not afterwards), keeps a copy beside it: `<name>.schema-<version>.bak`, never over
/// an earlier one. No copy, no migration. After a rollback
/// [`crate::rollback::restore`] puts it back.
fn copy_before_raising_floor(conn: &Connection, path: &Path) -> Result<()> {
    let found: u32 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    // 0: a database being made; the known version: nothing left to run.
    if found == 0 || found >= MIGRATIONS_SLICE.len() as u32 {
        return Ok(());
    }
    let floor = stored_floor(conn)?.unwrap_or(SCHEMA_FLOORS[found as usize - 1]);
    if newest_floor() <= floor {
        return Ok(());
    }
    let mut name = path.as_os_str().to_owned();
    name.push(format!(".schema-{found}"));
    let mut copy = PathBuf::from(name.clone());
    copy.as_mut_os_string().push(".bak");
    for n in 2.. {
        if !copy.exists() {
            break;
        }
        copy = PathBuf::from(name.clone());
        copy.as_mut_os_string().push(format!("-{n}.bak"));
    }
    // VACUUM INTO refuses a file that exists, and reads through the WAL.
    if let Err(e) = conn.execute("VACUUM INTO ?1", [copy.to_string_lossy()]) {
        let _ = std::fs::remove_file(&copy);
        return Err(e.into());
    }
    Ok(())
}

/// Whether the database's schema is newer than this build's but compatible with it. A newer
/// schema this build cannot work with (its floor is above what it knows, or no floor is
/// stored) is `Error::TooNew`.
pub(crate) fn is_newer(conn: &Connection) -> Result<bool> {
    let found: u32 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    let known = MIGRATIONS_SLICE.len() as u32;
    if found <= known {
        return Ok(false);
    }
    match stored_floor(conn)? {
        Some(floor) if floor <= known => Ok(true),
        _ => Err(crate::Error::TooNew { found, known }),
    }
}

/// The floor in `schema_compat`; `None` when the table or its row is missing (unknown).
fn stored_floor(conn: &Connection) -> Result<Option<u32>> {
    let has_table: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'schema_compat')",
        [],
        |r| r.get(0),
    )?;
    if !has_table {
        return Ok(None);
    }
    // MIN: a stray second row can only make the check stricter.
    Ok(conn.query_row("SELECT MIN(min_known) FROM schema_compat", [], |r| r.get::<_, Option<u32>>(0))?)
}

/// Records this build's newest floor, after the migrations. Not called on a newer, compatible
/// schema: its floor belongs to the build that made it.
///
/// `schema_compat` is created here and not by a migration, on purpose: a migration would bump
/// `user_version`, and every installed build that predates the floor check (it refuses any
/// version above its own) would then refuse the shared library, which is the bug this fixes.
/// Only a table is added, so such builds keep working; they just ignore it.
fn store_floor(conn: &Connection) -> Result<()> {
    conn.execute_batch("CREATE TABLE IF NOT EXISTS schema_compat (min_known INTEGER NOT NULL)")?;
    let floor = newest_floor();
    if stored_floor(conn)? == Some(floor) {
        return Ok(());
    }
    conn.execute_batch(&format!(
        "BEGIN; DELETE FROM schema_compat; INSERT INTO schema_compat(min_known) VALUES ({floor}); COMMIT;"
    ))?;
    Ok(())
}

/// Opens a read-only connection. Call after [`open_writer`] has created the schema.
pub fn open_reader(path: &Path) -> Result<Connection> {
    let conn = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    conn.busy_timeout(Duration::from_secs(5))?;
    conn.pragma_update(None, "cache_size", -8_000)?;
    Ok(conn)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn count(conn: &Connection, q: &str) -> i64 {
        conn.query_row("SELECT count(*) FROM tracks_fts WHERE tracks_fts MATCH ?1", [q], |r| {
            r.get(0)
        })
        .unwrap()
    }

    /// A database as a build with `version` migrations left it, with one setting in it.
    fn old_db(path: &Path, version: u32) {
        let mut c = Connection::open(path).unwrap();
        c.pragma_update(None, "journal_mode", "WAL").unwrap();
        migrations().to_version(&mut c, version as usize).unwrap();
        c.execute("INSERT INTO settings(key, value) VALUES ('mark', '1')", []).unwrap();
    }

    fn copies(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|n| n.ends_with(".bak"))
            .collect();
        names.sort();
        names
    }

    #[test]
    fn a_migration_that_raises_the_floor_keeps_a_copy() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("t.db");
        old_db(&path, 10);
        drop(open_writer(&path).unwrap());
        assert_eq!(copies(dir.path()), ["t.db.schema-10.bak"]);
        let copy = dir.path().join("t.db.schema-10.bak");
        assert_eq!(user_version(&copy), 10, "taken before the migration");
        let c = Connection::open(&copy).unwrap();
        let mark: String = c.query_row("SELECT value FROM settings WHERE key = 'mark'", [], |r| r.get(0)).unwrap();
        assert_eq!(mark, "1");
    }

    #[test]
    fn an_earlier_copy_is_never_overwritten() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("t.db");
        std::fs::write(dir.path().join("t.db.schema-10.bak"), "first").unwrap();
        std::fs::write(dir.path().join("t.db.schema-10-2.bak"), "second").unwrap();
        old_db(&path, 10);
        drop(open_writer(&path).unwrap());
        assert_eq!(copies(dir.path()), ["t.db.schema-10-2.bak", "t.db.schema-10-3.bak", "t.db.schema-10.bak"]);
        assert_eq!(std::fs::read_to_string(dir.path().join("t.db.schema-10.bak")).unwrap(), "first");
        assert_eq!(std::fs::read_to_string(dir.path().join("t.db.schema-10-2.bak")).unwrap(), "second");
    }

    #[test]
    fn no_copy_without_a_higher_floor() {
        let dir = tempfile::tempdir().unwrap();
        // A new database, migrations that only add (12 on), an up to date one.
        let fresh = dir.path().join("fresh.db");
        drop(open_writer(&fresh).unwrap());
        drop(open_writer(&fresh).unwrap());
        let added = dir.path().join("added.db");
        old_db(&added, 11);
        drop(open_writer(&added).unwrap());
        assert_eq!(copies(dir.path()), Vec::<String>::new());
    }

    #[test]
    fn a_newer_schema_is_refused_and_left_alone() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("t.db");
        let known = MIGRATIONS_SLICE.len() as u32;
        {
            let c = Connection::open(&path).unwrap();
            c.pragma_update(None, "user_version", known + 1).unwrap();
        }
        let err = open_writer(&path).unwrap_err();
        assert!(matches!(err, crate::Error::TooNew { found, known: k } if found == known + 1 && k == known), "{err}");
        let c = Connection::open(&path).unwrap();
        let v: u32 = c.query_row("PRAGMA user_version", [], |r| r.get(0)).unwrap();
        assert_eq!(v, known + 1, "the schema is not touched");
        let tables: i64 = c.query_row("SELECT count(*) FROM sqlite_master WHERE type = 'table'", [], |r| r.get(0)).unwrap();
        assert_eq!(tables, 0, "no migration ran");
    }

    /// A database as a newer build leaves it: this build's schema plus `extra` migrations that
    /// only ADD, `floor` stored in `schema_compat` (`None`: the table is gone).
    fn newer_db(path: &Path, extra: u32, floor: Option<u32>) -> u32 {
        let known = MIGRATIONS_SLICE.len() as u32;
        drop(open_writer(path).unwrap());
        let c = Connection::open(path).unwrap();
        c.execute_batch("CREATE TABLE from_the_future (id INTEGER PRIMARY KEY)").unwrap();
        match floor {
            Some(f) => {
                c.execute("UPDATE schema_compat SET min_known = ?1", [f]).unwrap();
            }
            None => c.execute_batch("DROP TABLE schema_compat").unwrap(),
        }
        c.pragma_update(None, "user_version", known + extra).unwrap();
        known + extra
    }

    fn user_version(path: &Path) -> u32 {
        Connection::open(path).unwrap().query_row("PRAGMA user_version", [], |r| r.get(0)).unwrap()
    }

    #[test]
    fn a_newer_schema_with_a_known_floor_opens_without_migrating() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("t.db");
        let known = MIGRATIONS_SLICE.len() as u32;
        // The newer build said: an app that knows this build's schema is enough.
        let found = newer_db(&path, 2, Some(known));
        let conn = open_writer(&path).unwrap();
        let tables: i64 = conn
            .query_row("SELECT count(*) FROM sqlite_master WHERE name = 'from_the_future'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(tables, 1, "the newer table is still there");
        drop(conn);
        assert_eq!(user_version(&path), found, "no migration ran and the version stays");
        let floor: u32 =
            Connection::open(&path).unwrap().query_row("SELECT min_known FROM schema_compat", [], |r| r.get(0)).unwrap();
        assert_eq!(floor, known, "the newer build's floor is not overwritten");
        // Opening again, with the library working on top of it.
        let db = open_writer(&path).unwrap();
        db.execute("INSERT INTO tracks(id, title) VALUES ('a', 'A')", []).unwrap();
    }

    #[test]
    fn a_newer_schema_with_a_higher_floor_is_refused_and_left_alone() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("t.db");
        let known = MIGRATIONS_SLICE.len() as u32;
        let found = newer_db(&path, 1, Some(known + 1));
        let err = open_writer(&path).unwrap_err();
        assert!(matches!(err, crate::Error::TooNew { found: f, known: k } if f == found && k == known), "{err}");
        assert_eq!(user_version(&path), found);
        let c = Connection::open(&path).unwrap();
        let floor: u32 = c.query_row("SELECT min_known FROM schema_compat", [], |r| r.get(0)).unwrap();
        assert_eq!(floor, known + 1, "the floor is not touched");
    }

    #[test]
    fn a_newer_schema_without_a_floor_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("t.db");
        let known = MIGRATIONS_SLICE.len() as u32;
        // No table.
        let found = newer_db(&path, 1, None);
        let err = open_writer(&path).unwrap_err();
        assert!(matches!(err, crate::Error::TooNew { found: f, known: k } if f == found && k == known), "{err}");
        assert_eq!(user_version(&path), found);
        // A table without a row.
        let c = Connection::open(&path).unwrap();
        c.execute_batch("CREATE TABLE schema_compat (min_known INTEGER NOT NULL)").unwrap();
        drop(c);
        assert!(matches!(open_writer(&path).unwrap_err(), crate::Error::TooNew { .. }));
        assert_eq!(user_version(&path), found);
    }

    #[test]
    fn open_writer_stores_the_newest_floor() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("t.db");
        drop(open_writer(&path).unwrap());
        let read = || -> Vec<u32> {
            Connection::open(&path)
                .unwrap()
                .prepare("SELECT min_known FROM schema_compat")
                .unwrap()
                .query_map([], |r| r.get(0))
                .unwrap()
                .collect::<rusqlite::Result<_>>()
                .unwrap()
        };
        assert_eq!(read(), [newest_floor()]);
        // A wrong or lost row is put right on the next open.
        let c = Connection::open(&path).unwrap();
        c.execute_batch("DELETE FROM schema_compat; INSERT INTO schema_compat VALUES (1), (2)").unwrap();
        drop(c);
        drop(open_writer(&path).unwrap());
        assert_eq!(read(), [newest_floor()]);
    }

    #[test]
    fn schema_floors_follow_the_migrations() {
        assert_eq!(SCHEMA_FLOORS.len(), MIGRATIONS_SLICE.len(), "one floor per migration");
        for (i, floor) in SCHEMA_FLOORS.iter().enumerate() {
            let number = i as u32 + 1;
            assert!(*floor >= 1 && *floor <= number, "migration {number}: floor {floor} is above it");
            if i > 0 {
                assert!(*floor >= SCHEMA_FLOORS[i - 1], "migration {number}: the floor goes down");
            }
        }
        // 012 only adds a table, 013 two nullable columns and 014 a per-device table: a build
        // that knows 011 still works on them.
        assert_eq!(SCHEMA_FLOORS[11], 11);
        assert_eq!(SCHEMA_FLOORS[12], 11);
        assert_eq!(SCHEMA_FLOORS[13], 11);
        assert_eq!(SCHEMA_FLOORS[14], 11, "015 only adds the live marks");
        assert_eq!(SCHEMA_FLOORS[15], 11, "016 only adds an index");
        assert_eq!(SCHEMA_FLOORS.last(), Some(&11));
        assert_eq!(newest_floor(), 11);
    }

    #[test]
    fn a_schema_12_database_keeps_its_version_and_gains_the_floor() {
        // What the shipped builds (0.10.0, the island) leave: schema 12, no `schema_compat`.
        // The table must not come from a migration, or those builds would refuse the library.
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("t.db");
        {
            let mut conn = Connection::open(&path).unwrap();
            Migrations::from_slice(&MIGRATIONS_SLICE[..12]).to_latest(&mut conn).unwrap();
            let has: i64 = conn
                .query_row("SELECT count(*) FROM sqlite_master WHERE name = 'schema_compat'", [], |r| r.get(0))
                .unwrap();
            assert_eq!(has, 0, "no migration creates the table");
        }
        assert_eq!(user_version(&path), 12);
        let conn = open_writer(&path).unwrap();
        let floor: u32 = conn.query_row("SELECT min_known FROM schema_compat", [], |r| r.get(0)).unwrap();
        assert_eq!(floor, 11);
        drop(conn);
        assert_eq!(
            user_version(&path),
            MIGRATIONS_SLICE.len() as u32,
            "only the migrations move the version; the floor table does not"
        );
    }

    #[test]
    fn the_current_schema_opens_again() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("t.db");
        drop(open_writer(&path).unwrap());
        open_writer(&path).unwrap();
    }

    #[test]
    fn migrations_are_valid() {
        migrations().validate().unwrap();
    }

    #[test]
    fn v2_database_gains_image_checked_at() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("t.db");
        {
            let mut conn = Connection::open(&path).unwrap();
            Migrations::from_slice(&MIGRATIONS_SLICE[..2]).to_latest(&mut conn).unwrap();
            conn.execute("INSERT INTO artists(id, name) VALUES ('UCa', 'A')", []).unwrap();
        }
        let conn = open_writer(&path).unwrap();
        let checked: Option<i64> =
            conn.query_row("SELECT image_checked_at FROM artists WHERE id = 'UCa'", [], |r| r.get(0)).unwrap();
        assert_eq!(checked, None);
        let limit: i64 = conn.query_row("PRAGMA journal_size_limit", [], |r| r.get(0)).unwrap();
        assert_eq!(limit, 1_048_576);
    }

    #[test]
    fn v7_media_files_keep_rows_and_accept_mp3() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("t.db");
        {
            let mut conn = Connection::open(&path).unwrap();
            Migrations::from_slice(&MIGRATIONS_SLICE[..7]).to_latest(&mut conn).unwrap();
            conn.execute("INSERT INTO tracks(id, title) VALUES ('a', 'A'), ('b', 'B')", []).unwrap();
            conn.execute(
                "INSERT INTO media_files(track_id, path, container, size_bytes, lufs, last_access, location)
                 VALUES ('a', 'library/a.webm', 'webm', 10, -9.5, 1, 'library')",
                [],
            )
            .unwrap();
            assert!(conn
                .execute("INSERT INTO media_files(track_id, path, container, size_bytes, last_access, location) VALUES ('b', 'x', 'mp3', 1, 1, 'library')", [])
                .is_err());
        }
        let conn = open_writer(&path).unwrap();
        let row: (String, String, f64) = conn
            .query_row("SELECT path, container, lufs FROM media_files WHERE track_id = 'a'", [], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?))
            })
            .unwrap();
        assert_eq!(row, ("library/a.webm".into(), "webm".into(), -9.5));
        conn.execute("INSERT INTO media_files(track_id, path, container, size_bytes, last_access, location) VALUES ('b', 'library/b.mp3', 'mp3', 1, 1, 'library')", [])
            .unwrap();
        assert!(conn
            .execute("UPDATE media_files SET container = 'flac' WHERE track_id = 'b'", [])
            .is_err());
        // Still cascades with its track.
        conn.execute("DELETE FROM tracks WHERE id = 'b'", []).unwrap();
        let n: i64 = conn.query_row("SELECT COUNT(*) FROM media_files", [], |r| r.get(0)).unwrap();
        assert_eq!(n, 1);
    }

    #[test]
    fn v8_play_events_get_this_device_and_seq() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("t.db");
        {
            let mut conn = Connection::open(&path).unwrap();
            Migrations::from_slice(&MIGRATIONS_SLICE[..8]).to_latest(&mut conn).unwrap();
            conn.execute("INSERT INTO tracks(id, title) VALUES ('a', 'A')", []).unwrap();
            conn.execute(
                "INSERT INTO play_events(id, track_id, started_at, listened_ms) VALUES (3, 'a', 10, 1), (7, 'a', 20, 2)",
                [],
            )
            .unwrap();
        }
        let conn = open_writer(&path).unwrap();
        let device = crate::settings::device_id(&conn).unwrap();
        assert_eq!(device.len(), 36);
        assert_eq!(&device[14..15], "4", "UUID v4: {device}");
        assert!("89ab".contains(&device[19..20]), "UUID variant: {device}");
        let rows: Vec<(i64, String, i64)> = conn
            .prepare("SELECT id, device, seq FROM play_events ORDER BY id")
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        assert_eq!(rows, [(3, device.clone(), 3), (7, device.clone(), 7)]);
        // A global id is unique.
        assert!(conn
            .execute("INSERT INTO play_events(track_id, started_at, listened_ms, device, seq) VALUES ('a', 1, 1, ?1, 7)", [&device])
            .is_err());
        // Ids never go back, even after the last row is gone: new local plays continue after 7.
        conn.execute("DELETE FROM play_events WHERE id = 7", []).unwrap();
        crate::stats::record(&conn, &mixtape_core::TrackId::from("a"), 30, 3).unwrap();
        let last: (i64, i64) =
            conn.query_row("SELECT id, seq FROM play_events WHERE started_at = 30", [], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
        assert_eq!(last, (8, 8));
        // Reopening keeps the same id.
        drop(conn);
        let conn = open_writer(&path).unwrap();
        assert_eq!(crate::settings::device_id(&conn).unwrap(), device);
    }

    #[test]
    fn v10_database_migrates_to_audio_source_and_tombstones() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("t.db");
        {
            let mut conn = Connection::open(&path).unwrap();
            Migrations::from_slice(&MIGRATIONS_SLICE[..10]).to_latest(&mut conn).unwrap();
            conn.execute("INSERT INTO tracks(id, title, liked, state) VALUES ('a', 'A', 1, 'downloaded')", []).unwrap();
            conn.execute(
                "INSERT INTO media_files(track_id, path, container, size_bytes, last_access, location)
                 VALUES ('a', 'library/a.webm', 'webm', 7, 1, 'library')",
                [],
            )
            .unwrap();
        }
        let conn = open_writer(&path).unwrap();
        let row: (Option<String>, Option<String>, String, Option<i64>, String) = conn
            .query_row(
                "SELECT video_kind, audio_id, audio_pref, audio_checked_at, state FROM tracks WHERE id = 'a'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )
            .unwrap();
        assert_eq!(row, (None, None, "auto".into(), None, "downloaded".into()));
        let source: Option<String> =
            conn.query_row("SELECT source_id FROM media_files WHERE track_id = 'a'", [], |r| r.get(0)).unwrap();
        assert_eq!(source, None);
        let version: u32 = conn.query_row("PRAGMA user_version", [], |r| r.get(0)).unwrap();
        assert_eq!(version, MIGRATIONS_SLICE.len() as u32);
        // The CHECKs hold, and the tombstone goes with its track.
        assert!(conn.execute("UPDATE tracks SET audio_pref = 'both' WHERE id = 'a'", []).is_err());
        assert!(conn.execute("UPDATE tracks SET video_kind = 'live' WHERE id = 'a'", []).is_err());
        conn.execute("INSERT INTO removed_tracks(track_id, removed_at) VALUES ('a', 5)", []).unwrap();
        conn.execute("DELETE FROM tracks WHERE id = 'a'", []).unwrap();
        let n: i64 = conn.query_row("SELECT COUNT(*) FROM removed_tracks", [], |r| r.get(0)).unwrap();
        assert_eq!(n, 0);
    }

    #[test]
    fn deleting_the_audio_version_row_unlinks_the_clip() {
        let dir = tempfile::tempdir().unwrap();
        let conn = open_writer(&dir.path().join("t.db")).unwrap();
        conn.execute("INSERT INTO tracks(id, title) VALUES ('clip', 'C'), ('song', 'S')", []).unwrap();
        conn.execute("UPDATE tracks SET audio_id = 'song' WHERE id = 'clip'", []).unwrap();
        conn.execute("DELETE FROM tracks WHERE id = 'song'", []).unwrap();
        let id: Option<String> = conn.query_row("SELECT audio_id FROM tracks WHERE id = 'clip'", [], |r| r.get(0)).unwrap();
        assert_eq!(id, None);
    }

    #[test]
    fn fts_follows_tracks() {
        let dir = tempfile::tempdir().unwrap();
        let conn = open_writer(&dir.path().join("t.db")).unwrap();
        conn.execute(
            "INSERT INTO tracks(id, title, search_text) VALUES ('a', 'Take on Me', 'take on me a-ha')",
            [],
        )
        .unwrap();
        assert_eq!(count(&conn, "\"a-ha\""), 1);
        assert_eq!(count(&conn, "\"kom\""), 0);
        conn.execute("UPDATE tracks SET search_text = 'kokomo' WHERE id = 'a'", []).unwrap();
        assert_eq!(count(&conn, "\"kom\""), 1);
        conn.execute("DELETE FROM tracks WHERE id = 'a'", []).unwrap();
        assert_eq!(count(&conn, "\"kom\""), 0);
    }

    #[test]
    fn v11_database_gains_discover_verdicts() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("t.db");
        {
            let mut conn = Connection::open(&path).unwrap();
            Migrations::from_slice(&MIGRATIONS_SLICE[..11]).to_latest(&mut conn).unwrap();
            conn.execute("INSERT INTO tracks(id, title, liked) VALUES ('a', 'A', 1)", []).unwrap();
        }
        let conn = open_writer(&path).unwrap();
        let liked: i64 = conn.query_row("SELECT liked FROM tracks WHERE id = 'a'", [], |r| r.get(0)).unwrap();
        assert_eq!(liked, 1, "old rows are untouched");
        let cols: Vec<String> = conn
            .prepare("SELECT name FROM pragma_table_info('discover_verdicts') ORDER BY cid")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        assert_eq!(cols, ["track_id", "verdict", "at", "device", "title", "artist", "duration_ms", "seq"]);
        let index: i64 = conn
            .query_row(
                "SELECT count(*) FROM pragma_index_list('discover_verdicts') WHERE name = 'discover_verdicts_seq'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(index, 1);
        let insert = |verdict: &str, id: &str| {
            conn.execute(
                "INSERT INTO discover_verdicts(track_id, verdict, at, device, title, artist, duration_ms, seq)
                 VALUES (?1, ?2, 1, 'd', 'T', 'A', 1000, 1)",
                [id, verdict],
            )
        };
        insert("find", "gone").unwrap();
        assert!(insert("maybe", "x").is_err(), "only find and skip");
        assert!(insert("skip", "gone").is_err(), "one verdict per track");
        // No foreign key: the verdict outlives a track that was never (or is no longer) in `tracks`.
        let n: i64 = conn.query_row("SELECT count(*) FROM discover_verdicts WHERE track_id = 'gone'", [], |r| r.get(0)).unwrap();
        assert_eq!(n, 1);
        let version: u32 = conn.query_row("PRAGMA user_version", [], |r| r.get(0)).unwrap();
        assert_eq!(version, MIGRATIONS_SLICE.len() as u32);
    }

    #[test]
    fn v12_database_gains_yt_plays() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("t.db");
        {
            let mut conn = Connection::open(&path).unwrap();
            Migrations::from_slice(&MIGRATIONS_SLICE[..12]).to_latest(&mut conn).unwrap();
            conn.execute("INSERT INTO tracks(id, title, liked) VALUES ('a', 'A', 1)", []).unwrap();
        }
        assert_eq!(user_version(&path), 12);
        let conn = open_writer(&path).unwrap();
        let (liked, plays, at): (i64, Option<i64>, Option<i64>) = conn
            .query_row("SELECT liked, yt_plays, yt_plays_at FROM tracks WHERE id = 'a'", [], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?))
            })
            .unwrap();
        assert_eq!(liked, 1, "old rows are untouched");
        assert_eq!((plays, at), (None, None), "no count was ever given for an old row");
        assert_eq!(user_version(&path), MIGRATIONS_SLICE.len() as u32);
        let floor: u32 = conn.query_row("SELECT min_known FROM schema_compat", [], |r| r.get(0)).unwrap();
        assert_eq!(floor, 11, "an older build that knows 11 keeps opening the library");
    }

    #[test]
    fn v13_database_gains_the_unplayable_table_and_keeps_its_rows() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("t.db");
        {
            let mut conn = Connection::open(&path).unwrap();
            Migrations::from_slice(&MIGRATIONS_SLICE[..13]).to_latest(&mut conn).unwrap();
            conn.execute("INSERT INTO tracks(id, title, liked) VALUES ('a', 'A', 1)", []).unwrap();
        }
        assert_eq!(user_version(&path), 13);
        let conn = open_writer(&path).unwrap();
        assert_eq!(user_version(&path), MIGRATIONS_SLICE.len() as u32);
        let liked: i64 = conn.query_row("SELECT liked FROM tracks WHERE id = 'a'", [], |r| r.get(0)).unwrap();
        assert_eq!(liked, 1, "old rows are untouched");
        let n: i64 = conn.query_row("SELECT count(*) FROM track_unplayable", [], |r| r.get(0)).unwrap();
        assert_eq!(n, 0, "no track is marked by the migration");
        let floor: u32 = conn.query_row("SELECT min_known FROM schema_compat", [], |r| r.get(0)).unwrap();
        assert_eq!(floor, 11, "an older build that knows 11 keeps opening the library");
    }

    #[test]
    fn v14_database_gains_the_live_marks_and_keeps_its_rows() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("t.db");
        {
            // What 0.12.0 leaves.
            let mut conn = Connection::open(&path).unwrap();
            Migrations::from_slice(&MIGRATIONS_SLICE[..14]).to_latest(&mut conn).unwrap();
            conn.execute("INSERT INTO tracks(id, title) VALUES ('keep', 'Kept')", []).unwrap();
        }
        assert_eq!(user_version(&path), 14);
        let conn = open_writer(&path).unwrap();
        assert_eq!(user_version(&path), MIGRATIONS_SLICE.len() as u32);
        let title: String = conn.query_row("SELECT title FROM tracks WHERE id = 'keep'", [], |r| r.get(0)).unwrap();
        assert_eq!(title, "Kept");
        let n: i64 = conn.query_row("SELECT count(*) FROM live_tracks", [], |r| r.get(0)).unwrap();
        assert_eq!(n, 0, "no track is marked by the migration");
        conn.execute("INSERT INTO live_tracks(track_id, seen_at) VALUES ('x', 1)", []).unwrap();
        let floor: u32 = conn.query_row("SELECT min_known FROM schema_compat", [], |r| r.get(0)).unwrap();
        assert_eq!(floor, 11, "0.12.0 (knows 14) keeps opening the library");
    }

    #[test]
    fn a_mark_goes_with_its_track() {
        let dir = tempfile::tempdir().unwrap();
        let conn = open_writer(&dir.path().join("t.db")).unwrap();
        conn.execute("INSERT INTO tracks(id, title) VALUES ('a', 'A'), ('b', 'B')", []).unwrap();
        conn.execute(
            "INSERT INTO track_unplayable(track_id, kind, reason, checked_at) VALUES ('a', 'age', 'r', 1), ('b', 'age', 'r', 1)",
            [],
        )
        .unwrap();
        conn.execute("DELETE FROM tracks WHERE id = 'a'", []).unwrap();
        let left: Vec<String> = conn
            .prepare("SELECT track_id FROM track_unplayable")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        assert_eq!(left, ["b"], "the cascade removed only the deleted track's mark");
    }
}
