# Tasks: Sleep timer

**Input**: [spec.md](spec.md), [plan.md](plan.md)

Every task that adds behaviour adds its tests in the same task, edge cases included; tests never play sound, open
windows or go online. Agents check only their own crates (`cargo check -p` / `cargo test -p`); the workspace gates run
once after the merge. Tasks marked **owner** are live checks the owner runs himself.

## Phase 1: Core (blocking for the UI and the phone)

- [x] T001 [P] `crates/audio/src/output.rs`, `engine.rs`: sleep fader (`Shared.fade_target`, `fade_frames`, callback
  ramp through `volume_curve`), `Engine::set_fader`, `Command::Fader`, re-applied on output reopen, reset by `Play`
  from pause. Tests with `Output::fake`: reaches 0 after exactly the asked frames; volume change mid-fade keeps the
  fader's course; `ms = 0` is instant; `Play` from pause resets to 1.0; `Load` does not; a reopened output keeps the
  target (US1, US3)
- [x] T002 [P] `crates/player/src/sleep.rs` + `pub mod sleep`, re-exports in `lib.rs`: `SleepRequest`, `SleepKind`,
  `SleepView`, `SleepTimer`, `SleepAction`, `EndDecision`, constants; ts-rs derives. Tests (fake clock): presets
  15/30/45/60 → deadline and fade start; minutes 0 and 721 rejected, 1 and 720 accepted, 1 min fades over 30 s;
  `EndOfTrack` without a track rejected; `tick` before fade start nothing, at fade start `StartFade` once, at deadline
  `Pause` then cleared; paused at deadline → `Clear`; deadline + 6 s → `PauseNow`, + 4 s → `Pause`; cancel and
  replace during the fade → `Restore`, before it → no `Restore`; `on_play` in the fade window → `Refade` with the time
  left, outside → none; `blocks_successor` only for `EndOfTrack`; `on_track_end` completed+current → `StopOnNext`,
  not completed or not current → `Continue`; `next_wake` ≤ fade start and ≤ deadline; view for armed, fading,
  end-of-track (US1–US4)
- [x] T003 `crates/player/src/state.rs`, `player.rs`: `PlaybackState.sleep`; `Inner.sleep`; the `player-sleep`
  thread (condvar, no wake-ups when unarmed); `set_sleep`, `cancel_sleep`, `sleep`; `refresh_next` / `NeedNext` hand
  `None` while blocked (arming clears a lined-up successor); `Ended` with `StopOnNext` pauses on the next item;
  `play()` re-fade; `shutdown` drops the timer; `Snapshot` unchanged. Tests: `PlaybackState` JSON without `sleep`
  reads `None` and `None` is not serialized; the thread exits when the player is dropped (weak ref, as
  `player-events`); a pure helper deciding `set_next` (`successor_for(blocks, next)`) gives `None` while blocked (US1,
  US2, US3, SC-003)

## Phase 2: PC IPC and interface

- [x] T004 `crates/session/src/commands/player.rs`, `crates/session/src/state.rs`, `src-tauri/src/lib.rs`:
  `player_sleep_set`, `player_sleep_cancel`, registered; `Session::handoff_out` cancels the timer (FR-007); bindings exported to `ui/src/lib/ipc/bindings`. Tests: bad minutes → `ErrorKind::Invalid` with a
  translated message; cancel without a timer is a no-op (US1, US3, US5)
- [x] T005 `ui/src/lib/stores/player.svelte.ts`: `sleep` copied from the state, `sleepRemaining(now)`, `setSleep`,
  `cancelSleep`; dev mock (`ui/src/lib/ipc/mock.ts`) answers both commands. Vitest: remaining for after,
  end-of-track (duration − live position), none; never negative (US1, US2)
- [x] T006 `ui/src/lib/ui/SleepTimer.svelte` (new), `MiniPlayer.svelte`, `FullscreenPlayer.svelte`,
  `ui/src/lib/stores/hotkeys.ts`, `ui/src/lib/i18n/{en,ru,uk}`: button with countdown (`mm:ss` / `h:mm:ss`, a 1 s
  ticker only while armed), menu with presets, Custom…, Until end of track, Turn off timer; custom `Modal`; `KeyZ`
  and its line in the shortcuts dialog. Vitest: time format at 59:59, 1:00:00, 0:00; custom field bounds 0, 1, 720,
  721, empty, letters; «Turn off timer» only when armed; «Until end of track» disabled without a track; the current
  choice marked (US1–US4)

## Phase 3: Polish and checks

- [x] T007 Workspace gates after the merge: `cargo clippy --workspace -- -D warnings`, `cargo test --workspace`,
  `svelte-check`, vitest; then skill `clean-cache` (dry run first)
- [X] T008 (closed by the owner 2026-12-25) **owner** live on the PC: 15-minute timer with crossfade on (or a 1-minute custom one) fades smoothly and
  pauses, Play resumes at the old volume; «Until end of track» with smart transitions on stops without blending and
  Play starts the next track; cancel during the fade restores the volume (SC-004)
- [x] T009 Release the PC version and tag it (planned `v0.9.0`); hand mixtape-android 022 the tag: bump every
  `mixtape-*` dep together, fix `PlaybackState` literals, mirror `player_sleep_set` / `player_sleep_cancel` (US5)
