//! Audio instead of clips (spec 008): which tracks still need the «is there an audio version»
//! check, what the check found, which video id a track plays and downloads as, and what to do
//! with a file of the wrong version. Pure SQL, no network: `sync` asks YouTube and writes the
//! answers here.
//!
//! The track row stays the library item (likes, playlists, plays, scrobbles use its id). Its
//! «current source» is `audio_id` when `audio_pref = 'auto'` and one is known, else the track's
//! own id; streaming, downloading and YouTube's loudness use the current source.

use crate::jobs::enqueue_replace;
use crate::{Error, Result};
use mixtape_core::TrackId;
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use ts_rs::TS;

/// A track with no audio version found is looked at again after this long.
pub const NOT_FOUND_RECHECK_MS: i64 = 30 * 24 * 60 * 60 * 1000;

/// What YouTube Music says a video is. (`sync` maps `yt::VideoKind`; «unknown» writes nothing.)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// A song: the audio-only upload (ATV).
    Audio,
    /// A music video.
    Video,
}

impl Kind {
    fn as_str(self) -> &'static str {
        match self {
            Self::Audio => "audio",
            Self::Video => "video",
        }
    }
}

/// The user's choice for a track that has an audio version.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AudioPref {
    /// Play the audio version when there is one.
    Auto,
    /// The user picked the clip.
    Clip,
}

impl AudioPref {
    fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Clip => "clip",
        }
    }
}

/// Which version of a track with an audio version is in use, for the UI.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum AudioVersion {
    Audio,
    Clip,
}

impl From<AudioVersion> for AudioPref {
    fn from(v: AudioVersion) -> Self {
        match v {
            AudioVersion::Audio => Self::Auto,
            AudioVersion::Clip => Self::Clip,
        }
    }
}

/// The current source of a track before and after a change (equal: nothing moved).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceChange {
    pub from: TrackId,
    pub to: TrackId,
}

impl SourceChange {
    pub fn moved(&self) -> bool {
        self.from != self.to
    }
}

/// A track the audio check should look at.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate {
    pub id: TrackId,
    pub title: String,
    /// Empty when the track has no artist.
    pub first_artist: String,
    pub duration_ms: u64,
}

/// What `apply_source_change` leaves for the caller.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Followup {
    /// Relative path of a cache file of the wrong version: its record is forgotten, the caller
    /// deletes the file (when nothing plays it).
    pub delete: Option<String>,
    /// A replacement download of the right version was queued; the old library file stays until
    /// it is done.
    pub queued: bool,
}

/// Download-job states that count as «queued for download».
const ACTIVE_JOB: &str = "'queued', 'running', 'paused'";

/// The candidate rule (FR-002), as a `SELECT … WHERE …` over `tracks t` joined with the oldest
/// active job `q`; `?1` is now (Unix ms). A YouTube track (11 characters, not `local…`) without
/// an album, of kind clip or unknown, that the user did not switch to the clip, has no audio
/// version yet, was not checked in the last 30 days, is not removed, and is in the library.
fn candidate_sql(extra_where: &str, order: &str) -> String {
    format!(
        "SELECT t.id, t.title,
                COALESCE((SELECT name FROM track_artists WHERE track_id = t.id AND position = 0), ''),
                t.duration_ms
         FROM tracks t
         LEFT JOIN (SELECT track_id, min(id) AS job FROM download_jobs
                    WHERE status IN ({ACTIVE_JOB}) GROUP BY track_id) q ON q.track_id = t.id
         WHERE length(t.id) = 11 AND t.id NOT LIKE 'local%'
           AND t.album_id IS NULL
           AND (t.video_kind IS NULL OR t.video_kind = 'video')
           AND t.audio_pref = 'auto' AND t.audio_id IS NULL
           AND (t.audio_checked_at IS NULL OR t.audio_checked_at <= ?1 - {NOT_FOUND_RECHECK_MS})
           AND NOT EXISTS (SELECT 1 FROM removed_tracks r WHERE r.track_id = t.id)
           AND (t.liked = 1 OR t.state = 'downloaded' OR q.job IS NOT NULL
                OR EXISTS (SELECT 1 FROM playlist_items p WHERE p.track_id = t.id))
           {extra_where}
         {order}"
    )
}

fn candidate_from_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<Candidate> {
    Ok(Candidate {
        id: TrackId(r.get(0)?),
        title: r.get(1)?,
        first_artist: r.get(2)?,
        duration_ms: r.get::<_, i64>(3)?.max(0) as u64,
    })
}

/// Tracks to check, at most `limit`: those with a queued download first (oldest job first),
/// then liked ones, newest like first, then the rest.
pub fn candidates(conn: &Connection, now: i64, limit: usize) -> Result<Vec<Candidate>> {
    let sql = candidate_sql(
        "",
        "ORDER BY q.job IS NULL, q.job, t.liked DESC, t.liked_at DESC, t.rowid LIMIT ?2",
    );
    let mut stmt = conn.prepare_cached(&sql)?;
    let rows = stmt
        .query_map(params![now, limit as i64], candidate_from_row)?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}

/// The candidate rule for one track.
pub fn needs_check(conn: &Connection, id: &TrackId, now: i64) -> Result<bool> {
    let sql = candidate_sql("AND t.id = ?2", "");
    let mut stmt = conn.prepare_cached(&sql)?;
    Ok(stmt.exists(params![now, id.as_str()])?)
}

/// Records what YouTube Music says the video is. Call on every save of a track from YouTube
/// (unknown kinds write nothing, so a known kind is never erased).
pub fn set_kind(conn: &Connection, id: &TrackId, kind: Kind) -> Result<()> {
    conn.execute(
        "UPDATE tracks SET video_kind = ?2 WHERE id = ?1",
        params![id.as_str(), kind.as_str()],
    )?;
    Ok(())
}

/// The check found `audio` for the clip `clip`: it is a clip, it plays as `audio` from now on
/// (unless the user chose the clip; `audio_pref` is not touched). The `audio` row must exist
/// (store it first). Follow with [`apply_source_change`].
pub fn set_found(conn: &Connection, clip: &TrackId, audio: &TrackId) -> Result<SourceChange> {
    if clip == audio {
        return Err(Error::Other(
            "a track cannot be its own audio version".into(),
        ));
    }
    let from = current_source(conn, clip)?;
    conn.execute(
        "UPDATE tracks SET audio_id = ?2, audio_checked_at = ?3, video_kind = 'video' WHERE id = ?1",
        params![clip.as_str(), audio.as_str(), crate::repo::now_ms()],
    )?;
    Ok(SourceChange {
        from,
        to: current_source(conn, clip)?,
    })
}

/// The check ran and found no audio version: look again after [`NOT_FOUND_RECHECK_MS`].
pub fn set_not_found(conn: &Connection, id: &TrackId, now: i64) -> Result<()> {
    conn.execute(
        "UPDATE tracks SET audio_checked_at = ?2 WHERE id = ?1",
        params![id.as_str(), now],
    )?;
    Ok(())
}

/// The check found the track is a song itself: never checked again.
pub fn set_is_audio(conn: &Connection, id: &TrackId, now: i64) -> Result<()> {
    conn.execute(
        "UPDATE tracks SET video_kind = 'audio', audio_checked_at = ?2 WHERE id = ?1",
        params![id.as_str(), now],
    )?;
    Ok(())
}

/// The user's choice. Follow with [`apply_source_change`] when the source moved.
pub fn set_pref(conn: &Connection, id: &TrackId, pref: AudioPref) -> Result<SourceChange> {
    let from = current_source(conn, id)?;
    conn.execute(
        "UPDATE tracks SET audio_pref = ?2 WHERE id = ?1",
        params![id.as_str(), pref.as_str()],
    )?;
    Ok(SourceChange {
        from,
        to: current_source(conn, id)?,
    })
}

/// The video id `id` streams, downloads and takes YouTube's loudness from: its audio version
/// when one is known and the user did not choose the clip, else `id` itself (also for an
/// unknown track).
pub fn current_source(conn: &Connection, id: &TrackId) -> Result<TrackId> {
    let source: Option<String> = conn
        .query_row(
            "SELECT CASE WHEN audio_pref = 'auto' AND audio_id IS NOT NULL THEN audio_id END
             FROM tracks WHERE id = ?1",
            [id.as_str()],
            |r| r.get(0),
        )
        .optional()?
        .flatten();
    Ok(source.map_or_else(|| id.clone(), TrackId))
}

/// Track → current source, only for tracks whose source is not themselves (the resolver map).
pub fn sources(conn: &Connection) -> Result<HashMap<TrackId, TrackId>> {
    let mut stmt = conn.prepare_cached(
        "SELECT id, audio_id FROM tracks WHERE audio_pref = 'auto' AND audio_id IS NOT NULL",
    )?;
    let rows = stmt
        .query_map([], |r| Ok((TrackId(r.get(0)?), TrackId(r.get(1)?))))?
        .collect::<rusqlite::Result<HashMap<_, _>>>()?;
    Ok(rows)
}

/// Tracks that have an audio version and which version they use, for the track menu.
pub fn versions(conn: &Connection) -> Result<Vec<(TrackId, AudioVersion)>> {
    let mut stmt = conn.prepare_cached(
        "SELECT id, audio_pref FROM tracks WHERE audio_id IS NOT NULL ORDER BY id",
    )?;
    let rows = stmt
        .query_map([], |r| {
            let pref: String = r.get(1)?;
            let version = if pref == "clip" {
                AudioVersion::Clip
            } else {
                AudioVersion::Audio
            };
            Ok((TrackId(r.get(0)?), version))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}

/// The video id the track's file was taken from (`None`: no file). A file recorded without a
/// source is the track's own.
pub fn file_source(conn: &Connection, id: &TrackId) -> Result<Option<TrackId>> {
    let row: Option<Option<String>> = conn
        .query_row(
            "SELECT source_id FROM media_files WHERE track_id = ?1",
            [id.as_str()],
            |r| r.get(0),
        )
        .optional()?;
    Ok(row.map(|s| s.map_or_else(|| id.clone(), TrackId)))
}

/// Records which video id the track's file was taken from. Call right after `put_media_file` /
/// `register_cached` (they reset it to «the track's own id»). The track's own id is stored as
/// NULL.
pub fn set_file_source(conn: &Connection, id: &TrackId, source: &TrackId) -> Result<()> {
    let stored = (source != id).then(|| source.as_str());
    conn.execute(
        "UPDATE media_files SET source_id = ?2 WHERE track_id = ?1",
        params![id.as_str(), stored],
    )?;
    Ok(())
}

/// After the current source of `id` changed (found, user choice): a cache file of another
/// version is forgotten at once (its path comes back to delete); a library file of another
/// version stays playable and a replacement download is queued (`jobs::enqueue_replace`,
/// source `audio`). A right file or no file: nothing to do.
pub fn apply_source_change(conn: &Connection, id: &TrackId) -> Result<Followup> {
    let row: Option<(String, String)> = conn
        .query_row(
            "SELECT path, location FROM media_files WHERE track_id = ?1",
            [id.as_str()],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let Some((path, location)) = row else {
        return Ok(Followup::default());
    };
    if file_source(conn, id)? == Some(current_source(conn, id)?) {
        return Ok(Followup::default());
    }
    if location == "cache" {
        crate::cache_lru::forget_cached(conn, id.as_str())?;
        return Ok(Followup {
            delete: Some(path),
            queued: false,
        });
    }
    let queued = enqueue_replace(conn, id, "audio")?.is_some();
    Ok(Followup {
        delete: None,
        queued,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Db;
    use crate::jobs::{self, JobStatus};
    use crate::repo::tests::{db, meta};
    use crate::repo::{
        FileLocation, MediaFile, put_media_file, set_liked, set_state, set_track_loudness, track,
        track_loudness, tracks_by_ids, upsert_track,
    };
    use mixtape_core::TrackState;

    const DAY: i64 = 24 * 60 * 60 * 1000;
    const NOW: i64 = 100 * DAY;
    // Eleven characters, as YouTube ids are.
    const CLIP: &str = "clipAAAAAAA";
    const SONG: &str = "songBBBBBBB";

    fn id(s: &str) -> TrackId {
        TrackId::from(s)
    }

    fn add(db: &Db, track: &str, liked: bool) {
        let track = track.to_owned();
        db.write(move |t| {
            upsert_track(t, &meta(&track, "Song", ("UCa", "Band"), None))?;
            if liked {
                set_liked(t, &id(&track), true)?;
            }
            Ok(())
        })
        .unwrap();
    }

    fn ids(db: &Db, limit: usize) -> Vec<String> {
        db.read(|c| candidates(c, NOW, limit))
            .unwrap()
            .into_iter()
            .map(|c| c.id.0)
            .collect()
    }

    fn sql(db: &Db, q: &'static str) {
        db.write(move |t| Ok(t.execute_batch(q)?)).unwrap();
    }

    fn file(db: &Db, track: &str, location: FileLocation, source: Option<&str>) {
        let rel = match location {
            FileLocation::Library => format!("library/{track}.webm"),
            FileLocation::Cache => format!("cache/{track}.webm"),
        };
        let track = track.to_owned();
        let source = source.map(str::to_owned);
        db.write(move |t| {
            put_media_file(
                t,
                &MediaFile {
                    track_id: id(&track),
                    path: rel,
                    container: "webm".into(),
                    itag: None,
                    size_bytes: 10,
                    sample_rate: None,
                    location,
                },
            )?;
            if let Some(s) = &source {
                set_file_source(t, &id(&track), &id(s))?;
            }
            Ok(())
        })
        .unwrap();
    }

    #[test]
    fn a_plain_liked_clip_is_a_candidate() {
        let (_d, db) = db();
        add(&db, CLIP, true);
        let c = db.read(|c| candidates(c, NOW, 10)).unwrap();
        assert_eq!(
            c,
            [Candidate {
                id: id(CLIP),
                title: "Song".into(),
                first_artist: "Band".into(),
                duration_ms: 180_000
            }]
        );
        assert!(db.read(|c| needs_check(c, &id(CLIP), NOW)).unwrap());
        assert!(
            !db.read(|c| needs_check(c, &id("nope0000000"), NOW))
                .unwrap()
        );
    }

    /// Each condition of the candidate rule, switched on and off.
    #[test]
    fn candidate_conditions() {
        let (_d, db) = db();
        let is_cand = |db: &Db| ids(db, 10) == [CLIP];
        let reset = "UPDATE tracks SET video_kind = NULL, album_id = NULL, audio_pref = 'auto', audio_id = NULL,
                     audio_checked_at = NULL, liked = 1, state = 'remote' WHERE id = 'clipAAAAAAA';
                     DELETE FROM removed_tracks; DELETE FROM playlist_items; DELETE FROM download_jobs;";
        add(&db, CLIP, true);
        add(&db, SONG, false);
        assert!(is_cand(&db));

        // Kind: unknown and video count, audio does not.
        sql(
            &db,
            "UPDATE tracks SET video_kind = 'video' WHERE id = 'clipAAAAAAA'",
        );
        assert!(is_cand(&db));
        sql(
            &db,
            "UPDATE tracks SET video_kind = 'audio' WHERE id = 'clipAAAAAAA'",
        );
        assert!(!is_cand(&db));
        sql(&db, reset);

        // Album: a track with one is not a candidate.
        db.write(|t| {
            upsert_track(
                t,
                &meta(CLIP, "Song", ("UCa", "Band"), Some(("MPRE1", "Album"))),
            )
        })
        .unwrap();
        assert!(!is_cand(&db));
        sql(
            &db,
            "UPDATE tracks SET album_id = NULL WHERE id = 'clipAAAAAAA'",
        );
        assert!(is_cand(&db));

        // The user chose the clip.
        sql(
            &db,
            "UPDATE tracks SET audio_pref = 'clip' WHERE id = 'clipAAAAAAA'",
        );
        assert!(!is_cand(&db));
        sql(&db, reset);

        // An audio version is already known.
        sql(
            &db,
            "UPDATE tracks SET audio_id = 'songBBBBBBB' WHERE id = 'clipAAAAAAA'",
        );
        assert!(!is_cand(&db));
        sql(&db, reset);

        // Removed.
        sql(
            &db,
            "INSERT INTO removed_tracks(track_id, removed_at) VALUES ('clipAAAAAAA', 1)",
        );
        assert!(!is_cand(&db));
        sql(&db, reset);

        // Not in the library: not liked, no playlist, not downloaded, no job.
        sql(&db, "UPDATE tracks SET liked = 0 WHERE id = 'clipAAAAAAA'");
        assert!(!is_cand(&db));
        // …each way in brings it back.
        sql(
            &db,
            "UPDATE tracks SET state = 'downloaded' WHERE id = 'clipAAAAAAA'",
        );
        assert!(is_cand(&db));
        sql(&db, reset);
        sql(&db, "UPDATE tracks SET liked = 0 WHERE id = 'clipAAAAAAA'");
        sql(
            &db,
            "INSERT INTO playlists(id, title, origin) VALUES ('pl', 'P', 'local')",
        );
        sql(
            &db,
            "INSERT INTO playlist_items(playlist_id, position, track_id) VALUES ('pl', 0, 'clipAAAAAAA')",
        );
        assert!(is_cand(&db));
        sql(&db, reset);
        sql(&db, "UPDATE tracks SET liked = 0 WHERE id = 'clipAAAAAAA'");
        for status in ["queued", "running", "paused"] {
            db.write(move |t| {
                t.execute("DELETE FROM download_jobs", [])?;
                t.execute(
                    "INSERT INTO download_jobs(track_id, source, status, updated_at) VALUES ('clipAAAAAAA', 's', ?1, 1)",
                    [status],
                )?;
                Ok(())
            })
            .unwrap();
            assert!(is_cand(&db), "{status}");
        }
        for status in ["done", "failed"] {
            db.write(move |t| {
                t.execute("DELETE FROM download_jobs", [])?;
                t.execute(
                    "INSERT INTO download_jobs(track_id, source, status, updated_at) VALUES ('clipAAAAAAA', 's', ?1, 1)",
                    [status],
                )?;
                Ok(())
            })
            .unwrap();
            assert!(!is_cand(&db), "{status}");
        }
    }

    #[test]
    fn only_youtube_ids_are_candidates() {
        let (_d, db) = db();
        // local import (16), SoundCloud (18), a short test id: none of them.
        for track in ["local0123456789ab", "sc0123456789abcdef", "short"] {
            add(&db, track, true);
        }
        assert_eq!(ids(&db, 10), Vec::<String>::new());
        // `local…` with a YouTube-length id is still local.
        add(&db, "localABCDEF", true);
        assert_eq!(ids(&db, 10), Vec::<String>::new());
        add(&db, CLIP, true);
        assert_eq!(ids(&db, 10), [CLIP]);
        for t in ["local0123456789ab", "sc0123456789abcdef", "localABCDEF"] {
            assert!(!db.read(|c| needs_check(c, &id(t), NOW)).unwrap(), "{t}");
        }
    }

    #[test]
    fn not_found_is_rechecked_after_30_days() {
        let (_d, db) = db();
        add(&db, CLIP, true);
        db.write(|t| set_not_found(t, &id(CLIP), NOW - 29 * DAY))
            .unwrap();
        assert!(ids(&db, 10).is_empty());
        assert!(!db.read(|c| needs_check(c, &id(CLIP), NOW)).unwrap());
        db.write(|t| set_not_found(t, &id(CLIP), NOW - 31 * DAY))
            .unwrap();
        assert_eq!(ids(&db, 10), [CLIP]);
        // Exactly 30 days: due.
        db.write(|t| set_not_found(t, &id(CLIP), NOW - 30 * DAY))
            .unwrap();
        assert_eq!(ids(&db, 10), [CLIP]);
        // A fresh «not found» takes it out again.
        db.write(|t| set_not_found(t, &id(CLIP), NOW)).unwrap();
        assert!(ids(&db, 10).is_empty());
    }

    #[test]
    fn queued_downloads_come_first_then_newest_likes() {
        let (_d, db) = db();
        let names = [
            "aaaaaaaaaaa",
            "bbbbbbbbbbb",
            "ccccccccccc",
            "ddddddddddd",
            "eeeeeeeeeee",
        ];
        for n in names {
            add(&db, n, false);
        }
        db.write(|t| {
            // Liked: b (old), c (new). Playlist only: a. Queued: e (job 1), d (job 2).
            t.execute("UPDATE tracks SET liked = 1, liked_at = 10 WHERE id = 'bbbbbbbbbbb'", [])?;
            t.execute("UPDATE tracks SET liked = 1, liked_at = 20 WHERE id = 'ccccccccccc'", [])?;
            t.execute("INSERT INTO playlists(id, title, origin) VALUES ('pl', 'P', 'local')", [])?;
            t.execute("INSERT INTO playlist_items(playlist_id, position, track_id) VALUES ('pl', 0, 'aaaaaaaaaaa')", [])?;
            jobs::enqueue(t, &id("eeeeeeeeeee"), "sync")?;
            jobs::enqueue(t, &id("ddddddddddd"), "sync")?;
            Ok(())
        })
        .unwrap();
        assert_eq!(
            ids(&db, 10),
            [
                "eeeeeeeeeee",
                "ddddddddddd",
                "ccccccccccc",
                "bbbbbbbbbbb",
                "aaaaaaaaaaa"
            ]
        );
        assert_eq!(ids(&db, 3), ["eeeeeeeeeee", "ddddddddddd", "ccccccccccc"]);
        assert!(ids(&db, 0).is_empty());
    }

    #[test]
    fn a_hundred_candidates_are_cut_to_the_limit() {
        let (_d, db) = db();
        db.write(|t| {
            for i in 0..120 {
                let id = format!("track{i:06}");
                upsert_track(t, &meta(&id, "S", ("UCa", "B"), None))?;
                set_liked(t, &TrackId(id), true)?;
            }
            Ok(())
        })
        .unwrap();
        assert_eq!(ids(&db, 100).len(), 100);
    }

    #[test]
    fn found_and_current_source() {
        let (_d, db) = db();
        add(&db, CLIP, true);
        add(&db, SONG, false);
        assert_eq!(db.read(|c| current_source(c, &id(CLIP))).unwrap(), id(CLIP));
        assert_eq!(
            db.read(|c| current_source(c, &id("unknown0000"))).unwrap(),
            id("unknown0000")
        );
        assert!(db.read(sources).unwrap().is_empty());

        let change = db.write(|t| set_found(t, &id(CLIP), &id(SONG))).unwrap();
        assert_eq!(
            change,
            SourceChange {
                from: id(CLIP),
                to: id(SONG)
            }
        );
        assert!(change.moved());
        assert_eq!(db.read(|c| current_source(c, &id(CLIP))).unwrap(), id(SONG));
        // The audio row itself still plays as itself.
        assert_eq!(db.read(|c| current_source(c, &id(SONG))).unwrap(), id(SONG));
        assert_eq!(
            db.read(sources).unwrap(),
            HashMap::from([(id(CLIP), id(SONG))])
        );
        assert_eq!(
            db.read(versions).unwrap(),
            [(id(CLIP), AudioVersion::Audio)]
        );
        // Found: no longer a candidate, and marked a clip.
        assert!(ids(&db, 10).is_empty());
        let kind: String = db
            .read(|c| {
                Ok(
                    c.query_row("SELECT video_kind FROM tracks WHERE id = ?1", [CLIP], |r| {
                        r.get(0)
                    })?,
                )
            })
            .unwrap();
        assert_eq!(kind, "video");
        // A track is not its own audio version.
        assert!(db.write(|t| set_found(t, &id(CLIP), &id(CLIP))).is_err());
    }

    #[test]
    fn set_pref_goes_both_ways_and_found_keeps_the_choice() {
        let (_d, db) = db();
        add(&db, CLIP, true);
        add(&db, SONG, false);
        db.write(|t| set_found(t, &id(CLIP), &id(SONG))).unwrap();

        let back = db
            .write(|t| set_pref(t, &id(CLIP), AudioPref::Clip))
            .unwrap();
        assert_eq!(
            back,
            SourceChange {
                from: id(SONG),
                to: id(CLIP)
            }
        );
        assert_eq!(db.read(|c| current_source(c, &id(CLIP))).unwrap(), id(CLIP));
        assert!(db.read(sources).unwrap().is_empty());
        assert_eq!(db.read(versions).unwrap(), [(id(CLIP), AudioVersion::Clip)]);

        // A later check finding the same (or another) audio row does not take the choice away.
        let again = db.write(|t| set_found(t, &id(CLIP), &id(SONG))).unwrap();
        assert!(!again.moved());
        assert_eq!(db.read(|c| current_source(c, &id(CLIP))).unwrap(), id(CLIP));
        assert_eq!(db.read(versions).unwrap(), [(id(CLIP), AudioVersion::Clip)]);
        // …and not a candidate again either.
        assert!(ids(&db, 10).is_empty());

        let fwd = db
            .write(|t| set_pref(t, &id(CLIP), AudioVersion::Audio.into()))
            .unwrap();
        assert_eq!(
            fwd,
            SourceChange {
                from: id(CLIP),
                to: id(SONG)
            }
        );
        // No-op change.
        assert!(
            !db.write(|t| set_pref(t, &id(CLIP), AudioPref::Auto))
                .unwrap()
                .moved()
        );
        // A choice on a track without an audio version moves nothing.
        add(&db, "otherCCCCCC", true);
        assert!(
            !db.write(|t| set_pref(t, &id("otherCCCCCC"), AudioPref::Clip))
                .unwrap()
                .moved()
        );
    }

    #[test]
    fn is_audio_ends_the_checking() {
        let (_d, db) = db();
        add(&db, CLIP, true);
        db.write(|t| set_is_audio(t, &id(CLIP), NOW)).unwrap();
        assert!(ids(&db, 10).is_empty());
        // Even after the recheck time.
        db.write(|t| set_not_found(t, &id(CLIP), 0)).unwrap();
        assert!(ids(&db, 10).is_empty());
    }

    #[test]
    fn set_kind_and_the_audio_version_row_deletion() {
        let (_d, db) = db();
        add(&db, CLIP, true);
        let kind = |db: &Db| -> Option<String> {
            db.read(|c| {
                Ok(
                    c.query_row("SELECT video_kind FROM tracks WHERE id = ?1", [CLIP], |r| {
                        r.get(0)
                    })?,
                )
            })
            .unwrap()
        };
        assert_eq!(kind(&db), None);
        db.write(|t| set_kind(t, &id(CLIP), Kind::Video)).unwrap();
        assert_eq!(kind(&db).as_deref(), Some("video"));
        db.write(|t| set_kind(t, &id(CLIP), Kind::Audio)).unwrap();
        assert_eq!(kind(&db).as_deref(), Some("audio"));

        // The audio row is deleted: the clip plays as itself again.
        sql(&db, "UPDATE tracks SET video_kind = NULL");
        add(&db, SONG, false);
        db.write(|t| set_found(t, &id(CLIP), &id(SONG))).unwrap();
        sql(&db, "DELETE FROM tracks WHERE id = 'songBBBBBBB'");
        assert_eq!(db.read(|c| current_source(c, &id(CLIP))).unwrap(), id(CLIP));
        assert!(db.read(versions).unwrap().is_empty());
    }

    #[test]
    fn file_source_defaults_to_the_track_and_resets_on_a_new_file() {
        let (_d, db) = db();
        add(&db, CLIP, true);
        assert_eq!(db.read(|c| file_source(c, &id(CLIP))).unwrap(), None);
        file(&db, CLIP, FileLocation::Library, None);
        assert_eq!(
            db.read(|c| file_source(c, &id(CLIP))).unwrap(),
            Some(id(CLIP))
        );
        db.write(|t| set_file_source(t, &id(CLIP), &id(SONG)))
            .unwrap();
        assert_eq!(
            db.read(|c| file_source(c, &id(CLIP))).unwrap(),
            Some(id(SONG))
        );
        // Recording the track's own id is the same as no source.
        db.write(|t| set_file_source(t, &id(CLIP), &id(CLIP)))
            .unwrap();
        let raw: Option<String> = db
            .read(|c| {
                Ok(c.query_row(
                    "SELECT source_id FROM media_files WHERE track_id = ?1",
                    [CLIP],
                    |r| r.get(0),
                )?)
            })
            .unwrap();
        assert_eq!(raw, None);
        // A new file through put_media_file or register_cached forgets the old source.
        db.write(|t| set_file_source(t, &id(CLIP), &id(SONG)))
            .unwrap();
        file(&db, CLIP, FileLocation::Library, None);
        assert_eq!(
            db.read(|c| file_source(c, &id(CLIP))).unwrap(),
            Some(id(CLIP))
        );
        sql(&db, "DELETE FROM media_files");
        db.write(|t| {
            crate::cache_lru::register_cached(
                t,
                &id(CLIP),
                "cache/clipAAAAAAA.webm",
                "webm",
                None,
                3,
            )?;
            set_file_source(t, &id(CLIP), &id(SONG))?;
            crate::cache_lru::register_cached(
                t,
                &id(CLIP),
                "cache/clipAAAAAAA.webm",
                "webm",
                None,
                3,
            )?;
            Ok(())
        })
        .unwrap();
        assert_eq!(
            db.read(|c| file_source(c, &id(CLIP))).unwrap(),
            Some(id(CLIP))
        );
    }

    fn found(db: &Db) {
        add(db, CLIP, true);
        add(db, SONG, false);
        db.write(|t| set_found(t, &id(CLIP), &id(SONG))).unwrap();
    }

    #[test]
    fn source_change_without_a_file_does_nothing() {
        let (_d, db) = db();
        found(&db);
        let f = db.write(|t| apply_source_change(t, &id(CLIP))).unwrap();
        assert_eq!(f, Followup::default());
        assert!(db.read(jobs::next_queued).unwrap().is_none());
    }

    #[test]
    fn source_change_forgets_a_wrong_cache_file() {
        let (_d, db) = db();
        add(&db, CLIP, true);
        add(&db, SONG, false);
        file(&db, CLIP, FileLocation::Cache, None);
        db.write(|t| set_found(t, &id(CLIP), &id(SONG))).unwrap();
        let f = db.write(|t| apply_source_change(t, &id(CLIP))).unwrap();
        assert_eq!(
            f,
            Followup {
                delete: Some("cache/clipAAAAAAA.webm".into()),
                queued: false
            }
        );
        assert!(
            db.read(|c| crate::repo::media_file(c, &id(CLIP)))
                .unwrap()
                .is_none()
        );
        let t = db.read(|c| track(c, &id(CLIP))).unwrap().unwrap();
        assert_eq!(t.state, TrackState::Remote);
        assert!(
            db.read(jobs::next_queued).unwrap().is_none(),
            "no download for a cache file"
        );
    }

    #[test]
    fn source_change_queues_a_replacement_and_keeps_a_wrong_library_file() {
        let (_d, db) = db();
        add(&db, CLIP, true);
        add(&db, SONG, false);
        file(&db, CLIP, FileLocation::Library, None);
        db.write(|t| set_found(t, &id(CLIP), &id(SONG))).unwrap();
        let f = db.write(|t| apply_source_change(t, &id(CLIP))).unwrap();
        assert_eq!(
            f,
            Followup {
                delete: None,
                queued: true
            }
        );
        // The old file and its record stay, the track stays downloaded.
        let m = db
            .read(|c| crate::repo::media_file(c, &id(CLIP)))
            .unwrap()
            .unwrap();
        assert_eq!(
            (m.path.as_str(), m.location),
            ("library/clipAAAAAAA.webm", FileLocation::Library)
        );
        assert_eq!(
            db.read(|c| track(c, &id(CLIP))).unwrap().unwrap().state,
            TrackState::Downloaded
        );
        let job = db.read(jobs::next_queued).unwrap().unwrap();
        assert_eq!(
            (job.track_id, job.source.as_str(), job.status),
            (id(CLIP), "audio", JobStatus::Queued)
        );
        // Asking again does not queue a second job.
        let again = db.write(|t| apply_source_change(t, &id(CLIP))).unwrap();
        assert_eq!(
            again,
            Followup {
                delete: None,
                queued: false
            }
        );
    }

    #[test]
    fn source_change_leaves_a_right_file_alone() {
        let (_d, db) = db();
        add(&db, CLIP, true);
        add(&db, SONG, false);
        file(&db, CLIP, FileLocation::Library, Some(SONG));
        db.write(|t| set_found(t, &id(CLIP), &id(SONG))).unwrap();
        assert_eq!(
            db.write(|t| apply_source_change(t, &id(CLIP))).unwrap(),
            Followup::default()
        );
        assert!(db.read(jobs::next_queued).unwrap().is_none());
        // Switching back to the clip makes that file the wrong one.
        db.write(|t| set_pref(t, &id(CLIP), AudioPref::Clip))
            .unwrap();
        let f = db.write(|t| apply_source_change(t, &id(CLIP))).unwrap();
        assert!(f.queued);
        // A clip file after switching back is right, and nothing happens.
        let (_d2, db2) = crate::repo::tests::db();
        add(&db2, CLIP, true);
        add(&db2, SONG, false);
        file(&db2, CLIP, FileLocation::Cache, None);
        db2.write(|t| set_found(t, &id(CLIP), &id(SONG))).unwrap();
        db2.write(|t| set_pref(t, &id(CLIP), AudioPref::Clip))
            .unwrap();
        assert_eq!(
            db2.write(|t| apply_source_change(t, &id(CLIP))).unwrap(),
            Followup::default()
        );
    }

    #[test]
    fn a_tombstoned_track_gets_no_replacement() {
        let (_d, db) = db();
        add(&db, CLIP, true);
        add(&db, SONG, false);
        file(&db, CLIP, FileLocation::Library, None);
        db.write(|t| set_found(t, &id(CLIP), &id(SONG))).unwrap();
        sql(
            &db,
            "INSERT INTO removed_tracks(track_id, removed_at) VALUES ('clipAAAAAAA', 1)",
        );
        let f = db.write(|t| apply_source_change(t, &id(CLIP))).unwrap();
        assert_eq!(f, Followup::default());
    }

    #[test]
    fn upsert_track_keeps_kind_and_audio_columns() {
        let (_d, db) = db();
        found(&db);
        db.write(|t| {
            set_pref(t, &id(CLIP), AudioPref::Clip)?;
            set_kind(t, &id(CLIP), Kind::Video)?;
            set_not_found(t, &id(SONG), 77)
        })
        .unwrap();
        let read = |db: &Db| -> (Option<String>, Option<String>, String, Option<i64>) {
            db.read(|c| {
                Ok(c.query_row(
                    "SELECT video_kind, audio_id, audio_pref, audio_checked_at FROM tracks WHERE id = ?1",
                    [CLIP],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                )?)
            })
            .unwrap()
        };
        let before = read(&db);
        assert_eq!(before.0.as_deref(), Some("video"));
        assert_eq!(before.1.as_deref(), Some(SONG));
        // A sync save again (metadata changed, album now known).
        db.write(|t| {
            upsert_track(
                t,
                &meta(
                    CLIP,
                    "Song (Official Video)",
                    ("UCa", "Band"),
                    Some(("MP1", "A")),
                ),
            )
        })
        .unwrap();
        assert_eq!(read(&db), before);
    }

    #[test]
    fn tracks_by_ids_shows_the_length_of_the_current_source() {
        let (_d, db) = db();
        add(&db, CLIP, true);
        add(&db, SONG, false);
        db.write(|t| {
            t.execute(
                "UPDATE tracks SET duration_ms = 200000 WHERE id = ?1",
                [CLIP],
            )?;
            t.execute(
                "UPDATE tracks SET duration_ms = 214000 WHERE id = ?1",
                [SONG],
            )?;
            Ok(())
        })
        .unwrap();
        let len =
            |db: &Db, i: &str| db.read(|c| tracks_by_ids(c, &[id(i)])).unwrap()[0].duration_ms;
        assert_eq!(len(&db, CLIP), 200_000);
        db.write(|t| set_found(t, &id(CLIP), &id(SONG))).unwrap();
        assert_eq!(len(&db, CLIP), 214_000);
        assert_eq!(len(&db, SONG), 214_000);
        db.write(|t| set_pref(t, &id(CLIP), AudioPref::Clip))
            .unwrap();
        assert_eq!(len(&db, CLIP), 200_000);
        // An audio version of unknown length (0) does not blank the clip's length.
        db.write(|t| set_pref(t, &id(CLIP), AudioPref::Auto))
            .unwrap();
        sql(
            &db,
            "UPDATE tracks SET duration_ms = 0 WHERE id = 'songBBBBBBB'",
        );
        assert_eq!(len(&db, CLIP), 200_000);
        // Order and presence are as before.
        let all = db
            .read(|c| tracks_by_ids(c, &[id(SONG), id("nothere0000"), id(CLIP)]))
            .unwrap();
        assert_eq!(
            all.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(),
            [SONG, CLIP]
        );
    }

    #[test]
    fn loudness_follows_the_source_and_the_choice() {
        let (_d, db) = db();
        add(&db, CLIP, true);
        add(&db, SONG, false);
        let get = |db: &Db| db.read(|c| track_loudness(c, &id(CLIP))).unwrap();
        db.write(|t| set_track_loudness(t, &id(CLIP), -8.0))
            .unwrap();
        assert_eq!(get(&db).lufs, Some(-8.0));
        db.write(|t| set_found(t, &id(CLIP), &id(SONG))).unwrap();
        // The audio version has no value yet: the clip's own stays.
        assert_eq!(get(&db).lufs, Some(-8.0));
        db.write(|t| set_track_loudness(t, &id(SONG), -10.5))
            .unwrap();
        let l = get(&db);
        assert_eq!((l.lufs, l.has_youtube), (Some(-10.5), true));
        // The clip chosen: its own value again.
        db.write(|t| set_pref(t, &id(CLIP), AudioPref::Clip))
            .unwrap();
        assert_eq!(get(&db).lufs, Some(-8.0));
        // A measurement of the file still beats both.
        db.write(|t| set_pref(t, &id(CLIP), AudioPref::Auto))
            .unwrap();
        file(&db, CLIP, FileLocation::Library, Some(SONG));
        db.write(|t| crate::repo::set_loudness(t, &id(CLIP), -9.1, -0.5))
            .unwrap();
        let l = get(&db);
        assert_eq!((l.lufs, l.true_peak), (Some(-9.1), Some(-0.5)));
        // State is untouched by all of it.
        db.write(|t| set_state(t, &id(CLIP), TrackState::Downloaded))
            .unwrap();
    }
}
