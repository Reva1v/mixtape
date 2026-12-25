//! Reading and writing library entities. Functions take a `&Connection`; inside
//! `Db::write` a `&Transaction` derefs to one.

use crate::normalize::{normalize, track_search_text};
use crate::{Error, Result};
use mixtape_core::{
    Album, AlbumId, AlbumRef, AlbumType, Artist, ArtistId, ArtistRef, Playlist, PlaylistId,
    PlaylistOrigin, Track, TrackId, TrackState,
};
use rusqlite::{Connection, OptionalExtension, params, params_from_iter};
use std::collections::HashMap;

pub fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

// ---------- writes ----------

/// Metadata for a track as it comes from YouTube Music or a local import.
#[derive(Debug, Clone)]
pub struct TrackMeta {
    pub id: TrackId,
    pub title: String,
    pub artists: Vec<ArtistRef>,
    pub album: Option<AlbumRef>,
    pub track_no: Option<u32>,
    pub duration_ms: u64,
    pub cover_key: Option<String>,
}

#[derive(Debug, Clone)]
pub struct AlbumMeta {
    pub id: AlbumId,
    pub title: String,
    pub artists: Vec<ArtistRef>,
    pub year: Option<u16>,
    pub album_type: AlbumType,
    pub cover_key: Option<String>,
    pub palette: Vec<String>,
    pub track_count: Option<u32>,
}

/// Inserts or refreshes a track's metadata. The state, like and dates are left alone
/// for existing rows; new rows start as `remote`.
pub fn upsert_track(conn: &Connection, t: &TrackMeta) -> Result<()> {
    let names: Vec<&str> = t.artists.iter().map(|a| a.name.as_str()).collect();
    let search = track_search_text(&t.title, &names, t.album.as_ref().map(|a| a.title.as_str()));
    if let Some(album) = &t.album {
        conn.execute(
            "INSERT INTO albums(id, title, search_text) VALUES (?1, ?2, ?3) ON CONFLICT(id) DO NOTHING",
            params![album.id.as_str(), album.title, normalize(&album.title)],
        )?;
    }
    conn.execute(
        "INSERT INTO tracks(id, title, album_id, track_no, duration_ms, cover_key, search_text)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
         ON CONFLICT(id) DO UPDATE SET
            title = excluded.title,
            album_id = COALESCE(excluded.album_id, tracks.album_id),
            track_no = COALESCE(excluded.track_no, tracks.track_no),
            duration_ms = CASE WHEN excluded.duration_ms > 0 THEN excluded.duration_ms ELSE tracks.duration_ms END,
            cover_key = COALESCE(excluded.cover_key, tracks.cover_key),
            search_text = excluded.search_text",
        params![
            t.id.as_str(),
            t.title,
            t.album.as_ref().map(|a| a.id.as_str()),
            t.track_no,
            t.duration_ms as i64,
            t.cover_key,
            search
        ],
    )?;
    conn.execute("DELETE FROM track_artists WHERE track_id = ?1", [t.id.as_str()])?;
    for (pos, a) in t.artists.iter().enumerate() {
        if let Some(id) = &a.id {
            upsert_artist_name(conn, id, &a.name)?;
        }
        conn.execute(
            "INSERT INTO track_artists(track_id, position, artist_id, name) VALUES (?1, ?2, ?3, ?4)",
            params![t.id.as_str(), pos as i64, a.id.as_ref().map(|i| i.as_str()), a.name],
        )?;
    }
    Ok(())
}

fn upsert_artist_name(conn: &Connection, id: &ArtistId, name: &str) -> Result<()> {
    conn.execute(
        "INSERT INTO artists(id, name, search_text) VALUES (?1, ?2, ?3)
         ON CONFLICT(id) DO UPDATE SET name = excluded.name, search_text = excluded.search_text",
        params![id.as_str(), name, normalize(name)],
    )?;
    Ok(())
}

pub fn upsert_artist(conn: &Connection, a: &Artist) -> Result<()> {
    conn.execute(
        "INSERT INTO artists(id, name, image_key, in_library, search_text) VALUES (?1, ?2, ?3, ?4, ?5)
         ON CONFLICT(id) DO UPDATE SET name = excluded.name,
            image_key = COALESCE(excluded.image_key, artists.image_key),
            in_library = MAX(artists.in_library, excluded.in_library),
            search_text = excluded.search_text",
        params![a.id.as_str(), a.name, a.image_key, a.in_library, normalize(&a.name)],
    )?;
    Ok(())
}

pub fn upsert_album(conn: &Connection, a: &AlbumMeta) -> Result<()> {
    let names: Vec<&str> = a.artists.iter().map(|x| x.name.as_str()).collect();
    let search = normalize(&format!("{} {}", a.title, names.join(" ")));
    let palette = (!a.palette.is_empty()).then(|| serde_json::to_string(&a.palette)).transpose()?;
    conn.execute(
        "INSERT INTO albums(id, title, year, album_type, cover_key, palette, track_count, search_text)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
         ON CONFLICT(id) DO UPDATE SET title = excluded.title,
            year = COALESCE(excluded.year, albums.year),
            album_type = excluded.album_type,
            cover_key = COALESCE(excluded.cover_key, albums.cover_key),
            palette = COALESCE(excluded.palette, albums.palette),
            track_count = COALESCE(excluded.track_count, albums.track_count),
            search_text = excluded.search_text",
        params![
            a.id.as_str(),
            a.title,
            a.year,
            a.album_type.as_str(),
            a.cover_key,
            palette,
            a.track_count,
            search
        ],
    )?;
    conn.execute("DELETE FROM album_artists WHERE album_id = ?1", [a.id.as_str()])?;
    for (pos, ar) in a.artists.iter().enumerate() {
        if let Some(id) = &ar.id {
            upsert_artist_name(conn, id, &ar.name)?;
        }
        conn.execute(
            "INSERT INTO album_artists(album_id, position, artist_id, name) VALUES (?1, ?2, ?3, ?4)",
            params![a.id.as_str(), pos as i64, ar.id.as_ref().map(|i| i.as_str()), ar.name],
        )?;
    }
    Ok(())
}

pub fn set_state(conn: &Connection, id: &TrackId, state: TrackState) -> Result<()> {
    let added = state == TrackState::Downloaded;
    conn.execute(
        "UPDATE tracks SET state = ?2,
            added_at = CASE WHEN ?3 AND added_at IS NULL THEN ?4 ELSE added_at END
         WHERE id = ?1",
        params![id.as_str(), state.as_str(), added, now_ms()],
    )?;
    Ok(())
}

/// Which of `ids` have a row.
pub fn existing_track_ids(conn: &Connection, ids: &[TrackId]) -> Result<std::collections::HashSet<TrackId>> {
    let mut stmt = conn.prepare_cached("SELECT 1 FROM tracks WHERE id = ?1")?;
    let mut out = std::collections::HashSet::new();
    for id in ids {
        if stmt.exists([id.as_str()])? {
            out.insert(id.clone());
        }
    }
    Ok(out)
}

/// Ids of the tracks held as liked.
pub fn liked_track_ids(conn: &Connection) -> Result<std::collections::HashSet<TrackId>> {
    let mut stmt = conn.prepare_cached("SELECT id FROM tracks WHERE liked = 1")?;
    let ids = stmt.query_map([], |r| r.get::<_, String>(0))?.collect::<rusqlite::Result<std::collections::HashSet<_>>>()?;
    Ok(ids.into_iter().map(TrackId).collect())
}

pub fn set_liked(conn: &Connection, id: &TrackId, liked: bool) -> Result<()> {
    conn.execute(
        "UPDATE tracks SET liked = ?2, liked_at = CASE WHEN ?2 THEN ?3 ELSE NULL END WHERE id = ?1",
        params![id.as_str(), liked, now_ms()],
    )?;
    Ok(())
}

#[derive(Debug, Clone)]
pub struct MediaFile {
    pub track_id: TrackId,
    /// Relative to the data directory.
    pub path: String,
    pub container: String,
    pub itag: Option<u32>,
    pub size_bytes: u64,
    pub sample_rate: Option<u32>,
    pub location: FileLocation,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileLocation {
    Cache,
    Library,
}

impl FileLocation {
    fn as_str(self) -> &'static str {
        match self {
            Self::Cache => "cache",
            Self::Library => "library",
        }
    }
}

/// Records an audio file and moves the track to `cached` or `downloaded` accordingly. The
/// file counts as taken from the track's own video id; a caller that took it from another
/// one (an audio version) says so with `audio_source::set_file_source` right after.
pub fn put_media_file(conn: &Connection, f: &MediaFile) -> Result<()> {
    conn.execute(
        "INSERT INTO media_files(track_id, path, container, itag, size_bytes, sample_rate, last_access, location)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
         ON CONFLICT(track_id) DO UPDATE SET path = excluded.path, container = excluded.container,
            itag = excluded.itag, size_bytes = excluded.size_bytes, sample_rate = excluded.sample_rate,
            last_access = excluded.last_access, location = excluded.location, source_id = NULL",
        params![
            f.track_id.as_str(),
            f.path,
            f.container,
            f.itag,
            f.size_bytes as i64,
            f.sample_rate,
            now_ms(),
            f.location.as_str()
        ],
    )?;
    let state = match f.location {
        FileLocation::Cache => TrackState::Cached,
        FileLocation::Library => TrackState::Downloaded,
    };
    set_state(conn, &f.track_id, state)?;
    // Audio on this device beats whatever YouTube refused: the mark is stale from now on.
    crate::unplayable::clear(conn, &f.track_id)?;
    Ok(())
}

#[derive(Debug, Clone)]
pub struct MediaInfo {
    pub path: String,
    pub container: String,
    pub location: FileLocation,
    pub lufs: Option<f64>,
    pub true_peak: Option<f64>,
}

pub fn media_file(conn: &Connection, id: &TrackId) -> Result<Option<MediaInfo>> {
    Ok(conn
        .query_row(
            "SELECT path, container, location, lufs, true_peak FROM media_files WHERE track_id = ?1",
            [id.as_str()],
            |r| {
                Ok(MediaInfo {
                    path: r.get(0)?,
                    container: r.get(1)?,
                    location: if r.get::<_, String>(2)? == "library" {
                        FileLocation::Library
                    } else {
                        FileLocation::Cache
                    },
                    lufs: r.get(3)?,
                    true_peak: r.get(4)?,
                })
            },
        )
        .optional()?)
}

pub fn set_loudness(conn: &Connection, id: &TrackId, lufs: f64, true_peak: f64) -> Result<()> {
    conn.execute(
        "UPDATE media_files SET lufs = ?2, true_peak = ?3 WHERE track_id = ?1",
        params![id.as_str(), lufs, true_peak],
    )?;
    Ok(())
}

/// What normalisation knows about a track's loudness.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct TrackLoudness {
    /// Integrated loudness, LUFS: measured on the file when there is one, else YouTube's.
    pub lufs: Option<f64>,
    /// True peak, dBTP; only a measurement has it.
    pub true_peak: Option<f64>,
    /// YouTube's value is stored (it is fetched once per track).
    pub has_youtube: bool,
}

/// YouTube's value is the current source's (see `audio_source`) when it has one, else the
/// track's own.
pub fn track_loudness(conn: &Connection, id: &TrackId) -> Result<TrackLoudness> {
    Ok(conn
        .query_row(
            "SELECT m.lufs, m.true_peak, COALESCE(s.loudness_lufs, t.loudness_lufs) FROM tracks t
             LEFT JOIN media_files m ON m.track_id = t.id
             LEFT JOIN tracks s ON s.id = t.audio_id AND t.audio_pref = 'auto'
             WHERE t.id = ?1",
            [id.as_str()],
            |r| {
                let (measured, peak, yt): (Option<f64>, Option<f64>, Option<f64>) = (r.get(0)?, r.get(1)?, r.get(2)?);
                Ok(TrackLoudness {
                    lufs: measured.or(yt),
                    true_peak: measured.and(peak),
                    has_youtube: yt.is_some(),
                })
            },
        )
        .optional()?
        .unwrap_or_default())
}

/// Stores YouTube's loudness of a track (LUFS).
pub fn set_track_loudness(conn: &Connection, id: &TrackId, lufs: f64) -> Result<()> {
    conn.execute("UPDATE tracks SET loudness_lufs = ?2 WHERE id = ?1", params![id.as_str(), lufs])?;
    Ok(())
}

/// Counts a play; `full` marks a complete listen (data-model.md, play_stats).
pub fn record_play(conn: &Connection, id: &TrackId, full: bool) -> Result<u32> {
    conn.execute(
        "INSERT INTO play_stats(track_id, play_count, full_play_count, last_played_at) VALUES (?1, 1, ?2, ?3)
         ON CONFLICT(track_id) DO UPDATE SET play_count = play_count + 1,
            full_play_count = full_play_count + ?2, last_played_at = ?3",
        params![id.as_str(), full as i64, now_ms()],
    )?;
    Ok(conn.query_row(
        "SELECT full_play_count FROM play_stats WHERE track_id = ?1",
        [id.as_str()],
        |r| r.get(0),
    )?)
}

/// Stores YouTube's play count for a track already in the library. `None` does nothing: a
/// read that carried no count (a playlist row, a search hit) never erases the one a better
/// page gave. `Some(n)` replaces the stored value even when it is smaller, because the newest
/// figure from YouTube is the truth, and stamps `at_ms`. An unknown id changes nothing: the
/// count is written beside `upsert_track`, never instead of it.
pub fn set_yt_plays(conn: &Connection, id: &TrackId, plays: Option<u64>, at_ms: i64) -> Result<()> {
    let Some(plays) = plays else { return Ok(()) };
    // SQLite integers are signed 64-bit; a count above that is not a real count anyway.
    let plays = plays.min(i64::MAX as u64) as i64;
    conn.prepare_cached("UPDATE tracks SET yt_plays = ?2, yt_plays_at = ?3 WHERE id = ?1")?
        .execute(rusqlite::params![id.as_str(), plays, at_ms])?;
    Ok(())
}

/// The owner's plays of a track on all devices (`play_stats.play_count`); 0 when never played
/// or unknown.
pub fn play_count(conn: &Connection, id: &TrackId) -> Result<u32> {
    let n: Option<i64> = conn
        .prepare_cached("SELECT play_count FROM play_stats WHERE track_id = ?1")?
        .query_row([id.as_str()], |r| r.get(0))
        .optional()?;
    Ok(n.unwrap_or(0).clamp(0, u32::MAX as i64) as u32)
}

// ---------- reads ----------

fn placeholders(n: usize) -> String {
    let mut s = String::with_capacity(n * 2);
    for i in 0..n {
        if i > 0 {
            s.push(',');
        }
        s.push('?');
    }
    s
}

/// `o` is the same song as `t` under another id. YouTube Music often has one song as
/// several videos (the single and the album, the song and its video), and a like on one
/// shows on all of them there. Same title and first artist, length within 2 s.
/// `twins::same_song` is this rule over plain strings, extended with video and version marks
/// and a caller's length tolerance (matching a clip with its audio version); a test there
/// keeps the two in agreement.
const TWIN_OF_T: &str = "o.id != t.id AND o.title = t.title COLLATE NOCASE
    AND t.duration_ms > 0 AND abs(o.duration_ms - t.duration_ms) <= 2000
    AND (SELECT lower(name) FROM track_artists WHERE track_id = o.id AND position = 0)
      = (SELECT lower(name) FROM track_artists WHERE track_id = t.id AND position = 0)";

/// Liked twins of `id`, not `id` itself. A track shows as liked when a twin is: unliking
/// it takes them off too.
pub fn liked_twins(conn: &Connection, id: &TrackId) -> Result<Vec<TrackId>> {
    let mut stmt = conn.prepare_cached(&format!(
        "SELECT o.id FROM tracks t JOIN tracks o ON o.liked = 1 AND {TWIN_OF_T} WHERE t.id = ?1"
    ))?;
    let ids = stmt.query_map([id.as_str()], |r| Ok(TrackId(r.get(0)?)))?;
    Ok(ids.collect::<rusqlite::Result<_>>()?)
}

/// Loads tracks by id, preserving the order of `ids` and skipping unknown ones. `liked`
/// is also true for a twin of a liked track (`TWIN_OF_T`). `duration_ms` is the current
/// source's length when the track plays as an audio version of known length. `yt_plays` is
/// YouTube's count as last stored (`set_yt_plays`); `my_plays` is `play_stats.play_count`, 0
/// for a track never played. `unplayable` is the fresh mark of a track without audio here
/// (`unplayable::get`'s rule, read in the same query).
pub fn tracks_by_ids(conn: &Connection, ids: &[TrackId]) -> Result<Vec<Track>> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let now = now_ms();
    let mut out: HashMap<String, Track> = HashMap::with_capacity(ids.len());
    for chunk in ids.chunks(500) {
        let ph = placeholders(chunk.len());
        let mut stmt = conn.prepare_cached(&format!(
            "SELECT t.id, t.title, t.album_id, a.title, t.track_no,
                    CASE WHEN s.duration_ms > 0 THEN s.duration_ms ELSE t.duration_ms END,
                    COALESCE(t.cover_key, a.cover_key), t.state,
                    (t.liked = 1 OR EXISTS (SELECT 1 FROM tracks o WHERE o.liked = 1 AND {TWIN_OF_T})),
                    t.yt_plays, COALESCE(p.play_count, 0),
                    u.kind, u.reason, u.checked_at
             FROM tracks t LEFT JOIN albums a ON a.id = t.album_id
             LEFT JOIN play_stats p ON p.track_id = t.id
             LEFT JOIN track_unplayable u ON u.track_id = t.id AND t.state IN ('remote', 'broken')
             LEFT JOIN tracks s ON s.id = t.audio_id AND t.audio_pref = 'auto'
             WHERE t.id IN ({ph})"
        ))?;
        let rows = stmt.query_map(params_from_iter(chunk.iter().map(|i| i.as_str())), |r| {
            let album_id: Option<String> = r.get(2)?;
            let album_title: Option<String> = r.get(3)?;
            Ok(Track {
                id: TrackId(r.get(0)?),
                title: r.get(1)?,
                artists: Vec::new(),
                album: album_id.map(|id| AlbumRef { id: AlbumId(id), title: album_title.unwrap_or_default() }),
                track_no: r.get(4)?,
                duration_ms: r.get::<_, i64>(5)? as u64,
                cover_key: r.get(6)?,
                state: TrackState::parse(&r.get::<_, String>(7)?).unwrap_or(TrackState::Remote),
                liked: r.get(8)?,
                yt_plays: r.get::<_, Option<i64>>(9)?.map(|n| n.max(0) as u64),
                my_plays: r.get::<_, i64>(10)?.clamp(0, u32::MAX as i64) as u32,
                unplayable: match r.get::<_, Option<String>>(11)? {
                    Some(kind) => {
                        crate::unplayable::from_row(&kind, r.get::<_, String>(12)?, r.get::<_, i64>(13)?, now)
                    }
                    None => None,
                },
            })
        })?;
        for t in rows {
            let t = t?;
            out.insert(t.id.0.clone(), t);
        }
        let mut stmt = conn.prepare_cached(&format!(
            "SELECT track_id, artist_id, name FROM track_artists WHERE track_id IN ({ph}) ORDER BY track_id, position"
        ))?;
        let rows = stmt.query_map(params_from_iter(chunk.iter().map(|i| i.as_str())), |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?, r.get::<_, String>(2)?))
        })?;
        for row in rows {
            let (tid, aid, name) = row?;
            if let Some(t) = out.get_mut(&tid) {
                t.artists.push(ArtistRef { id: aid.map(ArtistId), name });
            }
        }
    }
    Ok(ids.iter().filter_map(|id| out.remove(id.as_str())).collect())
}

pub fn track(conn: &Connection, id: &TrackId) -> Result<Option<Track>> {
    Ok(tracks_by_ids(conn, std::slice::from_ref(id))?.pop())
}

/// The album of a track; `None` for an unknown track or one without an album.
pub fn track_album_id(conn: &Connection, id: &TrackId) -> Result<Option<AlbumId>> {
    let album: Option<Option<String>> = conn
        .prepare_cached("SELECT album_id FROM tracks WHERE id = ?1")?
        .query_row([id.as_str()], |r| r.get(0))
        .optional()?;
    Ok(album.flatten().map(AlbumId))
}

fn album_artists(conn: &Connection, ids: &[String]) -> Result<HashMap<String, Vec<ArtistRef>>> {
    let mut out: HashMap<String, Vec<ArtistRef>> = HashMap::new();
    for chunk in ids.chunks(500) {
        let mut stmt = conn.prepare_cached(&format!(
            "SELECT album_id, artist_id, name FROM album_artists WHERE album_id IN ({}) ORDER BY album_id, position",
            placeholders(chunk.len())
        ))?;
        let rows = stmt.query_map(params_from_iter(chunk.iter()), |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?, r.get::<_, String>(2)?))
        })?;
        for row in rows {
            let (alb, aid, name) = row?;
            out.entry(alb).or_default().push(ArtistRef { id: aid.map(ArtistId), name });
        }
    }
    Ok(out)
}

pub fn albums_by_ids(conn: &Connection, ids: &[AlbumId]) -> Result<Vec<Album>> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let keys: Vec<String> = ids.iter().map(|i| i.0.clone()).collect();
    let mut artists = album_artists(conn, &keys)?;
    let mut out: HashMap<String, Album> = HashMap::new();
    for chunk in keys.chunks(500) {
        let mut stmt = conn.prepare_cached(&format!(
            "SELECT id, title, year, album_type, cover_key, palette, track_count FROM albums WHERE id IN ({})",
            placeholders(chunk.len())
        ))?;
        let rows = stmt.query_map(params_from_iter(chunk.iter()), |r| {
            let palette: Option<String> = r.get(5)?;
            Ok(Album {
                id: AlbumId(r.get(0)?),
                title: r.get(1)?,
                artists: Vec::new(),
                year: r.get(2)?,
                album_type: AlbumType::parse(&r.get::<_, String>(3)?),
                cover_key: r.get(4)?,
                palette: palette.and_then(|p| serde_json::from_str(&p).ok()).unwrap_or_default(),
                track_count: r.get(6)?,
            })
        })?;
        for a in rows {
            let mut a = a?;
            a.artists = artists.remove(a.id.as_str()).unwrap_or_default();
            out.insert(a.id.0.clone(), a);
        }
    }
    Ok(ids.iter().filter_map(|id| out.remove(id.as_str())).collect())
}

pub fn album(conn: &Connection, id: &AlbumId) -> Result<Option<Album>> {
    Ok(albums_by_ids(conn, std::slice::from_ref(id))?.pop())
}

pub fn album_track_ids(conn: &Connection, id: &AlbumId) -> Result<Vec<TrackId>> {
    let mut stmt = conn.prepare_cached(
        "SELECT id FROM tracks WHERE album_id = ?1 ORDER BY track_no IS NULL, track_no, title",
    )?;
    let ids = stmt.query_map([id.as_str()], |r| Ok(TrackId(r.get(0)?)))?;
    Ok(ids.collect::<std::result::Result<_, _>>()?)
}

/// Whether any of the album's tracks is in the library.
pub fn album_owned(conn: &Connection, id: &AlbumId) -> Result<bool> {
    Ok(conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM tracks WHERE album_id = ?1 AND state IN ('downloaded', 'broken'))",
        [id.as_str()],
        |r| r.get(0),
    )?)
}

pub fn artists_by_ids(conn: &Connection, ids: &[ArtistId]) -> Result<Vec<Artist>> {
    let mut out: HashMap<String, Artist> = HashMap::new();
    for chunk in ids.chunks(500) {
        let mut stmt = conn.prepare_cached(&format!(
            "SELECT id, name, image_key, in_library, palette FROM artists WHERE id IN ({})",
            placeholders(chunk.len())
        ))?;
        let rows = stmt.query_map(params_from_iter(chunk.iter().map(|i| i.as_str())), |r| {
            let palette: Option<String> = r.get(4)?;
            Ok(Artist {
                id: ArtistId(r.get(0)?),
                name: r.get(1)?,
                image_key: r.get(2)?,
                in_library: r.get(3)?,
                palette: palette.and_then(|p| serde_json::from_str(&p).ok()).unwrap_or_default(),
            })
        })?;
        for a in rows {
            let a = a?;
            out.insert(a.id.0.clone(), a);
        }
    }
    Ok(ids.iter().filter_map(|id| out.remove(id.as_str())).collect())
}

pub fn artist(conn: &Connection, id: &ArtistId) -> Result<Option<Artist>> {
    Ok(artists_by_ids(conn, std::slice::from_ref(id))?.pop())
}

/// Library tracks by this artist, most played first.
pub fn artist_track_ids(conn: &Connection, id: &ArtistId) -> Result<Vec<TrackId>> {
    let mut stmt = conn.prepare_cached(
        "SELECT t.id FROM tracks t
         JOIN track_artists ta ON ta.track_id = t.id AND ta.artist_id = ?1
         LEFT JOIN play_stats p ON p.track_id = t.id
         WHERE t.state IN ('downloaded', 'broken')
         ORDER BY COALESCE(p.play_count, 0) DESC, t.title",
    )?;
    let ids = stmt.query_map([id.as_str()], |r| Ok(TrackId(r.get(0)?)))?;
    Ok(ids.collect::<std::result::Result<_, _>>()?)
}

/// Every known track of the artist, owned or not: newest albums first, album order inside.
pub fn artist_all_track_ids(conn: &Connection, id: &ArtistId) -> Result<Vec<TrackId>> {
    let mut stmt = conn.prepare_cached(
        "SELECT t.id FROM tracks t
         JOIN track_artists ta ON ta.track_id = t.id AND ta.artist_id = ?1
         LEFT JOIN albums al ON al.id = t.album_id
         GROUP BY t.id
         ORDER BY al.year IS NULL, al.year DESC, al.title, t.track_no IS NULL, t.track_no, t.title",
    )?;
    let ids = stmt.query_map([id.as_str()], |r| Ok(TrackId(r.get(0)?)))?;
    Ok(ids.collect::<std::result::Result<_, _>>()?)
}

/// Albums by this artist that have at least one library track or are saved.
pub fn artist_album_ids(conn: &Connection, id: &ArtistId) -> Result<Vec<AlbumId>> {
    let mut stmt = conn.prepare_cached(
        "SELECT DISTINCT al.id FROM albums al
         JOIN album_artists aa ON aa.album_id = al.id AND aa.artist_id = ?1
         ORDER BY al.year DESC, al.title",
    )?;
    let ids = stmt.query_map([id.as_str()], |r| Ok(AlbumId(r.get(0)?)))?;
    Ok(ids.collect::<std::result::Result<_, _>>()?)
}

pub fn playlists_by_ids(conn: &Connection, ids: &[PlaylistId]) -> Result<Vec<Playlist>> {
    let mut out: HashMap<String, Playlist> = HashMap::new();
    for chunk in ids.chunks(500) {
        let mut stmt = conn.prepare_cached(&format!(
            "SELECT p.id, p.title, p.origin,
                    (SELECT count(*) FROM playlist_items i WHERE i.playlist_id = p.id),
                    COALESCE(p.cover_key, (SELECT COALESCE(t.cover_key, a.cover_key) FROM playlist_items i
                        JOIN tracks t ON t.id = i.track_id LEFT JOIN albums a ON a.id = t.album_id
                        WHERE i.playlist_id = p.id ORDER BY i.position LIMIT 1))
             FROM playlists p WHERE p.id IN ({})",
            placeholders(chunk.len())
        ))?;
        let rows = stmt.query_map(params_from_iter(chunk.iter().map(|i| i.as_str())), |r| {
            Ok(Playlist {
                id: PlaylistId(r.get(0)?),
                title: r.get(1)?,
                origin: if r.get::<_, String>(2)? == "ytm" { PlaylistOrigin::Ytm } else { PlaylistOrigin::Local },
                track_count: r.get(3)?,
                cover_key: r.get(4)?,
            })
        })?;
        for p in rows {
            let p = p?;
            out.insert(p.id.0.clone(), p);
        }
    }
    Ok(ids.iter().filter_map(|id| out.remove(id.as_str())).collect())
}

pub fn playlist(conn: &Connection, id: &PlaylistId) -> Result<Option<Playlist>> {
    Ok(playlists_by_ids(conn, std::slice::from_ref(id))?.pop())
}

pub fn playlist_track_ids(conn: &Connection, id: &PlaylistId) -> Result<Vec<TrackId>> {
    let mut stmt =
        conn.prepare_cached("SELECT track_id FROM playlist_items WHERE playlist_id = ?1 ORDER BY position")?;
    let ids = stmt.query_map([id.as_str()], |r| Ok(TrackId(r.get(0)?)))?;
    Ok(ids.collect::<std::result::Result<_, _>>()?)
}

pub fn ensure_found<T>(v: Option<T>, what: &str) -> Result<T> {
    v.ok_or_else(|| Error::Other(mixtape_core::trf!("{what} not found", "{what}: не знайдено", "{what} не найден")))
}

// ---------- home ----------

fn ids_query<T>(conn: &Connection, sql: &str, limit: usize, wrap: impl Fn(String) -> T) -> Result<Vec<T>> {
    let mut stmt = conn.prepare_cached(sql)?;
    let rows = stmt.query_map([limit as i64], |r| r.get::<_, String>(0))?;
    let mut out = Vec::new();
    for r in rows {
        out.push(wrap(r?));
    }
    Ok(out)
}

/// Albums with the most recently played tracks first.
pub fn recently_played_album_ids(conn: &Connection, limit: usize) -> Result<Vec<AlbumId>> {
    ids_query(
        conn,
        "SELECT t.album_id FROM play_stats p JOIN tracks t ON t.id = p.track_id
         WHERE t.album_id IS NOT NULL GROUP BY t.album_id ORDER BY MAX(p.last_played_at) DESC LIMIT ?1",
        limit,
        AlbumId,
    )
}

/// Albums whose tracks were added to the library most recently.
pub fn recently_added_album_ids(conn: &Connection, limit: usize) -> Result<Vec<AlbumId>> {
    ids_query(
        conn,
        "SELECT album_id FROM tracks WHERE album_id IS NOT NULL AND state IN ('downloaded', 'broken')
         GROUP BY album_id ORDER BY MAX(added_at) DESC LIMIT ?1",
        limit,
        AlbumId,
    )
}

/// Library tracks played most often.
pub fn most_played_track_ids(conn: &Connection, limit: usize) -> Result<Vec<TrackId>> {
    ids_query(
        conn,
        "SELECT p.track_id FROM play_stats p JOIN tracks t ON t.id = p.track_id
         WHERE t.state IN ('downloaded', 'broken') AND p.play_count > 0
         ORDER BY p.play_count DESC, p.last_played_at DESC LIMIT ?1",
        limit,
        TrackId,
    )
}

pub fn liked_count(conn: &Connection) -> Result<u32> {
    Ok(conn.query_row("SELECT count(*) FROM tracks WHERE liked = 1", [], |r| r.get(0))?)
}

/// Library tracks by the artists of `seeds` in random order, then other library tracks:
/// what a mix plays when YouTube Music is out of reach.
pub fn offline_mix_ids(conn: &Connection, seeds: &[TrackId], limit: usize) -> Result<Vec<TrackId>> {
    let seeds_json = serde_json::to_string(&seeds.iter().map(|t| t.as_str()).collect::<Vec<_>>())
        .unwrap_or_else(|_| "[]".into());
    let mut stmt = conn.prepare_cached(
        "WITH seed_artists AS (
             SELECT DISTINCT ta.name FROM track_artists ta
             WHERE ta.track_id IN (SELECT value FROM json_each(?1))
         )
         SELECT t.id FROM tracks t
         WHERE t.state = 'downloaded' AND t.id NOT IN (SELECT value FROM json_each(?1))
         ORDER BY EXISTS (
             SELECT 1 FROM track_artists ta WHERE ta.track_id = t.id AND ta.name IN (SELECT name FROM seed_artists)
         ) DESC, random()
         LIMIT ?2",
    )?;
    let ids = stmt.query_map(params![seeds_json, limit as i64], |r| Ok(TrackId(r.get(0)?)))?;
    Ok(ids.collect::<std::result::Result<_, _>>()?)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::Db;

    pub fn meta(id: &str, title: &str, artist: (&str, &str), album: Option<(&str, &str)>) -> TrackMeta {
        TrackMeta {
            id: TrackId::from(id),
            title: title.into(),
            artists: vec![ArtistRef { id: Some(ArtistId::from(artist.0)), name: artist.1.into() }],
            album: album.map(|(i, t)| AlbumRef { id: AlbumId::from(i), title: t.into() }),
            track_no: None,
            duration_ms: 180_000,
            cover_key: None,
        }
    }

    pub fn db() -> (tempfile::TempDir, Db) {
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open(&dir.path().join("t.db")).unwrap();
        (dir, db)
    }

    #[test]
    fn a_twin_of_a_liked_track_shows_liked_and_unlikes_with_it() {
        let (_d, db) = db();
        db.write(|t| {
            upsert_track(t, &meta("singleAAAAA", "Loser", ("UCti", "Tame Impala"), Some(("MPs", "Loser"))))?;
            upsert_track(t, &meta("albumBBBBBB", "loser", ("UCti", "Tame Impala"), Some(("MPa", "Deadbeat"))))?;
            upsert_track(t, &meta("otherCCCCCC", "Loser", ("UCbk", "Beck"), None))?;
            set_liked(t, &TrackId::from("singleAAAAA"), true)
        })
        .unwrap();
        let ids = ["singleAAAAA", "albumBBBBBB", "otherCCCCCC"].map(TrackId::from);
        let liked = |db: &Db| db.read(|c| tracks_by_ids(c, &ids)).unwrap().iter().map(|t| t.liked).collect::<Vec<_>>();
        assert_eq!(liked(&db), [true, true, false]);

        db.write(|t| crate::likes::set_like(t, &TrackId::from("albumBBBBBB"), false)).unwrap();
        assert_eq!(liked(&db), [false, false, false]);
        // The like YouTube Music has goes away there too.
        let queued = db.read(|c| crate::likes::pending_likes(c, 10)).unwrap();
        assert!(queued.iter().any(|p| p.track_id.as_str() == "singleAAAAA" && !p.liked));
    }

    #[test]
    fn offline_mix_prefers_seed_artists_and_skips_queued() {
        let (_d, db) = db();
        db.write(|t| {
            for (id, artist) in [("s", ("a1", "A")), ("x", ("a1", "A")), ("y", ("a2", "B")), ("r", ("a1", "A"))] {
                upsert_track(t, &meta(id, id, artist, None))?;
                if id != "r" {
                    set_state(t, &TrackId::from(id), TrackState::Downloaded)?;
                }
            }
            Ok(())
        })
        .unwrap();
        let ids = db.read(|c| offline_mix_ids(c, &[TrackId::from("s")], 10)).unwrap();
        let names: Vec<&str> = ids.iter().map(|t| t.as_str()).collect();
        assert_eq!(names, ["x", "y"], "same artist first, no seed, no remote tracks");
    }

    #[test]
    fn upsert_and_load_preserves_order_and_artists() {
        let (_d, db) = db();
        db.write(|t| {
            upsert_track(t, &meta("a", "Take on Me", ("UCaha", "a-ha"), Some(("MPRE1", "Hunting High"))))?;
            upsert_track(t, &meta("b", "Kokomo", ("UCbb", "The Beach Boys"), None))?;
            set_state(t, &TrackId::from("a"), TrackState::Downloaded)?;
            set_liked(t, &TrackId::from("b"), true)?;
            Ok(())
        })
        .unwrap();
        let ts = db.read(|c| tracks_by_ids(c, &[TrackId::from("b"), TrackId::from("x"), TrackId::from("a")])).unwrap();
        assert_eq!(ts.len(), 2);
        assert_eq!(ts[0].title, "Kokomo");
        assert!(ts[0].liked);
        assert_eq!(ts[1].artists[0].name, "a-ha");
        assert_eq!(ts[1].album.as_ref().unwrap().title, "Hunting High");
        assert_eq!(ts[1].state, TrackState::Downloaded);
        // Re-upserting metadata keeps the state.
        db.write(|t| upsert_track(t, &meta("a", "Take On Me", ("UCaha", "a-ha"), None))).unwrap();
        let a = db.read(|c| track(c, &TrackId::from("a"))).unwrap().unwrap();
        assert_eq!(a.state, TrackState::Downloaded);
        assert_eq!(a.title, "Take On Me");
        assert!(a.album.is_some());
        let album = |id: &str| db.read(|c| track_album_id(c, &TrackId::from(id))).unwrap();
        assert_eq!(album("a"), Some(AlbumId::from("MPRE1")));
        assert_eq!(album("b"), None);
        assert_eq!(album("x"), None);
    }

    #[test]
    fn media_file_moves_state_and_counts_plays() {
        let (_d, db) = db();
        let id = TrackId::from("a");
        db.write(move |t| {
            upsert_track(t, &meta("a", "A", ("UC1", "X"), None))?;
            put_media_file(
                t,
                &MediaFile {
                    track_id: TrackId::from("a"),
                    path: "library/a.webm".into(),
                    container: "webm".into(),
                    itag: Some(251),
                    size_bytes: 10,
                    sample_rate: Some(48_000),
                    location: FileLocation::Library,
                },
            )?;
            assert_eq!(record_play(t, &TrackId::from("a"), true)?, 1);
            assert_eq!(record_play(t, &TrackId::from("a"), false)?, 1);
            Ok(())
        })
        .unwrap();
        let t = db.read(|c| track(c, &id)).unwrap().unwrap();
        assert_eq!(t.state, TrackState::Downloaded);
        let m = db.read(|c| media_file(c, &id)).unwrap().unwrap();
        assert_eq!(m.location, FileLocation::Library);
    }

    #[test]
    fn loudness_prefers_the_measurement() {
        let (_d, db) = db();
        let id = TrackId::from("a");
        let get = |db: &Db| db.read(|c| track_loudness(c, &TrackId::from("a"))).unwrap();
        db.write(|t| upsert_track(t, &meta("a", "A", ("UC1", "X"), None))).unwrap();
        assert_eq!(get(&db), TrackLoudness::default());
        db.write(|t| set_track_loudness(t, &TrackId::from("a"), -8.86)).unwrap();
        assert_eq!(get(&db), TrackLoudness { lufs: Some(-8.86), true_peak: None, has_youtube: true });
        db.write(move |t| {
            put_media_file(
                t,
                &MediaFile {
                    track_id: id.clone(),
                    path: "cache/a.webm".into(),
                    container: "webm".into(),
                    itag: Some(251),
                    size_bytes: 10,
                    sample_rate: Some(48_000),
                    location: FileLocation::Cache,
                },
            )?;
            // Not measured yet: YouTube's value still counts.
            assert_eq!(track_loudness(t, &id)?.lufs, Some(-8.86));
            set_loudness(t, &id, -9.5, -0.3)
        })
        .unwrap();
        assert_eq!(get(&db), TrackLoudness { lufs: Some(-9.5), true_peak: Some(-0.3), has_youtube: true });
        assert_eq!(db.read(|c| track_loudness(c, &TrackId::from("x"))).unwrap(), TrackLoudness::default());
    }

    fn yt_plays(db: &Db, id: &str) -> (Option<i64>, Option<i64>) {
        db.read(|c| {
            Ok(c.query_row("SELECT yt_plays, yt_plays_at FROM tracks WHERE id = ?1", [id], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })?)
        })
        .unwrap()
    }

    fn one(db: &Db, id: &str) -> Track {
        db.read(|c| tracks_by_ids(c, &[TrackId::from(id)])).unwrap().remove(0)
    }

    fn gone(kind: mixtape_core::UnplayableKind, reason: &str) -> mixtape_core::Unplayable {
        mixtape_core::Unplayable { kind, reason: reason.into() }
    }

    fn media(id: &str, location: FileLocation) -> MediaFile {
        MediaFile {
            track_id: TrackId::from(id),
            path: format!("library/{id}.webm"),
            container: "webm".into(),
            itag: Some(251),
            size_bytes: 10,
            sample_rate: Some(48_000),
            location,
        }
    }

    /// Without the index every row read walks all liked tracks (about 1 000 times slower on 20 000 rows).
    #[test]
    fn a_liked_twin_is_looked_up_by_its_title() {
        let (_d, db) = db();
        let sql = format!(
            "EXPLAIN QUERY PLAN SELECT EXISTS (SELECT 1 FROM tracks o WHERE o.liked = 1 AND {TWIN_OF_T})
             FROM tracks t WHERE t.id IN (?1)"
        );
        let plan: Vec<String> = db
            .read(|c| {
                let mut stmt = c.prepare(&sql)?;
                let rows = stmt.query_map(["a"], |r| r.get(3))?;
                Ok(rows.collect::<rusqlite::Result<_>>()?)
            })
            .unwrap();
        assert!(plan.iter().any(|l| l.contains("SEARCH o USING INDEX tracks_liked_title")), "{plan:?}");
    }

    #[test]
    fn tracks_by_ids_carry_the_fresh_mark_of_a_track_without_audio() {
        use mixtape_core::UnplayableKind::{Copyright, Region};
        let (_d, db) = db();
        db.write(|t| {
            for id in ["rem", "plain", "brk", "old", "dl", "cch"] {
                upsert_track(t, &meta(id, id, ("UCx", "X"), None))?;
            }
            put_media_file(t, &media("brk", FileLocation::Library))?;
            set_state(t, &TrackId::from("brk"), TrackState::Broken)?;
            let now = now_ms();
            crate::unplayable::mark(t, &TrackId::from("rem"), &gone(Copyright, "takedown"), now)?;
            crate::unplayable::mark(t, &TrackId::from("brk"), &gone(Region, "geo"), now)?;
            crate::unplayable::mark(t, &TrackId::from("old"), &gone(Copyright, "stale"), now)?;
            // A mark that is already stale: back-dated just past the TTL.
            t.execute(
                "UPDATE track_unplayable SET checked_at = ?1 WHERE track_id = 'old'",
                [now - crate::unplayable::UNPLAYABLE_TTL_MS - 1],
            )?;
            // Marks of tracks that got audio afterwards (written by hand, as an older build might).
            for id in ["dl", "cch"] {
                t.execute(
                    "INSERT INTO track_unplayable(track_id, kind, reason, checked_at) VALUES (?1, 'removed', 'r', ?2)",
                    rusqlite::params![id, now],
                )?;
            }
            t.execute("UPDATE tracks SET state = 'downloaded' WHERE id = 'dl'", [])?;
            t.execute("UPDATE tracks SET state = 'cached' WHERE id = 'cch'", [])?;
            Ok(())
        })
        .unwrap();
        let ids = ["cch", "rem", "plain", "dl", "old", "brk"].map(TrackId::from);
        let got = db.read(|c| tracks_by_ids(c, &ids)).unwrap();
        assert_eq!(got.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(), ["cch", "rem", "plain", "dl", "old", "brk"], "order kept");
        let marks: Vec<Option<(mixtape_core::UnplayableKind, &str)>> =
            got.iter().map(|t| t.unplayable.as_ref().map(|u| (u.kind, u.reason.as_str()))).collect();
        assert_eq!(
            marks,
            [None, Some((Copyright, "takedown")), None, None, None, Some((Region, "geo"))],
            "remote and broken with a fresh mark only"
        );
    }

    #[test]
    fn a_mark_changes_no_other_field_of_the_row() {
        let (_d, db) = db();
        db.write(|t| {
            upsert_track(t, &meta("a", "Song", ("UCx", "X"), Some(("MPa", "Album"))))?;
            set_yt_plays(t, &TrackId::from("a"), Some(7), 1)?;
            set_liked(t, &TrackId::from("a"), true)
        })
        .unwrap();
        let before = one(&db, "a");
        assert!(before.unplayable.is_none());
        db.write(|t| {
            crate::unplayable::mark(t, &TrackId::from("a"), &gone(mixtape_core::UnplayableKind::Age, "r"), now_ms()).map(|_| ())
        })
        .unwrap();
        let after = one(&db, "a");
        assert!(after.unplayable.is_some());
        assert_eq!(Track { unplayable: None, ..after }, before);
    }

    #[test]
    fn a_file_clears_the_mark_a_cache_fill_too() {
        for location in [FileLocation::Library, FileLocation::Cache] {
            let (_d, db) = db();
            db.write(move |t| {
                upsert_track(t, &meta("a", "A", ("UCx", "X"), None))?;
                crate::unplayable::mark(t, &TrackId::from("a"), &gone(mixtape_core::UnplayableKind::Removed, "r"), now_ms())?;
                put_media_file(t, &media("a", location))
            })
            .unwrap();
            let t = one(&db, "a");
            assert!(t.unplayable.is_none());
            let rows: i64 = db.read(|c| Ok(c.query_row("SELECT count(*) FROM track_unplayable", [], |r| r.get(0))?)).unwrap();
            assert_eq!(rows, 0, "the row is deleted, not only hidden");
        }
    }

    #[test]
    fn a_read_without_a_count_keeps_the_stored_one() {
        let (_d, db) = db();
        let a = TrackId::from("a");
        db.write(move |t| {
            upsert_track(t, &meta("a", "A", ("UCx", "X"), None))?;
            set_yt_plays(t, &a, Some(10), 1_000)?;
            set_yt_plays(t, &a, None, 2_000)
        })
        .unwrap();
        assert_eq!(yt_plays(&db, "a"), (Some(10), Some(1_000)), "None neither erases nor re-stamps");
    }

    #[test]
    fn a_newer_count_replaces_even_a_smaller_one() {
        let (_d, db) = db();
        let a = TrackId::from("a");
        db.write(move |t| {
            upsert_track(t, &meta("a", "A", ("UCx", "X"), None))?;
            set_yt_plays(t, &a, Some(10), 1_000)?;
            set_yt_plays(t, &a, Some(5), 2_000)
        })
        .unwrap();
        assert_eq!(yt_plays(&db, "a"), (Some(5), Some(2_000)));
        assert_eq!(one(&db, "a").yt_plays, Some(5));
    }

    #[test]
    fn a_count_for_an_unknown_track_creates_nothing() {
        let (_d, db) = db();
        db.write(|t| set_yt_plays(t, &TrackId::from("ghost"), Some(7), 1_000)).unwrap();
        let rows: i64 = db.read(|c| Ok(c.query_row("SELECT count(*) FROM tracks", [], |r| r.get(0))?)).unwrap();
        assert_eq!(rows, 0);
        assert!(db.read(|c| tracks_by_ids(c, &[TrackId::from("ghost")])).unwrap().is_empty());
    }

    #[test]
    fn a_huge_count_clamps_to_what_sqlite_stores() {
        let (_d, db) = db();
        let a = TrackId::from("a");
        db.write(move |t| {
            upsert_track(t, &meta("a", "A", ("UCx", "X"), None))?;
            set_yt_plays(t, &a, Some(u64::MAX), 1)
        })
        .unwrap();
        assert_eq!(yt_plays(&db, "a").0, Some(i64::MAX));
        assert_eq!(one(&db, "a").yt_plays, Some(i64::MAX as u64));
    }

    #[test]
    fn refreshing_a_track_leaves_its_count_and_likes_alone() {
        let (_d, db) = db();
        let a = TrackId::from("a");
        db.write(move |t| {
            upsert_track(t, &meta("a", "A", ("UCx", "X"), Some(("MPRE1", "One"))))?;
            set_yt_plays(t, &a, Some(1_200_000), 1_000)?;
            set_liked(t, &a, true)?;
            upsert_track(t, &meta("a", "A (remaster)", ("UCx", "X"), Some(("MPRE1", "One"))))
        })
        .unwrap();
        let t = one(&db, "a");
        assert_eq!(t.title, "A (remaster)");
        assert_eq!(t.yt_plays, Some(1_200_000));
        assert!(t.liked);
    }

    #[test]
    fn tracks_carry_both_counts_in_the_order_asked() {
        let (_d, db) = db();
        db.write(|t| {
            for id in ["a", "b", "c"] {
                upsert_track(t, &meta(id, id, ("UCx", "X"), None))?;
            }
            set_yt_plays(t, &TrackId::from("a"), Some(3_456), 1)?;
            record_play(t, &TrackId::from("b"), true)?;
            record_play(t, &TrackId::from("b"), false)?;
            Ok(())
        })
        .unwrap();
        let ids = ["c", "ghost", "b", "a"].map(TrackId::from);
        let got = db.read(|c| tracks_by_ids(c, &ids)).unwrap();
        let got: Vec<_> = got.iter().map(|t| (t.id.as_str(), t.yt_plays, t.my_plays)).collect();
        assert_eq!(got, [("c", None, 0), ("b", None, 2), ("a", Some(3_456), 0)]);
    }

    #[test]
    fn plays_merged_from_the_phone_count_with_local_ones() {
        use crate::peer_store::{PeerEvent, PeerTrack};
        let (_d, db) = db();
        let a = TrackId::from("a");
        db.write(|t| {
            upsert_track(t, &meta("a", "A", ("UCx", "X"), None))?;
            record_play(t, &TrackId::from("a"), true)?;
            Ok(())
        })
        .unwrap();
        let track = PeerTrack {
            id: a.clone(),
            title: "A".into(),
            artists: Vec::new(),
            album: None,
            duration_ms: 180_000,
        };
        let events: Vec<PeerEvent> = (1..=3)
            .map(|seq| PeerEvent {
                device: "phone".into(),
                seq,
                started_at: seq * 1_000,
                listened_ms: 170_000,
                track: track.clone(),
            })
            .collect();
        assert_eq!(db.write(move |t| crate::peer_store::merge_events(t, &events)).unwrap(), 3);
        assert_eq!(one(&db, "a").my_plays, 4, "one local play and three from the phone");
        assert_eq!(db.read(|c| play_count(c, &a)).unwrap(), 4);
    }

    #[test]
    fn play_count_is_zero_for_a_track_never_played_or_unknown() {
        let (_d, db) = db();
        db.write(|t| upsert_track(t, &meta("a", "A", ("UCx", "X"), None))).unwrap();
        assert_eq!(db.read(|c| play_count(c, &TrackId::from("a"))).unwrap(), 0);
        assert_eq!(db.read(|c| play_count(c, &TrackId::from("ghost"))).unwrap(), 0);
        assert_eq!(one(&db, "a").my_plays, 0);
    }

    #[test]
    fn counts_read_back_whole_and_a_damaged_negative_one_reads_as_zero() {
        let (_d, db) = db();
        db.write(|t| {
            upsert_track(t, &meta("a", "A", ("UCx", "X"), None))?;
            for _ in 0..150 {
                record_play(t, &TrackId::from("a"), true)?;
            }
            upsert_track(t, &meta("b", "B", ("UCx", "X"), None))?;
            record_play(t, &TrackId::from("b"), true)?;
            t.execute("UPDATE tracks SET yt_plays = -5 WHERE id = 'b'", [])?;
            t.execute("UPDATE play_stats SET play_count = -3 WHERE track_id = 'b'", [])?;
            Ok(())
        })
        .unwrap();
        assert_eq!(one(&db, "a").my_plays, 150, "no small ceiling on the owner's plays");
        let b = one(&db, "b");
        assert_eq!((b.yt_plays, b.my_plays), (Some(0), 0));
    }
}
