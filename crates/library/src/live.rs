//! Which tracks are live broadcasts (24/7 streams), by what YouTube last answered for them.
//!
//! The mark is a hint for the UI before a stream opens (a «LIVE» badge, no duration, no seek).
//! The truth is the resolver's answer when the track opens: it sets the mark (`true` for an
//! HLS answer, `false` for a file) so a broadcast that ended, or a video that became one, is
//! put right on the next open.

use crate::Result;
use mixtape_core::TrackId;
use rusqlite::{Connection, params};
use std::collections::HashSet;

/// Ids per `IN (...)` query, below SQLite's variable limit.
const CHUNK: usize = 500;

/// Marks `id` as live (`seen_at = now_ms`) or clears the mark.
pub fn set_live(conn: &Connection, id: &TrackId, live: bool, now_ms: i64) -> Result<()> {
    if live {
        conn.execute(
            "INSERT INTO live_tracks(track_id, seen_at) VALUES (?1, ?2)
             ON CONFLICT(track_id) DO UPDATE SET seen_at = excluded.seen_at",
            params![id.as_str(), now_ms],
        )?;
    } else {
        conn.execute("DELETE FROM live_tracks WHERE track_id = ?1", [id.as_str()])?;
    }
    Ok(())
}

/// Whether `id` is marked live; an unknown id is not.
pub fn is_live(conn: &Connection, id: &TrackId) -> Result<bool> {
    Ok(conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM live_tracks WHERE track_id = ?1)",
        [id.as_str()],
        |r| r.get(0),
    )?)
}

/// The ids of `ids` that are marked live.
pub fn live_among(conn: &Connection, ids: &[TrackId]) -> Result<HashSet<TrackId>> {
    let mut found = HashSet::new();
    for chunk in ids.chunks(CHUNK) {
        let marks = vec!["?"; chunk.len()].join(",");
        let mut stmt = conn.prepare(&format!(
            "SELECT track_id FROM live_tracks WHERE track_id IN ({marks})"
        ))?;
        let rows = stmt.query_map(
            rusqlite::params_from_iter(chunk.iter().map(TrackId::as_str)),
            |r| r.get::<_, String>(0),
        )?;
        for id in rows {
            found.insert(TrackId::new(id?));
        }
    }
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::open_writer;

    fn conn() -> (tempfile::TempDir, Connection) {
        let dir = tempfile::tempdir().unwrap();
        let conn = open_writer(&dir.path().join("t.db")).unwrap();
        (dir, conn)
    }

    fn id(s: &str) -> TrackId {
        TrackId::new(s)
    }

    #[test]
    fn an_unknown_id_is_not_live() {
        let (_d, c) = conn();
        assert!(!is_live(&c, &id("nope")).unwrap());
        assert!(live_among(&c, &[]).unwrap().is_empty());
        assert!(live_among(&c, &[id("nope")]).unwrap().is_empty());
    }

    #[test]
    fn set_true_false_true() {
        let (_d, c) = conn();
        set_live(&c, &id("a"), true, 1).unwrap();
        assert!(is_live(&c, &id("a")).unwrap());
        // Setting it again only moves `seen_at`.
        set_live(&c, &id("a"), true, 5).unwrap();
        let seen: i64 = c
            .query_row(
                "SELECT seen_at FROM live_tracks WHERE track_id = 'a'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(seen, 5);
        set_live(&c, &id("a"), false, 6).unwrap();
        assert!(!is_live(&c, &id("a")).unwrap());
        // Clearing what is not marked is fine.
        set_live(&c, &id("a"), false, 7).unwrap();
        set_live(&c, &id("a"), true, 8).unwrap();
        assert!(is_live(&c, &id("a")).unwrap());
    }

    #[test]
    fn live_among_returns_the_marked_subset() {
        let (_d, c) = conn();
        // Neither track is stored in `tracks`: the mark does not need a row there.
        set_live(&c, &id("a"), true, 1).unwrap();
        set_live(&c, &id("c"), true, 1).unwrap();
        let got = live_among(&c, &[id("a"), id("b"), id("c"), id("d")]).unwrap();
        assert_eq!(got, HashSet::from([id("a"), id("c")]));
    }

    #[test]
    fn live_among_handles_more_ids_than_one_chunk() {
        let (_d, c) = conn();
        let ids: Vec<TrackId> = (0..CHUNK * 2 + 7).map(|i| id(&format!("v{i}"))).collect();
        set_live(&c, &ids[3], true, 1).unwrap();
        set_live(&c, &ids[CHUNK + 1], true, 1).unwrap();
        set_live(&c, &ids[CHUNK * 2 + 6], true, 1).unwrap();
        let got = live_among(&c, &ids).unwrap();
        assert_eq!(got.len(), 3);
        assert!(got.contains(&ids[CHUNK * 2 + 6]));
    }

    #[test]
    fn the_mark_survives_a_reopen() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("t.db");
        set_live(&open_writer(&path).unwrap(), &id("a"), true, 1).unwrap();
        assert!(is_live(&open_writer(&path).unwrap(), &id("a")).unwrap());
    }
}
