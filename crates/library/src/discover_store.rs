//! The SQL side of «Поиск новых интересов»: what the owner has heard (for [`discover::filter`]
//! to leave out), the verdicts on suggested songs, the «Находки» playlist and the rows verdicts
//! travel in between the PC and the phone (specs/012-discovery-game, plan D6–D9).
//!
//! Functions take a `&Connection`; inside `Db::write` a `&Transaction` derefs to one.
//!
//! [`discover::filter`]: crate::discover::filter

use crate::discover::{SKIP_TTL_MS, Taste};
use crate::likes::is_youtube_track;
use crate::peer_store::{PeerTrack, store_tracks};
use crate::twins::{SongKey, artist_key};
use crate::{Error, Result, playlists, repo};
use mixtape_core::{ArtistRef, PlaylistId, TrackId};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};

/// Setting: the id of the «Находки» playlist on this device (a JSON string).
const FINDS_KEY: &str = "discover_finds_playlist";
/// Setting: the highest `seq` ever handed out, so deleting the newest verdict never lets a
/// number be used twice (a peer whose cursor is past it would never see the new row).
const SEQ_KEY: &str = "discover_seq";
/// Setting: peer device id → how far its verdicts were exchanged (a JSON map).
const CURSOR_KEY: &str = "discover_peer_cursor";

const DAY_MS: i64 = 24 * 60 * 60 * 1000;
/// «Top artists» look at this much recent listening.
const TOP_WINDOW_MS: i64 = 90 * DAY_MS;
const TOP_ARTISTS: usize = 10;

fn get_json<T: serde::de::DeserializeOwned>(conn: &Connection, key: &str) -> Result<Option<T>> {
    let raw: Option<String> = conn
        .query_row("SELECT value FROM settings WHERE key = ?1", [key], |r| {
            r.get(0)
        })
        .optional()?;
    // A value that no longer parses is the same as none: the caller starts over.
    Ok(raw.and_then(|s| serde_json::from_str(&s).ok()))
}

fn set_json<T: Serialize>(conn: &Connection, key: &str, value: &T) -> Result<()> {
    conn.execute(
        "INSERT INTO settings(key, value) VALUES (?1, ?2)
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        params![key, serde_json::to_string(value)?],
    )?;
    Ok(())
}

// ---------- taste ----------

/// What the owner has heard, liked and judged, as of `now` (Unix ms).
///
/// - **Played** — any track with a logged play on any device (`play_events` already holds both
///   devices' plays, specs 007) or a `play_stats.play_count` from before the log existed. A
///   track's plays are the larger of the two counts, so a play in both is not counted twice. A
///   played clip also puts its audio version's id in.
/// - **Liked** — `tracks.liked`.
/// - **Judged** — every find, and skips younger than [`SKIP_TTL_MS`]: tastes change, and a pool
///   that only shrinks dries up.
///
/// An empty library gives an empty taste, not an error.
pub fn taste(conn: &Connection, now: i64) -> Result<Taste> {
    let mut t = Taste::default();

    let mut stmt = conn.prepare_cached(
        "SELECT t.id, t.audio_id, t.title, t.duration_ms,
                (SELECT name FROM track_artists WHERE track_id = t.id AND position = 0),
                MAX(COALESCE(e.n, 0), COALESCE(s.play_count, 0))
         FROM tracks t
         LEFT JOIN (SELECT track_id, count(*) AS n FROM play_events GROUP BY track_id) e ON e.track_id = t.id
         LEFT JOIN play_stats s ON s.track_id = t.id
         WHERE COALESCE(e.n, 0) > 0 OR COALESCE(s.play_count, 0) > 0",
    )?;
    let rows = stmt.query_map([], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, Option<String>>(1)?,
            r.get::<_, String>(2)?,
            r.get::<_, i64>(3)?,
            r.get::<_, Option<String>>(4)?,
            r.get::<_, i64>(5)?,
        ))
    })?;
    for row in rows {
        let (id, audio_id, title, duration_ms, artist, plays) = row?;
        t.played_ids.insert(id);
        t.played_ids.extend(audio_id);
        let artist = artist.unwrap_or_default();
        let akey = artist_key(&artist);
        if !akey.is_empty() {
            *t.artist_plays.entry(akey).or_default() += plays.max(0) as u32;
        }
        push_key(&mut t.played_keys, title, artist, duration_ms);
    }

    let mut stmt = conn.prepare_cached(
        "SELECT t.id, t.title, t.duration_ms,
                (SELECT name FROM track_artists WHERE track_id = t.id AND position = 0)
         FROM tracks t WHERE t.liked = 1",
    )?;
    let rows = stmt.query_map([], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, i64>(2)?,
            r.get::<_, Option<String>>(3)?,
        ))
    })?;
    for row in rows {
        let (id, title, duration_ms, artist) = row?;
        t.liked_ids.insert(id);
        let artist = artist.unwrap_or_default();
        let akey = artist_key(&artist);
        if !akey.is_empty() {
            *t.artist_likes.entry(akey).or_default() += 1;
        }
        push_key(&mut t.liked_keys, title, artist, duration_ms);
    }

    let mut stmt = conn.prepare_cached(
        "SELECT track_id, title, artist, duration_ms FROM discover_verdicts
         WHERE verdict = 'find' OR at > ?1",
    )?;
    let rows = stmt.query_map([now - SKIP_TTL_MS], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, String>(2)?,
            r.get::<_, i64>(3)?,
        ))
    })?;
    for row in rows {
        let (id, title, artist, duration_ms) = row?;
        t.verdict_ids.insert(id);
        push_key(&mut t.verdict_keys, title, artist, duration_ms);
    }

    t.top_artists = top_artist_totals(conn, now)?
        .into_iter()
        .take(TOP_ARTISTS)
        .map(|a| a.key)
        .collect();
    Ok(t)
}

/// A song key for matching; a length of 0 never matches (`twins::same_song`), so it is not kept.
fn push_key(keys: &mut Vec<SongKey>, title: String, first_artist: String, duration_ms: i64) {
    if duration_ms > 0 {
        keys.push(SongKey {
            title,
            first_artist,
            duration_ms: duration_ms as u64,
        });
    }
}

struct ArtistTotal {
    key: String,
    /// The name as the library spells it (the first seen for the most played track).
    name: String,
    plays: u32,
    /// The most played YouTube track, if the artist has one.
    best_youtube: Option<(u32, TrackId)>,
}

/// Plays of the last 90 days per artist, most played first (ties by key, for a stable order).
fn top_artist_totals(conn: &Connection, now: i64) -> Result<Vec<ArtistTotal>> {
    let mut stmt = conn.prepare_cached(
        "SELECT e.track_id, (SELECT name FROM track_artists WHERE track_id = e.track_id AND position = 0), count(*)
         FROM play_events e WHERE e.started_at >= ?1 GROUP BY e.track_id",
    )?;
    let rows = stmt.query_map([now - TOP_WINDOW_MS], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, Option<String>>(1)?,
            r.get::<_, i64>(2)?,
        ))
    })?;
    let mut by_key: HashMap<String, ArtistTotal> = HashMap::new();
    for row in rows {
        let (id, name, plays) = row?;
        let name = name.unwrap_or_default();
        let key = artist_key(&name);
        if key.is_empty() {
            continue;
        }
        let plays = plays.max(0) as u32;
        let id = TrackId(id);
        let entry = by_key.entry(key.clone()).or_insert_with(|| ArtistTotal {
            key,
            name,
            plays: 0,
            best_youtube: None,
        });
        entry.plays += plays;
        if is_youtube_track(&id) {
            let better = match &entry.best_youtube {
                None => true,
                Some((n, best)) => plays > *n || (plays == *n && id.as_str() < best.as_str()),
            };
            if better {
                entry.best_youtube = Some((plays, id));
            }
        }
    }
    let mut out: Vec<ArtistTotal> = by_key.into_values().collect();
    out.sort_by(|a, b| b.plays.cmp(&a.plays).then_with(|| a.key.cmp(&b.key)));
    Ok(out)
}

/// The owner's most played artists of the last 90 days with each one's most played YouTube
/// track (the seed of an artist radio): `(artist name, track id)`, most played artist first. An
/// artist with no YouTube track (local files only) is skipped, not counted toward `limit`.
pub fn top_artist_tracks(
    conn: &Connection,
    now: i64,
    limit: usize,
) -> Result<Vec<(String, TrackId)>> {
    Ok(top_artist_totals(conn, now)?
        .into_iter()
        .filter_map(|a| a.best_youtube.map(|(_, id)| (a.name, id)))
        .take(limit)
        .collect())
}

// ---------- verdicts ----------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Verdict {
    Find,
    Skip,
}

impl Verdict {
    pub fn as_str(self) -> &'static str {
        match self {
            Verdict::Find => "find",
            Verdict::Skip => "skip",
        }
    }

    fn parse(s: &str) -> Option<Self> {
        match s {
            "find" => Some(Verdict::Find),
            "skip" => Some(Verdict::Skip),
            _ => None,
        }
    }
}

/// The next change number: above everything handed out before, even by rows since deleted.
fn next_seq(conn: &Connection) -> Result<i64> {
    let counter: i64 = get_json(conn, SEQ_KEY)?.unwrap_or(0);
    let max: i64 = conn.query_row(
        "SELECT COALESCE(MAX(seq), 0) FROM discover_verdicts",
        [],
        |r| r.get(0),
    )?;
    let next = counter.max(max) + 1;
    set_json(conn, SEQ_KEY, &next)?;
    Ok(next)
}

struct Row<'a> {
    id: &'a str,
    verdict: Verdict,
    at: i64,
    device: &'a str,
    title: &'a str,
    artist: &'a str,
    duration_ms: u64,
}

fn put(conn: &Connection, r: &Row) -> Result<()> {
    let seq = next_seq(conn)?;
    conn.execute(
        "INSERT INTO discover_verdicts(track_id, verdict, at, device, title, artist, duration_ms, seq)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
         ON CONFLICT(track_id) DO UPDATE SET verdict = excluded.verdict, at = excluded.at,
            device = excluded.device, title = excluded.title, artist = excluded.artist,
            duration_ms = excluded.duration_ms, seq = excluded.seq",
        params![r.id, r.verdict.as_str(), r.at, r.device, r.title, r.artist, r.duration_ms as i64, seq],
    )?;
    Ok(())
}

/// The verdict on a track and when it was made, if any.
pub fn verdict(conn: &Connection, id: &TrackId) -> Result<Option<(Verdict, i64)>> {
    let row: Option<(String, i64)> = conn
        .query_row(
            "SELECT verdict, at FROM discover_verdicts WHERE track_id = ?1",
            [id.as_str()],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    Ok(row.and_then(|(v, at)| Verdict::parse(&v).map(|v| (v, at))))
}

/// Records the owner's verdict on `id` at `at` (Unix ms) on `device`; a new verdict replaces the
/// old one (a find can be changed to a skip and back). The track's names are copied from its
/// row (the game stores the round's cards first), so a later clip of the same song is still
/// recognised after the stub is pruned. Does not touch «Находки»: see [`add_find`].
pub fn judge(
    conn: &Connection,
    id: &TrackId,
    verdict: Verdict,
    at: i64,
    device: &str,
) -> Result<()> {
    let row: Option<(String, i64, Option<String>)> = conn
        .query_row(
            "SELECT title, duration_ms, (SELECT name FROM track_artists WHERE track_id = tracks.id AND position = 0)
             FROM tracks WHERE id = ?1",
            [id.as_str()],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    let (title, duration_ms, artist) =
        row.ok_or_else(|| Error::Other(format!("cannot judge an unknown track: {}", id.as_str())))?;
    put(
        conn,
        &Row {
            id: id.as_str(),
            verdict,
            at,
            device,
            title: &title,
            artist: artist.as_deref().unwrap_or(""),
            duration_ms: duration_ms.max(0) as u64,
        },
    )
}

/// Takes a verdict back (undo in a round). Nothing there is fine. A peer that already got the
/// verdict keeps it: an undo is seconds after the swipe, long before the next exchange.
pub fn unjudge(conn: &Connection, id: &TrackId) -> Result<()> {
    conn.execute(
        "DELETE FROM discover_verdicts WHERE track_id = ?1",
        [id.as_str()],
    )?;
    Ok(())
}

// ---------- «Находки» ----------

/// The «Находки» playlist, created (a local one titled `title`) when there is none yet or the
/// owner deleted it. A renamed one stays the target: only the id is remembered.
pub fn finds_playlist(conn: &Connection, title: &str) -> Result<PlaylistId> {
    if let Some(id) = get_json::<String>(conn, FINDS_KEY)? {
        let id = PlaylistId(id);
        if repo::playlist(conn, &id)?.is_some() {
            return Ok(id);
        }
    }
    let id = playlists::create(conn, title)?;
    set_json(conn, FINDS_KEY, &id.as_str())?;
    Ok(id)
}

/// Appends `id` to «Находки» unless it is already there; `true` when it was added. The track
/// row must exist (a playlist item points at it).
pub fn add_find(conn: &Connection, id: &TrackId, title: &str) -> Result<bool> {
    let playlist = finds_playlist(conn, title)?;
    if repo::playlist_track_ids(conn, &playlist)?.contains(id) {
        return Ok(false);
    }
    playlists::add(conn, &playlist, std::slice::from_ref(id))?;
    Ok(true)
}

/// Takes `id` out of «Находки» (every copy); `true` when something was removed. Never creates
/// the playlist.
pub fn remove_find(conn: &Connection, id: &TrackId) -> Result<bool> {
    let Some(playlist) = get_json::<String>(conn, FINDS_KEY)?.map(PlaylistId) else {
        return Ok(false);
    };
    if repo::playlist(conn, &playlist)?.is_none() {
        return Ok(false);
    }
    let items = repo::playlist_track_ids(conn, &playlist)?;
    let kept: Vec<TrackId> = items.iter().filter(|t| *t != id).cloned().collect();
    if kept.len() == items.len() {
        return Ok(false);
    }
    playlists::rewrite(conn, &playlist, &kept)?;
    Ok(true)
}

/// How many tracks «Находки» holds; 0 when it was never created (never creates it).
pub fn finds_count(conn: &Connection) -> Result<u32> {
    let Some(playlist) = get_json::<String>(conn, FINDS_KEY)?.map(PlaylistId) else {
        return Ok(0);
    };
    if repo::playlist(conn, &playlist)?.is_none() {
        return Ok(0);
    }
    Ok(repo::playlist_track_ids(conn, &playlist)?.len() as u32)
}

// ---------- sync ----------

/// One verdict as it travels between devices (peer revision 3).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PeerVerdict {
    pub id: TrackId,
    pub verdict: Verdict,
    /// Unix ms, by the clock of the device that decided.
    pub at: i64,
    pub title: String,
    /// The first artist; with the title and length it lets the other side match a clip of the
    /// song and make a stub of an unknown track.
    pub artist: String,
    pub duration_ms: u64,
}

/// Verdicts changed after `seq`, oldest change first, at most `limit`; and the change number to
/// store as the cursor once the other side has them: that of the last row sent, or `seq` when
/// nothing is new (a page cut by `limit` leaves the rest for the next exchange).
pub fn changed_since(conn: &Connection, seq: i64, limit: usize) -> Result<(Vec<PeerVerdict>, i64)> {
    let mut stmt = conn.prepare_cached(
        "SELECT track_id, verdict, at, title, artist, duration_ms, seq FROM discover_verdicts
         WHERE seq > ?1 ORDER BY seq LIMIT ?2",
    )?;
    let rows = stmt.query_map(params![seq, limit as i64], |r| {
        Ok((
            PeerVerdict {
                id: TrackId(r.get(0)?),
                verdict: Verdict::parse(&r.get::<_, String>(1)?).unwrap_or(Verdict::Skip),
                at: r.get(2)?,
                title: r.get(3)?,
                artist: r.get(4)?,
                duration_ms: r.get::<_, i64>(5)?.max(0) as u64,
            },
            r.get::<_, i64>(6)?,
        ))
    })?;
    let mut out = Vec::new();
    let mut upto = seq;
    for row in rows {
        let (v, s) = row?;
        upto = s;
        out.push(v);
    }
    Ok((out, upto))
}

/// Whether a verdict made at `new_at` replaces the one held (made at `old_at`): the newer wins,
/// and at the same moment a find beats a skip (losing a find costs more than keeping a skip).
fn replaces(new: Verdict, new_at: i64, old: Verdict, old_at: i64) -> bool {
    new_at > old_at || (new_at == old_at && new == Verdict::Find && old == Verdict::Skip)
}

/// Merges verdicts from the other device; returns how many changed anything here. Run it inside
/// a transaction. Idempotent: a row that is not newer than the held one is ignored, so a resend
/// after a lost answer changes nothing.
///
/// A winning find makes a stub of an unknown track and is appended to «Находки» (titled
/// `finds_title` if it must be created). Only a *winning* verdict touches the playlist: a find
/// the owner removed by hand is not put back by the same verdict arriving again, and a find that
/// lost to a later skip stays in the playlist.
pub fn merge(conn: &Connection, rows: &[PeerVerdict], finds_title: &str) -> Result<u32> {
    let mut changed = 0;
    for r in rows {
        if let Some((held, held_at)) = verdict(conn, &r.id)?
            && !replaces(r.verdict, r.at, held, held_at)
        {
            continue;
        }
        put(
            conn,
            &Row {
                id: r.id.as_str(),
                verdict: r.verdict,
                at: r.at,
                // The deciding device is not on the wire; the column only says it was not this one.
                device: "peer",
                title: &r.title,
                artist: &r.artist,
                duration_ms: r.duration_ms,
            },
        )?;
        if r.verdict == Verdict::Find {
            let artists = if r.artist.is_empty() {
                Vec::new()
            } else {
                vec![ArtistRef {
                    id: None,
                    name: r.artist.clone(),
                }]
            };
            store_tracks(
                conn,
                &[PeerTrack {
                    id: r.id.clone(),
                    title: r.title.clone(),
                    artists,
                    album: None,
                    duration_ms: r.duration_ms,
                }],
            )?;
            add_find(conn, &r.id, finds_title)?;
        }
        changed += 1;
    }
    Ok(changed)
}

/// How far verdicts were exchanged with the peer device `device` (0 before the first time).
pub fn peer_cursor(conn: &Connection, device: &str) -> Result<i64> {
    let map: BTreeMap<String, i64> = get_json(conn, CURSOR_KEY)?.unwrap_or_default();
    Ok(map.get(device).copied().unwrap_or(0))
}

/// Remembers the cursor for `device`; the caller sets it only once the exchange finished.
pub fn set_peer_cursor(conn: &Connection, device: &str, seq: i64) -> Result<()> {
    let mut map: BTreeMap<String, i64> = get_json(conn, CURSOR_KEY)?.unwrap_or_default();
    map.insert(device.to_owned(), seq);
    set_json(conn, CURSOR_KEY, &map)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::discover::{Candidate, Drop, Rules, filter};
    use crate::repo::tests::meta;
    use crate::repo::{set_liked, upsert_track};

    const NOW: i64 = 1_800_000_000_000;
    const DEVICE: &str = "this-device";

    /// A migrated database on disk. `Db::write` wants `'static` closures; here they may borrow.
    struct Lib {
        _dir: tempfile::TempDir,
        conn: Connection,
    }

    impl Lib {
        fn write<R>(&self, f: impl FnOnce(&Connection) -> Result<R>) -> Result<R> {
            f(&self.conn)
        }
        fn read<R>(&self, f: impl FnOnce(&Connection) -> Result<R>) -> Result<R> {
            f(&self.conn)
        }
    }

    fn db() -> Lib {
        let dir = tempfile::tempdir().unwrap();
        let conn = crate::db::open_writer(&dir.path().join("t.db")).unwrap();
        Lib { _dir: dir, conn }
    }

    fn yt(name: &str) -> TrackId {
        TrackId(format!("{name:x<11}"))
    }

    /// A track with its first artist; 180 s long unless `ms` says otherwise.
    fn add(db: &Lib, id: &str, title: &str, artist: &str, ms: u64) -> TrackId {
        let mut m = meta(
            yt(id).as_str(),
            title,
            (&format!("UC{artist}"), artist),
            None,
        );
        m.duration_ms = ms;
        db.write(|t| upsert_track(t, &m)).unwrap();
        yt(id)
    }

    fn play(db: &Lib, id: &TrackId, at: i64) {
        db.write(|t| crate::stats::record(t, id, at, 60_000))
            .unwrap();
    }

    fn play_on_other_device(db: &Lib, id: &TrackId, at: i64, seq: i64) {
        db.write(|t| {
            t.execute(
                "INSERT INTO play_events(track_id, started_at, listened_ms, device, seq) VALUES (?1, ?2, 60000, 'other', ?3)",
                params![id.as_str(), at, seq],
            )?;
            Ok(())
        })
        .unwrap();
    }

    fn taste_of(db: &Lib) -> Taste {
        db.read(|c| taste(c, NOW)).unwrap()
    }

    fn cand(id: &str, title: &str, artist: &str, ms: u64) -> Candidate {
        Candidate {
            id: yt(id),
            title: title.into(),
            artists: vec![artist.into()],
            duration_ms: ms,
            is_video: false,
            thumbnail: None,
            hits: vec![],
        }
    }

    fn dropped(db: &Lib, c: Candidate) -> Option<Drop> {
        let (kept, report) = filter(vec![c], &taste_of(db), &Rules::default());
        if kept.is_empty() {
            report.into_keys().next()
        } else {
            None
        }
    }

    fn items(db: &Lib, playlist: &PlaylistId) -> Vec<String> {
        db.read(|c| repo::playlist_track_ids(c, playlist))
            .unwrap()
            .into_iter()
            .map(|t| t.0.trim_end_matches('x').to_owned())
            .collect()
    }

    fn pv(id: &str, verdict: Verdict, at: i64) -> PeerVerdict {
        PeerVerdict {
            id: yt(id),
            verdict,
            at,
            title: format!("Title {id}"),
            artist: format!("Artist {id}"),
            duration_ms: 200_000,
        }
    }

    fn judge_at(db: &Lib, id: &TrackId, v: Verdict, at: i64) {
        db.write(|t| judge(t, id, v, at, DEVICE)).unwrap();
    }

    // ---------- taste ----------

    #[test]
    fn taste_of_an_empty_library_is_empty_and_does_not_fail() {
        let db = db();
        let t = taste_of(&db);
        assert!(t.played_ids.is_empty() && t.liked_ids.is_empty() && t.verdict_ids.is_empty());
        assert!(t.played_keys.is_empty() && t.artist_plays.is_empty() && t.top_artists.is_empty());
        assert!(t.is_empty_history());
    }

    #[test]
    fn plays_on_both_devices_count() {
        let db = db();
        let a = add(&db, "a", "Song A", "Band", 180_000);
        let b = add(&db, "b", "Song B", "Band", 180_000);
        play(&db, &a, NOW - 1000);
        play_on_other_device(&db, &b, NOW - 2000, 1);
        play_on_other_device(&db, &b, NOW - 3000, 2);
        let t = taste_of(&db);
        assert!(t.played_ids.contains(a.as_str()) && t.played_ids.contains(b.as_str()));
        assert_eq!(t.artist_plays[&artist_key("Band")], 3);
        assert_eq!(t.played_keys.len(), 2);
        assert!(!t.is_empty_history());
    }

    #[test]
    fn a_play_count_without_events_counts() {
        let db = db();
        let a = add(&db, "a", "Old Song", "Veteran", 180_000);
        db.write(|t| repo::record_play(t, &a, true)).unwrap();
        db.write(|t| repo::record_play(t, &a, false)).unwrap();
        let t = taste_of(&db);
        assert!(t.played_ids.contains(a.as_str()));
        assert_eq!(t.artist_plays[&artist_key("Veteran")], 2);
    }

    #[test]
    fn a_play_logged_in_both_places_is_not_counted_twice() {
        let db = db();
        let a = add(&db, "a", "Song", "Band", 180_000);
        for i in 0..3 {
            play(&db, &a, NOW - i);
            db.write(|t| repo::record_play(t, &a, true)).unwrap();
        }
        assert_eq!(taste_of(&db).artist_plays[&artist_key("Band")], 3);
    }

    #[test]
    fn a_track_never_played_is_not_played() {
        let db = db();
        add(&db, "a", "Never Heard", "Stranger", 180_000);
        let t = taste_of(&db);
        assert!(t.played_ids.is_empty() && t.artist_plays.is_empty());
    }

    #[test]
    fn a_played_clip_brings_its_audio_version_along() {
        let db = db();
        let clip = add(&db, "clip", "Song (Official Video)", "Band VEVO", 215_000);
        let audio = add(&db, "audio", "Song", "Band - Topic", 200_000);
        db.write(|t| {
            t.execute(
                "UPDATE tracks SET audio_id = ?2 WHERE id = ?1",
                params![clip.as_str(), audio.as_str()],
            )?;
            Ok(())
        })
        .unwrap();
        play(&db, &clip, NOW - 1000);
        let t = taste_of(&db);
        assert!(
            t.played_ids.contains(audio.as_str()),
            "the audio id is known as played"
        );
        // And an unrelated upload of the same song is caught by the key.
        assert_eq!(
            dropped(&db, cand("other", "Song", "Band", 205_000)),
            Some(Drop::Played)
        );
        assert_eq!(
            dropped(&db, cand("audio", "Anything", "Anyone", 1)),
            Some(Drop::Played)
        );
    }

    #[test]
    fn the_clip_of_a_played_track_is_filtered_by_song_key() {
        let db = db();
        let audio = add(&db, "audio", "Song", "Band", 200_000);
        play(&db, &audio, NOW - 1000);
        let mut clip = cand("clip", "Song (Official Video)", "Band VEVO", 214_000);
        clip.is_video = true;
        assert_eq!(dropped(&db, clip), Some(Drop::Played));
        assert_eq!(
            dropped(&db, cand("new", "Another Song", "Band", 200_000)),
            None
        );
    }

    #[test]
    fn a_liked_track_and_its_twin_are_liked() {
        let db = db();
        let single = add(&db, "single", "Loser", "Tame Impala", 200_000);
        db.write(|t| set_liked(t, &single, true)).unwrap();
        let t = taste_of(&db);
        assert!(t.liked_ids.contains(single.as_str()));
        assert_eq!(t.artist_likes[&artist_key("Tame Impala")], 1);
        assert_eq!(t.liked_keys.len(), 1);
        assert_eq!(
            dropped(&db, cand("album", "loser", "Tame Impala", 200_500)),
            Some(Drop::Liked)
        );
        assert_eq!(dropped(&db, cand("other", "Loser", "Beck", 200_000)), None);
    }

    #[test]
    fn three_liked_tracks_make_an_artist_known() {
        let db = db();
        for i in 0..3 {
            let id = add(&db, &format!("l{i}"), &format!("Liked {i}"), "Fav", 180_000);
            db.write(|t| set_liked(t, &id, true)).unwrap();
        }
        assert_eq!(taste_of(&db).artist_likes[&artist_key("Fav")], 3);
        assert_eq!(
            dropped(&db, cand("new", "Brand New", "Fav", 180_000)),
            Some(Drop::HeardArtist)
        );
    }

    #[test]
    fn a_skip_under_180_days_old_is_judged_and_an_older_one_returns() {
        let db = db();
        let young = add(&db, "young", "Young Skip", "A1", 200_000);
        let old = add(&db, "old", "Old Skip", "A2", 200_000);
        judge_at(&db, &young, Verdict::Skip, NOW - 179 * DAY_MS);
        judge_at(&db, &old, Verdict::Skip, NOW - 181 * DAY_MS);
        let t = taste_of(&db);
        assert!(t.verdict_ids.contains(young.as_str()));
        assert!(!t.verdict_ids.contains(old.as_str()));
        assert_eq!(t.verdict_keys.len(), 1);
        assert_eq!(dropped(&db, cand("young", "x", "y", 1)), Some(Drop::Judged));
        assert_eq!(
            dropped(&db, cand("again", "Young Skip", "A1", 200_000)),
            Some(Drop::Judged),
            "by song key too"
        );
        assert_eq!(
            dropped(&db, cand("old", "Old Skip", "A2", 200_000)),
            None,
            "back after 180 days"
        );
        assert_eq!(
            dropped(
                &db,
                cand("oldclip", "Old Skip (Official Video)", "A2", 200_000)
            ),
            None
        );
    }

    #[test]
    fn a_find_is_judged_forever() {
        let db = db();
        let a = add(&db, "a", "Old Find", "A1", 200_000);
        judge_at(&db, &a, Verdict::Find, NOW - 2000 * DAY_MS);
        assert!(taste_of(&db).verdict_ids.contains(a.as_str()));
        assert_eq!(
            dropped(&db, cand("clip", "Old Find (Lyric Video)", "A1", 205_000)),
            Some(Drop::Judged)
        );
    }

    #[test]
    fn a_verdict_outlives_its_pruned_stub() {
        let db = db();
        let a = add(&db, "a", "Gone Song", "A1", 200_000);
        judge_at(&db, &a, Verdict::Find, NOW - DAY_MS);
        db.write(|t| {
            t.execute("DELETE FROM tracks WHERE id = ?1", [a.as_str()])?;
            Ok(())
        })
        .unwrap();
        let t = taste_of(&db);
        assert!(t.verdict_ids.contains(a.as_str()));
        assert_eq!(
            dropped(&db, cand("clip", "Gone Song", "A1", 200_000)),
            Some(Drop::Judged),
            "names were kept"
        );
    }

    #[test]
    fn top_artists_are_the_last_90_days_most_played_first() {
        let db = db();
        let a = add(&db, "a", "A Song", "Alpha", 180_000);
        let b = add(&db, "b", "B Song", "Beta", 180_000);
        let g = add(&db, "g", "G Song", "Gamma", 180_000);
        for i in 0..2 {
            play(&db, &a, NOW - i * DAY_MS);
        }
        for i in 0..3 {
            play(&db, &b, NOW - i * DAY_MS);
        }
        // Many plays, but long ago.
        for i in 0..10 {
            play(&db, &g, NOW - 100 * DAY_MS - i);
        }
        let t = taste_of(&db);
        assert_eq!(t.top_artists, [artist_key("Beta"), artist_key("Alpha")]);
        // …yet the heavy listening back then still makes the artist known.
        assert_eq!(t.artist_plays[&artist_key("Gamma")], 10);
    }

    #[test]
    fn top_artist_tracks_pick_each_artists_best_youtube_track() {
        let db = db();
        let hit = add(&db, "hit", "Hit", "Alpha", 180_000);
        let deep = add(&db, "deep", "Deep Cut", "Alpha", 180_000);
        let local = {
            let mut m = meta("local0123456789a", "Local", ("UCl", "Localist"), None);
            m.duration_ms = 100_000;
            db.write(|t| upsert_track(t, &m)).unwrap();
            TrackId::from("local0123456789a")
        };
        let other = add(&db, "other", "Other", "Beta", 180_000);
        for _ in 0..3 {
            play(&db, &hit, NOW - 10);
        }
        play(&db, &deep, NOW - 10);
        for _ in 0..9 {
            play(&db, &local, NOW - 10);
        }
        play(&db, &other, NOW - 10);
        let top = db.read(|c| top_artist_tracks(c, NOW, 5)).unwrap();
        assert_eq!(
            top,
            [
                ("Alpha".to_owned(), hit.clone()),
                ("Beta".to_owned(), other.clone())
            ],
            "the local-only artist is skipped"
        );
        let one = db.read(|c| top_artist_tracks(c, NOW, 1)).unwrap();
        assert_eq!(one, [("Alpha".to_owned(), hit)]);
        assert!(
            db.read(|c| top_artist_tracks(c, NOW, 0))
                .unwrap()
                .is_empty()
        );
    }

    // ---------- verdicts ----------

    #[test]
    fn a_new_verdict_replaces_the_old_one() {
        let db = db();
        let a = add(&db, "a", "Song", "Band", 200_000);
        judge_at(&db, &a, Verdict::Find, 100);
        judge_at(&db, &a, Verdict::Skip, 200);
        assert_eq!(
            db.read(|c| verdict(c, &a)).unwrap(),
            Some((Verdict::Skip, 200))
        );
        judge_at(&db, &a, Verdict::Find, 300);
        assert_eq!(
            db.read(|c| verdict(c, &a)).unwrap(),
            Some((Verdict::Find, 300))
        );
        let n: i64 = db
            .read(|c| Ok(c.query_row("SELECT count(*) FROM discover_verdicts", [], |r| r.get(0))?))
            .unwrap();
        assert_eq!(n, 1);
    }

    #[test]
    fn the_names_are_copied_from_the_track() {
        let db = db();
        let a = add(&db, "a", "Song", "Band", 200_000);
        judge_at(&db, &a, Verdict::Skip, 100);
        let (rows, _) = db.read(|c| changed_since(c, 0, 10)).unwrap();
        assert_eq!(
            rows,
            [PeerVerdict {
                id: a,
                verdict: Verdict::Skip,
                at: 100,
                title: "Song".into(),
                artist: "Band".into(),
                duration_ms: 200_000
            }]
        );
    }

    #[test]
    fn judging_an_unknown_track_is_an_error_not_a_blank_row() {
        let db = db();
        assert!(
            db.write(|t| judge(t, &yt("nope"), Verdict::Find, 1, DEVICE))
                .is_err()
        );
        let (rows, _) = db.read(|c| changed_since(c, 0, 10)).unwrap();
        assert!(rows.is_empty());
    }

    #[test]
    fn unjudge_removes_the_verdict_and_missing_is_fine() {
        let db = db();
        let a = add(&db, "a", "Song", "Band", 200_000);
        judge_at(&db, &a, Verdict::Skip, 100);
        db.write(|t| unjudge(t, &a)).unwrap();
        assert_eq!(db.read(|c| verdict(c, &a)).unwrap(), None);
        assert!(taste_of(&db).verdict_ids.is_empty());
        db.write(|t| unjudge(t, &a)).unwrap();
    }

    // ---------- «Находки» ----------

    #[test]
    fn the_finds_playlist_is_created_once() {
        let db = db();
        let first = db.write(|t| finds_playlist(t, "Находки")).unwrap();
        let second = db.write(|t| finds_playlist(t, "Находки")).unwrap();
        assert_eq!(first, second);
        assert!(first.is_local());
        let n: i64 = db
            .read(|c| Ok(c.query_row("SELECT count(*) FROM playlists", [], |r| r.get(0))?))
            .unwrap();
        assert_eq!(n, 1);
    }

    #[test]
    fn a_deleted_finds_playlist_is_recreated() {
        let db = db();
        let first = db.write(|t| finds_playlist(t, "Находки")).unwrap();
        db.write(|t| playlists::delete(t, &first)).unwrap();
        let second = db.write(|t| finds_playlist(t, "Находки")).unwrap();
        assert_ne!(first, second);
        assert!(db.read(|c| repo::playlist(c, &second)).unwrap().is_some());
    }

    #[test]
    fn a_renamed_finds_playlist_stays_the_target() {
        let db = db();
        let first = db.write(|t| finds_playlist(t, "Находки")).unwrap();
        db.write(|t| playlists::rename(t, &first, "Моё новое"))
            .unwrap();
        let again = db.write(|t| finds_playlist(t, "Находки")).unwrap();
        assert_eq!(first, again);
        let p = db.read(|c| repo::playlist(c, &again)).unwrap().unwrap();
        assert_eq!(p.title, "Моё новое");
    }

    #[test]
    fn add_find_twice_is_one_row() {
        let db = db();
        let a = add(&db, "a", "Song", "Band", 200_000);
        assert!(db.write(|t| add_find(t, &a, "Находки")).unwrap());
        assert!(!db.write(|t| add_find(t, &a, "Находки")).unwrap());
        let pl = db.write(|t| finds_playlist(t, "Находки")).unwrap();
        assert_eq!(items(&db, &pl), ["a"]);
    }

    #[test]
    fn finds_count_is_zero_until_the_playlist_exists_and_never_creates_it() {
        let db = db();
        assert_eq!(db.read(finds_count).unwrap(), 0);
        assert!(db.read(|c| get_json::<String>(c, FINDS_KEY)).unwrap().is_none(), "not created");
        let [a, b] = ["a", "b"].map(|n| add(&db, n, n, "Band", 200_000));
        for t in [&a, &b] {
            db.write(|x| add_find(x, t, "Находки")).unwrap();
        }
        assert_eq!(db.read(finds_count).unwrap(), 2);
    }

    #[test]
    fn finds_are_appended_in_order_and_remove_find_takes_one_out() {
        let db = db();
        let [a, b, c] = ["a", "b", "c"].map(|n| add(&db, n, n, "Band", 200_000));
        for t in [&a, &b, &c] {
            db.write(|x| add_find(x, t, "Находки")).unwrap();
        }
        let pl = db.write(|t| finds_playlist(t, "Находки")).unwrap();
        assert_eq!(items(&db, &pl), ["a", "b", "c"]);
        assert!(db.write(|t| remove_find(t, &b)).unwrap());
        assert!(!db.write(|t| remove_find(t, &b)).unwrap());
        assert_eq!(items(&db, &pl), ["a", "c"]);
    }

    #[test]
    fn remove_find_without_a_playlist_does_nothing_and_creates_nothing() {
        let db = db();
        let a = add(&db, "a", "Song", "Band", 200_000);
        assert!(!db.write(|t| remove_find(t, &a)).unwrap());
        let n: i64 = db
            .read(|c| Ok(c.query_row("SELECT count(*) FROM playlists", [], |r| r.get(0))?))
            .unwrap();
        assert_eq!(n, 0);
    }

    // ---------- changed_since ----------

    #[test]
    fn changed_since_pages_by_seq_and_reports_the_cursor() {
        let db = db();
        let ids: Vec<TrackId> = (0..5)
            .map(|i| add(&db, &format!("t{i}"), &format!("Song {i}"), "Band", 200_000))
            .collect();
        for (i, id) in ids.iter().enumerate() {
            judge_at(&db, id, Verdict::Skip, 100 + i as i64);
        }
        let (page, upto) = db.read(|c| changed_since(c, 0, 2)).unwrap();
        assert_eq!(
            page.iter().map(|v| v.title.as_str()).collect::<Vec<_>>(),
            ["Song 0", "Song 1"]
        );
        assert_eq!(upto, 2);
        let (page, upto) = db.read(|c| changed_since(c, upto, 10)).unwrap();
        assert_eq!(page.len(), 3);
        assert_eq!(upto, 5);
        let (page, upto) = db.read(|c| changed_since(c, upto, 10)).unwrap();
        assert!(page.is_empty());
        assert_eq!(upto, 5, "nothing new: the cursor stays");
    }

    #[test]
    fn a_rejudged_track_is_sent_again() {
        let db = db();
        let a = add(&db, "a", "Song", "Band", 200_000);
        let b = add(&db, "b", "Song B", "Band", 200_000);
        judge_at(&db, &a, Verdict::Skip, 100);
        judge_at(&db, &b, Verdict::Skip, 100);
        let (_, upto) = db.read(|c| changed_since(c, 0, 10)).unwrap();
        judge_at(&db, &a, Verdict::Find, 200);
        let (page, _) = db.read(|c| changed_since(c, upto, 10)).unwrap();
        assert_eq!(page.len(), 1);
        assert_eq!(page[0].verdict, Verdict::Find);
    }

    #[test]
    fn a_deleted_newest_verdict_does_not_let_its_number_be_reused() {
        let db = db();
        let [a, b, c] = ["a", "b", "c"].map(|n| add(&db, n, n, "Band", 200_000));
        judge_at(&db, &a, Verdict::Skip, 1);
        judge_at(&db, &b, Verdict::Skip, 2);
        let (_, upto) = db.read(|c| changed_since(c, 0, 10)).unwrap();
        assert_eq!(upto, 2);
        db.write(|t| unjudge(t, &b)).unwrap();
        judge_at(&db, &c, Verdict::Find, 3);
        let (page, _) = db.read(|c| changed_since(c, upto, 10)).unwrap();
        assert_eq!(
            page.len(),
            1,
            "a peer whose cursor is 2 still gets the new verdict"
        );
        assert_eq!(page[0].id, yt("c"));
    }

    // ---------- merge ----------

    fn merge_rows(db: &Lib, rows: &[PeerVerdict]) -> u32 {
        db.write(|t| merge(t, rows, "Находки")).unwrap()
    }

    fn held(db: &Lib, id: &str) -> Option<(Verdict, i64)> {
        db.read(|c| verdict(c, &yt(id))).unwrap()
    }

    #[test]
    fn a_newer_find_beats_an_older_skip_and_joins_the_playlist() {
        let db = db();
        let a = add(&db, "a", "Song", "Band", 200_000);
        judge_at(&db, &a, Verdict::Skip, 100);
        assert_eq!(merge_rows(&db, &[pv("a", Verdict::Find, 200)]), 1);
        assert_eq!(held(&db, "a"), Some((Verdict::Find, 200)));
        let pl = db.write(|t| finds_playlist(t, "Находки")).unwrap();
        assert_eq!(items(&db, &pl), ["a"]);
    }

    #[test]
    fn a_newer_skip_beats_an_older_find_but_the_playlist_keeps_it() {
        let db = db();
        let a = add(&db, "a", "Song", "Band", 200_000);
        judge_at(&db, &a, Verdict::Find, 100);
        db.write(|t| add_find(t, &a, "Находки")).unwrap();
        assert_eq!(merge_rows(&db, &[pv("a", Verdict::Skip, 200)]), 1);
        assert_eq!(held(&db, "a"), Some((Verdict::Skip, 200)));
        let pl = db.write(|t| finds_playlist(t, "Находки")).unwrap();
        assert_eq!(items(&db, &pl), ["a"], "merges only ever add finds");
    }

    #[test]
    fn an_older_verdict_changes_nothing() {
        let db = db();
        let a = add(&db, "a", "Song", "Band", 200_000);
        judge_at(&db, &a, Verdict::Find, 300);
        assert_eq!(merge_rows(&db, &[pv("a", Verdict::Skip, 200)]), 0);
        assert_eq!(held(&db, "a"), Some((Verdict::Find, 300)));
        judge_at(&db, &a, Verdict::Skip, 400);
        assert_eq!(merge_rows(&db, &[pv("a", Verdict::Find, 399)]), 0);
        assert_eq!(held(&db, "a"), Some((Verdict::Skip, 400)));
    }

    #[test]
    fn a_tie_goes_to_the_find_both_ways() {
        let db = db();
        let a = add(&db, "a", "Song", "Band", 200_000);
        let b = add(&db, "b", "Song B", "Band", 200_000);
        judge_at(&db, &a, Verdict::Skip, 100);
        assert_eq!(merge_rows(&db, &[pv("a", Verdict::Find, 100)]), 1);
        assert_eq!(held(&db, "a"), Some((Verdict::Find, 100)));
        judge_at(&db, &b, Verdict::Find, 100);
        assert_eq!(merge_rows(&db, &[pv("b", Verdict::Skip, 100)]), 0);
        assert_eq!(held(&db, "b"), Some((Verdict::Find, 100)));
    }

    #[test]
    fn the_same_verdict_twice_changes_nothing_the_second_time() {
        let db = db();
        let row = pv("a", Verdict::Find, 100);
        assert_eq!(merge_rows(&db, std::slice::from_ref(&row)), 1);
        assert_eq!(merge_rows(&db, std::slice::from_ref(&row)), 0);
        let pl = db.write(|t| finds_playlist(t, "Находки")).unwrap();
        assert_eq!(items(&db, &pl), ["a"], "one playlist row");
        let (page, _) = db.read(|c| changed_since(c, 0, 10)).unwrap();
        assert_eq!(page.len(), 1);
    }

    #[test]
    fn a_find_removed_by_hand_is_not_put_back_by_the_same_verdict() {
        let db = db();
        merge_rows(&db, &[pv("a", Verdict::Find, 100)]);
        db.write(|t| remove_find(t, &yt("a"))).unwrap();
        assert_eq!(merge_rows(&db, &[pv("a", Verdict::Find, 100)]), 0);
        let pl = db.write(|t| finds_playlist(t, "Находки")).unwrap();
        assert!(items(&db, &pl).is_empty());
        // A newer find is a fresh decision of the owner and does add it.
        assert_eq!(merge_rows(&db, &[pv("a", Verdict::Find, 500)]), 1);
        assert_eq!(items(&db, &pl), ["a"]);
    }

    #[test]
    fn an_unknown_found_track_becomes_a_stub() {
        let db = db();
        merge_rows(&db, &[pv("new", Verdict::Find, 100)]);
        let track = db.read(|c| repo::track(c, &yt("new"))).unwrap().unwrap();
        assert_eq!(track.title, "Title new");
        assert_eq!(track.artists[0].name, "Artist new");
        assert_eq!(track.duration_ms, 200_000);
        assert_eq!(track.state, mixtape_core::TrackState::Remote);
        let pl = db.write(|t| finds_playlist(t, "Находки")).unwrap();
        assert_eq!(items(&db, &pl), ["new"]);
    }

    #[test]
    fn a_known_track_is_not_overwritten_by_the_stub() {
        let db = db();
        let a = add(&db, "a", "My Title", "My Artist", 200_000);
        db.write(|t| repo::set_state(t, &a, mixtape_core::TrackState::Downloaded))
            .unwrap();
        merge_rows(&db, &[pv("a", Verdict::Find, 100)]);
        let track = db.read(|c| repo::track(c, &a)).unwrap().unwrap();
        assert_eq!(track.title, "My Title");
        assert_eq!(track.state, mixtape_core::TrackState::Downloaded);
    }

    #[test]
    fn a_skip_for_an_unknown_track_makes_no_stub() {
        let db = db();
        assert_eq!(merge_rows(&db, &[pv("x", Verdict::Skip, NOW - DAY_MS)]), 1);
        assert!(db.read(|c| repo::track(c, &yt("x"))).unwrap().is_none());
        assert_eq!(held(&db, "x"), Some((Verdict::Skip, NOW - DAY_MS)));
        // It still keeps the song out of rounds on this device.
        assert!(taste_of(&db).verdict_ids.contains(yt("x").as_str()));
    }

    #[test]
    fn a_found_track_without_an_artist_still_merges() {
        let db = db();
        let mut row = pv("a", Verdict::Find, 100);
        row.artist.clear();
        assert_eq!(merge_rows(&db, &[row]), 1);
        let track = db.read(|c| repo::track(c, &yt("a"))).unwrap().unwrap();
        assert!(track.artists.is_empty());
    }

    #[test]
    fn merging_nothing_changes_nothing() {
        let db = db();
        assert_eq!(merge_rows(&db, &[]), 0);
        let n: i64 = db
            .read(|c| Ok(c.query_row("SELECT count(*) FROM playlists", [], |r| r.get(0))?))
            .unwrap();
        assert_eq!(n, 0, "no find, no playlist");
    }

    #[test]
    fn a_merged_verdict_is_filtered_and_echoes_back_harmlessly() {
        let db = db();
        merge_rows(&db, &[pv("a", Verdict::Skip, NOW - DAY_MS)]);
        assert_eq!(dropped(&db, cand("a", "x", "y", 1)), Some(Drop::Judged));
        // The merged row is in the next delta to the peer; the peer sees the same `at` and skips it.
        let (page, _) = db.read(|c| changed_since(c, 0, 10)).unwrap();
        assert_eq!(page.len(), 1);
    }

    // ---------- cursor and wire ----------

    #[test]
    fn peer_cursors_are_kept_per_device() {
        let db = db();
        assert_eq!(db.read(|c| peer_cursor(c, "phone")).unwrap(), 0);
        db.write(|t| set_peer_cursor(t, "phone", 7)).unwrap();
        db.write(|t| set_peer_cursor(t, "tablet", 3)).unwrap();
        assert_eq!(db.read(|c| peer_cursor(c, "phone")).unwrap(), 7);
        assert_eq!(db.read(|c| peer_cursor(c, "tablet")).unwrap(), 3);
        db.write(|t| set_peer_cursor(t, "phone", 9)).unwrap();
        assert_eq!(db.read(|c| peer_cursor(c, "phone")).unwrap(), 9);
    }

    #[test]
    fn a_broken_cursor_setting_starts_over() {
        let db = db();
        db.write(|t| {
            t.execute(
                "INSERT INTO settings(key, value) VALUES ('discover_peer_cursor', 'not json')",
                [],
            )?;
            Ok(())
        })
        .unwrap();
        assert_eq!(db.read(|c| peer_cursor(c, "phone")).unwrap(), 0);
        db.write(|t| set_peer_cursor(t, "phone", 4)).unwrap();
        assert_eq!(db.read(|c| peer_cursor(c, "phone")).unwrap(), 4);
    }

    #[test]
    fn a_peer_verdict_travels_as_camel_case_json() {
        let v = pv("a", Verdict::Find, 5);
        let json = serde_json::to_value(&v).unwrap();
        assert_eq!(json["verdict"], "find");
        assert_eq!(json["durationMs"], 200_000);
        assert_eq!(serde_json::from_value::<PeerVerdict>(json).unwrap(), v);
    }
}
