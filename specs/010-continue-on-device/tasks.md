# Tasks: Continue playback on the other device

**Input**: [spec.md](spec.md), [plan.md](plan.md), [contracts/protocol.md](contracts/protocol.md), [quickstart.md](quickstart.md)

**Tests**: required. Every new behaviour gets tests, edge cases included (owner's rule). No network in tests (`tokio::io::duplex`, `tokio::time::pause`), nothing that opens windows or plays sound. Device and two-machine checks are owner checks (quickstart).

**Agents**: each agent runs `cargo check -p` / `cargo test -p` only for its own crates (CLAUDE.md). The full build, clippy and tests run once after each merge.

## Format: `[ID] [P?] [Story] Description`

## Phase 1: Setup

- [x] T001 Create branch `010-continue-on-device` from `main`; agents work in worktrees off it (skill `parallel-agents`)

---

## Phase 2: Core — shared crates (blocks everything)

Crates `mixtape-sync`, `mixtape-player`, `mixtape-library` only.

- [x] T002 [P] `crates/player/src/queue.rs`: `pub struct QueueParts { items: Vec<(TrackId, Origin)>, current: Option<usize>, repeat, shuffle, original_order: Option<Vec<usize>> /* indices */, context }`, `Queue::to_parts()` and `Queue::from_parts(QueueParts) -> Option<Queue>` (fresh uids; `None` on out-of-range current/order or an order that isn't a permutation)
- [x] T003 [P] Tests in `crates/player/src/queue.rs`: round trip with shuffle on and off, duplicates of one track, empty queue, no current, bad current, order with a repeat or a missing index → `None`; turning shuffle off after `from_parts` restores the original order
- [x] T004 [P] `crates/player/src/player.rs`: `Player::played_ago() -> Option<Duration>` (`None` while Playing/Buffering/Loading; time since status left playing; `None` before anything played) and a `pub fn carry_status(&self) -> (Snapshot, bool, Option<Duration>)` convenience if it avoids a second lock; tests with the existing test player (no sound: the test engine sink)
- [x] T005 `crates/sync/Cargo.toml`: add `mixtape-player.workspace = true` (plan D4); `cargo check -p mixtape-sync`
- [x] T006 `crates/library/src/peer_store.rs`: make the stub upsert used by `merge` callable for a list of `PeerTrack`s (`pub fn store_tracks(tx, &[PeerTrack]) -> Result<()>`, existing tracks untouched, new ones `remote`); `peer_rev` get/set helpers on `settings`; tests: new stub, existing downloaded track not downgraded, repeat call idempotent
- [x] T007 `crates/sync/src/peer/wire.rs`: `REV = 2` (doc: 2 = live connection + transfer); new `Msg` variants per the contract (`watch`, `watching`, `state`, `ping`, `pong`, `transfer`, `transferDone`) and `#[serde(other)] Unknown`; `Session::split() -> (SessionTx<WriteHalf>, SessionRx<ReadHalf>)` keeping per-direction counters
- [x] T008 Tests in `wire.rs`: JSON round trip of every new message; a copy of the rev-1 `Msg` enum parses every frame a rev-1 build sends us (we never send it new ones) and rev-1 frames parse in the new enum; an unknown `t` → `Unknown`; split halves talk both ways concurrently over duplex; a frame replayed on a split half still fails as `BadKey`; existing `the_session_revision_is_the_lower_of_the_two` extended with 2/1, 1/2, 2/2
- [x] T009 `crates/sync/src/peer/exchange.rs`: `serve` accepts `Watch` as the first frame when `rev() >= 2` → answers `Watching { state }` from a `state` callback/argument and returns `Served::Live(Live<S>)`; a client `watch(stream, db, address, state) -> Result<Live<S>, PeerError>`; `PeerError::Outdated` (tr ru/uk/en «на другом устройстве старая версия Mixtape») when `rev() < 2`, raised before any rev-2 frame; both sides store the peer's `rev` (`peer_rev`) after every handshake (exchange, watch, pair); `unpair`/`Served::Unpaired` also clear `peer_play_state`
- [x] T010 Tests in `exchange.rs`: every existing exchange/pair/unpair test green with `REV = 2`; rev-1 client ↔ rev-2 server exchange unchanged (play log + recent searches); rev-2 `watch` against a rev-1 server → `Outdated` and the server saw no unknown frame; `watch` from an unpaired device → `UnknownDevice`; `watch` with a wrong key → `BadKey`; `peer_rev` stored on both sides; unpair clears the remembered state
- [x] T011 New `crates/sync/src/peer/carry.rs` (export in `peer/mod.rs`): `PlayState`, `CarryItem`, `Status`, `Refuse`, `TransferResult` exactly as the contract; constants `MAX_ITEMS = 1000`, `BEFORE = 200`; `from_snapshot(&Snapshot, status, played_ago, tracks: &dyn Fn(&TrackId) -> Option<PeerTrack>, stamp)` (window, original order rebuilt; items whose metadata is missing get a bare `PeerTrack` with the id); `validate(&PlayState) -> Result<(), Refuse>`
- [x] T012 In `carry.rs`: `to_snapshot(state, keep: &dyn Fn(&TrackId) -> bool) -> Result<Snapshot, Refuse>` per the contract (drop unkept, move current to next kept at 0 ms, `Nothing` when none, filter order, drop mix when its seed is dropped, clamp position to duration − 1 s, volume left to the caller); `pub fn is_ytm_id(&TrackId) -> bool` (11-char video id) for hosts' `keep`
- [x] T013 Tests for T011–T012 in `carry.rs`: windowing with 1 / 50 / 3 000 items and current at 0, middle, last (SC-003); shuffle original order inside the window; `validate` each failure (1 001 items, current out of range, order not a permutation, empty id, 65-char id, 1 001-char title); `to_snapshot`: local current dropped → next at 0, all local → `Nothing`, mix dropped with seed, mix kept otherwise, position clamp, repeat/shuffle/context kept; `from_snapshot` → `to_snapshot` with `keep = all` gives the same tracks, order, current and position
- [x] T014 In `carry.rs`: `Remembered { state, heard_at, lost_at, last_at }`, `remember(db, ..)`, `remembered(db)`, `forget(db)` on settings key `peer_play_state`; `hint(remembered, link_up, local_playing, local_last_played, dismissed, now) -> Option<Hint { stamp, track: PeerTrack, position_ms }>` and the position estimate per the contract; `HINT_WINDOW = 12 h`
- [x] T015 Tests for T014: a table where each of the five conditions alone turns the hint off; paused → offered position = `positionMs`; playing then lost → `lastAt` + (lost − heard of that ping), clamped; still up and playing → none; exactly 12 h vs 12 h + 1 ms; local played later → none; dismissed stamp → none, new stamp → offered; remember/remembered round trip in an in-memory DB; forget
- [x] T016 In `carry.rs`: `trait Host` (contract), `enum Out { State(PlayState), Transfer { state, reply: oneshot::Sender<Result<(), TransferFailure>> } }`, `async fn drive(live, host, outbox)`: ping after `PING_EVERY` (30 s) of silence, close after `DEAD_AFTER` (75 s) without a frame, coalesce outgoing states (≤ 1/s, newest wins), answer `transfer` via `host.take_over` (`busy` while an own transfer waits or a take-over runs), match `transferDone` by id, `TRANSFER_TIMEOUT` (10 s) → `TransferFailure::Timeout`, `Unknown` ignored, `host.heard(..)` on `watching`/`state`/`ping` and with `link_up = false` on close
- [x] T017 Tests for T016 over duplex with `tokio::time::pause`: states both ways; 10 states in 100 ms → at most 2 frames and the last state arrives; transfer ok; transfer refused (`nothing`) reaches the sender's reply; no answer → `Timeout` at 10 s; both sides send a transfer at once → both `busy`; ping/pong keep a quiet link up past 75 s; a silent peer → closed at 75 s and `heard(.., false)`; an `Unknown` frame doesn't close; outbox dropped → link closes cleanly
- [x] T018 Test in `exchange.rs` or `carry.rs`: server holding a live link for device A gets a second `watch` from A → the first `drive` ends, the second works (helper `keep_newest` for the host's link slot, pure)
- [x] T019 `cargo test -p mixtape-sync -p mixtape-player -p mixtape-library` and `cargo clippy -p mixtape-sync -p mixtape-player -p mixtape-library --all-targets -- -D warnings` green; `cargo check -p mixtape` (desktop builds on the same crates)

**Checkpoint**: contract fixed; merge to the feature branch, then T020.

- [x] T020 Core tag for the phone (skill `core-release` in `../mixtape-android`): merge core to `main`, tag the next `v0.8.1-android.N` (after `v0.6.0-android.19`/`v0.3.1-android.18`, check `git tag --sort=-v:refname`), push the tag

---

## Phase 3: PC app — `crates/session`, `src-tauri` (US1, US2, US3, US4)

- [x] T021 [US1] New `crates/session/src/commands/carry.rs`: `CarryState` (in `Session`, next to `peer`): live link slot (`keep_newest`), outbox sender, in-flight flag, dismissed stamp, last `CarryStatus`; `#[derive(Serialize, TS)] CarryStatus { paired, peer_name, reachable, peer_outdated, sending }`, `CarryHint { stamp, track, position_ms, peer_name }`, `CarryResult { ok, reason }` with ts-rs export
- [x] T022 [US1] `impl carry::Host` for the PC: `state()` from `Player::snapshot()` + `played_ago()` + track metadata from the library (`PeerTrack` per id) + a stamp (random start, +1 on each change); `take_over()` → validate, `to_snapshot(keep = is_ytm_id || has local file in library)`, `peer_store::store_tracks`, `restore_snapshot(s, true)` keeping the current volume; `heard()` → `carry::remember`, emit `carry:status` / re-evaluate the hint
- [x] T023 [US1] `crates/session/src/commands/peer.rs` `answer`: `Served::Live(live)` → `carry::run_link(st, live)` spawned outside `SERVE_TIMEOUT`; unpairing clears carry state and emits status; registering the new module in `commands/mod.rs` and `generate_handler!`
- [x] T024 [US1] Player-event hook (where the session forwards player events, e.g. `crates/session/src/events.rs`): play / pause / stop / track change / queue change / seek → `Out::State` (coalescing is in `drive`)
- [x] T025 [US1] Command `carry_send()`: reject when not paired / no link / outdated / queue empty / in flight (`ErrorKind::Invalid` with the localised reason); else pause, `Out::Transfer`, await reply; ok → emit `carry:result {ok}`; failure → resume if it was playing, emit `carry:result {reason}` (texts: «Телефон не ответил», «На телефоне нечего играть: локальные файлы не переносятся», «Телефон занят, попробуйте ещё раз», the phone's text)
- [x] T026 [US3] Commands `carry_status()`, `carry_hint() -> Option<CarryHint>` (uses `carry::hint` with the player's state and the stored dismissed stamp), `carry_accept_hint(stamp)` (restore from the remembered state through the same take-over path, no message to the phone), `carry_dismiss_hint(stamp)` (stored in settings so a restart keeps it)
- [x] T027 [US1] `src-tauri/src/tray_menu.rs`: `TrayAction::Continue` → `carry_send` logic; `tray_menu_snapshot` carries `CarryStatus` so the item can show disabled with a reason; test for the action mapping if the file has one
- [x] T028 [US1] Tests in `crates/session/src/commands/carry.rs` with a fake player/host seam (no audio device, no network): send pauses then stays paused on ok; resumes on refusal and on timeout only if it was playing; take-over restores and stores stubs; outdated / unreachable / empty-queue / in-flight rejections; dismissed stamp survives a reload; hint cleared after unpair
- [x] T029 Regenerate ts-rs bindings (`CarryStatus`, `CarryHint`, `CarryResult`, `TrayMenuSnapshot`) into `ui/src/lib/ipc/bindings/` the way the repo does it
- [x] T030 `cargo test -p mixtape-session` and `cargo clippy -p mixtape-session -- -D warnings` green; `cargo check -p mixtape`

---

## Phase 4: PC UI — `ui/` (US1, US2, US3, US4)

- [x] T031 [P] [US1] `ui/src/lib/ipc/carry.ts` (invoke wrappers + event listeners) and the mock in `ui/src/lib/ipc/mock.ts` for dev without Rust
- [x] T032 [P] [US1] Pure `ui/src/lib/stores/carryView.ts`: `button(status, queueEmpty) -> { visible, disabled, label, reason }` («Продолжить на <имя>», «Телефон не на связи: откройте Mixtape на телефоне», «Обновите Mixtape на телефоне», sending), `showHint(hint, { visibleSince, hiddenFor, playing, dismissed })` (cold start or hidden ≥ 5 min; within 15 s of that a late hint still shows)
- [x] T033 [US1] Vitest `ui/src/lib/stores/carryView.test.ts`: every status combination of `button` (not paired → hidden, empty queue, unreachable, outdated, sending, ready); `showHint` at 4:59 vs 5:00 hidden, late hint at 14 s vs 16 s, local playing, dismissed stamp
- [x] T034 [US1] `ui/src/lib/stores/carry.svelte.ts`: status/hint/sending state from events; `send()` with toasts on `carry:result` («Играет на <имя>» / reason)
- [x] T035 [US1] New `ui/src/lib/ui/ContinueButton.svelte` (phone icon, tooltip with the reason when disabled, spinner while sending, focusable) in `ui/src/lib/ui/MiniPlayer.svelte` next to the queue button and in `ui/src/screens/FullscreenPlayer.svelte`; keep `MiniPlayer.test.ts` / `FullscreenPlayer.test.ts` green and add a case that the button renders only when paired
- [x] T036 [US3] New `ui/src/lib/ui/ContinueHint.svelte` above the mini player in `ui/src/App.svelte`: cover, «Играло на <имя> — продолжить?», title and `m:ss`, «Продолжить» / ✕, enter/leave transition; hides on local play
- [x] T037 [US1] `ui/src/lib/trayMenu/TrayMenu.svelte`: «Продолжить на телефоне» item (disabled with reason from the snapshot)
- [x] T038 [US1] Shortcut: pick a free combination in `ui/src/lib/stores/hotkeys.ts` (check the existing list), add it to `ui/src/lib/ui/Shortcuts.svelte`
- [x] T039 [US1] Strings ru/uk/en in `ui/src/lib/i18n/{ru,uk,en}/` (new `carry.ts` + tray entry) with skill `i18n-keys`
- [x] T040 `pnpm -C ui check` and `pnpm -C ui test` green

---

## Phase 5: Phone — repo `../mixtape-android` (US1, US2, US3, US4)

Starts after T020. Paths are relative to `../mixtape-android`.

- [x] T041 [US1] `src-tauri/Cargo.toml`: all eight `mixtape-*` git lines → the T020 tag; `cargo test` in `src-tauri` green
- [x] T042 [US1] Pure lifecycle in new `src-tauri/src/carry.rs`: `fn want_link(visible, playing, stopped_in_background_for: Option<Duration>, on_wifi) -> bool` (visible or playing or stopped < 10 min, and on Wi-Fi) and reconnect backoff (5 s doubling to 60 s, reset on success); tests for every input combination, the 10 min edge, Wi-Fi lost while playing, backoff sequence
- [x] T043 [US1] Live link runner in `src-tauri/src/carry.rs`: when `want_link`, find the PC through `peer.rs` (`addresses`, key reveal/hide around the handshake only), `peer::watch`, `carry::drive`; close when no longer wanted; independent of the 15-minute exchange; `peer.rs` exposes what `carry.rs` needs (`pub(crate)`), nothing else changes there
- [x] T044 [US1] `impl carry::Host` for the phone: `state()` from the player (`events.rs` snapshot path) + metadata; `take_over()` as on the PC (stubs, `restore_snapshot(s, true)`, works with the app in background while `PlaybackService` runs); `heard()` → remember, emit `carry:status`, hint re-evaluation
- [x] T045 [US1] Hooks: visibility from `media.rs` (where `peer::on_visible` is called) and playback status / service start-stop from `events.rs` → lifecycle inputs; player events → `Out::State`; Wi-Fi state from the existing `NetworkWatch`
- [x] T046 [US2] Command `carry_send`: with a link → as the PC; without → dial on demand (all addresses, any network, 8 s budget, `watch` then transfer, close afterwards unless `want_link`); the phone pauses only after the PC was reached and the transfer is sent, resumes on failure; texts «ПК не найден: запустите Mixtape на компьютере», «Обновите Mixtape на ПК», «ПК не ответил»
- [x] T047 [US3] Commands `carry_status`, `carry_hint`, `carry_accept_hint`, `carry_dismiss_hint` (as the PC); register all in `lib.rs`
- [x] T048 [US1] Tests in `src-tauri/src/carry.rs`: send with a fake PC over duplex (ok / refused / timeout → resume), dial-on-demand failure keeps playing, take-over in background path calls the player once, `Outdated` maps to the update text
- [x] T049 [P] [US1] `src/lib/carry.svelte.ts` + pure view helper with vitest (same cases as T033, phone wording «Продолжить на ПК», «ПК не найден…»)
- [x] T050 [US1] New `src/components/ContinueButton.svelte` in `src/components/PlayerSheet.svelte` (top bar) and an entry in the player's ⋯ menu; spinner while dialling
- [x] T051 [US3] New `src/components/ContinueHint.svelte` above `src/components/MiniPlayer.svelte` in `src/App.svelte` (cold start / resume after ≥ 5 min)
- [x] T052 [US1] Strings ru/uk/en in the phone's `src/lib/i18n/` (`i18n-keys`); Rust texts via `tr`
- [x] T053 Phone gates: `cargo test` and `cargo clippy` in `src-tauri`, `svelte-check`, vitest, Kotlin build per that repo's docs; update `docs/STATUS.md` stage table with the tag

---

## Phase 6: Polish, owner checks, releases

- [x] T054 Merge the PC agents' branches into `010-continue-on-device`; full `cargo build`, `cargo clippy --workspace -- -D warnings`, `cargo test --workspace`, `pnpm -C ui check`, `pnpm -C ui test` (one run, after the merge)
- [X] T055 (2026-12-30: `carry::validate`, `track_ok`, `is_ytm_id` and the verdicts exchange: every mutant caught; the rest skipped on 2026-12-30, the owner agreed to cut the list) Mutation check (skill `mutation-check`) of `carry::{validate, to_snapshot, hint, from_snapshot}`, the rev gate in `exchange.rs` and the timers in `drive`, once after the merge
- [x] T056 Update `specs/001-mixtape-mvp/STATUS.md`; run `clean-cache` (dry run first)
- [X] T057 (closed by the owner 2026-12-25) Owner checks quickstart 1–10 (two machines, phone, battery, version mismatch), only with consent and when sound is OK; record results in quickstart.md
- [x] T058 Releases: PC `0.9.0` per `mixtape-release` (`scripts/release.ps1`; `-NoIsland` unless the island moves too), then the phone moves its `mixtape-*` lines from the `-android` tag to `v0.9.0` and releases its next minor via its `scripts/release.ps1`; note in both STATUS files that old/new combinations were checked (T057 step 9)

---

## Dependencies

- T002–T019 block everything; inside: T002–T004 (player) and T006 (library) are independent of T007–T010 (wire/exchange); T011–T018 need T002, T005, T007.
- T020 (tag) blocks Phase 5.
- Phase 3 and Phase 4 run in parallel after the core merge; Phase 4 needs T029's bindings or writes against the contract and regenerates after.
- T054–T055 after Phases 3–4; T057 after T054 and T053; T058 last.

## Parallel plan

- Agent **A — core** (`sonnet-5.5-high`): T002–T019 (crates `player`, `library`, `sync`). Then the orchestrator merges and does T020.
- Agent **B — PC backend** (`sonnet-5.5-high`): T021–T030 (crates `session`, `src-tauri`).
- Agent **C — PC UI** (`sonnet-5.5-medium`): T031–T040 (`ui/` only).
- Agent **D — phone** (`sonnet-5.5-high`): T041–T053 (`../mixtape-android` only), after T020.
- B, C and D run at the same time on disjoint trees.

## Implementation strategy

MVP = core + PC backend + phone backend + both buttons (US1 + US2 + US4). The hint (US3) is the last slice in each app (T026, T036, T047, T051) and can ship in the same release or the next one.
