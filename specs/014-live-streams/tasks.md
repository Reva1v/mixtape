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

## Format: `[ID] [P?] [Story] Description`

## Phase 1: Setup

- [ ] T001 Branch `014-live-streams` from `main` (orchestrator); agents in worktrees off it (skill `parallel-agents`)
- [ ] T002 (agent B, blocks T007/T008) Capture fixtures with an `#[ignore] live_capture_live_fixtures` test in
  `crates/yt/src/direct.rs` tests (network, run once; scrub URLs' signatures/tokens/cookies to placeholders that keep
  `/itag/<n>/` and `/expire/<n>/`): `crates/yt/tests/fixtures/player_live.json` (direct answer of a live video),
  `ytdlp_live.json` (one `-J` object), `browse_home_live.json` (a shelf with a live card), plus
  `crates/sync/tests/fixtures/live_master.m3u8`, `live_media_234.m3u8`, two consecutive `live_seg_234_*.ts` (or
  whatever container they are) and one muxed `live_seg_91.ts`. Record in the plan's R1/R2 lines: segment container,
  whether plain GETs with `yt.http()` work, and the live card's badge renderer. If segments are not TS, stop and amend
  the plan (R1) before T008

---

## Phase 2: Foundations — `mixtape-audio`, `mixtape-sync` live (A) ∥ `mixtape-yt`, `mixtape-library` (B)

**Goal**: everything US1–US3 need below the player: recognise a broadcast, fetch and decode it.
**Independent test**: crate tests only; a fixture broadcast decodes through `LiveBuffer` to the exact frame count.

### Agent A

- [ ] T003 [P] [US1] `crates/audio/src/live.rs` (new, `pub use` in `lib.rs`): `LiveBuffer`, `LiveReader`, `LiveState`,
  constants `LIVE_START_SEGMENTS = 3`, `LIVE_READ_AHEAD = 16 KiB`, `LIVE_MAX_BUFFER = 4 MiB`, per plan («`crates/audio`»)
- [ ] T004 [US1][US3] Tests in `crates/audio/src/live.rs`: `can_open` false below 3 segments and true at 3 or when
  ended with bytes; `WouldBlock` when drained and open; EOF when ended and drained; failed → the reason through the
  `LiveFailed` io error; trimming keeps the newest 3 segments plus unread bytes; cap 4 MiB drops the oldest; a new
  reader starts 3 segments from the end; `readers()` / `idle_for()` across reader drop; `jump_to_newest`;
  `is_seekable() == false`, `byte_len() == None`
- [ ] T005 [US1] `crates/audio/src/lib.rs`, `decoder.rs`: `SourceOpener::Live`, `Source::live` (`hint_ext "aac"`,
  `crossfade = false`), `Source::is_live`, `Error::Live(String)` (Display = reason); decoder: no `mp4_edit` for live,
  `ready()` by `LIVE_READ_AHEAD`, a dry live read reopens at the newest segment (no `wait_at`), `seek` no-op,
  `pending()` maps `LiveFailed` → `Error::Live`
- [ ] T006 [US1][US3] Tests in `crates/audio/src/decoder.rs`: a `LiveBuffer` fed with ADTS fixture chunks
  (`crates/audio/tests/fixtures/live_*.aac`, produced from T002's segments by `ts::to_adts` once and checked in) decodes
  to the exact frame count with `duration_frames() == None`; `Buffering` (not an error) while short of
  `LIVE_READ_AHEAD`, then continues when a segment is pushed; ended → `next_chunk` false after draining; failed →
  `Error::Live(reason)`; seek is a no-op; a dry reader reopens at the newest segment; `Source::live(..).crossfade` false
- [ ] T007 [P] [US1] `crates/sync/src/hls.rs` (new, pure) per plan + tests: master with audio renditions → itag 234;
  master without → lowest bandwidth; media playlist (relative URIs, `#EXT-X-MEDIA-SEQUENCE`, float `#EXTINF`,
  `#EXT-X-ENDLIST`, unknown tags ignored); malformed → `HlsError`; `plan_fetch`: first join = newest 3, continuation =
  only newer, duplicate reload = `Nothing`, fell behind = `Behind` newest 3, sequence reset = `Behind`;
  `reload_delay` (target; half after an empty reload; ≥ 1 s); T002's real playlists parse
- [ ] T008 [P] [US1] `crates/sync/src/ts.rs` (new, pure) `to_adts` per plan + tests: T002's audio-only segment → ADTS
  frame count; muxed segment → audio only; PES split across packets; adaptation field; PID change in a later segment;
  raw ADTS passthrough; fMP4 / junk → `Unsupported`; trailing partial frame dropped
- [ ] T009 [US1][US3] `crates/sync/src/live.rs` (new) `LiveFill` per plan (playlist loop, master → media once,
  segment retries and skip, `ENDLIST`, expiry/403/404/410 → `on_expired` + `retarget`, `LIVE_STALL`,
  `LIVE_OFFLINE_GIVE_UP`, format failure, `LIVE_IDLE_STOP`; messages via `tr!` in en/uk/ru)
- [ ] T010 [US1][US3] Tests for T009 with a fake HTTP server on 127.0.0.1 (tokio, `start_paused`): 20 fixture
  segments over 3 reloads with one playlist 403 + `retarget` in between pushed in order, none twice, and the buffer
  decoded through `Source::live` (mixtape-audio, `no-device`) gives exactly the sum of the segments' frames (SC-002); `ENDLIST` → `Ended` + `finish`; playlist 403 → one `on_expired`, `retarget` →
  continues at the next sequence; non-overlapping playlist after retarget → newest 3; a segment failing 3× → skipped;
  server down 60 s → `Failed(unreachable)`; down 30 s with the buffer drained, then back → resumes at the newest 3 segments
  without failure; stalled sequence →
  `on_expired`, then offline path; junk segment → `Failed(format)`; no reader 10 s → `Idle`; reloads use the media URL,
  not the master; `cancel` → `Cancelled`
- [ ] T011 `cargo test -p mixtape-audio -p mixtape-sync` and `cargo clippy -p mixtape-audio -p mixtape-sync
  --all-targets -- -D warnings` green

### Agent B

- [ ] T012 [P] [US1] `crates/yt/src/resolver.rs`: `Container::Hls` (`as_str "hls"`), `ResolvedStream::is_live`;
  fix exhaustive `match`es on `Container` in this crate (`chain.rs`, `direct.rs`)
- [ ] T013 [US1][US3] `resolver.rs::parse_info` live branch + `pick_live_format` per plan; tests on
  `ytdlp_live.json`: `Hls`, itag 234, duration 0, expiry from `/expire/`; only muxed m3u8 → lowest `tbr`; no m3u8 →
  `Unavailable`; `live_status: is_upcoming` → today's error; `ytdlp_batch.jsonl` VODs unchanged
- [ ] T014 [US1][US3] `direct.rs::parse_player_with` live branch per plan; tests on `player_live.json` → `Hls` with
  the master URL; `isLive` without `hlsManifestUrl` → `no_direct_url`; `player_ok.json` unchanged; chain test: a
  direct `no_direct_url` for a live id falls through to the yt-dlp tier answering `Hls`
- [ ] T015 [P] [US5] `crates/yt/src/home.rs`: `HomeItem::Live(YtTrack)` by the badge T002 found; tests on
  `browse_home_live.json` (the live card → `Live`, its neighbour stays `Track`) and `browse_home.json` (no `Live`)
- [ ] T016 [P] [US3][US5] `crates/library/migrations/013_live_tracks.sql` + `MIGRATIONS_SLICE` entry;
  `crates/library/src/live.rs` (`set_live`, `is_live`, `live_among`); tests: 12 → 13 keeps data, set true/false/true,
  `live_among` subset, unknown id false
- [ ] T017 `cargo test -p mixtape-yt -p mixtape-library`, `cargo clippy -p mixtape-yt -p mixtape-library
  --all-targets -- -D warnings`

**Checkpoint**: merge A and B to the feature branch; Phase 3 starts.

---

## Phase 3: Player (C) ∥ PC streaming, downloads, Home (D)

**Goal**: US1–US3 work end to end on the PC; US4 rules in the player.
**Independent test**: player tests with a fake live provider; session tests with a fake resolver.

### Agent C — `crates/player`

- [ ] T018 [P] [US2][US5] `crates/player/src/state.rs`: `PlaybackState.live`, `QueueEntry.live`
  (`#[serde(default, skip_serializing_if = "std::ops::Not::not")]`, `#[ts(optional)]`); serde tests: absent when
  false, old JSON without it reads false
- [ ] T019 [US1][US3] `crates/player/src/player.rs`: `load_track` hint from `live::is_live` (never for a track with
  audio on disk), `duration_ms = 0` when live; `open_stream` callback sets `live = src.is_live()`; `request_next` drops
  a live source; `Inner.live_id`; `prefetch.rs` doc (a provider may refuse a non-current live id)
- [ ] T020 [US2] Same file: `seek` ignored while live; `pause` while live → `engine.stop()`, `deferred (id, 0)`,
  position 0, `Paused`; `save_snapshot` position 0 while live
- [ ] T021 [US2][US4] Same file: no `count_play` / `record_end` play count for live (listening log unchanged);
  `set_sleep(EndOfTrack)` refused while live; an armed end-of-track cancelled with `PlayerEvent::Error` when a live
  source opens; `crates/player/src/autoplay.rs` `Facts.last_live` → not due
- [ ] T022 [US5] Same file: `queue_view` fills `QueueEntry.live` from `live::live_among`
- [ ] T023 [US1][US2][US3][US4] Tests in `crates/player` (test sink, fake provider answering `Source::live` over a
  `LiveBuffer`, temp db; no sound): `live` true and duration 0 on open; seek ignored; pause → engine stopped, `deferred
  (id, 0)`, play → `open` again; no `Played` / `record_play` for live, `Listened` still logged after 40 s of positions;
  snapshot position 0; end-of-track refused while live, cancelled (error event) when a live source opens; a live
  successor from `request_next` never reaches the engine; marked-live track opening as a file → `live` false, duration
  from `Started`; unmarked track opening live → `live` true; repeat-one on a live item that ends → re-opened through
  the provider; autoplay not due with a marked-live last item (truth-table rows in `autoplay.rs`); `QueueEntry.live`
  from the mark; «Next» from a live item with crossfade on still uses the short manual blend (US4.1)
- [ ] T024 `cargo test -p mixtape-player`, `cargo clippy -p mixtape-player --all-targets -- -D warnings`

### Agent D — `crates/session`, `crates/sync/src/downloader.rs`

- [ ] T025 [US1][US3] `crates/session/src/streaming.rs`: `Active` enum (`File` / `Live`); `begin` live branch
  (`LIVE_NOT_AHEAD` for a non-current id without a fill; `LiveBuffer` + `LiveFill`; `set_live(true)`; a file answer →
  `set_live(false)`); `open` → `Source::live`; a reused running live slot gives a reader at the live edge
- [ ] T026 [US3] Same file: `finish` for `Live` removes the slot on any end and emits `live:ended` on `Ended`;
  `refresh_url` live branch (Hls → `retarget` without the itag check; file → `buffer.finish()`; error → left to the
  fill's give-up); `drop_unwanted` cancels live fills
- [ ] T027 [US1][US3] Tests in `streaming.rs` with the fake resolver (extend `Fake` to answer `Hls`) and a fake live
  server: non-current `Hls` → `Err(LIVE_NOT_AHEAD)`, no fill, mark set; current → a live source, mark set; a file
  answer clears the mark; `refresh_url` Hls → retargeted, file → buffer ended; a slot ended → next `open` starts a new
  fill
- [ ] T028 [P] [US2] `crates/sync/src/downloader.rs`: `Hls` answer → mark set, job failed «Live broadcasts can't be
  downloaded», no `.part`; file answer clears the mark; tests in `downloader_audio_tests.rs` with the fake resolver
  (the rest of a batch still downloads)
- [ ] T029 [US2][US5] `crates/session/src/commands/mix.rs::track_download`: marked live → error;
  `crates/session/src/commands/home.rs`: `ShelfItem::Track { track, live }`, `HomeItem::Live` stored + marked, other
  cards' `live` from `live_among`; tests (`track_download` on a marked id errors without enqueuing; a feed with a
  `Live` card → `live: true` and the mark; a plain card for a marked id → `live: true`; a plain card never clears it)
- [ ] T030 `cargo test -p mixtape-session -p mixtape-sync`, `cargo clippy -p mixtape-session -p mixtape-sync
  -- -D warnings`, `cargo check -p mixtape`

**Checkpoint**: merge C and D (Phase 3) to the feature branch; Phase 4 starts.

---

## Phase 4: PC integrations (D) ∥ PC UI (E)

### Agent D

- [ ] T031 [US4] `crates/session/src/lastfm.rs` (marked-live `TrackChanged` → `track_changed(id, None, now)`; `State {
  live }` → the same once), `media.rs` (live → one `set_timeline(0, 0)`, no further updates), `commands/carry.rs`
  (refuse while `live` with «Live broadcasts can't be moved to the phone yet»), `events.rs`/emit for `live:ended`;
  tests: no now-playing for a marked-live track, play dropped on `State { live }` (no scrobble), one timeline clear,
  `discord.rs` activity of a live state has `end_ms == None`, carry refused while live and allowed otherwise
- [ ] T032 Regenerate ts-rs bindings (`PlaybackState`, `QueueEntry`, `ShelfItem`) into `ui/src/lib/ipc/bindings/` the
  way the repo does it (before T035–T038 merge)
- [ ] T033 `cargo test -p mixtape-session`, `cargo clippy -p mixtape-session -- -D warnings`, `cargo check -p mixtape`

### Agent E — `ui/`

- [ ] T034 [P] [US2] `ui/src/lib/stores/player.svelte.ts`: mirror `live` (missing → false), `seek`/`scrubTo` no-ops
  while live, `live:ended` → `toasts.push(t.playerToasts.liveEnded)`; `ui/src/lib/ui/LiveBadge.svelte` (new)
- [ ] T035 [US2] `ui/src/lib/ui/Timeline.svelte`, `ui/src/lib/ui/MiniPlayer.svelte`: `LiveBadge` instead of the
  slider / progress while live
- [ ] T036 [US2] `ui/src/lib/stores/hotkeys.ts` (seek keys ignored while live); `ui/src/lib/ui/SleepTimer.svelte` /
  `sleepActions.ts` («until end of track» disabled while live, hint)
- [ ] T037 [US2] `ui/src/lib/ui/trackMenu.ts`: a `live` option hides «Download»; callers pass it (Home card
  `ShelfItem.live`, queue row `QueueEntry.live`, now playing `player.state.live`)
- [ ] T038 [US5] `ui/src/screens/Home.svelte` card and `ui/src/lib/ui/QueuePanel.svelte` row: LIVE pill instead of
  the duration when live
- [ ] T039 [P] i18n (skill `i18n-keys`): `ui/src/lib/i18n/{en,ru,uk}` `player.live`, `playerToasts.liveEnded`,
  `sleep.liveNoEnd` (texts in plan), same shape in all three
- [ ] T040 `ui/src/lib/ipc/mock.ts`: a live Home card «SYNE Radio – 24/7» and a live playing state (`live: true`,
  `durationMs: 0`)
- [ ] T041 [US2][US5] vitest: `LiveBadge` renders; Timeline / MiniPlayer show the badge, not the slider, when live and
  the slider otherwise (`MiniPlayer.test.ts`, `FullscreenPlayer.test.ts`); hotkey seek ignored while live; the sleep
  menu disables end-of-track while live (`SleepTimer.test.ts`); `trackMenu` without «Download» when live, with it
  otherwise (`trackMenu.test.ts`); Home card / queue row pill; the store reads a state without `live` as false
- [ ] T042 `pnpm --dir ui test`, `pnpm --dir ui check`

---

## Phase 5: After merge (orchestrator, once)

- [ ] T043 Workspace `cargo build`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`;
  `pnpm --dir ui test`
- [ ] T044 Mutation check (skill `mutation-check`) on `crates/sync/src/hls.rs`, `crates/sync/src/ts.rs`,
  `crates/audio/src/live.rs`, `LiveFill`'s end/stall/give-up rules, the player's live branches; kill survivors with tests
- [ ] T045 Core tag for the phone (skill `core-release` in `../mixtape-android`) only together with the phone's
  refusal of `Container::Hls` (FR-017): until that task is ready, do not move the phone to a tag containing this
  feature. Follow-ups recorded (not written here): mixtape-android spec «live streams on the phone» whose first task,
  in the same tag bump as this core, makes the phone's `StreamProvider` refuse `Container::Hls` (FR-017) and adds the
  new `match` arms; Droplet Island task for the LIVE badge from `PlaybackState.live` (and a build check of literal
  `PlaybackState` / `ShelfItem` constructions)
- [ ] T046 [US1][US2][US3] Owner's live check (agents play no audio): SC-001 — «SYNE Radio – 24/7» from Home within
  8 s, 2 h without gap/toast, memory growth < 10 MB; pause/play rejoins live; Wi-Fi off 20 s resumes, 90 s → message;
  the badge, no «Download», no end-of-track; Island plays it
- [ ] T047 Skill `clean-cache` (dry run first); release per `mixtape-release` (minor: new feature)

## Dependencies

- T001 → T002 (agent B) → Phase 2: A (T003–T011) ∥ B (T012–T017); A's T003–T006 and T007 may start before T002
  finishes on synthetic data, T008 waits for T002 (R1).
- Phase 2 merged → Phase 3: C (needs `Source::is_live`, `LiveBuffer`, `library::live`) ∥ D (needs `LiveFill`,
  `Container::Hls`, `library::live`).
- Phase 3 merged → Phase 4: D's T031 needs `PlaybackState.live`; T032 before E's T035–T038 land; E can start T034,
  T039, T040 against hand-edited bindings and rebase on T032.
- Phases 2–4 → Phase 5.

## Parallel examples

- Phase 2: A on `crates/audio` + `crates/sync/src/{hls,ts,live}.rs`, B on `crates/yt` + `crates/library` at once.
- Phase 3: C on `crates/player`, D on `crates/session` + `crates/sync/src/downloader.rs` at once.
- Phase 4: D on `crates/session`, E on `ui/` at once.

## Implementation strategy

MVP = Phases 1–3 (US1 + US3 + the player's US2 rules): the broadcast plays, ends and recovers; the UI shows an empty
timeline until Phase 4. Phase 4 completes US2/US4/US5 visibly. Release only after Phase 5.

## Analyze (2026-12-10)

`/speckit-analyze` over spec, plan and tasks: 0 critical, 0 high. Fixed in place: US3.2 «resumes at the live edge»
vs. the fill continuing from the old sequence (plan rule + T010 case added); SC-002's end-to-end frame count had no
single test (T010 now decodes the filled buffer across a 403/retarget); `LIVE_NOT_AHEAD` would have made the session
agent depend on the player agent in the same phase (now a session-local reason); «source id live at its end» was vague
(`Inner.live_id`); `EXPIRY_MARGIN` undefined in the spec (10 min); FR-017 had no gating task (T045 gates the phone
tag); US4.1's manual blend out of live had no test (T023). Accepted as house style: gate/bindings/i18n tasks inside
agent phases carry no story label; research/data model/contracts live in plan.md. Coverage: FR-001…FR-018 and
SC-001…SC-004 all map to ≥ 1 task (SC-001 is the owner's live check, T046).
