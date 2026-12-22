# Bug Fix: a track "plays" with no sound after switching headphones / Bluetooth

- **Slug**: audio-output-stall
- **Fixed**: 2026-12-19
- **Assessment**: ./assessment.md
- **Status**: applied

## Summary

Added a callback-stall watchdog. `Output::stalled` (`StallWatch` in `crates/audio/src/output.rs`) reports a stream
that stopped consuming while the engine plays, the stream runs and the ring has frames. `State::check_output` in
`engine.rs` logs a warning and takes the existing `failed` path (close, reopen, re-prime at the audible position).

## Constants

- `STALL_AFTER` 1.5 s: no frames taken after the stream has delivered at least once.
- `STALL_STARTUP` 4 s: the same for a stream that has not consumed anything since open / resume / playback start.
  Above `REOPEN_EVERY`, so a dead device reopens at most every 4 s.
- `STALL_GAP` 500 ms: an engine gap longer than this restarts the watch (frozen process).

Resume, pause, suspend, an empty ring and a new run each restart or reset the count. Every stream error is now logged at
warn with its kind. `DeviceChanged` stays ignored (cpal: stream remains active, only CoreAudio/PipeWire emit it).
