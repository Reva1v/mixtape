# Plan: Library polish — audio instead of clips, removing tracks, the playing mix on Home

Spec: [spec.md](spec.md). Builds on 001 (sync, downloads, `cache_lru`, mixes, Home shelves).

## Data (migration `011_audio_source_and_tombstones.sql`)

The latest migration on `main` is `010_recent_search.sql`, so this one is `011`. Re-check the number right before
merging: a parallel feature may also take `011`; the later one renumbers. Only `ADD COLUMN` and `CREATE TABLE`, so
the phone (same crates as a git dependency) migrates too.

```sql
-- What YouTube Music says the video is: 'audio' (a song, ATV) or 'video' (a clip); NULL unknown.
ALTER TABLE tracks ADD COLUMN video_kind TEXT CHECK (video_kind IN ('audio', 'video'));
-- The audio version used instead of this clip (a catalog row of its own, `remote`).
ALTER TABLE tracks ADD COLUMN audio_id TEXT REFERENCES tracks(id) ON DELETE SET NULL;
-- 'auto': play audio_id when known; 'clip': the user chose the clip.
ALTER TABLE tracks ADD COLUMN audio_pref TEXT NOT NULL DEFAULT 'auto' CHECK (audio_pref IN ('auto', 'clip'));
-- When the audio check last ran to an answer (found or not found), Unix ms.
ALTER TABLE tracks ADD COLUMN audio_checked_at INTEGER;
-- The video id the file was taken from; NULL means the track's own id.
ALTER TABLE media_files ADD COLUMN source_id TEXT;
-- «Remove from library» tombstones; trash_path/media are set only during the undo window.
CREATE TABLE removed_tracks (
    track_id   TEXT PRIMARY KEY REFERENCES tracks(id) ON DELETE CASCADE,
    removed_at INTEGER NOT NULL,
    trash_path TEXT,   -- relative to the data root, under trash/
    media      TEXT    -- JSON of the media_files row, for undo
);
```

«Current source» of a track = `audio_id` when `audio_pref = 'auto' AND audio_id IS NOT NULL`, else its own id.

## Interfaces

### `crates/library` (pure SQL and file moves, no network)

- `twins.rs` (new, pure): `clean_title(&str) -> String` (drops bracketed video marks, punctuation, case),
  `version_marks(&str) -> BTreeSet<&'static str>` (live, remix, acoustic, cover, sped up, slowed, nightcore,
  instrumental, karaoke, demo, edit…), `same_artist(a, b) -> bool` (nocase, strips «VEVO», « - Topic», «Official»),
  `same_song(clip: &SongKey, cand: &SongKey, tolerance_ms: u64) -> bool` with
  `SongKey { title, first_artist, duration_ms }`. Constants `PAIR_TOLERANCE_MS = 30_000`,
  `SEARCH_TOLERANCE_MS = 10_000`. The existing SQL `TWIN_OF_T` (2 s, liked twins) stays as is and its doc points
  here.
- `audio_source.rs` (new):
  - `candidates(conn, now, limit) -> Vec<Candidate>` per FR-002, queued download jobs first, then liked newest;
    `Candidate { id, title, first_artist, duration_ms }`. Recheck `NOT_FOUND_RECHECK_MS = 30 days`.
  - `needs_check(conn, id, now) -> bool` (same predicate, one track).
  - `set_kind(conn, id, VideoKind)`; `set_found(conn, clip, audio)` (writes `audio_id`, `audio_checked_at`,
    `video_kind='video'`); `set_not_found(conn, id, now)`; `set_is_audio(conn, id, now)`.
  - `set_pref(conn, id, AudioPref) -> Result<SourceChange>`; `SourceChange { from: TrackId, to: TrackId }`.
  - `current_source(conn, id) -> TrackId`; `sources(conn) -> HashMap<TrackId, TrackId>` (only tracks whose current
    source differs, for the resolver map); `versions(conn) -> Vec<(TrackId, AudioVersion)>` with
    `AudioVersion::{Audio, Clip}` (for the UI: tracks with an `audio_id`).
  - `apply_source_change(conn, id) -> Result<Followup>`: forgets a cache record whose `source_id` is not the current
    source (returns its path for deletion), and if a library file has the wrong source queues a replacement job via
    `jobs::enqueue_replace(conn, id, "audio")`. `Followup { delete: Option<String>, queued: bool }`.
- No new fields in shared structs (`Track`, `TrackMeta`, `MediaFile` are built by struct literal in this repo, in
  `mixtape-android` and in Droplet Island; a new field would break them): kind and file source are written by
  separate calls. `audio_source::set_kind(conn, id, Kind)` (`Kind::{Audio, Video}`, library's own enum; `sync` maps
  `yt::VideoKind`, `Unknown` writes nothing) and `audio_source::set_file_source(conn, id, source)` right after
  `put_media_file` / `register_cached` (`put_media_file` resets `source_id` to NULL, so a caller that does not know
  about sources records the track's own id).
- `repo.rs`: `upsert_track` never touches `video_kind` or `audio_*` (test it); `tracks_by_ids` returns the current
  source's `duration_ms` (LEFT JOIN on `audio_id` when `audio_pref = 'auto'`); `track_loudness` prefers the current
  source's `loudness_lufs` for YouTube's value.
- `jobs.rs`: `enqueue` returns `None` for a tombstoned track unless `source == "manual"`, which deletes the tombstone
  first; new `enqueue_replace` (allowed for `downloaded` tracks, skips tombstoned ones); `next_queued_tracks` unchanged.
- `cache_lru.rs`: new `promote_for(conn, root, id, why: Promote)` with `Promote::{Manual, Like, Autosave, Download}`:
  refuses (and forgets the cache record) when `source_id` is not the current source; refuses for a tombstoned track
  for `Autosave` and `Download` (`Download` = the downloader taking a cached copy for a queued job); `Manual` and
  `Like` on a tombstoned track delete the tombstone. The existing
  `promote(conn, root, id)` keeps its signature (the phone calls it) and means `promote_for(.., Manual)`.
- `removal.rs` (new):
  - `can_remove(conn, id) -> bool` (state `downloaded`/`broken`, id not `local…`).
  - `remove(conn, root, id, now) -> Result<Removed>`: moves the file (only if under `root/library` or `root/cache`)
    to `root/trash/<file name>`, deletes `media_files` row (keeps `track_analysis`, so undo needs no re-analysis),
    sets state `remote`, deletes queued/paused/failed jobs,
    upserts `removed_tracks` with `trash_path` and `media` JSON. The move happens first; if the transaction fails the
    file is moved back. `Removed { running_job: Option<i64> }` for the caller to cancel.
  - `restore(conn, root, id) -> Result<bool>`: only if the trash file exists and the track is still `remote` with no
    media row; moves the file back, re-inserts the row, state `downloaded`, deletes the tombstone. `false` = expired.
  - `purge_trash(conn, root, older_than_ms, now) -> Result<usize>`: deletes trash files of older tombstones (and any
    orphan file in `trash/`), clears `trash_path`/`media`; the tombstone stays. `UNDO_WINDOW_MS = 10 min`.
  - `clear(conn, ids)`: deletes tombstones (collection download, like).
  - `is_removed(conn, id) -> bool`.

### `crates/yt` (the only code that knows YouTube)

- `radio::seed_versions(resp, seed) -> SeedVersions` (pure): finds the panel row of `seed` in a `next` response
  (plain row or wrapper, `seed` as primary or counterpart) and returns `{ seed_kind: VideoKind, audio: Option<YtTrack> }`,
  `audio` = the ATV side of the wrapper when `seed` is the video side.
- `Yt::seed_versions(&self, id) -> Result<SeedVersions>`: one `next` call with `radio_body(id)`.
- Search fallback uses the existing `Yt::search(query, SearchKind::Songs)`; no new endpoint.
- Fixtures under `crates/yt/tests/fixtures/`: `next_clip_paired.json` (clip primary, ATV counterpart),
  `next_clip_unpaired.json`, `next_seed_is_audio.json` (trimmed real responses).

### `crates/sync`

- `audio_source.rs` (new):
  - `AudioMap` (`Arc<RwLock<HashMap<TrackId, TrackId>>>`, loaded from `library::audio_source::sources`).
  - `MappedResolver<R: Resolve>`: implements `Resolve` by mapping ids through `AudioMap` before calling the inner
    resolver and mapping results back. Downloader and `AppStreams` get it instead of the bare resolver, so nothing
    else changes on the URL path.
  - `decide(clip: &Candidate, seed: &SeedVersions, songs: Option<&[YtTrack]>) -> Decision` (pure;
    `Decision::{IsAudio, Found(YtTrack), NotFound, NeedSearch}`), and a small trait `Lookup` (`seed_versions`,
    `search_songs`) implemented for the YouTube client and for test fakes, so `check` runs without network in tests.
  - `check(lookup, db, covers, map, clip) -> Result<Checked>`: `seed_versions`; paired ATV accepted by
    `same_song(.., PAIR_TOLERANCE_MS)`; seed is audio → `set_is_audio`; else search songs
    `"{first artist} {clean title}"`, first page, keep `VideoKind::Audio` rows, pick by `same_song(.., SEARCH_TOLERANCE_MS)`,
    closest length wins. A found audio row is stored with `sources::store_tracks_now`, then `set_found` and
    `apply_source_change`; `map` is updated. Network errors and 429 write nothing.
  - `Checker` (own `Pacer::with_config` max 1, 1–3 s, default backoff): `sweep(limit = 100)` reads candidates and runs
    `check` one by one, stops a run on 429 (the pacer backs off); `check_now(id)` for the downloader. One sweep at a time.
- `downloader.rs`: before resolving, a job whose track `needs_check` waits for `checker.check_now(id)` (errors ignored);
  the file is written as `library/{id}.{ext}` when the source is the track itself, else `library/{id}~{source}.{ext}`,
  and `set_file_source` records the source; `cancel_track(id)` stops a running job; `promote_for(.., Download)` at job start.
- `sources.rs`: `save` calls `audio_source::set_kind` from `YtTrack.kind` next to `upsert_track`; after `save`, the
  caller triggers `checker.sweep`.

### `crates/player`

- `MixSession` gains `#[serde(default)] source: Option<String>`; `MixSession::start_from(seed, page, source)`;
  `start` stays (source `None`); `source()` getter; pages and chips never change it.
- `Player::start_mix_from(seed, page, source)`; `start_mix` delegates with `None` (the island and the phone keep compiling).
- `QueueView.mix_source: Option<String>` (`#[ts(optional)]`), `Some` while `mix` is set and has a source.

### `crates/session` and UI

- `commands/home.rs::mix_start_playlist` calls `start_mix_from(seed, page, Some(playlist_id))`.
- New commands (registered in `lib.rs` and `build.rs`): `track_set_audio_version(id, version: AudioVersion)`,
  `audio_versions() -> Vec<(TrackId, AudioVersion)>`, `library_remove(id)`, `library_restore(id) -> bool`.
  After a change: update `AudioMap`, invalidate the resolver for both ids, delete a forgotten cache file, wake the
  downloader, `player.media_moved(id)`, emit `library:changed` and a new `audio:versions` event.
- `track_download` clears the tombstone (`enqueue(.., "manual")`, `promote_for(.., Manual)`); `catalog_download` calls
  `removal::clear` for the collection's tracks; `track_set_liked(true)` on a track that was not liked clears it and
  uses `promote_for(.., Like)`; `autosave` uses `promote_for(.., Autosave)`.
- Startup (`background.rs`): `removal::purge_trash(.., 0)` (a restart ends the undo window), load `AudioMap`,
  `checker.sweep` 60 s after start; after every sync save, `checker.sweep`.
- `streaming.rs::fetch_loudness` maps ids through `AudioMap`.
- UI: `trackMenu.ts` — «Remove from library» active when `canRemove(track)` (owned and not `local…`), calls
  `library_remove`, toast «Removed from library» with «Undo» (8 s) → `library_restore`; «Use the music video» /
  «Use the audio version» from a `audioVersions` store (`lib/stores/audioVersions.svelte.ts`, loaded once and on
  `audio:versions`). i18n keys in en/uk/ru: `track.useClip`, `track.useAudio`, `trackMenu.removed`,
  `trackMenu.removeFailed`, `trackMenu.restoreExpired`, `common.undo`.
- UI: the player store keeps `mixSource` from the queue view; `Home.svelte` passes
  `current={i.kind === "mix" && player.mixSource === i.playlistId}` (tracks keep their rule).

## Rules

- Identity stays on the clip: likes (`like_outbox`), playlists, play events and scrobbles use the clip's id.
- A library file is never deleted before its replacement is committed; a wrong-source library file keeps playing
  (offline-first). A wrong-source cache record is forgotten at once.
- Checks never run on the play path; the downloader's inline check runs inside its own pacer slot.
- 429 from the check → `Pacer::report(RateLimited)`, the sweep stops; next trigger resumes.
- Only `manual`, collection downloads and a fresh like clear a tombstone; sync (`liked`, `playlist`, `album`,
  `artist`, `url`, `sync`), Spotify import and autosave respect it.
- `remove` and `restore` touch only files under the data root's `library/`, `cache/` and `trash/`.

## Constitution

I: no work on the start or play path (the sweep starts 60 s after launch, candidates are an indexed-enough scan of
library rows, at most 100 checks per run); `tracks_by_ids` gains one LEFT JOIN by primary key. II: undo toast,
error toasts, menu states for both versions. III: files stay playable offline until replaced; removal is local.
IV: all YouTube parsing (`seed_versions`, search) is in `yt`; the matching rule is plain text logic in `library`.
Pacing per principle IV. V: no new dependency, no new crate. VI: not affected.

## Tests

- `library::twins`: official video/audio/lyric/visualizer marks dropped; live vs studio and remix vs original
  rejected; «ArtistVEVO» and «Artist - Topic» equal «Artist»; another artist with the same title rejected; length
  exactly at and just past each tolerance; Cyrillic titles; empty artist.
- `library::audio_source`: candidate predicate (each condition on and off: kind, album, pref, checked 29 vs 31 days,
  tombstoned, not in library, `local…`), queued first; `set_found` + `current_source`; `set_pref` both ways;
  `apply_source_change` with no file, a wrong cache file, a wrong library file, a right file; `upsert_track` keeps
  `audio_*` and does not erase `video_kind` with `None`; `tracks_by_ids` length follows the source.
- `library::jobs`/`cache_lru`: tombstone blocks every source except `manual`, which clears it; `enqueue_replace` on a
  downloaded track and refused for a tombstoned one; `promote_for` refuses a wrong source for every reason and a
  tombstoned track for `Autosave`/`Download`; old `promote` still works as before for a plain cached track.
- `library::removal` (temp dir): remove downloaded (file in trash, rows), remove broken (no file), remove local
  refused, file outside the root never moved, restore within window, restore after purge → `false`, restore after
  a re-download → `false`, purge keeps the tombstone, failed transaction moves the file back, running job id returned.
- `yt::radio::seed_versions` on the three fixtures plus seed as counterpart and seed missing.
- `sync::audio_source` (fake resolver and fake YouTube responses, no network): `MappedResolver` maps
  `resolve_one`/`batch`/`cached`/`invalidate` and returns original ids; `check` paired, search hit, lookalike miss,
  seed is audio, 429 writes nothing and backs the pacer off; sweep cap 100; sync save re-run keeps `audio_pref = 'clip'`.
- `sync::downloader`: job of an unchecked candidate checks first; file name and `source_id` for an audio source;
  replacement keeps the old file until commit; `cancel_track`.
- `player::mix`: `start_from` keeps the source through `accept_more`, `select_chip`/`accept_chip`, serde round trip,
  and an old snapshot without the field restores with `None`; `QueueView.mix_source`.
- UI (vitest): `trackMenu` items for owned/local/remote tracks and both versions; undo toast calls restore; Home card
  `current` for the matching mix only.
- Owner, live (SC-006): liked clips sound like the album version; switch back and forth; remove + next sync; mix card mark.
