# Tasks: Распознавание треков, которое работает хорошо

- [x] T001 `crates/recognize`: schedule, `window`, `is_silent`, `is_derivative`, `Answers`, `pick_track`, with tests (US1, US3, US4, US2)
- [x] T002 `crates/audio/src/capture.rs`: keep the newest 20 s, with a test (US1)
- [x] T003 `crates/session/src/commands/recognize.rs`: new listen loop; `catalog::first_track` takes the song and uses `pick_track` (US1–US4)
- [x] T004 Workspace gates: clippy, tests, svelte-check
- [x] T005 Bench: «худший» condition through the new listen rules (US1, US3)
- [x] T006 Tag for the phone; mixtape-android: shared crate, listen loop, `first_track`, `Recorder.kt` source and 20 s (US5)
- [x] T007 Phone gates: cargo check/test, Kotlin build
- [x] T008 Releases: PC and phone
- [x] T009 Live: owner checks computer sound, PC microphone, phone (SC-006; closes 002 T006) — confirmed by the owner live 2026-12-09
