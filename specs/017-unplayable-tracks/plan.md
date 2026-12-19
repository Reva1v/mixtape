# Plan: Tracks YouTube will not play, and audio from the PC

Spec: [spec.md](spec.md). Phone: `../mixtape-android/specs/028-unplayable-tracks` (builds on this feature's tag).

## Shape of the change

One new error variant at the YouTube boundary says «unplayable for good» with a kind; one new table remembers it per
track; `tracks_by_ids` hands it to every list; the player turns it into skips with one toast; the PC UI dims the rows.
Separately, peer revision 4 adds one request, «give me this track's file», answered by the PC from its media files and
stored by the receiver as a download. Crates: `core`, `yt`, `library`, `player`, `sync`, `session`, `ui/`.

## Decisions (planner; the owner approved the behaviour, these are the how)

- **D1 — permanence is decided in `crates/yt` only, by status first, text second.** Direct (`playabilityStatus`):
  `ERROR` is always permanent (the captured takedown and a missing id both answer `ERROR`, for every client, in every
  `hl`); `UNPLAYABLE`, `LOGIN_REQUIRED`, `AGE_CHECK_REQUIRED`/`AGE_VERIFICATION_REQUIRED` are permanent only with a
  known reason word (table in «Interfaces»), otherwise they stay today's transient `Unavailable` (a client-specific
  refusal another client may not share). yt-dlp: `classify` maps its English messages. Words are en/uk/ru because those
  are the `hl` values the app sends.
- **D2 — a new variant, not a re-read of `Unavailable`'s text.** `YtError::Unplayable(Unplayable)`; `Unavailable(String)`
  keeps meaning «this item, now» (albums, artists, likes, mixes, transient stream refusals). Only the resolvers (direct,
  yt-dlp, chain) produce `Unplayable`. Every `YtError::Unavailable` match in the workspace is audited (T-list); sites that
  consume resolver results treat `Unplayable` as at least as final as `Unavailable`.
- **D3 — PC chain stays conservative.** «Direct never decides» is kept: a direct `Unplayable` still goes to yt-dlp;
  `pick_error` lets direct's `Unplayable` win over yt-dlp's `Tool`/`Parse`/no-data (as it does for `Unavailable`), but a
  yt-dlp `RateLimited`/`Network`/`Auth` wins (no mark). yt-dlp's own `Unplayable` is final: no anonymous retry (the
  takedown is the same for everyone; region/age/members/Premium get no better without cookies).
- **D4 — the mark lives in a new table, migration 015** (`track_unplayable`, see «Migration number»). No existing table
  fits: `tracks.state = 'broken'` means a lost file and drives library membership; `settings` JSON would not join into
  `tracks_by_ids`. The table is per device and never synced (spec edge case).
- **D5 — expiry 7 days** (`UNPLAYABLE_TTL`), checked on read, so no timer; stale rows are deleted by the next `mark`.
  Cleared by: the track's `Started` from a stream, `put_media_file` (download, cache fill, file from the PC).
- **D6 — the player owns the skip and the toast; providers report.** `Opened` carries a structured `OpenError` instead
  of `String`; the player marks on an unplayable open failure. Providers that resolve ahead (prefetch) call a host hook
  that ends in `Player::note_unplayable`, so the queue greys before the track is reached. One code path for PC and phone.
- **D7 — explicit vs advancing.** The item a user command lands on directly (`play_tracks` start index, `start_mix*`
  seed, `jump`, `restore_snapshot` current) is tried even if marked (that is the re-check). Everything reached by moving
  (`next`, `prev`, end of track, failure skip, autoplay, gapless successor, `start_current`'s skip loop) passes over
  marked tracks with no request. One pass over the queue at most; nothing playable → stop + one toast.
- **D8 — the file request is its own connection, like `Watch`.** First frame `Fetch` instead of `Cursors`; `serve_rev`
  returns `Served::Fetch` and the PC host streams the file under its own timeout (5 min, not `SERVE_TIMEOUT` 60 s: a
  Tailscale relay can be slow) and a semaphore of 2. Chunks are base64 in the existing encrypted JSON frames (1 MiB raw
  per chunk, ~1.4 MiB frame < `MAX_FRAME`); SHA-256 at the end. No new dependency (`sha2`, `base64` are in `sync`).
- **D9 — the client never names a path.** The PC looks the id up in `media_files`, then checks the relative path
  (no root, no `..`, first component `library` or `cache`), canonicalises it under the canonical data root's
  `library/`/`cache/`, requires a regular file ≤ 512 MiB and a track state `downloaded`/`cached`. Pairing auth is the
  existing handshake: an unpaired device is refused before the first encrypted frame.

## Interfaces

### `crates/core` (`mixtape-core`, `model.rs`)

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")] #[ts(export)]
pub enum UnplayableKind { Copyright, Removed, Private, Region, Age, MembersOnly, Premium }
impl UnplayableKind {
    pub fn as_str(self) -> &'static str;          // "copyright", "removed", … "members_only", "premium" (DB)
    pub fn parse(s: &str) -> Option<Self>;
    pub fn label(self) -> &'static str;           // tr(en, uk, ru): «Removed by the copyright holder» / «Видалено
                                                  // правовласником» / «Удалено правообладателем», «Video removed», …
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")] #[ts(export)]
pub struct Unplayable { pub kind: UnplayableKind, /// YouTube's / yt-dlp's own text, ≤ 300 chars
                        pub reason: String }
// Track, after `my_plays`:
#[ts(optional)] #[serde(default, skip_serializing_if = "Option::is_none")]
pub unplayable: Option<Unplayable>,
```

Every `Track { .. }` literal gets `unplayable: None` (mechanical, all crates and `ui/` bindings: `Track.ts` gains
`unplayable?: Unplayable`).

### `crates/yt` (`mixtape-yt`)

- `lib.rs`: `YtError::Unplayable(Unplayable)`, `#[error("{}", .0.kind.label())]`; `From<YtError> for AppError` → kind
  `YouTube`; `pub fn unplayable(&self) -> Option<&Unplayable>`; `clone_err` covers it.
- `playability.rs` (new, pure): `pub fn classify_status(status: &str, reason: &str) -> Verdict` where
  `enum Verdict { Unplayable(UnplayableKind), BotCheck, Transient }`. Table (case-insensitive substring, en / ru / uk):

  | status | words → kind |
  | --- | --- |
  | `ERROR` | copyright words → `Copyright`; else `Removed` (always permanent) |
  | `UNPLAYABLE` | copyright → `Copyright`; country (`country` / `стран` / `країн`) → `Region`; members (`members` / `спонсор` / `спонсор`) → `MembersOnly`; `premium` → `Premium`; removed (`removed` / `удал` / `видал`) → `Removed`; else `Transient` |
  | `LOGIN_REQUIRED` | bot (`not a bot` / `confirm you` / `не робот` / `не бот`) → `BotCheck`; private (`private` / `приватн`) → `Private`; age (`age` as a word / `возраст` / `вік`) → `Age`; else `Transient` |
  | `AGE_CHECK_REQUIRED`, `AGE_VERIFICATION_REQUIRED` | → `Age` |
  | anything else | `Transient` |

  copyright words: `copyright` / `авторск` / `авторськ` / `правообладател` / `правовласник`. The table is a `const`
  slice so one probe run can extend it.
- `direct.rs` `parse_player_with`: uses `classify_status`; `Unplayable` → `YtError::Unplayable { kind, reason }`
  (reason = YouTube's text, trimmed to 300 chars), `BotCheck` → `RateLimited`, `Transient` → today's result.
  `telling`: `Unplayable` = 4 (above everything). The client loop stops at the first `ERROR` (same for every client;
  saves up to 3 requests).
- `resolver.rs` `classify`: copyright → `Unplayable(Copyright)`; country/geo → `Region`; private → `Private`;
  members → `MembersOnly`; premium → `Premium`; removed/terminated/`was removed` → `Removed`; new, before the `sign in`
  rule: `confirm your age` / `age-restricted` / `inappropriate for some users` → `Age`; generic `video unavailable` /
  `this video is unavailable` / `no longer available` → `Removed`; `is not available on this app`, bare `is not
  available`, `requested format is not available`, premieres → stay transient `Unavailable` as today. `reason` = the
  message after `Video unavailable. ` (yt-dlp's English text). `retry_anonymously` is false for `Unplayable`.
- `chain.rs` `pick_error`: `(Some(Unplayable), Tool|Parse|no_data)` → direct's; yt-dlp's `Unplayable` stays;
  `Auth`/`RateLimited`/`Network` from yt-dlp win.
- `examples/playability_probe.rs` (new): prints `status`/`reason` per client and `hl` for ids given on the command
  line; used once to capture fixtures `tests/fixtures/playability_*.json` (takedown `baAsUR851Eg` ru/en, missing id,
  and whatever private/region/age ids the implementer finds; noise keys stripped as in 016).

### `crates/library` (`mixtape-library`)

- `migrations/015_track_unplayable.sql`:
  ```sql
  CREATE TABLE track_unplayable (
      track_id   TEXT PRIMARY KEY REFERENCES tracks(id) ON DELETE CASCADE,
      kind       TEXT NOT NULL,      -- UnplayableKind::as_str
      reason     TEXT NOT NULL,
      checked_at INTEGER NOT NULL    -- Unix ms
  );
  ```
  CREATE only; `SCHEMA_FLOORS` entry = the previous floor (older builds keep opening the library).
- `unplayable.rs` (new): `pub const UNPLAYABLE_TTL_MS: i64 = 7 * 24 * 60 * 60 * 1000;`
  `mark(t, id, &Unplayable, now_ms) -> Result<bool>` (false and nothing written when the track has a media file or no
  track row; upsert; deletes rows older than the TTL); `clear(t, id) -> Result<bool>`; `get(c, id, now_ms) ->
  Result<Option<Unplayable>>` (fresh only, `None` with a media file, unknown kind string → `None`);
  `fresh_among(c, ids, now_ms) -> Result<HashSet<TrackId>>` (chunks of 500).
- `repo.rs`: `tracks_by_ids` LEFT JOINs `track_unplayable` and fills `Track.unplayable` when fresh and
  `t.state IN ('remote','broken')`; `put_media_file` deletes the track's mark in the same transaction.

### `crates/player` (`mixtape-player`)

- `prefetch.rs`: `pub struct OpenError { pub message: String, pub unplayable: Option<Unplayable> }`,
  `From<String>`, `From<&str>`; `Opened = Box<dyn FnOnce(Result<Source, OpenError>) + Send>`.
- `player.rs`:
  - `PlayerEvent::Unplayable { track_id: TrackId, unplayable: Option<Unplayable> }` — a mark set (`Some`) or cleared
    (`None`), for live list patches.
  - `PlayerEvent::Skipped { count: u32, message: String }` — one per skip run; `message` from `trf!`: count 1 «Skipped
    «{title}»: {label}» / «Пропущено «{title}»: {label}» / «Пропущен «{title}»: {label}»; more «Skipped {n} unavailable
    tracks» / «Пропущено недоступних треків: {n}» / «Пропущено недоступных треков: {n}»; nothing playable «Nothing in the
    queue can be played» / «У черзі немає доступних треків» / «В очереди нет доступных треков».
  - `pub fn note_unplayable(&self, id: &TrackId, u: Unplayable)` — `library::unplayable::mark`; when written, emits
    `Unplayable`; if `id` is the lined-up successor, drops it and recomputes (`refresh_next`).
  - Open failure with `unplayable: Some` (current track): mark, add to the skip run, advance (not counted in
    `skips`/`MAX_SKIPS`, no `PlayerEvent::Error`). Without it: today's path.
  - Advancing selection (D7) passes over ids in `fresh_among` with no media file; the run's first title/label and count
    are kept in `Inner.skip_run`, flushed as one `Skipped` on the next `Started`, on queue end, on stop or on a new user
    command. One pass at most (counted against queue length, also with repeat-all/one).
  - `EngineEvent::Started` of a streamed track whose mark exists → `clear` + `Unplayable { None }`.
  - Prefetch window (`window`/`upcoming_remote`) leaves marked tracks out (no resolve for them).

### `crates/sync` (`mixtape-sync`)

- `downloader.rs`: a resolve error with `unplayable()` → `unplayable::mark` and the job fails with the kind's label;
  no retry. Hosts' `Hooks` gain `fn unplayable(&self, id: &TrackId, u: &Unplayable)` (default no-op) so the PC/phone
  can emit the live event.
- `peer/wire.rs`: `REV = 4`. New `Msg` variants (rev 4):
  `Fetch { track: TrackId }` (client → server, first frame);
  `FileHead { container: String, size: u64, lufs: Option<f32>, true_peak: Option<f32>, source_id: Option<String> }`;
  `FileChunk { data: String }` (base64url, ≤ `FETCH_CHUNK` = 1 MiB raw);
  `FileEnd { sha256: String }` (hex);
  `NoFile { why: NoFile }` with `enum NoFile { NotHere, Busy }`.
- `peer/fetch.rs` (new):
  - `pub fn servable_file(c: &Connection, root: &Path, id: &TrackId) -> Result<Option<ServedFile>>` (D9; pure apart
    from the file system; logs the reason for `None`).
  - `pub async fn send_file<S: Stream>(s: &mut Session<S>, file: Option<ServedFile>) -> Result<u64, PeerError>`.
  - `pub async fn fetch_into_library<S: Stream>(stream: S, db: &Db, root: &Path, id: &TrackId) -> Result<Fetched,
    FetchFailure>` — client: handshake (rev < 4 → `Outdated`), `Fetch`, reads head/chunks into
    `library/<id>.<ext>.part` (the downloader's `library_name`, made `pub(crate)`), checks size and SHA-256, renames,
    `put_media_file` (location `Library`, state `downloaded`, the head's loudness via `set_loudness`, `source_id`),
    deletes the part file on any error. `FetchFailure { NotHere, Busy, Outdated, Peer(PeerError), Io }`.
  - `MAX_FETCH_BYTES = 512 MiB`, `FETCH_CHUNK = 1 MiB`.
- `peer/exchange.rs` `serve_rev`: `Msg::Fetch { track } if s.rev() >= 4` → `Served::Fetch(Box<FetchRequest<S>>)`
  (`session`, `track`); a `Fetch` below rev 4 → protocol error.

### `crates/session` (PC only)

- `streaming.rs` `AppStreams`: `open` passes `OpenError { message, unplayable: e.unplayable().cloned() }`; prefetch
  errors with `unplayable()` call the new `on_unplayable` hook (wired to `Player::note_unplayable`).
- `events.rs`: `PlayerEvent::Skipped` → info toast; `PlayerEvent::Unplayable` → `track:unplayable` event
  `{ trackId, unplayable? }` (`TS` export, camelCase); downloader hook → same event.
- `commands/peer.rs`: `Served::Fetch` → spawn with `FETCH_TIMEOUT` (5 min) behind a `Semaphore(2)` (`try_acquire`
  fails → `NoFile { Busy }`); `servable_file` against the data root; info log «served <id> (<bytes>) to <peer name>».

### `ui/` (PC)

- Bindings `Unplayable.ts`, `UnplayableKind.ts`, `Track.ts` (`unplayable?: Unplayable`), `UnplayableChanged.ts`.
- `lib/stores/unplayable.svelte.ts`: `SvelteMap<TrackId, Unplayable | null>` from `track:unplayable`;
  `unplayableOf(track)` = live value if present, else `track.unplayable`.
- `TrackRow.svelte`, `QueuePanel.svelte` rows: dimmed (`opacity-50` on cover and text, the row still clickable), line 2
  shows the kind label instead of `TrackCounts`, `title` = `reason`. `FullscreenPlayer.svelte`, `MiniPlayer.svelte`:
  the label under the title while the current track is marked. `DownloadButton` disabled with the label as tooltip.
- i18n `{en,uk,ru}/ui.ts` `unplayable.{copyright, removed, private, region, age, membersOnly, premium}`.
- `ipc/mock.ts`: two marked tracks (copyright, region) in the library and one in the queue, for `show-whats-new`.

## Rules

- Marked + media file = playable, never dimmed, never skipped.
- Only the resolvers produce `Unplayable`; only the player, the downloader and the providers' hook write marks.
- A user's direct pick is always tried; a pick that fails again renews the mark and gives one toast.
- Fetch serves only by track id from `library/`/`cache/` to the paired device; it writes only under the receiver's
  `library/`.

## Migration number

`015_track_unplayable.sql`, assuming `014-live-streams` (`014_live_tracks.sql`) merges first. Positions count, not
names: if this feature merges first it takes position 14 (`014_track_unplayable.sql`) and the live branch renumbers to
015, extending the other's `db.rs` tests — the same rule as 015-play-counts. Never renumber after a release ships it.

## Android tag

Public API changes for the phone: `YtError::Unplayable`, `mixtape_core::{Unplayable, UnplayableKind}`,
`Track.unplayable`, `library::unplayable`, `OpenError`/`Opened`, `PlayerEvent::{Unplayable, Skipped}`,
`Player::note_unplayable`, downloader `Hooks::unplayable`, `peer::fetch::fetch_into_library`, peer `REV = 4`. After
merge and the workspace gates: tag `v0.12.0` with the PC release (or `v0.11.0-android.21` if the PC release waits);
`028` pins it.

## Constitution

- I: one PK LEFT JOIN in `tracks_by_ids`; marked tracks cost no request; skipping is in-memory over a set read once
  per pass. Fetch runs off the player and the UI.
- II: dimmed rows with a reason and a tooltip; one toast per run; no new screen.
- III: marks are local; downloaded audio always plays; the PC file makes the phone local-first again.
- IV: every YouTube word and status lives in `crates/yt/src/playability.rs` / `resolver.rs`.
- V: one table, one variant, one message family; no dependency.

## Risks

- R1: ru/uk reason words for private/region/age are not captured yet (only the takedown and the missing id are). T003
  captures them; until then those cases are `Transient` (safe: no mark).
- R2: a client-specific `ERROR` would mark a playable track for 7 days on the phone; the user's tap re-checks it and the
  PC rescue covers downloaded ones. The 2026-12-19 capture shows `ERROR` identical across clients.
- R3: `Opened` signature change breaks the phone build until 028 (planned; the tag bump is that feature's first task).
- R4: merge with 014: `db.rs` migrations, `Track` literals 014 adds (`unplayable: None`).

## Tests

- `yt`: `classify_status` every table row in en/ru/uk incl. the captured texts (`ERROR` + takedown ru/en → `Copyright`,
  missing id → `Removed`), every transient case of the spec's edge cases; `parse_player` on the fixtures;
  `telling` order; the client loop stops on `ERROR` (fake answers); `classify` on yt-dlp's real line for
  `baAsUR851Eg`, age line (→ `Age`, not `Auth`), «not available on this app» (transient), every existing case still
  passing; `pick_error` table incl. `Unplayable` vs `RateLimited`/`Auth`/`Tool`; no anonymous retry after `Unplayable`
  (fake runner counts runs).
- `library`: migration 14 → 15 keeps rows; `mark` with a media file / without a track row → false; upsert refreshes
  time; `get` fresh at TTL−1 ms, `None` at TTL+1 ms; stale rows pruned; `fresh_among` > 500 ids; `put_media_file` clears;
  `tracks_by_ids` fills `unplayable` for `remote`/`broken`, not for `downloaded`/`cached`; cascade on track delete.
- `core`: `Track` JSON without `unplayable` deserialises; `UnplayableKind` `as_str`/`parse` round-trip; labels in 3
  languages non-empty and distinct.
- `player` (fake provider, temp db, no sound): spec US1 scenarios 1–6; five marked in a row → one `Skipped { count: 5 }`;
  all marked + repeat-all → one pass, stop, one toast; repeat-one marked; marked successor never handed to the engine;
  `prev` over marked; `jump` to a marked track tries it; `Started` clears and emits `Unplayable { None }`; unplayable
  failures don't touch `MAX_SKIPS`, transient ones still stop after 3; prefetch window excludes marked;
  `note_unplayable` on the successor re-lines the next one.
- `sync`: `servable_file` — `library/x.webm` ok; `cache/` ok; absolute path, `..`, `other/`, symlink out of the root
  (unix-only test, skipped on Windows), directory, missing file, `broken`/`remote` state, > limit → `None`;
  `fetch_into_library` over `tokio::io::duplex` against `serve` — identical bytes, media row, loudness, mark cleared;
  `NoFile` → nothing written; a corrupted chunk / wrong sha / short file / dropped stream → no file, no row; rev 3 server
  → `Outdated`; unpaired device refused before `Fetch` is read; non-safe id refused; empty file; exactly 1 MiB and
  1 MiB + 1; downloader marks on `Unplayable` and does not retry.
- `session`: `track:unplayable` payload shape; `Served::Fetch` busy path with the semaphore exhausted.
- `ui` (vitest): `TrackRow` dimmed + label + tooltip, no counts when marked; live store wins over the list value; `null`
  clears; queue row; download button disabled.
- After merge (once): workspace clippy/tests, `pnpm --dir ui check`/`test`; mutation check of `playability.rs`,
  `classify`, `unplayable.rs`, the player's skip selection, `servable_file`.
- Live, owner: SC-001 on the PC; SC-004 with the phone (028).
