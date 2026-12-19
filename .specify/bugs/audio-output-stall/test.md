# Bug Test: a track "plays" with no sound after switching headphones / Bluetooth

- **Slug**: audio-output-stall
- **Tested**: 2026-12-19
- **Status**: verified headless (fake output); no real device, no sound played

## Regression tests (written first, failed before the fix)

Engine (`crates/audio/src/engine.rs`): `a_silent_device_is_reopened_where_it_stopped`,
`a_new_run_after_a_pause_gets_the_grace_period`, `the_first_moments_after_open_are_a_grace_period`,
`a_device_that_stays_dead_is_not_reopened_faster_than_the_startup_limit`.
Guards (pass before and after, mutation-checked): `no_stall_while_paused_or_suspended`, `a_drained_ring_is_not_a_stall`,
`a_frozen_process_is_not_a_stalled_device`, `a_stall_is_noticed_in_time_by_the_sleeping_thread`.
Watch unit tests (`output.rs`, synthetic time): `stall_fires_after_the_limit_only_with_frames_queued`,
`stall_uses_the_startup_limit_until_the_first_frame`, `stall_ignores_inactive_time_and_a_frozen_engine`.

## Results

- `cargo test -p mixtape-audio`: 121 passed, 0 failed, 1 ignored (one unrelated real-time test,
  `streams_while_downloading`, failed once under load during the first full run, passed in 4 reruns).
- `cargo clippy -p mixtape-audio --all-targets -- -D warnings`: clean.
- Hand mutation of 6 conditions (no empty-ring reset, no suspended check, no gap rule, no resume restart, one limit
  instead of two, ignoring `playing`): all caught.

## Not verified

- On a real phone / Bluetooth headset: needs the owner (live check after release).
