# Plan: Live broadcasts (24/7 streams)

Spec: [spec.md](spec.md). House style (012, 013): research, data model and contracts are folded into this file
(«Decisions», «Interfaces»); no separate research.md / data-model.md / contracts/.

## Technical context

Rust workspace (stable), Tauri 2, Svelte 5 + TS. Audio: symphonia 0.6.1 (`aac` feature already on: AAC decoder **and**
the ADTS format reader `AdtsReader`, registered by `register_enabled_formats`; it works on a non-seekable source and
reports no duration without `byte_len`), cpal. HTTP: reqwest 0.13 (sync crate). Tests: `cargo test -p`, vitest; no
network, no sound. No new dependency.

## Decisions (research)

- **D1 Where the 206 comes from**: the PC chain tries direct InnerTube clients first; for a live video they return
  `adaptiveFormats` URLs without `clen`; `exact_len`'s `Range: bytes=0-0` gets `206` with `Content-Range: bytes 0-0/*`
  and a 1-byte body → `Http(206)`. A yt-dlp answer for a live video carries `m3u8` formats; its playlist text reached
  symphonia → «no suitable format reader». Fix at the boundary (IV): the resolvers recognise live and answer
  `Container::Hls`; nothing downstream ever range-fetches a live URL.
- **D2 Protocol**: HLS (`hlsManifestUrl` / yt-dlp `m3u8_native`), not live DASH (`sq=` fragment fetching needs
  per-client tricks yt-dlp itself gates behind `--live-from-start`). Audio-only renditions (itag 234 ≈128k AAC, 233
  ≈48k) first; muxed variants 91–96 (TS, H.264 + AAC) as the fallback, video packets dropped.
- **D3 Container/decoder**: segments are MPEG-TS; a tiny pure demuxer (PAT → PMT → first stream_type 0x0F AAC PID →
  PES payloads) yields ADTS frames; the ADTS bytes go into an in-memory `LiveBuffer`; symphonia's `AdtsReader` decodes
  them (hint `aac`). Rejected: a TS FormatReader for symphonia (more code, same result); ffmpeg (new dependency, V);
  a disk sparse file (needs a length; a 24/7 stream has none).
- **D4 Engine integration**: a new `SourceOpener::Live(Arc<LiveBuffer>)`. Reads never block (`WouldBlock` when empty,
  like `Sparse`); `ready()` asks for `LIVE_READ_AHEAD` unread bytes (≥ one max ADTS frame) so symphonia never stops
  mid-frame; segments are appended whole, so the buffer only holds whole frames. A live decoder never parks and
  reseeks: if it ever runs dry mid-read it reopens at the newest segment start (a jump forward is right for live).
- **D5 Pause**: stop + rejoin (Clarifications Q1). Player: `engine.stop()`, `deferred = (id, 0)`; the fill notices no
  reader for `LIVE_IDLE_STOP` and ends; Play → `load_track` → `open` → a new reader at the live edge (a running fill is
  reused).
- **D6 Live mark**: a library table, not a `Track` field (adding a field to `mixtape_core::Track` touches 89 struct
  literals across every crate and would serialise agents); badges come through `PlaybackState.live`,
  `QueueEntry.live` and `ShelfItem::Track.live`.
- **D7 Successor**: live is never lined up ahead (the PC provider answers `Err(LIVE_NOT_AHEAD)` when asked to open
  a live id that is not current; the player also drops a live source in `request_next`). The finished track ends, the stalled path
  starts the live item: a short gap, no crossfade.

## Interfaces

### `crates/yt` (resolver boundary)

- `resolver.rs`: `Container::Hls` (`as_str() == "hls"`): `url` is an HLS playlist (master or media); `duration_ms = 0`,
  `size = None`, `itag` = the chosen format's itag, 0 for a master. `pub fn is_live(&self) -> bool` on
  `ResolvedStream` (`container == Hls`).
- `resolver.rs::parse_info`: `is_live == true || live_status == "is_live"` → `pick_live_format(&v["formats"])`
  (audio-only `protocol` starting with `m3u8` and `vcodec == "none"` with the highest `abr`, ties → itag 234; else
  the `m3u8*` format with the lowest `tbr`) → `Container::Hls`; none → `Unavailable(«No playable stream for this
  broadcast»)`. `live_status` `is_upcoming` / `post_live` keep today's `classify` errors.
- **yt-dlp run (T002/T013)**: the batch run's `-f 251/140/…` selector names no live format (live audio is `ext mp4`,
  `m3u8_native`, `vcodec none`, `abr` null), so yt-dlp answered `Requested format is not available` and printed `null`.
  The run now also passes `--ignore-no-formats-error`: a live video then prints its full `-J` object with `formats`
  and no selected format, and `parse_info` takes the live branch. The same flag lets a VOD without a matching format and
  an upcoming broadcast through as objects with `formats` and no selection; `parse_info` answers those with the same
  error `classify` gave from the old `ERROR:` line («No suitable audio track», «hasn't started yet»).
- `direct.rs::parse_player_with`: `videoDetails.isLive == true`, or `isLiveContent == true` with
  `streamingData.hlsManifestUrl` and no adaptive format having `contentLength` → `Container::Hls` with the master
  URL; live without `hlsManifestUrl` → `no_direct_url()` (the chain passes it to yt-dlp, as for any direct failure).
- `home.rs`: `HomeItem::Live(YtTrack)` for a track card whose renderer contains `liveBadgeRenderer` or a badge with
  `style == "BADGE_STYLE_TYPE_LIVE_NOW"` / `icon.iconType == "LIVE"` (confirmed on the captured fixture, T002).
- Fixtures (`crates/yt/tests/fixtures/`): `player_live.json` (direct answer of a live video, trimmed),
  `ytdlp_live.json` (one `-J` object of a live video), `browse_home_live.json` (a shelf with a live card). Captured by
  `#[ignore] live_capture_live_fixtures` (needs network; run once by the implementer, URLs/tokens scrubbed).

### `crates/library`

- `migrations/013_live_tracks.sql`: `CREATE TABLE live_tracks (track_id TEXT PRIMARY KEY, seen_at INTEGER NOT NULL)`.
- `live.rs` (new, `pub mod live`): `set_live(conn, id, live: bool, now_ms)` (insert-or-replace / delete),
  `is_live(conn, id) -> bool`, `live_among(conn, ids: &[TrackId]) -> HashSet<TrackId>`.

### `crates/audio`

- `live.rs` (new): `pub struct LiveBuffer` (`Mutex` state + `Condvar`-free; readers poll through the engine):
  `new() -> Arc<Self>`; `push_segment(&self, adts: &[u8])` (appends whole frames, records the segment's start
  offset, trims to the newest `LIVE_START_SEGMENTS` segments plus what any live reader has not read, hard cap
  `LIVE_MAX_BUFFER` = 4 MiB dropping the oldest); `finish()` (ended: readers get EOF after draining);
  `fail(reason: String)`; `reader(self: &Arc<Self>) -> LiveReader` (starts at the start of the
  `LIVE_START_SEGMENTS`-th newest segment); `readers() -> usize`; `idle_for() -> Option<Duration>` (time since the last
  reader was dropped, `None` while one exists); `can_open() -> bool` (≥ `LIVE_START_SEGMENTS` segments, or ended
  with any bytes); `state() -> LiveState { Open, Ended, Failed(String) }`.
- `LiveReader`: `Read` (non-blocking: `WouldBlock` when nothing unread and open; `Ok(0)` when ended and drained;
  `io::Error::other(LiveFailed(reason))` when failed) + `MediaSource` (`is_seekable() == false`, `byte_len() == None`);
  `unread() -> u64`; `jump_to_newest()`.
- Constants: `LIVE_START_SEGMENTS = 3`, `LIVE_READ_AHEAD = 16 KiB`, `LIVE_MAX_BUFFER = 4 MiB`.
- `lib.rs`: `SourceOpener::Live(Arc<LiveBuffer>)` (`open` → a reader; `ready` → `can_open`; `Debug`);
  `Source::live(id, buffer, gain_db)` (`hint_ext = "aac"`, `crossfade = false`); `Source::is_live()`;
  `Error::Live(String)` with `Display` = the reason alone (the toast shows «Ошибка воспроизведения: <reason>»).
- `decoder.rs`: `try_open` skips `mp4_edit` for `Live`; `ready()` for `Live` = `unread() ≥ LIVE_READ_AHEAD` or not
  `Open`; a `Buffering` mid-read on `Live` reopens at the newest segment instead of `wait_at`; `seek` on `Live` is a
  no-op `Ok`; `pending()` maps `LiveFailed` to `Error::Live(reason)`.
- Engine: no change beyond what `SourceOpener::ready()` and `crossfade = false` already give (a live head has no
  duration, so no `NeedNext` lead and no automatic fade).

### `crates/sync`

- `hls.rs` (new, pure): `parse_playlist(text, base: &Url) -> Result<Playlist, HlsError>` with
  `Playlist::Master(Vec<Variant { url, bandwidth, itag: Option<u32>, audio_only: bool }>)` (audio renditions from
  `#EXT-X-MEDIA TYPE=AUDIO,URI=…`, variants from `#EXT-X-STREAM-INF`) and
  `Playlist::Media(MediaPlaylist { target_ms, media_seq, segments: Vec<Segment { seq, dur_ms, url }>, ended })`; relative
  URIs resolved against `base`; itag parsed from `/itag/<n>/` in the URL. `pick_variant(&[Variant]) -> Option<&Variant>`
  (audio-only by itag rank 234 > 233 > others, else the lowest bandwidth). `plan_fetch(last: Option<u64>, &MediaPlaylist)
  -> Fetch { Segments(Vec<Segment>) /* after `last`, or the newest LIVE_START_SEGMENTS when `last` is None */,
  Behind(Vec<Segment>) /* `last + 1` left the window: the newest LIVE_START_SEGMENTS */, Nothing }`;
  `reload_delay(target_ms, got_new: bool) -> Duration` (target, or target/2 after an empty reload, min 1 s).
- `ts.rs` (new, pure): `to_adts(segment: &[u8]) -> Result<Vec<u8>, FormatError>`: sniff — `0x47` every 188 bytes →
  demux (PAT, PMT, first PID with stream_type 0x0F; PES reassembly across packets, adaptation fields, continuity);
  bytes starting with an ID3v2 tag (`ID3`; skip 10 + synchsafe size, +10 with a footer) then an ADTS sync word (`0xFFF`), or with a bare ADTS sync word → the ADTS passed through (this is what the audio-only renditions 233/234 really send, T002); else `FormatError::Unsupported`. Output = whole
  ADTS frames only (a trailing partial frame is dropped and logged). `FormatError` has two variants: `Unsupported`
  (neither TS nor ADTS) and `NoAudio` (TS without an AAC stream, e.g. the video rendition); the fill treats both as
  «format isn't supported».
- Implemented (agent A): `LiveBuffer::starved()` (open, a reader exists, every reader has < `LIVE_READ_AHEAD` unread)
  is the fill's «the buffer ran dry» test; the rejoin after an outage takes the newest 3 segments **newer than the last
  one already pushed** (never replays what was heard). `LiveBuffer::had_reader()`: the fill's idle clock runs only
  after a first reader existed (the player may open late). `mixtape_audio::decode_live_to_end` (`no-device` feature,
  `#[doc(hidden)]`) decodes a buffer headless for the sync tests. The fill talks to the network through a private
  `Http` trait (reqwest in production, a scripted broadcast in tests, so `start_paused` time is deterministic).
- `live.rs` (new): `LiveFill::start(client, url: String, buffer: Arc<LiveBuffer>, on_expired: impl Fn() + Send + Sync
  + 'static) -> LiveFill` on the current runtime; `retarget(url)`; `cancel()`; `async ended() -> LiveEnd { Ended,
  Failed(String), Cancelled, Idle }`; `done()`. Loop: get the playlist (a master → `pick_variant` → its media
  playlist, kept for reloads), `plan_fetch`, fetch each segment (`RETRIES` = 3 with 500 ms × n backoff, then skip),
  `to_adts`, `push_segment`; sleep `reload_delay`. Rules: `#EXT-X-ENDLIST` → push the rest, `finish()`, `Ended`;
  playlist 403/404/410 or `expire` within 10 min → `on_expired()` and wait for `retarget` (≤ `LIVE_OFFLINE_GIVE_UP`);
  media sequence unchanged for `LIVE_STALL` = 6 × target → `on_expired()` once, then as offline; after an outage that let the
  buffer run dry, the next fetch rejoins at the newest `LIVE_START_SEGMENTS` (as on a first join) instead of
  continuing from the old sequence, so playback resumes at the live edge (US3.2); no new segment for
  `LIVE_OFFLINE_GIVE_UP` = 60 s → `fail(«The broadcast is unreachable: no network»)`, `Failed`; `FormatError` →
  `fail(«This broadcast's format isn't supported»)`; `buffer.idle_for() ≥ LIVE_IDLE_STOP` = 10 s → `Idle`.
  Messages through `tr!` (en/uk/ru).
- `downloader.rs::download`: a resolved `Container::Hls` → `live::set_live(id, true)`, `jobs::mark_failed(«Live
  broadcasts can't be downloaded»)`, `Outcome::OtherError` (no `.part` claimed); a file answer → `set_live(id,
  false)`.

### `crates/player`

- `state.rs`: `PlaybackState.live: bool` and `QueueEntry.live: bool`, both `#[serde(default, skip_serializing_if =
  "std::ops::Not::not")]`, `#[ts(optional)]`.
- `player.rs`:
  - `load_track`: `state.live = live::is_live(db, id)` (the hint; a track with audio on disk is never live), and
    `duration_ms = 0` when live.
  - `open_stream` callback: `state.live = src.is_live()`; when live: `duration_ms = 0`, and an armed «until end of
    track» is cancelled with `PlayerEvent::Error(«The sleep timer "until end of track" was cancelled: a live broadcast
    has no end»)`; emit state.
  - `request_next` callback: a live source is dropped (not handed to the engine; `next_request` cleared).
  - `seek`: nothing while `state.live`.
  - `pause`: while live → `engine.stop()`, `deferred = Some((id, 0))`, position 0, status `Paused`.
  - `Inner.live_id: Option<TrackId>`: the id whose source opened live (cleared when another track loads);
    `count_play` / `record_end` do nothing for it; the listening log is unchanged (audible time).
  - `save_snapshot`: position 0 while live.
  - `set_sleep(EndOfTrack)` while live → `Err(invalid(«A live broadcast has no end»))`.
  - `autoplay_facts`: `last_live` = the last queue item is marked live; `autoplay::Facts.last_live` → `due` false.
  - `queue_view`: `QueueEntry.live` from `live::live_among(ids)`.
- `prefetch.rs`: doc of `StreamProvider::open`: a provider may refuse to open a live id that is not the current track
  (the player already ignores errors of a successor open; no shared constant needed).

### `crates/session` (PC shell)

- `streaming.rs`: `Active` becomes an enum `File { … }` / `Live { buffer, fill }`. `begin`: after resolving,
  `Container::Hls` → if `id` is not the current track → `Err(LIVE_NOT_AHEAD)` (a `const` reason string in
  `streaming.rs`) without a fill; else
  `LiveBuffer::new()`, `LiveFill::start(.., on_expired = refresh_url)`, `live::set_live(id, true)`; a file answer →
  `set_live(id, false)` and today's path. `open` → `Source::live(id, buffer, gain)` once `can_open` (the engine waits
  for that itself). `finish` for `Live`: on any end the slot is removed (the next open starts a fresh fill); `Ended` →
  emit `live:ended` (payload: track id). `refresh_url` for `Live`: re-resolve; Hls → `retarget` (no itag check);
  file → `buffer.finish()`; error → retried by the fill until its give-up. A reused live slot (fill running) → a new
  reader starts at the live edge. Live ids are never prefetched beyond URL resolution.
- `commands/mix.rs::track_download`: `live::is_live` → `Err(«Live broadcasts can't be downloaded»)`.
- `commands/home.rs`: `ShelfItem::Track { track, live: bool }` (`#[serde(skip_serializing_if = "Not::not")]`,
  `#[ts(optional)]`); `HomeItem::Live(t)` → stored like a track, `set_live(true)`, `live: true`; other track cards →
  `live` from `live_among`.
- `lastfm.rs`: `TrackChanged` of a marked-live track → `track_changed(id, None, now)` (no now-playing); `State` with
  `live` → the same once (drops the play: no scrobble).
- `media.rs`: while `live` → `set_timeline(0, 0)` once (clears a previous timeline), no further timeline updates.
- `discord.rs`: nothing to change (duration 0 → no end); a test pins it.
- `commands/carry.rs`: no refusal (both devices play live); a carried live item goes at position 0 (the player's
  snapshot already saves 0 while live) and the receiver joins the live edge.
- `events.rs` / UI: `live:ended` → neutral toast.

### `ui`

- `stores/player.svelte.ts`: mirror `live` (`st.live = s.live ?? false`); `scrubTo`/`seek` no-ops while live;
  `livePosition` unchanged (duration 0 already means no clamp).
- `ui/LiveBadge.svelte` (new): red dot + `t.player.live` + listened time (`formatTime(livePosition)`), `role="status"`.
- `ui/Timeline.svelte`, `ui/MiniPlayer.svelte`: `LiveBadge` instead of the slider / progress when `player.state.live`.
- `stores/hotkeys.ts`: seek keys (digits, arrows) ignored while live.
- `ui/SleepTimer.svelte` / `sleepActions.ts`: «until end of track» disabled while live, hint `t.sleep.liveNoEnd`.
- `ui/trackMenu.ts`: `trackMenu(track, { live })` hides «Download» when `live`; callers pass it from
  `ShelfItem.live`, `QueueEntry.live`, `player.state.live` (now playing).
- `screens/Home.svelte` card and `ui/QueuePanel.svelte` row: small LIVE pill instead of the duration when live.
- `player.svelte.ts` `init`: `live:ended` → `toasts.push(t.playerToasts.liveEnded)`.
- i18n `{en,ru,uk}`: `player.live` «LIVE» / «ЭФИР» / «НАЖИВО»; `playerToasts.liveEnded` «The broadcast has ended» /
  «Эфир завершён» / «Ефір завершено»; `sleep.liveNoEnd` «A live broadcast has no end» / «У эфира нет конца» / «Ефір
  не має кінця». (Error texts come from Rust `tr!`.)
- ts-rs bindings `PlaybackState.ts`, `QueueEntry.ts`, `ShelfItem.ts` regenerated; `ipc/mock.ts`: a live Home card
  («SYNE Radio – 24/7») and a live playing state.

## Rules

- Live ⇔ the resolver answered `Container::Hls` for this open. The library mark is only a hint for the UI before a
  source opens; every resolve corrects it. A track with audio on disk plays its file (never live).
- A live item: duration 0, position = listened time of this join (resets on every join), no seek, no cache, no
  analysis, no loudness measurement (YouTube's loudness used if the `player` call has one, else 0 dB).
- Join: `can_open` (3 segments) → engine starts; buffer empty → `Buffering`; give-up → `Error::Live` → the player's
  error path (toast, skip or `queue_ran_out(false)`).
- Ended: `finish()` → the decoder drains → `Ended { completed: true }` → the player's normal end (next item or
  `Idle`), plus the `live:ended` toast.
- Never more than one live fill per id; a fill without a reader for 10 s ends; a successor is never a live fill.
- Repeat-one on a live item: its end reloads it through the resolver (ended → `Unavailable` → error path; VOD → file).

## Phone (`../mixtape-android`, in scope — owner 2026-12-10)

The phone uses the same `mixtape-audio` engine, `mixtape-player` and `mixtape-sync`, so the live path (detection in
`direct.rs`, `LiveFill`, `LiveBuffer`, `SourceOpener::Live`, the player rules, `PlaybackState.live`,
`QueueEntry.live`, the live mark) arrives with the tag. The shell adds only wiring; the phone agent works only in
`../mixtape-android`.

- **Resolving (FR-019)**: `DirectResolver` alone. Core T014 makes a live answer without `hlsManifestUrl` a client
  failure, so the next client in `clients.json` is tried. T002 records which of ANDROID_VR / visionOS / ANDROID_REEL
  return `hlsManifestUrl` for a live video; if none do, core T014 also adds a client that does (e.g. an iOS-type client
  as yt-dlp uses for live) at the end of `crates/yt/src/clients.json` — data only, tried after the others. Risk R6.
- **`src-tauri/src/streams.rs` (FR-020)**: the PC's T025/T026 logic ported (it is already a port of `streaming.rs`):
  `Active` enum `File` / `Live`; `begin` → `Container::Hls`: non-current id → `Err(LIVE_NOT_AHEAD)` without a fill,
  else `LiveBuffer` + `LiveFill::start(.., on_expired = refresh_url)` + `live::set_live(true)`; a file answer →
  `set_live(false)`; `open` → `Source::live`; `finish` removes a live slot on any end and emits `live:ended`;
  `refresh_url`: Hls → `retarget`, file → `buffer.finish()`; `drop_unwanted` cancels live fills; `log_first_bytes` and
  `store`/`trim` skip live; `resolve_length` (used for previews) answers an error for a live id.
- **`src-tauri/src/media.rs` (FR-021)**: `MediaSnapshot.live: bool` (`#[serde(default)]`); `snapshot()` copies
  `PlaybackState.live`; `worth_sending` ignores position drift while live (positions mean nothing to the system there).
  The bridge contract `../mixtape-android/specs/001-prototype/contracts/media-bridge.md` gains the field.
- **Kotlin (`plugins/mixtape-media/android/src/main/java/app/mixtape/media/`)**: `Snapshot.kt` parses `live`
  (default false); `RustPlayer.kt`: for a live snapshot the `MediaItemData` is `setIsDynamic(true)`,
  `setLiveConfiguration(MediaItem.LiveConfiguration.UNSET)`, duration `TIME_UNSET`, position 0, and
  `COMMAND_SEEK_IN_CURRENT_MEDIA_ITEM` is left out of the available commands; `handleSeek` in-item seeks are ignored
  while live. `PlaybackService` foreground rules unchanged (`Snapshot.active` already covers playing / loading /
  buffering). JVM test `src/test/java/app/mixtape/media/SnapshotTest.kt` for the parse and a pure helper
  `liveCommands(base, live)` / `itemFor(snapshot)` that the test can reach without a device.
- **Other shell files**: `downloads.rs` — the per-track download command refuses a marked-live id («Live broadcasts
  can't be downloaded»); bulk jobs are refused by the core downloader. `home.rs` — the phone's shelf DTO gets `live`
  like the PC's `ShelfItem::Track` (`HomeItem::Live` → stored + marked; others from `live_among`). `lastfm.rs` — same
  rule as the PC (`track_changed(id, None, now)` for marked-live, once more on `State { live }`). `carry.rs` — no
  change (a live item travels at position 0). Exhaustive `match`es on `Container`, `SourceOpener`, `HomeItem` gain arms.
- **UI (`src/`)**: `lib/player.svelte.ts` mirrors `live` (missing → false), `seek` no-op while live, `live:ended`
  toast; `components/LiveBadge.svelte` (new); `components/PlayerSheet.svelte` shows it instead of `<Seek />` and the
  queue rows' duration shows a LIVE pill for `live` entries; `components/MiniPlayer.svelte` shows it instead of the
  progress line and its swipe-to-seek (if any) is off; `components/TrackMenu.svelte` hides «Download» when live;
  `components/SleepTimer.svelte` / `lib/sleepUi.ts` disable «until end of track» while live; `components/ShelfCard.svelte`
  LIVE pill; i18n `src/lib/i18n/{en,ru,uk}` same keys and texts as the PC; `lib/mock` a live card and a live state;
  bindings regenerated from the new tag.
- **Tag and release order (FR-022)**: the core changes ship in the PC's next minor tag (`v0.11.0` unless another
  release comes first). While the core is unreleased the phone agent builds against the merged feature branch with a
  temporary `[patch."https://github.com/Reva1v/mixtape"]` section pointing at the mixtape checkout (skill
  `core-release`, «Verifying an unreleased core from the shell»). Release: merge 014 to `main` → PC release tag →
  phone moves all eight `mixtape-*` lines to that tag and drops the `[patch]` in the same commit → `cargo test` in
  `src-tauri` → phone release (`scripts/release.ps1`). Never ship the phone on a tag with `Container::Hls` without its
  `streams.rs` live branch.
- Droplet Island: plays broadcasts with no code change (embeds the session); its player widget should read
  `PlaybackState.live` for the badge — a follow-up in its repo; it must re-check its build if it constructs
  `PlaybackState` / `ShelfItem` literally.

## Constitution

I: no new thread (the fill is a tokio task like `StreamFill`); the engine never blocks on live reads; memory ≤ 4 MiB
per broadcast; no extra events (state on join and on live/duration changes only). II: LIVE badge, joining/buffering
states, end/offline/format messages, disabled actions explained (sleep hint); keyboard: seek keys inert, everything
else as before. The phone repo's own constitution governs its shell; nothing there is copied from the core (it pins the tag). III: **deviation, justified**: a live stream is not cached to disk — it has no end and no replay value;
everything else stays local-first, and offline the item fails with a clear message. IV: all YouTube knowledge (isLive,
hlsManifestUrl, yt-dlp fields, card badges) stays in `crates/yt`; sync only speaks generic HLS/TS. V: no dependency;
the HLS/TS code is small, pure and tested; the mark is a table, not a model change. VI: not touched.

## Risks

- R1 **(T002 result, 2026-12-10, «lofi hip hop radio», `rFZHOHl-L8A`)**: the audio-only renditions (itag 233, 234)
  are **not MPEG-TS and not fMP4: each segment is raw ADTS AAC behind an ID3v2 tag** (`49 44 33`, one `PRIV`
  frame `com.apple.streaming.transportStreamTimestamp`, 73 bytes), ~5 s, ~81 KB, 215 whole ADTS frames, `seg.ts` in
  the URL notwithstanding. So `ts::to_adts` must (1) skip a leading ID3v2 tag (10-byte header, synchsafe size at
  bytes 6-9, plus 10 if the footer flag is set) before the ADTS sniff, otherwise the ID3 bytes land in the middle of
  the concatenated ADTS stream; (2) keep the TS demux for the video renditions and for any muxed rendition that
  appears (the captured video rendition 229 is real TS: `0x47` sync, PAT, PMT 4095, video PID 256, no audio PID —
  `live_seg_229_video.ts`, useful as «TS without an AAC stream»). No muxed 91–96 rendition was on offer in this
  broadcast, so there is no muxed fixture; the TS demux is only exercised by synthetic tests and the video segment.
  The master playlist is demuxed too: `#EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID="234",URI="…/itag/234/…/index.m3u8"` lines
  carry the audio rendition URLs (no `#EXT-X-STREAM-INF` line points at them), `#EXT-X-STREAM-INF` lines are video
  variants with `AUDIO="234"`; the `/itag/<n>/` of the URI is the itag. Media playlist: `#EXT-X-VERSION:3`,
  `TARGETDURATION:5`, `MEDIA-SEQUENCE`, `DISCONTINUITY-SEQUENCE`, `PROGRAM-DATE-TIME`, 720 segments (a 1 h DVR
  window), absolute segment URLs, `#EXTINF:5.0,`, no `ENDLIST`.
- R1 (original text): segments may be fMP4 rather than TS for some clients/renditions → T002 captures real segments first; if fMP4,
  `ts::to_adts` gains an fMP4 branch through symphonia's isomp4 reader per segment (same buffer, decoded PCM is not
  needed — re-mux to ADTS from the `mp4a` samples), and the plan is amended before T008.
- R2 **(T002 result)**: plain GETs with no headers, no cookies and no visitor id work for the master, the media
  playlists and the segments (all `200`, the playlist `application/vnd.apple.mpegurl`, segments
  `application/octet-stream`); URLs are signed and carry the requester's IP (`/ip/…/`), so a link must be fetched from
  the machine that resolved it (true for the app). R2: YouTube may refuse HLS segment requests without the client's headers (UA, cookies) → the fill uses the same
  `reqwest::Client` as streaming (`yt.http()`); T002's capture records whether plain GETs work.
- R3: direct clients may lack `hlsManifestUrl` → yt-dlp fallback (chain), seconds slower on the first join only (URL
  cached ~6 h).
- R4: the first play of an unmarked broadcast sends a Last.fm «now playing» (accepted in FR-014).
- R5: island/phone literal constructions of changed structs — flagged above.
- R6 **(T002 result)**: with a visitor id (as the app sends it) `visionOS` and `Android Reel` return `OK`,
  `isLive: true` and `hlsManifestUrl`; both `Android VR` entries answer the bot check («Sign in to confirm you're not a
  bot», as for ordinary videos today, no `isLive`). Without a visitor id only `Android Reel` answered. The adaptive
  formats of a live answer have no `contentLength`; `Android Reel`'s have no `url` at all. `dashManifestUrl` is present
  for Reel. No client had to be added: FR-019 holds with the existing list. R6 (original text): none of the phone's direct clients returns `hlsManifestUrl` for live → FR-019's added client; if YouTube refuses
  that too, live on the phone fails with the clear message while the PC still works through yt-dlp (reported to the
  owner, not hidden).
- R7: Media3 notification look for a dynamic item varies by Android version → checked live on the owner's phone
  (SC-005).

## Tests

- `crates/yt`: `parse_info` on `ytdlp_live.json` → `Hls`, itag 234, duration 0, expiry from the URL; only muxed m3u8
  → lowest tbr; no m3u8 → `Unavailable`; `is_upcoming` → today's error; a normal VOD fixture unchanged.
  `parse_player_with` on `player_live.json` → `Hls` with the master URL; `isLive` without `hlsManifestUrl` →
  `no_direct_url`; VOD fixtures unchanged. `home::item` on `browse_home_live.json` → `HomeItem::Live`; the plain card
  next to it stays `Track`.
- `crates/library`: migration from 12 → 13 keeps data; `set_live` true/false/true; `live_among` subset; unknown id →
  false.
- `crates/audio` (`live.rs`, decoder): reader before 3 segments → `can_open` false; `WouldBlock` when drained and
  open, EOF when ended and drained, `Error::Live(reason)` when failed; trimming keeps the newest 3 segments plus unread
  bytes, cap 4 MiB drops the oldest; a new reader starts 3 segments from the end; `readers`/`idle_for`; decoder on a
  buffer of fixture ADTS (from `ts::to_adts` fixtures copied into `crates/audio/tests/fixtures/live_*.aac`) decodes
  the exact frame count with no duration; seek is a no-op; a dry reader reopens at the newest segment; `Source::live`
  has `crossfade == false`, `is_live()`.
- `crates/sync` `hls.rs`: master with audio renditions → 234 picked; master without → lowest bandwidth; media
  playlist with relative URIs, `#EXT-X-MEDIA-SEQUENCE`, `#EXTINF` floats, `#EXT-X-ENDLIST`; malformed → error;
  `plan_fetch` first join (3 newest), continuation (only newer), duplicate reload (Nothing), fell behind (Behind),
  sequence reset (Behind); `reload_delay`. `ts.rs`: fixture TS segment → ADTS frame count and bytes; PES split across
  packets; adaptation field; a PID change in a later segment; raw ADTS passthrough; fMP4 / junk → `Unsupported`;
  trailing partial frame dropped.
- `crates/sync` `live.rs` (fake HTTP server on 127.0.0.1 with tokio, `start_paused` time): 20 segments over 3 reloads
  → pushed in order, none twice (SC-002); `ENDLIST` → `Ended`, buffer finished; 403 on the playlist → `on_expired`
  once, `retarget` → continues from the next sequence; non-overlapping playlist after retarget → jump to newest 3;
  segment failing 3× → skipped, next fetched; server down 60 s → `Failed(unreachable)`; server back at 30 s after the buffer drained → resumes at the
  newest 3;
  stalled sequence → `on_expired` then offline path; junk segment → `Failed(format)`; reader dropped 10 s → `Idle`;
  master → media resolution once, reloads hit the media URL.
- `crates/sync` downloader: an `Hls` answer → job failed with the live reason, no `.part`, mark set; a file answer
  clears the mark.
- `crates/player` (test sink, fake streams, temp db; no sound): a fake provider answering `Source::live` →
  `state.live`, duration 0; seek ignored; pause → engine stopped, `deferred (id, 0)`, play → `open` again; no
  `Played` event / `record_play` for a live item, `Listened` still logged; snapshot position 0; `set_sleep(EndOfTrack)`
  refused while live; armed end-of-track cancelled with an error event when a live source opens; a live successor
  from `request_next` is not handed to the engine; a marked-live track that opens as a file → `live` false, duration
  from `Started`; autoplay not due with a marked-live last item; `QueueEntry.live` from the mark; serde: `live` absent
  when false in both structs.
- `crates/session`: `streaming` with a fake resolver answering `Hls` for a non-current id → `Err(LIVE_NOT_AHEAD)` and
  no fill; current id → mark set, a live source; a file answer clears the mark; `refresh_url` Hls → retarget, file →
  finished; `track_download` on a marked-live id → error; home: `HomeItem::Live` → `ShelfItem::Track { live: true }`
  and the mark; lastfm: marked-live `TrackChanged` → no now-playing, `State { live }` → play dropped; media: live →
  one `set_timeline(0, 0)`; discord: live state → `end_ms == None`; a carried snapshot of a live item has position 0.
- `ui` (vitest): `LiveBadge` renders for `live`; Timeline/MiniPlayer show the badge, not the slider; hotkey seek
  ignored while live; the sleep menu disables end-of-track while live; `trackMenu` without «Download» when live, with it
  otherwise; a Home card and a queue row with `live` show the pill; the store mirrors `live` and treats a missing key as
  false.
- Phone shell (`../mixtape-android`, against the `[patch]`ed core): `streams.rs` with its `FakeResolver` answering
  `Hls` and a fake live server — non-current id → `Err(LIVE_NOT_AHEAD)`, no fill; current → live source and mark; file
  answer clears the mark; `refresh_url` Hls → retarget, file → ended; ended slot → next open starts a new fill;
  `resolve_length` errors for live. `media.rs`: live snapshot carries `live: true`, `duration_ms: 0`; position drift
  alone is not sent while live; old JSON without `live` reads false (Kotlin side too). Kotlin JVM: `Snapshot` parses
  `live`; `itemFor(live)` is dynamic with unset duration; `liveCommands` drops the seek-in-item command only when live.
  `downloads.rs` refuses a marked-live id; `home.rs` live card → `live: true`; `lastfm.rs` no now-playing for
  marked-live. UI (`*.test.mjs`): badge instead of `Seek` in the sheet and of the progress in the mini player; no
  «Download» in the track menu when live; sleep end-of-track disabled while live; shelf card / queue row pill; store
  reads a missing `live` as false.
- After merge (once): workspace build, clippy, tests; mutation check of `hls.rs`, `ts.rs`, `audio/live.rs`,
  `LiveFill` rules; owner live checks SC-001 (PC: 2 h of SYNE Radio, memory before/after) and SC-005 (phone: 1 h
  screen off, notification, lock-screen Pause/Play).
