//! Tracks YouTube refuses for good, as this device saw them (migration 015).
//!
//! A mark is kind + YouTube's text + when it was seen, one per track. It lives
//! [`UNPLAYABLE_TTL_MS`] (checked on read, so no timer) and is never kept for a track that has
//! audio on this device: only `remote` and `broken` tracks (no file to play) can be marked or
//! read as marked. A download, a cache fill or a file from the PC ([`repo::put_media_file`])
//! clears it; a successful start of the stream does too (the player calls [`clear`]).
//!
//! The table is per device and never synced.

use crate::Result;
use mixtape_core::{TrackId, Unplayable, UnplayableKind};
use rusqlite::{Connection, OptionalExtension, params, params_from_iter};
use std::collections::HashSet;

/// How long a mark lives: long enough not to ask about a dead track every day, short enough to
/// notice a reinstated one. A tap on the track re-checks it at any time.
pub const UNPLAYABLE_TTL_MS: i64 = 7 * 24 * 60 * 60 * 1000;

/// The longest reason kept (`Unplayable::reason` is YouTube's text).
const MAX_REASON_CHARS: usize = 300;

/// A mark seen at `checked_at` still counts at `now_ms`: it expires at exactly the TTL.
pub(crate) fn is_fresh(checked_at: i64, now_ms: i64) -> bool {
    now_ms.saturating_sub(checked_at) < UNPLAYABLE_TTL_MS
}

/// States in which a track has no audio here (so a mark counts), as SQL.
pub(crate) const NO_AUDIO: &str = "t.state IN ('remote', 'broken')";

/// Marks `id` as refused by YouTube, or renews the mark. Writes nothing and returns `false` for
/// a track that is not in the library database or has audio here (`cached`/`downloaded`).
/// Also deletes every mark older than the TTL, so the table does not grow.
pub fn mark(conn: &Connection, id: &TrackId, u: &Unplayable, now_ms: i64) -> Result<bool> {
    let state: Option<String> = conn
        .prepare_cached("SELECT state FROM tracks WHERE id = ?1")?
        .query_row([id.as_str()], |r| r.get(0))
        .optional()?;
    if !matches!(state.as_deref(), Some("remote" | "broken")) {
        return Ok(false);
    }
    conn.prepare_cached("DELETE FROM track_unplayable WHERE checked_at <= ?1")?
        .execute([now_ms.saturating_sub(UNPLAYABLE_TTL_MS)])?;
    let reason: String = u.reason.chars().take(MAX_REASON_CHARS).collect();
    conn.prepare_cached(
        "INSERT INTO track_unplayable(track_id, kind, reason, checked_at) VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT(track_id) DO UPDATE SET kind = excluded.kind, reason = excluded.reason,
            checked_at = excluded.checked_at",
    )?
    .execute(params![id.as_str(), u.kind.as_str(), reason, now_ms])?;
    Ok(true)
}

/// Removes the mark of `id`; `false` when there was none.
pub fn clear(conn: &Connection, id: &TrackId) -> Result<bool> {
    Ok(conn.prepare_cached("DELETE FROM track_unplayable WHERE track_id = ?1")?.execute([id.as_str()])? > 0)
}

/// The fresh mark of `id`; `None` when there is none, it expired, the kind is unknown (a newer
/// build wrote it) or the track has audio here.
pub fn get(conn: &Connection, id: &TrackId, now_ms: i64) -> Result<Option<Unplayable>> {
    let row: Option<(String, String, i64)> = conn
        .prepare_cached(&format!(
            "SELECT u.kind, u.reason, u.checked_at FROM track_unplayable u
             JOIN tracks t ON t.id = u.track_id WHERE u.track_id = ?1 AND {NO_AUDIO}"
        ))?
        .query_row([id.as_str()], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .optional()?;
    Ok(row.and_then(|(kind, reason, at)| from_row(&kind, reason, at, now_ms)))
}

/// A stored row as a mark, when it is fresh and its kind is known.
pub(crate) fn from_row(kind: &str, reason: String, checked_at: i64, now_ms: i64) -> Option<Unplayable> {
    if !is_fresh(checked_at, now_ms) {
        return None;
    }
    Some(Unplayable { kind: UnplayableKind::parse(kind)?, reason })
}

/// Which of `ids` have a fresh mark (and no audio here): one query per 500 ids, for the
/// queue's skip pass.
pub fn fresh_among(conn: &Connection, ids: &[TrackId], now_ms: i64) -> Result<HashSet<TrackId>> {
    let mut out = HashSet::new();
    for chunk in ids.chunks(500) {
        let ph = vec!["?"; chunk.len()].join(",");
        let mut stmt = conn.prepare_cached(&format!(
            "SELECT u.track_id, u.kind, u.checked_at FROM track_unplayable u
             JOIN tracks t ON t.id = u.track_id WHERE u.track_id IN ({ph}) AND {NO_AUDIO}"
        ))?;
        let rows = stmt.query_map(params_from_iter(chunk.iter().map(|i| i.as_str())), |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, i64>(2)?))
        })?;
        for row in rows {
            let (id, kind, at) = row?;
            if is_fresh(at, now_ms) && UnplayableKind::parse(&kind).is_some() {
                out.insert(TrackId(id));
            }
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::repo::{FileLocation, MediaFile, put_media_file, set_state, tests as fx, upsert_track};
    use crate::Db;
    use mixtape_core::TrackState;

    const T0: i64 = 1_800_000_000_000;

    fn u(kind: UnplayableKind, reason: &str) -> Unplayable {
        Unplayable { kind, reason: reason.into() }
    }

    fn id(s: &str) -> TrackId {
        TrackId::from(s)
    }

    fn with_tracks(names: &[&str]) -> (tempfile::TempDir, Db) {
        let (d, db) = fx::db();
        let names: Vec<String> = names.iter().map(|s| s.to_string()).collect();
        db.write(move |t| {
            for n in &names {
                upsert_track(t, &fx::meta(n, n, ("UCx", "X"), None))?;
            }
            Ok(())
        })
        .unwrap();
        (d, db)
    }

    fn file(track: &str, loc: FileLocation) -> MediaFile {
        MediaFile {
            track_id: id(track),
            path: format!("library/{track}.webm"),
            container: "webm".into(),
            itag: Some(251),
            size_bytes: 10,
            sample_rate: Some(48_000),
            location: loc,
        }
    }

    #[test]
    fn marking_a_remote_track_stores_kind_reason_and_time() {
        let (_d, db) = with_tracks(&["a"]);
        let m = u(UnplayableKind::Copyright, "It was removed following a copyright removal request");
        let stored = m.clone();
        assert!(db.write(move |t| mark(t, &id("a"), &stored, T0)).unwrap());
        assert_eq!(db.read(|c| get(c, &id("a"), T0 + 1)).unwrap(), Some(m));
    }

    #[test]
    fn a_track_without_a_row_is_not_marked_and_nothing_is_written() {
        let (_d, db) = with_tracks(&[]);
        assert!(!db.write(|t| mark(t, &id("ghost"), &u(UnplayableKind::Removed, "r"), T0)).unwrap());
        let n: i64 = db.read(|c| Ok(c.query_row("SELECT count(*) FROM track_unplayable", [], |r| r.get(0))?)).unwrap();
        assert_eq!(n, 0);
    }

    #[test]
    fn a_track_with_audio_is_never_marked() {
        let (_d, db) = with_tracks(&["lib", "cache"]);
        db.write(|t| {
            put_media_file(t, &file("lib", FileLocation::Library))?;
            put_media_file(t, &file("cache", FileLocation::Cache))
        })
        .unwrap();
        for track in ["lib", "cache"] {
            assert!(!db.write(|t| mark(t, &id(track), &u(UnplayableKind::Removed, "r"), T0)).unwrap(), "{track}");
        }
        let n: i64 = db.read(|c| Ok(c.query_row("SELECT count(*) FROM track_unplayable", [], |r| r.get(0))?)).unwrap();
        assert_eq!(n, 0);
    }

    #[test]
    fn a_broken_track_can_be_marked_it_has_no_file_to_play() {
        let (_d, db) = with_tracks(&["a"]);
        db.write(|t| {
            put_media_file(t, &file("a", FileLocation::Library))?;
            set_state(t, &id("a"), TrackState::Broken)
        })
        .unwrap();
        assert!(db.write(|t| mark(t, &id("a"), &u(UnplayableKind::Region, "r"), T0)).unwrap());
        assert!(db.read(|c| get(c, &id("a"), T0)).unwrap().is_some());
    }

    #[test]
    fn marking_again_replaces_kind_reason_and_time() {
        let (_d, db) = with_tracks(&["a"]);
        db.write(|t| mark(t, &id("a"), &u(UnplayableKind::Region, "first"), T0)).unwrap();
        db.write(|t| mark(t, &id("a"), &u(UnplayableKind::Removed, "second"), T0 + 5_000)).unwrap();
        assert_eq!(
            db.read(|c| get(c, &id("a"), T0 + 5_000)).unwrap(),
            Some(u(UnplayableKind::Removed, "second"))
        );
        // The renewed time counts: alive at TTL after the first mark, as it is 5 s younger.
        assert!(db.read(|c| get(c, &id("a"), T0 + UNPLAYABLE_TTL_MS + 1_000)).unwrap().is_some());
        let n: i64 = db.read(|c| Ok(c.query_row("SELECT count(*) FROM track_unplayable", [], |r| r.get(0))?)).unwrap();
        assert_eq!(n, 1, "one mark per track");
    }

    #[test]
    fn a_mark_expires_at_exactly_seven_days() {
        let (_d, db) = with_tracks(&["a"]);
        db.write(|t| mark(t, &id("a"), &u(UnplayableKind::Age, "r"), T0)).unwrap();
        assert_eq!(UNPLAYABLE_TTL_MS, 604_800_000);
        let at = |dt: i64| db.read(|c| get(c, &id("a"), T0 + dt)).unwrap();
        assert!(at(0).is_some());
        assert!(at(UNPLAYABLE_TTL_MS - 1).is_some(), "TTL - 1 ms");
        assert!(at(UNPLAYABLE_TTL_MS).is_none(), "exactly 7 days: gone");
        assert!(at(UNPLAYABLE_TTL_MS + 1).is_none(), "TTL + 1 ms");
        // The same through fresh_among.
        let ids = [id("a")];
        let among = |dt: i64| db.read(|c| fresh_among(c, &ids, T0 + dt)).unwrap().len();
        assert_eq!((among(UNPLAYABLE_TTL_MS - 1), among(UNPLAYABLE_TTL_MS)), (1, 0));
    }

    #[test]
    fn the_next_mark_deletes_stale_rows() {
        let (_d, db) = with_tracks(&["old", "new"]);
        db.write(|t| mark(t, &id("old"), &u(UnplayableKind::Age, "r"), T0)).unwrap();
        let rows = |db: &Db| -> Vec<String> {
            db.read(|c| {
                Ok(c.prepare("SELECT track_id FROM track_unplayable ORDER BY track_id")?
                    .query_map([], |r| r.get(0))?
                    .collect::<rusqlite::Result<_>>()?)
            })
            .unwrap()
        };
        // Expired but still stored: nothing sweeps on read.
        assert_eq!(rows(&db), ["old"]);
        db.write(|t| mark(t, &id("new"), &u(UnplayableKind::Age, "r"), T0 + UNPLAYABLE_TTL_MS)).unwrap();
        assert_eq!(rows(&db), ["new"], "the stale row is gone with the next mark");
        // A mark refused (track with audio) does not sweep either.
        db.write(|t| mark(t, &id("ghost"), &u(UnplayableKind::Age, "r"), T0 + 10 * UNPLAYABLE_TTL_MS)).unwrap();
        assert_eq!(rows(&db), ["new"]);
    }

    #[test]
    fn an_unknown_kind_from_a_newer_build_reads_as_no_mark() {
        let (_d, db) = with_tracks(&["a", "b"]);
        db.write(|t| {
            t.execute(
                "INSERT INTO track_unplayable(track_id, kind, reason, checked_at) VALUES ('a', 'teleported', 'r', ?1)",
                [T0],
            )?;
            mark(t, &id("b"), &u(UnplayableKind::Age, "r"), T0)
        })
        .unwrap();
        assert_eq!(db.read(|c| get(c, &id("a"), T0)).unwrap(), None);
        let both = [id("a"), id("b")];
        let fresh = db.read(|c| fresh_among(c, &both, T0)).unwrap();
        assert_eq!(fresh, HashSet::from([id("b")]));
    }

    #[test]
    fn a_long_reason_is_cut_at_300_chars() {
        let (_d, db) = with_tracks(&["a"]);
        db.write(|t| mark(t, &id("a"), &u(UnplayableKind::Removed, &"й".repeat(1_000)), T0)).unwrap();
        let got = db.read(|c| get(c, &id("a"), T0)).unwrap().unwrap();
        assert_eq!(got.reason.chars().count(), 300);
    }

    #[test]
    fn fresh_among_spans_chunks_and_ignores_unmarked_unknown_and_audio_tracks() {
        let names: Vec<String> = (0..1_200).map(|i| format!("t{i:04}")).collect();
        let refs: Vec<&str> = names.iter().map(String::as_str).collect();
        let (_d, db) = with_tracks(&refs);
        let ids: Vec<TrackId> = names.iter().map(|n| id(n)).collect();
        // Mark every third track, and give one marked track a file afterwards.
        let to_mark = ids.clone();
        db.write(move |t| {
            for (i, tid) in to_mark.iter().enumerate() {
                if i % 3 == 0 {
                    mark(t, tid, &u(UnplayableKind::Private, "r"), T0)?;
                }
            }
            put_media_file(t, &file("t0003", FileLocation::Cache))
        })
        .unwrap();
        let mut ask = ids.clone();
        ask.push(id("unknown"));
        let got = db.read(|c| fresh_among(c, &ask, T0 + 1)).unwrap();
        let want: HashSet<TrackId> =
            ids.iter().enumerate().filter(|(i, _)| i % 3 == 0 && *i != 3).map(|(_, t)| t.clone()).collect();
        assert_eq!(got.len(), 399);
        assert_eq!(got, want, "ids from all three chunks, the one with audio excluded");
        assert!(db.read(|c| fresh_among(c, &[], T0)).unwrap().is_empty());
    }

    #[test]
    fn clear_removes_the_mark_and_says_whether_there_was_one() {
        let (_d, db) = with_tracks(&["a"]);
        db.write(|t| mark(t, &id("a"), &u(UnplayableKind::Premium, "r"), T0)).unwrap();
        assert!(db.write(|t| clear(t, &id("a"))).unwrap());
        assert!(!db.write(|t| clear(t, &id("a"))).unwrap(), "twice");
        assert!(!db.write(|t| clear(t, &id("ghost"))).unwrap());
        assert_eq!(db.read(|c| get(c, &id("a"), T0)).unwrap(), None);
    }

    #[test]
    fn a_file_from_a_download_clears_the_mark_and_hides_a_stale_one() {
        let (_d, db) = with_tracks(&["a"]);
        db.write(|t| mark(t, &id("a"), &u(UnplayableKind::Copyright, "r"), T0)).unwrap();
        db.write(|t| put_media_file(t, &file("a", FileLocation::Library))).unwrap();
        let n: i64 = db.read(|c| Ok(c.query_row("SELECT count(*) FROM track_unplayable", [], |r| r.get(0))?)).unwrap();
        assert_eq!(n, 0, "the file cleared the row itself");
    }

    #[test]
    fn a_row_left_for_a_track_with_audio_reads_as_no_mark() {
        // Another build or a sync that set the state without clearing: audio wins.
        let (_d, db) = with_tracks(&["a"]);
        db.write(|t| {
            mark(t, &id("a"), &u(UnplayableKind::Copyright, "r"), T0)?;
            t.execute("UPDATE tracks SET state = 'downloaded' WHERE id = 'a'", [])?;
            Ok(())
        })
        .unwrap();
        assert_eq!(db.read(|c| get(c, &id("a"), T0)).unwrap(), None);
        assert!(db.read(|c| fresh_among(c, &[id("a")], T0)).unwrap().is_empty());
    }
}
