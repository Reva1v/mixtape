# Plan: Sleep timer

Spec: [spec.md](spec.md). The phone's interface: mixtape-android spec 022, against the tag below.

## Interfaces

- `crates/audio` (shared): a sleep fader in the output stage, separate from the user volume.
  - `output::Shared` gains `fade_target: AtomicU32` (f32 bits, 0…1) and `fade_frames: AtomicU32` (ramp length); the
    callback moves its own `fader` linearly towards the target over that many frames and multiplies the sample gain by
    `volume_curve(fader)`, so the loudness falls evenly. No allocation or lock in the callback (as today).
  - `Engine::set_fader(level: f32, ms: u32)` → `Command::Fader { level, ms }`; the engine keeps the target and
    re-applies it when the output is reopened after a device error.
  - Rule: `Play` (resume from pause) sets the fader to 1.0 instantly before audio flows; `Load`, crossfades and
    gapless transitions leave it alone.
- `crates/player/src/sleep.rs` (new, pure, `pub mod sleep`, re-exported):
  - `SleepRequest` (serde, ts-rs, `tag = "kind"`): `After { minutes: u32 }` | `EndOfTrack`.
  - `SleepView` (serde, ts-rs, camelCase): `kind: SleepKind { After, EndOfTrack }`, `minutes: Option<u32>`,
    `deadline_ms: Option<u64>`, `fade_start_ms: Option<u64>` (unix ms), `fading: bool`.
  - `SleepTimer` state machine on an injected clock (unix ms): `arm(req, now, has_track) -> AppResult<SleepView>`
    (minutes 1…=720; `EndOfTrack` needs a track), `cancel()`, `view()`, `tick(now, playing) -> Vec<SleepAction>`,
    `next_wake(now) -> Option<u64>`, `blocks_successor() -> bool`, `on_track_end(completed, is_current) ->
    EndDecision { Continue, StopOnNext }`, `on_play(now) -> Option<SleepAction>` (re-fade during the fade window).
  - `SleepAction`: `StartFade { ms }`, `Refade { ms }`, `Restore` (fader to 1 over 1 s), `Pause` (with fade done),
    `PauseNow` (deadline long passed: slept PC), `Clear`.
  - Constants: `FADE_MS = 30_000` (half the timer if shorter), `MAX_MINUTES = 720`, `LATE_MS = 5_000` (past the
    deadline by more than this means the PC slept: pause without fade), `TICK_MAX = 1 s`.
- `crates/player/src/player.rs`:
  - `Inner.sleep: SleepTimer`; a `player-sleep` thread started in `Player::start`, waiting on a `Condvar` for
    `min(next_wake, TICK_MAX)` while armed and indefinitely when not (no wake-ups without a timer).
  - `pub fn set_sleep(&self, req: SleepRequest) -> AppResult<SleepView>`, `pub fn cancel_sleep(&self)`,
    `pub fn sleep(&self) -> Option<SleepView>`.
  - `PlaybackState.sleep: Option<SleepView>` (`#[ts(optional)]`, `#[serde(default)]`), emitted on arm, cancel, fade
    start and end only.
  - `refresh_next`: while `blocks_successor()`, hands the engine `set_next(None)` (arming clears a successor already
    lined up); `NeedNext` is answered the same way.
  - `Ended { completed: true }` of the current track with `StopOnNext`: advance the queue, load the next item paused at
    0 (`load_track(id, 0, false)`), status `Paused`, clear the timer, `QueueChanged`, save the snapshot; no next item:
    today's idle path, timer cleared.
  - `play()`: `engine.play()` resets the fader; `on_play` may answer `Refade`, sent right after.
  - `shutdown()` drops the timer; `Session::handoff_out` calls `cancel_sleep()` before pausing; nothing goes into
    `Snapshot`.
- `crates/session/src/commands/player.rs` (PC IPC, mirrored by the phone with the same names and payloads):
  - `player_sleep_set(request: SleepRequest) -> SleepView`
  - `player_sleep_cancel()`
  - no new event: the state travels in `PlaybackState` over the existing `player_subscribe` channel.
- `src-tauri/src/lib.rs`: registers both commands; ts-rs exports `SleepRequest`, `SleepView`, `SleepKind`.
- `ui`:
  - `ui/src/lib/stores/player.svelte.ts`: copies `sleep` from the state; `sleepRemaining(now)` (after: deadline − now;
    end of track: duration − live position); `setSleep(req)`, `cancelSleep()`.
  - `ui/src/lib/ui/SleepTimer.svelte` (new): moon icon button with the remaining time while armed (ticks once a second
    only while armed), opening the menu: 15 / 30 / 45 / 60 min, «Custom…», «Until end of track» (disabled without a
    track), «Turn off timer» (when armed); the current choice is marked. «Custom…» opens a small `Modal` with a
    minutes field (1–720, digits only, Enter starts).
  - Placed in `MiniPlayer.svelte` (player bar, next to queue/lyrics) and `FullscreenPlayer.svelte`.
  - `ui/src/lib/stores/hotkeys.ts`: `KeyZ` opens the timer menu; listed in the shortcuts dialog.
  - `ui/src/lib/i18n/{en,ru,uk}`: the strings (`t.sleep.*`), plural-aware minutes.

## Rules

- Fade start = deadline − min(`FADE_MS`, timer length / 2). At fade start: `set_fader(0.0, deadline − now)`, view
  `fading = true`. At the deadline: `pause()` (saves the snapshot), then the timer clears; the fader stays at 0 until
  the next `Play` resets it, so the pause ramp never blips at full volume.
- Already paused at fade start or deadline: no fader change, the timer just clears at the deadline.
- `tick` more than `LATE_MS` after the deadline (the PC slept): `PauseNow` without a fade.
- Cancel or replace during the fade: `set_fader(1.0, 1000)`.
- Manual pause keeps the timer; Play inside the fade window re-fades from full over `deadline − now`.
- «End of track» never fades and never sets the fader; it applies to whatever track is current when a natural end
  comes; an end by skip, stop or error (`completed: false`) keeps it armed.
- Events to the UI stay ≤10 Hz: the timer adds at most four state emits per run.

## Android tag

The phone pins every `mixtape-*` crate to one tag (now `v0.8.0`). This feature changes `mixtape-audio` (fader),
`mixtape-player` (timer, `PlaybackState.sleep`) and nothing else; the phone needs the first PC tag that ships it
(planned `v0.9.0`; if 007 ships first, the tag after it) and bumps all `mixtape-*` deps together. `PlaybackState` gains
a field: any struct literal in the phone without `..Default::default()` must add it (022's first task).

## Constitution

I: one sleeping thread, woken at most once a second only while a timer is armed; the fader is two atomics read once per
callback. II: one button with a live countdown; the menu and the custom dialog are keyboard-reachable, with a hotkey;
states: off, armed, fading, end-of-track, disabled without a track. III, IV, VI: not touched. V: no dependency;
the timer sits in the shared player so the phone has no copy.

## Risks

- R1: the fade in perceptual steps may sound uneven on some tracks; the curve is one function (`volume_curve`), tuned
  after the owner's check.
- R2: Android may suspend the process while the screen is off; the playing foreground service keeps threads alive,
  but 022 must check it on the device.
- R3: a phone build that constructs `PlaybackState` literally breaks at the tag bump (see Android tag).

## Tests

- `crates/audio` (fake output `Output::fake`): the fader reaches 0 after exactly the asked frames; the user volume
  changes during the fade and the fader is unaffected; `set_fader(1.0, 0)` is instant; `Play` from pause resets it to
  1.0; a reopened output keeps the target; `Load` does not reset it.
- `crates/player/src/sleep.rs` (fake clock): each preset gives deadline and fade start (15 min → 14:30 / 15:00);
  minutes 0 and 721 rejected, 1 and 720 accepted (1 min fades over 30 s); `EndOfTrack` without a track rejected;
  `tick` before fade start → nothing, at fade start → `StartFade` once (not again on the next tick), at the deadline →
  `Pause` then cleared; paused at the deadline → `Clear` only; deadline + 6 s → `PauseNow`; cancel and replace during
  the fade → `Restore`; `on_play` inside the fade window → `Refade` with the time left, outside → none;
  `blocks_successor` only for `EndOfTrack`; `on_track_end` completed+current → `StopOnNext`, not completed → `Continue`,
  not current → `Continue`; `next_wake` never later than fade start or deadline; view fields for each state.
- `crates/player` (`PlaybackState` serde): old JSON without `sleep` reads `None`; the field is skipped when `None`.
- `crates/session`: `player_sleep_set` with bad minutes returns `ErrorKind::Invalid` with a translated message; `player_sleep_cancel` without a timer is a no-op.
- `ui` (vitest): `sleepRemaining` for after / end-of-track / none; time format `mm:ss` and `h:mm:ss`; custom input
  bounds 0, 1, 720, 721, empty, letters; the menu shows «Turn off timer» only when armed and disables «Until end of
  track» without a track.
- Live, owner: the checks of SC-004 on the PC; the phone's in 022.
