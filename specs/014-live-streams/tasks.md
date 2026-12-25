# Tasks: Live broadcasts (24/7 streams)

**Input**: [spec.md](spec.md), [plan.md](plan.md)

**Tests**: required. Every new behaviour gets tests, edge cases included (owner's rule): playlist refresh, a reload
with nothing new, falling behind the window, stream end (`ENDLIST`), a stalled playlist, network drop shorter and
longer than the give-up, link expiry with an overlapping and a non-overlapping fresh playlist, an unsupported segment
format, a PES split across TS packets, a track that is live on a shelf but a normal video later (and the reverse),
pause/resume at the live edge, a live successor, repeat-one on a live item. No network in tests (fixtures, fake HTTP
on 127.0.0.1, fake resolvers/providers), nothing that opens windows or plays sound (CLAUDE.md). Live listening checks
are the owner's.

**Agents**: each agent runs `cargo check -p` / `cargo test -p` only for its own crates (CLAUDE.md). The full workspace
build, clippy, tests and the mutation check run once after the merge. No agent builds while another builds heavily.
Proposed split (≤ 10 tasks each, disjoint trees per phase):

| Agent | Phase | Trees | Tasks |
|-------|-------|-------|-------|
| A `sonnet-5.5-high` | 2 | `crates/audio`, `crates/sync/src/{hls,ts,live}.rs` | T003–T011 (9) |
| B `sonnet-5.5-medium` | 1–2 | `crates/yt`, `crates/library` | T002, T012–T017 (7) |
| C `sonnet-5.5-high` | 3 | `crates/player` | T018–T024 (7) |
| D `sonnet-5.5-high` | 3–4 | `crates/session`, `crates/sync/src/downloader.rs` | T025–T033 (9) |
| E `sonnet-5.5-medium` | 4 | `ui/` | T034–T042 (9) |
| F `sonnet-5.5-high` | 4 | `../mixtape-android` only (`src-tauri`, Kotlin plugin, `src/`) | T043–T051 (9) |

## Format: `[ID] [P?] [Story] Description`

## Phase 1: Setup

- [X] T001 Branch `014-live-streams` from `main` (orchestrator); agents in worktrees off it (skill `parallel-agents`)
- [X] T002 (agent B, blocks T007/T008) Capture fixtures with an `#[ignore] live_capture_live_fixtures` test in
  `crates/yt/src/direct.rs` tests (network, run once; scrub URLs' signatures/tokens/cookies to placeholders that keep
  `/itag/<n>/` and `/expire/<n>/`): `crates/yt/tests/fixtures/player_live.json` (direct answer of a live video),
  `ytdlp_live.json` (one `-J` object), `browse_home_live.json` (a shelf with a live card), plus
  `crates/sync/tests/fixtures/live_master.m3u8`, `live_media_234.m3u8`, two consecutive `live_seg_234_*.ts` (or
  whatever container they are) and one muxed `live_seg_91.ts`; and, for the phone (FR-019), one trimmed `player`
  answer per `clients.json` client (`player_live_<client>.json`). Record in the plan's R1/R2/R6 lines: segment
  container, whether plain GETs with `yt.http()` work, the live card's badge renderer, and which direct clients return
  `hlsManifestUrl` for live. If segments are not TS, stop and amend
  the plan (R1) before T008

---

## Phase 2: Foundations — `mixtape-audio`, `mixtape-sync` live (A) ∥ `mixtape-yt`, `mixtape-library` (B)

**Goal**: everything US1–US3 need below the player: recognise a broadcast, fetch and decode it.
**Independent test**: crate tests only; a fixture broadcast decodes through `LiveBuffer` to the exact frame count.

### Agent A

- [X] T003 [P] [US1] `crates/audio/src/live.rs` (new, `pub use` in `lib.rs`): `LiveBuffer`, `LiveReader`, `LiveState`,
  constants `LIVE_START_SEGMENTS = 3`, `LIVE_READ_AHEAD = 16 KiB`, `LIVE_MAX_BUFFER = 4 MiB`, per plan («`crates/audio`»)
- [X] T004 [US1][US3] Tests in `crates/audio/src/live.rs`: `can_open` false below 3 segments and true at 3 or when
  ended with bytes; `WouldBlock` when drained and open; EOF when ended and drained; failed → the reason through the
  `LiveFailed` io error; trimming keeps the newest 3 segments plus unread bytes; cap 4 MiB drops the oldest; a new
  reader starts 3 segments from the end; `readers()` / `idle_for()` across reader drop; `jump_to_newest`;
  `is_seekable() == false`, `byte_len() == None`
- [X] T005 [US1] `crates/audio/src/lib.rs`, `decoder.rs`: `SourceOpener::Live`, `Source::live` (`hint_ext "aac"`,
  `crossfade = false`), `Source::is_live`, `Error::Live(String)` (Display = reason); decoder: no `mp4_edit` for live,
  `ready()` by `LIVE_READ_AHEAD`, a dry live read reopens at the newest segment (no `wait_at`), `seek` no-op,
  `pending()` maps `LiveFailed` → `Error::Live`
- [X] T006 [US1][US3] Tests in `crates/audio/src/decoder.rs`: a `LiveBuffer` fed with ADTS fixture chunks
  (`crates/audio/tests/fixtures/live_*.aac`, produced from T002's segments by `ts::to_adts` once and checked in) decodes
  to the exact frame count with `duration_frames() == None`; `Buffering` (not an error) while short of
  `LIVE_READ_AHEAD`, then continues when a segment is pushed; ended → `next_chunk` false after draining; failed →
  `Error::Live(reason)`; seek is a no-op; a dry reader reopens at the newest segment; `Source::live(..).crossfade` false
- [X] T007 [P] [US1] `crates/sync/src/hls.rs` (new, pure) per plan + tests: master with audio renditions → itag 234;
  master without → lowest bandwidth; media playlist (relative URIs, `#EXT-X-MEDIA-SEQUENCE`, float `#EXTINF`,
  `#EXT-X-ENDLIST`, unknown tags ignored); malformed → `HlsError`; `plan_fetch`: first join = newest 3, continuation =
  only newer, duplicate reload = `Nothing`, fell behind = `Behind` newest 3, sequence reset = `Behind`;
  `reload_delay` (target; half after an empty reload; ≥ 1 s); T002's real playlists parse
- [X] T008 [P] [US1] `crates/sync/src/ts.rs` (new, pure) `to_adts` per plan + tests: T002's audio-only segment → ADTS
  frame count; muxed segment → audio only; PES split across packets; adaptation field; PID change in a later segment;
  raw ADTS passthrough; fMP4 / junk → `Unsupported`; trailing partial frame dropped
- [X] T009 [US1][US3] `crates/sync/src/live.rs` (new) `LiveFill` per plan (playlist loop, master → media once,
  segment retries and skip, `ENDLIST`, expiry/403/404/410 → `on_expired` + `retarget`, `LIVE_STALL`,
  `LIVE_OFFLINE_GIVE_UP`, format failure, `LIVE_IDLE_STOP`; messages via `tr!` in en/uk/ru)
- [X] T010 [US1][US3] Tests for T009 with a fake HTTP server on 127.0.0.1 (tokio, `start_paused`): 20 fixture
  segments over 3 reloads with one playlist 403 + `retarget` in between pushed in order, none twice, and the buffer
  decoded through `Source::live` (mixtape-audio, `no-device`) gives exactly the sum of the segments' frames (SC-002); `ENDLIST` → `Ended` + `finish`; playlist 403 → one `on_expired`, `retarget` →
  continues at the next sequence; non-overlapping playlist after retarget → newest 3; a segment failing 3× → skipped;
  server down 60 s → `Failed(unreachable)`; down 30 s with the buffer drained, then back → resumes at the newest 3 segments
  without failure; stalled sequence →
  `on_expired`, then offline path; junk segment → `Failed(format)`; no reader 10 s → `Idle`; reloads use the media URL,
  not the master; `cancel` → `Cancelled`
- [X] T011 `cargo test -p mixtape-audio -p mixtape-sync` and `cargo clippy -p mixtape-audio -p mixtape-sync
  --all-targets -- -D warnings` green

### Agent B

- [X] T012 [P] [US1] `crates/yt/src/resolver.rs`: `Container::Hls` (`as_str "hls"`), `ResolvedStream::is_live`;
  fix exhaustive `match`es on `Container` in this crate (`chain.rs`, `direct.rs`)
- [X] T013 [US1][US3] `resolver.rs::parse_info` live branch + `pick_live_format` per plan; tests on
  `ytdlp_live.json`: `Hls`, itag 234, duration 0, expiry from `/expire/`; only muxed m3u8 → lowest `tbr`; no m3u8 →
  `Unavailable`; `live_status: is_upcoming` → today's error; `ytdlp_batch.jsonl` VODs unchanged
- [X] T014 [US1][US3] `direct.rs::parse_player_with` live branch per plan; tests on `player_live.json` → `Hls` with
  the master URL; `isLive` without `hlsManifestUrl` → `no_direct_url`; `player_ok.json` unchanged; chain test: a
  direct `no_direct_url` for a live id falls through to the yt-dlp tier answering `Hls`; `DirectResolver` with two
  fake clients (first live without `hlsManifestUrl`, second with it) answers `Hls` from the second (FR-019); if T002
  found no client with `hlsManifestUrl`, add one at the end of `crates/yt/src/clients.json` and a parse test for it
- [X] T015 [P] [US5] `crates/yt/src/home.rs`: `HomeItem::Live(YtTrack)` by the badge T002 found; tests on
  `browse_home_live.json` (the live card → `Live`, its neighbour stays `Track`) and `browse_home.json` (no `Live`)
- [X] T016 [P] [US3][US5] `crates/library/migrations/016_live_tracks.sql` + `MIGRATIONS_SLICE` entry;
  `crates/library/src/live.rs` (`set_live`, `is_live`, `live_among`); tests: 14 → 15 keeps data, set true/false/true,
  `live_among` subset, unknown id false
- [X] T017 `cargo test -p mixtape-yt -p mixtape-library`, `cargo clippy -p mixtape-yt -p mixtape-library
  --all-targets -- -D warnings`

**Checkpoint**: merge A and B to the feature branch; Phase 3 starts.

---

## Phase 3: Player (C) ∥ PC streaming, downloads, Home (D)

**Goal**: US1–US3 work end to end on the PC; US4 rules in the player.
**Independent test**: player tests with a fake live provider; session tests with a fake resolver.

### Agent C — `crates/player`

- [X] T018 [P] [US2][US5] `crates/player/src/state.rs`: `PlaybackState.live`, `QueueEntry.live`
  (`#[serde(default, skip_serializing_if = "std::ops::Not::not")]`, `#[ts(optional)]`); serde tests: absent when
  false, old JSON without it reads false
- [X] T019 [US1][US3] `crates/player/src/player.rs`: `load_track` hint from `live::is_live` (never for a track with
  audio on disk), `duration_ms = 0` when live; `open_stream` callback sets `live = src.is_live()`; `request_next` drops
  a live source; `Inner.live_id`; `prefetch.rs` doc (a provider may refuse a non-current live id)
- [X] T020 [US2] Same file: `seek` ignored while live; `pause` while live → `engine.stop()`, `deferred (id, 0)`,
  position 0, `Paused`; `save_snapshot` position 0 while live
- [X] T021 [US2][US4] Same file: no `count_play` / `record_end` play count for live (listening log unchanged);
  `set_sleep(EndOfTrack)` refused while live; an armed end-of-track cancelled with `PlayerEvent::Error` when a live
  source opens; `crates/player/src/autoplay.rs` `Facts.last_live` → not due
- [X] T022 [US5] Same file: `queue_view` fills `QueueEntry.live` from `live::live_among`
- [X] T023 [US1][US2][US3][US4] Tests in `crates/player` (test sink, fake provider answering `Source::live` over a
  `LiveBuffer`, temp db; no sound): `live` true and duration 0 on open; seek ignored; pause → engine stopped, `deferred
  (id, 0)`, play → `open` again; no `Played` / `record_play` for live, `Listened` still logged after 40 s of positions;
  snapshot position 0; end-of-track refused while live, cancelled (error event) when a live source opens; a live
  successor from `request_next` never reaches the engine; marked-live track opening as a file → `live` false, duration
  from `Started`; unmarked track opening live → `live` true; repeat-one on a live item that ends → re-opened through
  the provider; autoplay not due with a marked-live last item (truth-table rows in `autoplay.rs`); `QueueEntry.live`
  from the mark; «Next» from a live item with crossfade on still uses the short manual blend (US4.1)
- [X] T024 `cargo test -p mixtape-player`, `cargo clippy -p mixtape-player --all-targets -- -D warnings`

### Agent D — `crates/session`, `crates/sync/src/downloader.rs`

- [X] T025 [US1][US3] `crates/session/src/streaming.rs`: `Active` enum (`File` / `Live`); `begin` live branch
  (`LIVE_NOT_AHEAD` for a non-current id without a fill; `LiveBuffer` + `LiveFill`; `set_live(true)`; a file answer →
  `set_live(false)`); `open` → `Source::live`; a reused running live slot gives a reader at the live edge
- [X] T026 [US3] Same file: `finish` for `Live` removes the slot on any end and emits `live:ended` on `Ended`;
  `refresh_url` live branch (Hls → `retarget` without the itag check; file → `buffer.finish()`; error → left to the
  fill's give-up); `drop_unwanted` cancels live fills
- [X] T027 [US1][US3] Tests in `streaming.rs` with the fake resolver (extend `Fake` to answer `Hls`) and a fake live
  server: non-current `Hls` → `Err(LIVE_NOT_AHEAD)`, no fill, mark set; current → a live source, mark set; a file
  answer clears the mark; `refresh_url` Hls → retargeted, file → buffer ended; a slot ended → next `open` starts a new
  fill
- [X] T028 [P] [US2] `crates/sync/src/downloader.rs`: `Hls` answer → mark set, job failed «Live broadcasts can't be
  downloaded», no `.part`; file answer clears the mark; tests in `downloader_audio_tests.rs` with the fake resolver
  (the rest of a batch still downloads)
- [X] T029 [US2][US5] `crates/session/src/commands/mix.rs::track_download`: marked live → error;
  `crates/session/src/commands/home.rs`: `ShelfItem::Track { track, live }`, `HomeItem::Live` stored + marked, other
  cards' `live` from `live_among`; tests (`track_download` on a marked id errors without enqueuing; a feed with a
  `Live` card → `live: true` and the mark; a plain card for a marked id → `live: true`; a plain card never clears it)
- [X] T030 `cargo test -p mixtape-session -p mixtape-sync`, `cargo clippy -p mixtape-session -p mixtape-sync
  -- -D warnings`, `cargo check -p mixtape`

**Checkpoint**: merge C and D (Phase 3) to the feature branch; Phase 4 starts.

---

## Phase 4: PC integrations (D) ∥ PC UI (E)

### Agent D

- [X] T031 [US4] `crates/session/src/lastfm.rs` (marked-live `TrackChanged` → `track_changed(id, None, now)`; `State {
  live }` → the same once), `media.rs` (live → one `set_timeline(0, 0)`, no further updates), `events.rs`/emit for
  `live:ended`; tests: no now-playing for a marked-live track, play dropped on `State { live }` (no scrobble), one
  timeline clear, `discord.rs` activity of a live state has `end_ms == None`, `commands/carry` test: a carried
  snapshot with a live current item has position 0 and is not refused
- [X] T032 Regenerate ts-rs bindings (`PlaybackState`, `QueueEntry`, `ShelfItem`) into `ui/src/lib/ipc/bindings/` the
  way the repo does it (before T035–T038 merge)
- [X] T033 `cargo test -p mixtape-session`, `cargo clippy -p mixtape-session -- -D warnings`, `cargo check -p mixtape`

### Agent E — `ui/`

- [X] T034 [P] [US2] `ui/src/lib/stores/player.svelte.ts`: mirror `live` (missing → false), `seek`/`scrubTo` no-ops
  while live, `live:ended` → `toasts.push(t.playerToasts.liveEnded)`; `ui/src/lib/ui/LiveBadge.svelte` (new)
- [X] T035 [US2] `ui/src/lib/ui/Timeline.svelte`, `ui/src/lib/ui/MiniPlayer.svelte`: `LiveBadge` instead of the
  slider / progress while live
- [X] T036 [US2] `ui/src/lib/stores/hotkeys.ts` (seek keys ignored while live); `ui/src/lib/ui/SleepTimer.svelte` /
  `sleepActions.ts` («until end of track» disabled while live, hint)
- [X] T037 [US2] `ui/src/lib/ui/trackMenu.ts`: a `live` option hides «Download»; callers pass it (Home card
  `ShelfItem.live`, queue row `QueueEntry.live`, now playing `player.state.live`)
- [X] T038 [US5] `ui/src/screens/Home.svelte` card and `ui/src/lib/ui/QueuePanel.svelte` row: LIVE pill instead of
  the duration when live
- [X] T039 [P] i18n (skill `i18n-keys`): `ui/src/lib/i18n/{en,ru,uk}` `player.live`, `playerToasts.liveEnded`,
  `sleep.liveNoEnd` (texts in plan), same shape in all three
- [X] T040 `ui/src/lib/ipc/mock.ts`: a live Home card «SYNE Radio – 24/7» and a live playing state (`live: true`,
  `durationMs: 0`)
- [X] T041 [US2][US5] vitest: `LiveBadge` renders; Timeline / MiniPlayer show the badge, not the slider, when live and
  the slider otherwise (`MiniPlayer.test.ts`, `FullscreenPlayer.test.ts`); hotkey seek ignored while live; the sleep
  menu disables end-of-track while live (`SleepTimer.test.ts`); `trackMenu` without «Download» when live, with it
  otherwise (`trackMenu.test.ts`); Home card / queue row pill; the store reads a state without `live` as false
- [X] T042 `pnpm --dir ui test`, `pnpm --dir ui check`

---

## Phase 4 (parallel): Phone shell (F) — `../mixtape-android` only (US6)

**Goal**: the phone plays broadcasts on the same core, with a live notification and its own LIVE UI.
**Independent test**: phone shell tests against the `[patch]`ed core, Kotlin JVM tests, phone UI tests.
Read first in that repo: `CLAUDE.md`, `docs/STATUS.md`, skill `.claude/skills/core-release`.

- [X] T043 [US6] `../mixtape-android/src-tauri/Cargo.toml`: temporary `[patch."https://github.com/Reva1v/mixtape"]` for
  all eight `mixtape-*` crates pointing at the mixtape checkout of the merged 014 branch (skill `core-release`); add the
  new arms to exhaustive `match`es on `Container`, `SourceOpener`, `HomeItem` in `src-tauri/src`; regenerate the phone's
  ts bindings (`src/lib/bindings`) from the patched core
- [X] T044 [US6] `../mixtape-android/src-tauri/src/streams.rs`: live branch per plan («Phone»): `Active` `File`/`Live`,
  `LIVE_NOT_AHEAD` for a non-current live id, `LiveBuffer` + `LiveFill`, `set_live` true/false, `Source::live`,
  `finish` removes live slots and emits `live:ended`, `refresh_url` Hls → `retarget` / file → `finish()`,
  `drop_unwanted` cancels live fills, `store`/`trim`/`log_first_bytes` skip live, `resolve_length` errors for live
- [X] T045 [US6] Tests in `streams.rs` (its `FakeResolver` answering `Hls`, a fake live server like its `serve`): the
  cases listed in plan «Tests → Phone shell» for `streams.rs`, plus a network drop of 30 s that resumes and one of 60 s
  that fails with the unreachable message
- [X] T046 [US6] `../mixtape-android/src-tauri/src/media.rs`: `MediaSnapshot.live` (`#[serde(default)]`), `snapshot()`
  copies it, `worth_sending` ignores position drift while live; tests (live snapshot `live: true` + `duration_ms: 0`;
  drift-only change not sent while live, still sent for a finite track; JSON without `live` reads false); `specs/001-prototype/contracts/media-bridge.md`
  gains the field
- [X] T047 [US6] Kotlin `../mixtape-android/src-tauri/plugins/mixtape-media/android/src/main/java/app/mixtape/media/`:
  `Snapshot.kt` parses `live` (default false); `RustPlayer.kt` uses pure helpers `itemFor(snapshot)` (live →
  `setIsDynamic(true)`, `LiveConfiguration.UNSET`, duration `TIME_UNSET`) and `liveCommands(base, live)` (drops
  `COMMAND_SEEK_IN_CURRENT_MEDIA_ITEM` only when live), `handleSeek` ignores in-item seeks while live; JVM test
  `src/test/java/app/mixtape/media/SnapshotTest.kt` for the parse and both helpers (finite and live)
- [X] T048 [P] [US6] `../mixtape-android/src-tauri/src/downloads.rs` (per-track download of a marked-live id refused),
  `home.rs` (shelf DTO `live`, `HomeItem::Live` stored + marked, others from `live_among`), `lastfm.rs` (no now-playing
  for marked-live, play dropped on `State { live }`); tests for each
- [X] T049 [US6] Phone UI `../mixtape-android/src/`: `lib/player.svelte.ts` (`live`, seek no-op, `live:ended` toast),
  `components/LiveBadge.svelte` (new), `components/PlayerSheet.svelte` (badge instead of `<Seek />`, LIVE pill on queue
  rows), `components/MiniPlayer.svelte` (badge instead of the progress line), `components/TrackMenu.svelte` (no
  «Download» when live), `components/SleepTimer.svelte` + `lib/sleepUi.ts` (end-of-track disabled while live),
  `components/ShelfCard.svelte` (LIVE pill), i18n `src/lib/i18n/{en,ru,uk}` (same keys/texts as the PC, plan «ui»),
  `src/lib/mock` (a live card and a live state)
- [X] T050 [US6] Phone UI tests (`src/lib/*.test.mjs`, `pnpm test:ui` = `node --test`): `sleepUi` end-of-track disabled while live;
  sheet/mini-player choose the badge for `live` and `Seek` otherwise (pure helper if components are not unit-tested);
  track menu without «Download» when live; store reads a missing `live` as false
- [X] T051 Gates in `../mixtape-android`: `cargo test` and `cargo clippy --all-targets -- -D warnings` in `src-tauri`,
  the Kotlin unit tests (`gradlew testDebugUnitTest` in the plugin's android project, through the hang-guard),
  `pnpm test:ui` and the repo's svelte check; a «014 live streams» row in `docs/STATUS.md`. The `[patch]` stays until T055

---

## Phase 5: After merge (orchestrator, once)

- [X] T052 Workspace `cargo build`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`;
  `pnpm --dir ui test`
- [X] T053 Mutation check (skill `mutation-check`) on `crates/sync/src/hls.rs`, `crates/sync/src/ts.rs`,
  `crates/audio/src/live.rs`, `LiveFill`'s end/stall/give-up rules, the player's live branches; kill survivors with tests
- [X] T054 Droplet Island follow-up recorded in its repo's plan (not written here): LIVE badge from
  `PlaybackState.live`, build check of literal `PlaybackState` / `ShelfItem` constructions
- [X] T055 Release together (FR-022): merge 014 to `main`, PC release per `mixtape-release` (minor: new feature, tag
  `v0.11.0` unless another came first); in `../mixtape-android` move all eight `mixtape-*` lines to that tag and drop
  the `[patch]` in one commit, `cargo test` in `src-tauri`, phone release (`scripts/release.ps1`)
- [X] T056 (closed by the owner 2026-12-25) [US1][US2][US3][US6] Owner's live checks (agents play no audio): SC-001 on the PC — «SYNE Radio – 24/7»
  from Home within 8 s, 2 h without gap/toast, memory growth < 10 MB; pause/play rejoins live; Wi-Fi off 20 s resumes,
  90 s → message; the badge, no «Download», no end-of-track; Island plays it. SC-005 on the phone — 1 h screen off,
  notification live without a seek bar, lock-screen Pause/Play stop and rejoin; carry PC ↔ phone of a live item.
  Then skill `clean-cache` in both repos (dry run first)

## Dependencies

- T001 → T002 (agent B) → Phase 2: A (T003–T011) ∥ B (T012–T017); A's T003–T006 and T007 may start before T002
  finishes on synthetic data, T008 waits for T002 (R1).
- Phase 2 merged → Phase 3: C (needs `Source::is_live`, `LiveBuffer`, `library::live`) ∥ D (needs `LiveFill`,
  `Container::Hls`, `library::live`).
- Phase 3 merged → Phase 4: D's T031 needs `PlaybackState.live`; T032 before E's T035–T038 land; E can start T034,
  T039, T040 against hand-edited bindings and rebase on T032.
- Phase 3 merged → Phase 4 F (phone) in parallel with D and E: it needs the core crates only (player, sync, audio, yt,
  library), not `crates/session`; it builds against the merged branch through `[patch]`.
- Phases 2–4 → Phase 5; T055 only after T052 and T051 are green.

## Parallel examples

- Phase 2: A on `crates/audio` + `crates/sync/src/{hls,ts,live}.rs`, B on `crates/yt` + `crates/library` at once.
- Phase 3: C on `crates/player`, D on `crates/session` + `crates/sync/src/downloader.rs` at once.
- Phase 4: D on `crates/session`, E on `ui/`, F on `../mixtape-android` at once.

## Implementation strategy

MVP = Phases 1–3 (US1 + US3 + the player's US2 rules): the broadcast plays, ends and recovers; the UI shows an empty
timeline until Phase 4. Phase 4 completes US2/US4/US5 on the PC and US6 on the phone. Release (both apps together)
only after Phase 5.

## Analyze (2026-12-10)

`/speckit-analyze` over spec, plan and tasks: 0 critical, 0 high. Fixed in place: US3.2 «resumes at the live edge»
vs. the fill continuing from the old sequence (plan rule + T010 case added); SC-002's end-to-end frame count had no
single test (T010 now decodes the filled buffer across a 403/retarget); `LIVE_NOT_AHEAD` would have made the session
agent depend on the player agent in the same phase (now a session-local reason); «source id live at its end» was vague
(`Inner.live_id`); `EXPIRY_MARGIN` undefined in the spec (10 min); FR-017 had no gating task (superseded: the phone is now in scope, see the second pass); US4.1's manual blend out of live had no test (T023). Accepted as house style: gate/bindings/i18n tasks inside
agent phases carry no story label; research/data model/contracts live in plan.md. Coverage: FR-001…FR-018 and
SC-001…SC-004 all map to ≥ 1 task (SC-001 is the owner's live check, now T056).

### Second pass (2026-12-10, after the owner's answers)

Owner: Q1, Q3, Q5 confirmed, Q4 kept, Q2 changed (phone in scope). Added US6, FR-019…FR-022, SC-005, the plan's
«Phone» section and Phase 4 F (T043–T051); the PC's carry refusal is dropped (both devices play live). `/speckit-analyze`
rerun: 0 critical, 0 high. Fixed: the PC carry refusal still in FR-015 / US4.5 / plan / T031 after the phone came into
scope (now «carried at position 0»); FR-019's «next client» rule had no test (T014); T002 did not capture per-client
answers needed to decide R6; the bridge contract path and the phone's UI test runner were unnamed (now
`specs/001-prototype/contracts/media-bridge.md`, `pnpm test:ui`); the release order could ship the phone on an HLS tag
without its provider branch (T055 moves the tag and drops the `[patch]` in one commit after T051/T052). Coverage:
FR-001…FR-022 and SC-001…SC-005 all map to ≥ 1 task (SC-005: T056). Accepted: US6.2 (service stays foreground) needs
no code — `Snapshot.active` already covers loading/buffering — and is checked live (T056).
