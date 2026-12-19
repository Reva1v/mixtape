# Bug Assessment: a track "plays" with no sound after switching headphones / Bluetooth

- **Slug**: audio-output-stall
- **Created**: 2026-12-19
- **Source**: owner report (phone, likely PC too)
- **Verdict**: valid
- **Severity**: high (silence while the UI shows playing; only a restart or a seek fixes it)

## Symptom

After the audio route changes (headphones, Bluetooth), the track shows as playing and the slider moves, but there is
no sound. The phone slider is extrapolated by wall clock in the UI, so it says nothing about the engine.

## Root cause

`crates/audio/src/output.rs` rebuilds the stream only when the cpal error callback sets `Shared::failed`
(everything except Xrun / RealtimeDenied / DeviceChanged). A device that simply stops calling the data callback
without reporting an error (AAudio after a route change, WASAPI endpoint hiccup) is never noticed: `Shared::consumed`
stops, the ring stays full, the engine sleeps and polls, state stays "playing". The only stall check is in
`flush()` (FLUSH_TIMEOUT) and runs on seek/stop only.

`DeviceChanged` stays ignored, justified from cpal 0.18.2 source: its doc says "the stream remains active and no
rebuild is required"; only CoreAudio and PipeWire emit it (WASAPI maps a default-device change to
`StreamInvalidated`/`DeviceNotAvailable`, AAudio maps Disconnected/Unavailable to `DeviceNotAvailable`; both set
`failed`). Treating it as failed would rebuild healthy streams. A route change that does NOT report anything is
exactly the case the watchdog covers.

## Remediation

Callback-stall watchdog in `Output` (`StallWatch`): while the engine is playing, the stream is not suspended, the
ring has queued frames and `consumed` has not advanced for `STALL_AFTER` (1.5 s; callbacks come every 10-40 ms,
Bluetooth buffers up to a few hundred ms), or `STALL_STARTUP` (4 s) if no callback has consumed anything since
open / resume / playback start (Bluetooth start-up latency), the engine logs a warning and takes the `failed` path
(close, reopen, re-prime at the audible position). Reopened output has a fresh watch, so a dead device reopens at
most every `STALL_STARTUP`, above `REOPEN_EVERY`. A gap between engine turns longer than 500 ms (process frozen)
resets the watch. `next_wait` already caps the sleep at `MAX_WAIT` (100 ms) while playing with a device.
Every stream error is logged at warn with its kind.

**Files**: `crates/audio/src/output.rs`, `crates/audio/src/engine.rs`.
**Tests**: headless, fake output (engine.rs tests).

## Risks

- A false positive only costs a re-prime at the audible position (a short gap).
