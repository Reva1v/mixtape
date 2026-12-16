# Plan: Play counts on songs

Spec: [spec.md](spec.md). The phone's interface is a mixtape-android spec written against the PC release tag (see
«Android tag»).

## Shape of the change

One number comes from YouTube (`YtTrack.plays`, parsed at the `yt` boundary), is stored on the track row
(`tracks.yt_plays`) by the one write path every YouTube read already uses (`sources::save`), and is read back by the one
read path every list already uses (`repo::tracks_by_ids`). The personal number is `play_stats.play_count`, joined in the
same read. The artist page's «Популярное» (`artist_catalog` → `catalog::store_artist` → `store_tracks` →
`tracks_by_ids`) and the album page (`album_get` → `fill_album`/`album_page` → `tracks_by_ids`) need no code of their
own beyond that. The UI shows both on line 2 of `TrackRow`; a play counted here patches the open lists through one small
event, without reloading them.

## Interfaces

### `crates/yt` (`mixtape-yt`)

- `crates/yt/src/plays.rs` (new, pure, `pub mod plays` in `lib.rs`):
  - `pub fn play_count(s: &str) -> Option<u64>` — a count as YouTube Music writes it in a song row, in any language the
    account may use. Grammar: optional leading/trailing whitespace; a number (digits with `,` or `.` as the decimal mark,
    or digit groups split by ` `, `\u{a0}`, `\u{202f}`, `,` or `.` in groups of exactly 3); an optional multiplier
    (`K`/`k`/`тыс.`/`тыс`/`тис.`/`тис` = 10³; `M`/`млн` = 10⁶; `B`/`млрд` = 10⁹; attached or after a space); then a
    count word that marks it as plays or views: en `play`/`plays`/`view`/`views`; ru `прослушивани*`, `просмотр*`; uk
    `прослуховуван*`, `перегляд*`; matched case-insensitively by prefix. Without a count word → `None` (a year, a
    track count or a duration never parse). A decimal mark is only valid with a multiplier («1,2 млн»); «1,234 plays» is
    a grouped integer (en), «1,2 plays» is `None`. Result = mantissa × multiplier, rounded to the nearest integer in
    integer arithmetic (no float: «1,2 млн» → 1 200 000 exactly). «нет просмотров», «No views», empty text, a
    multiplier word it does not know, overflow → `None`.
  - Constitution IV: the word list lives only here; other crates see a number.
- `crates/yt/src/api.rs`: `YtTrack.plays: Option<u64>` (doc: «YouTube's play or view count from the row, when it gave
  one»). Every `YtTrack { .. }` literal in the workspace gets `plays: None` (36 sites today: `yt` api/home/meta/parse/
  search, `sync` likes/search/sources/spotify and tests, `session` discover and mix tests).
- `crates/yt/src/parse.rs` `list_item_track`: `plays` = the first run, in flex columns 1.., whose text `play_count`
  accepts (per run, not the joined column: a column can read «Artist • 12M plays»). The album-row artist rule keeps
  working (it already uses `leading_number` on col 1). Other parsers (`panel_track`, search rows) stay `None` in this
  feature.

### `crates/library` (`mixtape-library`)

- Migration `crates/library/migrations/013_yt_plays.sql` (number: see «Migration number»):
  ```sql
  ALTER TABLE tracks ADD COLUMN yt_plays    INTEGER; -- YouTube's count, NULL = never given
  ALTER TABLE tracks ADD COLUMN yt_plays_at INTEGER; -- when it was read (Unix ms)
  ```
  ADD only: `SCHEMA_FLOORS` gets `11` (older builds keep opening the library; the phone migrates the same way).
- `crates/library/src/repo.rs`:
  - `pub fn set_yt_plays(conn, id: &TrackId, plays: Option<u64>, at_ms: i64) -> Result<()>` — `None` does nothing
    (a missing count never erases); `Some(n)` writes `yt_plays = min(n, i64::MAX)`, `yt_plays_at = at_ms` on an existing
    row (the newer read replaces, also a smaller number: YouTube's figure is the truth); no row → no-op.
  - `pub fn play_count(conn, id: &TrackId) -> Result<u32>` — `play_stats.play_count`, 0 when absent.
  - `tracks_by_ids`: selects `t.yt_plays` and `COALESCE(p.play_count, 0)` with `LEFT JOIN play_stats p ON p.track_id =
    t.id` (primary-key lookup per row, same chunks of 500). No other read changes: every list goes through it (library
    views, liked, playlists, albums, artists, search, queue, home, discover, stats, carry).
- `upsert_track` and `TrackMeta` are unchanged (no new field: 40+ literals stay as they are; the count is written
  beside, like `audio_source::set_kind`).

### `crates/core` (`mixtape-core`), `Track` (`crates/core/src/model.rs`)

```rust
/// YouTube Music's play count, when YouTube gave one for this track.
#[ts(optional, type = "number")]
#[serde(default, skip_serializing_if = "Option::is_none")]
pub yt_plays: Option<u64>,
/// The owner's plays on all devices (`play_stats.play_count`); 0 = never played.
#[serde(default)]
pub my_plays: u32,
```

Appended after `liked`. `serde(default)` keeps older payloads that carry a `Track` (peer wire, hand-off, cached Home
shelves) readable. Generated binding: `ui/src/lib/ipc/bindings/Track.ts` → `…, liked: boolean, ytPlays?: number,
myPlays: number, };`. Every `Track { .. }` literal gets `yt_plays: None, my_plays: 0` (or the real values where a test
needs them).

### `crates/sync` (`mixtape-sync`)

- `crates/sync/src/sources.rs` `save` (the loop that calls `repo::upsert_track` and `audio_source::set_kind`, ~line
  410): after `upsert_track`, `repo::set_yt_plays(t, &tr.id, tr.plays, now)` with one `now = repo::now_ms()` per save.
  This covers `store_album` (album pages, `fill_album`, library sync of albums), `store_artist` (artist top songs),
  `store_tracks`/`store_tracks_now`, playlist pages, and every other `Collected` write.

### `crates/session` (PC only)

- `crates/session/src/events.rs`: `PlaysChanged { track_id: TrackId, my_plays: u32 }` (`Serialize`, `TS`, export,
  camelCase). `PlayerEvent::Played { track_id, .. }` arm: after the existing autosave, read `repo::play_count` and emit
  `plays:changed`. One event per counted play (≤ 1 per track, far below 10 Hz). No `library:changed` for a play: that
  would rebuild every list.
- Phone plays merged by a peer exchange are not pushed live: they show the next time a list loads (any screen open or
  `library:changed`). Spec FR-006 is about the owner's play here; this is written into the spec's edge cases.
- `crates/session/src/commands/library.rs` `album_get` (decision D1, see Risks): `should_read_plays(&page,
  catalog::can_reach(&st), &mut st.plays_read.lock())` is true when `fill_album` did not run, the album page is complete
  (tracks ≥ `track_count` > 0), its id starts with `MPRE`, no track has `yt_plays`, the catalog is reachable and the id
  was not in `Session.plays_read: Mutex<HashSet<AlbumId>>` (new field, in memory; the fn inserts it); then spawn
  `catalog::store_album(.., download: false)`; on success `emit_changed_local(&st.app, &[ViewKind::Albums])` (the album
  page reloads on `library:changed`; the lists do not blink since b45daf0). The page is answered at once, never waits.
  Failure → `tracing::debug`, nothing shown. At most one such read per album per app run.

### `ui/` (PC)

- `ui/src/lib/ipc/bindings/Track.ts` (`ytPlays?: number`, `myPlays: number`) and `PlaysChanged.ts` (`{ trackId:
  TrackId, myPlays: number }`): hand-written by agent U exactly as ts-rs prints them; agent R's regeneration must give the
  same bytes.
- `ui/src/lib/ui/playCounts.ts` (new, pure): `compactCount(n: number, tag: string): string` — `n < 1000` → `new
  Intl.NumberFormat(tag).format(n)`, else `Intl.NumberFormat(tag, { notation: "compact", maximumFractionDigits: 1 })`
  (ru «1,2 млн», «45 тыс.»; uk «1,2 млн», «45 тис.»; en «1.2M», «45K»); `fullCount(n, tag)` = grouped full number
  («1 234 567», «1,234,567»). Formatters cached per tag.
- `ui/src/lib/stores/playCounts.svelte.ts` (new): a `SvelteMap<TrackId, number>` filled by `on("plays:changed")`
  (subscribed once at app start, where the player store subscribes); `myPlays(track) = Math.max(track.myPlays,
  live.get(track.id) ?? 0)` (a list reloaded with a newer number wins; a play counted after the load wins).
- `ui/src/lib/ui/TrackCounts.svelte` (new, inline): props `track: Track`, `lead: boolean` (something is shown before it
  on the line). Renders `track.ytPlays` (> 0) as `<span title={t.trackRow.ytPlays(n, fullCount(n))}>` with the compact
  number, then `myPlays(track)` (> 0) as `<span title={t.trackRow.myPlays(n)}>` with `IconHeadphones`
  (`~icons/solar/headphones-round-linear`, `size-3`, inline, `align-[-2px]`) and the plain number. « · » only between
  parts that are shown (and before the first when `lead`). `tnum` on the numbers. Nothing at all when neither is shown.
- `ui/src/lib/ui/TrackRow.svelte`: new prop `counts = true`. Line 2 stays one `truncate` line: `ArtistLinks`, then (when
  `counts`) `<TrackCounts track lead={track.artists.length > 0} />`. Order and one truncating line mean a narrow row cuts
  the counts first and the artists last. No count → line 2 renders as today.
- `ui/src/lib/ui/QueuePanel.svelte`: the queue row's line 2 (`ArtistLinks`, ~line 391) gets the same `TrackCounts`
  (the queue is a track list, spec US2).
- `ui/src/lib/ui/TrackList.svelte`: passes a `counts` prop through (default `true`); `ui/src/screens/Stats.svelte`
  passes `counts={false}` (its rows already show the period's plays as `note`).
- i18n (`ui/src/lib/i18n/{en,ru,uk}/ui.ts`, `trackRow`):
  - `ytPlays: (n: number, full: string) => string` — en «{full} plays on YouTube» («1 play on YouTube»); ru «{full}
    прослушивание/прослушивания/прослушиваний на YouTube» (`slavic`); uk «{full} прослуховування/прослуховування/
    прослуховувань на YouTube».
  - `myPlays: (n: number) => string` — en «You played it once» / «You played it {n} times»; ru «Вы слушали {n}
    раз/раза/раз»; uk «Ви слухали {n} раз/рази/разів».
- `ui/src/lib/ipc/mock.ts`: mock tracks get `myPlays` (some 0, some 3–40) and album/artist tracks `ytPlays` (from 312 to
  1.9 billion), so `show-whats-new` shows every case; every other `Track` literal in `ui/` gets `myPlays: 0`.

## Rules

- A count shown is the one stored last; YouTube's newer figure replaces an older one, a read without it changes nothing.
- `ytPlays` 0 or missing → not shown; `myPlays` 0 → not shown. Both missing → line 2 is unchanged.
- No network request just for counts, except D1's one background album read per album per app run.
- Views count as plays: YouTube Music prints «просмотров» for clips in the same column; the row shows the number it
  printed.

## Migration number

The 014 branch (`014-live-streams`, worktree `.claude/worktrees/agent-ab60fda97aef8e55d`) adds `013_live_tracks.sql`
with floor 11 and rewrites the `db.rs` tests around migration 13. Positions, not file names, count (rusqlite_migration
`user_version`). Rule: the branch that merges into `main` second renumbers its file to the next number (`014_…`),
appends its `M::up` and `SCHEMA_FLOORS` entry (`11`) after the other's and extends the other's db tests (13 → 14).
015 is written as `013_yt_plays.sql`. Neither file may be renumbered after a release ships it. A dev build of either
branch run against the owner's real library before the merge would leave `user_version` 13 with the other branch's
change: check `PRAGMA user_version` and the columns before running a merged build on it (agents never run against it).

## Android tag

The phone pins the `mixtape-*` crates to one tag. This feature changes the public API of `mixtape-yt`
(`YtTrack.plays`, `plays::play_count`), `mixtape-core` (`Track.yt_plays`, `Track.my_plays`), `mixtape-library`
(migration 013/014, `repo::set_yt_plays`, `repo::play_count`, `tracks_by_ids` fills both) and `mixtape-sync` (`save`
stores the count). Follow-up for the phone (mixtape-android spec, not this feature): bump all `mixtape-*` deps to the
release tag; add `plays: None` / `yt_plays: None, my_plays: 0` to its own `YtTrack`/`Track` literals; mirror the
`plays:changed` emit in its `Played` handler; its own row layout (YouTube count on the right of «Популярное» rows,
personal count after the artists).

## Constitution

- I (performance): one `LEFT JOIN` on a primary key inside the existing chunked read; no new query per row; `TrackRow`
  adds two optional spans and cached `Intl` formatters; virtualised lists unchanged; one event per counted play.
  SC-004: the 20k-track synth library (`crates/library/examples/synth_library.rs`) times `tracks_by_ids` before and
  after in the orchestrator's check.
- II (interface): numbers in the existing secondary colour; tooltips; icon distinguishes «mine»; no new column, nothing
  in an empty state; hidden when unknown.
- III (local-first): counts are stored and shown offline; no request only for counts except D1.
- IV (YouTube boundary): the text is parsed only in `mixtape-yt`; the rest sees `Option<u64>`.
- V (simplicity): no dependency; two nullable columns; no new sort or screen; the phone reuses the crates.
- VI (clean-room): not touched.

## Risks

- D1 (spec decision, owner to confirm): library albums are complete, so `fill_album` never reads them again and they
  would never show YouTube counts. The plan allows one background re-read per album per app run when none of its tracks
  has a count (spec FR-007 and edge case updated). Without D1, only albums opened from the catalog and artist top songs
  get counts. If the owner says no, drop T015 and its tests; nothing else depends on it.
- R1: the real row shapes (which column holds the count on artist and album pages) are not in the saved fixtures: the
  album test row has the count in column 2 with an empty column 1, the code comment says column 1. The per-run scan of
  all columns ≥1 covers both; T026 captures real fixtures to confirm (SC-001/002).
- R2: CLDR data differs slightly between Node (vitest) and WebView2 (e.g. NBSP vs space, «тыс.» spelling). Tests
  normalise spaces and assert the forms the spec names; the live check confirms in the app.
- R3: merging with 014: `db.rs` (migration list, floors, tests), `crates/yt/src/home.rs` (014 adds a `YtTrack` literal:
  needs `plays: None`), `Library.svelte`/`paged.svelte.ts` (014's branch predates the blink fix b45daf0; not touched
  here).
- R4: `store_album` on a library album (D1) must keep its library flag, likes, states and track count; T015 tests it.

## Tests

- `crates/yt` `plays.rs`: every spec form — «12 млн прослушиваний» 12 000 000, «1,2 тыс. прослушиваний» 1 200, «12M
  plays» 12 000 000, «1.2B plays» 1 200 000 000, «3 456 прослушиваний» (NBSP and narrow NBSP too) 3 456, «45K plays»
  45 000, «1 play», «1 прослушивание», «2 прослушивания», «1,9 тыс. просмотров», uk «1,2 млн прослуховувань», «45 тис.
  переглядів», «1,234,567 views», «999 views», «1,8 млрд просмотров», attached «12.5Kplays»; `None` for «нет
  просмотров», «No views», «», «2020», «23 трека», «3:37», «12 млн» (no word), «12 lakh views», «1,2 plays»,
  «1.2.3M plays», overflow («99999999999999999999 plays»). Every count string in the saved fixtures
  (`crates/yt/tests/fixtures/*.json`, ~300 strings with прослушиван/просмотр) parses to `Some` (a fixture sweep test).
- `crates/yt` `parse.rs`: album row (count in col 2, empty col 1) → `plays == Some(10_000_000)`, artists empty; album
  row with the count in col 1 → same, artists empty; artist top-song row (title, artists, album, «1,3 млн
  прослушиваний» col) → plays and artists both right; a column «Artist • 12M plays» → 12 000 000; a playlist row
  without a count → `None`; a clip row with «207 млн просмотров» → `Some`.
- `crates/library`: migration 12 → 13 keeps rows and adds both columns (NULL); `SCHEMA_FLOORS` last entry 11;
  `set_yt_plays` `None` keeps a known count; `Some(5)` after `Some(10)` → 5 and a newer `yt_plays_at`; unknown id →
  no-op; `u64::MAX` clamps; `tracks_by_ids`: `yt_plays` round-trips, `my_plays` from `record_play` (2 plays → 2),
  never played → 0, plays merged from the phone (`merge_events`) count, order and twins' `liked` unchanged; `upsert_track`
  of the same id leaves `yt_plays` alone; `play_count` 0 for unknown.
- `crates/core`: `Track` JSON without `ytPlays`/`myPlays` deserialises (`None`, 0); serialised without `ytPlays` when
  `None`.
- `crates/sync` (temp db, temp `CoverStore`, no network: there is no fake `YtMusic`, so the tests call
  `sources::store_tracks_now` and the private `save` with a `Collected` holding a `YtAlbum`, from a test module in
  `sources.rs`): tracks with counts are stored with them; a second write where YouTube sent no count keeps them; a third
  with new counts replaces them; an album write and then a top-songs write of the same id keep the latest; read back
  through `tracks_by_ids`.
- `crates/session`: `PlaysChanged` serialises `{ trackId, myPlays }`; D1: complete album without counts → exactly one
  `store_album` per app run (second open: none), album with a count → none, offline → none, non-`MPRE` id → none, an
  incomplete album (left to `fill_album`) → none. The decision is a pure fn `should_read_plays(page: &AlbumPage,
  reachable: bool, seen: &mut HashSet<AlbumId>) -> bool` in `library.rs`; the tests cover it (no network seam exists).
- `ui` (vitest): `compactCount` — 0, 999, 1 000, 1 234, 45 000, 1 200 000, 1 900 000 000 in en/ru/uk (spaces
  normalised); `fullCount` grouping; `playCounts` store — `max` of list value and event, an event for another id does
  not change this one, a lower event value never lowers the shown number; `TrackRow` (SSR render as the existing test):
  no counts → no separator, no headphones icon, same line-2 markup as today; ytPlays only; myPlays only; both, in the
  order artists · YouTube · mine; `myPlays: 0` and `ytPlays: 0` hidden; no artists + counts → no leading separator;
  `counts={false}` hides both; tooltips carry the full number and the plural form (ru 1/2/5/11/21); the counts sit in
  the same truncating line after the artists (narrow truncation cuts them first).
- After merge (once): workspace clippy/tests, `pnpm --dir ui check` / `test`; mutation check of `plays.rs`,
  `set_yt_plays`, `list_item_track`'s count scan, `compactCount`; `tracks_by_ids` timing on the 20k synth library.
- Live, owner: SC-001 (3 artists, 3 albums), SC-003.
