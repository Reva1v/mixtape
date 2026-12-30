# Tasks: Equalizer

**Input**: [spec.md](spec.md), [plan.md](plan.md), [decisions.md](decisions.md)

**Tests**: required for every behaviour, edge cases included (owner's rule). Headless only: `Renderer`, `Output::fake`, pure
modules, `svelte/server`; nothing opens a window or a device, plays sound or uses the network (except T022's script, run
once by hand). Listening is the owner's.

**Agents** (worktrees off the feature branch; each checks only its own trees: `cargo check/test/clippy -p <crate>` with
`--all-targets -- -D warnings`, or `pnpm --dir ui check`/`test`; no workspace build):

| Agent | Type | Files | Tasks | Wave |
| --- | --- | --- | --- | --- |
| **F** contract | `sonnet-5.6-medium` | types and stubs in every crate, bindings, golden file | T002–T006 (5) | 0 |
| **A** sound | `sonnet-5.6-high` | `crates/audio/src/{eq,eq_stage,output,engine}.rs` | T007–T015 (9) | 1 |
| **B** data and analysis | `sonnet-5.6-medium` | `crates/audio/src/{spectrum,eq_text}.rs`, `crates/headphones`, `scripts/update-opra.ps1`, notices | T016–T024 (9) | 1 |
| **U** curve | `sonnet-5.6-high` | `ui/src/lib/eq/*`, `ui/src/lib/stores/eq.svelte.ts`, `ui/src/lib/ui/eq/{EqCurve,EqSpectrum}.svelte` | T025–T031 (7) | 1 |
| **S** session | `sonnet-5.6-medium` | `crates/player`, `crates/session`, `src-tauri/capabilities` | T032–T038 (7) | 2 |
| **V** panel | `sonnet-5.6-medium` | the other `ui/src/lib/ui/eq/*`, i18n, buttons, Settings, hotkey, mock | T039–T048 (10) | 2 |

F is merged before wave 1; A, B, U before wave 2. Files are disjoint inside a wave: in `crates/audio` F declares all modules in
`lib.rs`, so A and B never touch it. The interfaces in the plan are fixed; an agent that must change one stops and reports.

## Format: `[ID] [P?] [Story] Description`

## Phase 1: Setup (orchestrator)

- [X] T001 Merge check: `014-live-streams` is in `main`. Branch `018-equalizer`; copy `spec.md`, `plan.md`, `tasks.md` into
  `specs/018-equalizer/`, set `.specify/feature.json`; one worktree per agent of a wave

## Phase 2: Agent F — contract (blocks everything)

- [X] T002 `crates/audio/src/lib.rs` (`mod eq, eq_stage, eq_presets, eq_text, spectrum`, public re-exports) and those files
  with the plan's public types, constants and signatures; `sane()` and `device_key()` implemented, the rest stubs
  (neutral values, no `todo!`). Tests: JSON shape of every exported type; `sane` on NaN, ±∞, below and above each limit; `device_key`:
  «Speakers (2- FiiO K11)» = «Speakers (FiiO K11)», «2- X», spaces, empty, a name with a real «2-» inside kept
- [X] T003 `crates/audio/src/eq_presets.rs`: the eight presets of the plan's table. Tests: ids unique, five bands each, every band
  passes `sane`, `flat` all zero
- [X] T004 `specs/018-equalizer/golden.py` (independent RBJ in Python) and its output
  `crates/audio/tests/fixtures/eq_golden.json` (plan «Tests»: 12 band sets incl. each type alone, each preset with boost, a
  10-band profile, extremes Q 0.1/20 and ±24 dB, a band above 0.45 of 16 kHz; 5 rates incl. 16 000; 64 frequencies;
  headroom). Deterministic: a second run gives the same bytes
- [X] T005 Stubs that compile across crates: `Engine::{set_eq, set_eq_compare, set_spectrum}`, `EngineEvent::Output`,
  `default_output`, `Player::*`, `PlayerEvent::Output` with a match arm everywhere; `crates/headphones` skeleton (Cargo.toml,
  API returning empty) in the workspace; all commands of the plan as stubs in `crates/session/src/commands/{eq,headphones}.rs`,
  `lib.rs` handler, `build.rs`, `src-tauri/capabilities/default.json`. Test: `COMMANDS`, the handler and the capability file agree for the new
  commands. One `cargo check --workspace --all-targets` is allowed here (F is alone)
- [X] T006 ts-rs bindings generated (`EqBand`, `BandKind`, `EqSettings`, `EqPreset`, `OutputCorrection`, `ProfileRef`, `EqOutput`,
  `EqView`, `SpectrumFrames`, `HeadphoneModel`, `HeadphoneProfile`), `ui/src/lib/ipc/eq.ts` with a typed call per command. Gates: tests of the touched
  crates, `pnpm --dir ui check`

**Checkpoint**: everything compiles, nothing changes for the user.

## Phase 3: Agent A — sound (US1, US3, US6) — hard: DSP and renderer

- [X] T007 [US1] `crates/audio/src/eq.rs`: RBJ coefficients (f64), `ChainSpec::new`, `response_db`, `headroom_db`. Tests: golden
  ≤ 1e-4 dB; a band ≥ 0.45 of the rate, with `on: false` or 0 dB does not count; more than 32 bands cut; all bands off =
  `is_flat`; headroom ≤ 0, finite for 12 × +24 dB
- [X] T008 [US3] `crates/audio/src/eq.rs`: `loudness_db`, `EqState::spec` (off, compare, correction by device key and strength). Tests:
  the plan's loudness column ±0.1 dB; compare gain ≤ 0 for 1 000 random curves; compare while off = flat; unknown device or `""` → his curve
  only; strength 0 / 0.5 / 1 / NaN
- [X] T009 [US1] `crates/audio/src/eq_stage.rs`: chains, `frame`, `reset`, `settle`, non-finite recovery. Tests: impulse
  response vs `response_db` ≤ 0.01 dB at 44.1/48/96/192 kHz; flat bit-exact; stability (random settings, 10 s of noise, then silence → exactly 0
  after `settle`); NaN and ∞ in → next frames finite; limiter only on a non-flat path
- [X] T010 [US1] `eq_stage.rs`: `poll`, crossfade, newest wins, silent take-over. Tests: click test for gain, frequency, preset, off,
  compare, 1 → 12 bands, 24 phases, < −90 dBFS above 6 kHz; level ≤ +0.5 dB over the louder side; the last fade frame equals the new
  path exactly, also to flat at full scale; 500 updates in 1 s end on the last; same spec again starts no fade
- [X] T011 [US1] `crates/audio/src/output.rs`: stage in `Renderer` (plan «Audio-thread rules» 2–5), `Output` fields, `open(…, &EqState)`,
  device name, `fake`. Tests: all existing renderer tests unchanged; bit-exact against a test-only copy of the old loop
  (pause, flush, volume and fader moving); flush and starvation leave zero state; bass tail does not leak over a seek; one buffer = many
  small buffers; mono and 6 channels
- [X] T012 [US4] `output.rs`: the tap (`Shared.tap`, mono pre-EQ, dropped when full). Tests: off → nothing written; on → equals the
  input regardless of volume and curve; a full tap changes nothing in the sound; discarded frames are not tapped
- [X] T013 [US1] No-allocation test: counting allocator (`#[cfg(test)]`, thread-local) around `render`: plain, 32 bands, during a fade,
  flush, starvation, tap on, queue full. Count is 0 in each
- [X] T014 [US1][US6] `crates/audio/src/engine.rs`: `Command::{Eq, EqCompare, Spectrum}`, `eq_dirty`, `sync_eq` (rule 7), `Opener` with
  `&EqState`, `EngineEvent::Output`, `default_output`. Tests with the fake device: reopen at another name and rate → right correction in the
  first frame; change while suspended, while closed, while paused → in force from the first resumed frame; full queue retried; many commands
  in one turn → one spec; `Output` once per open
- [X] T015 [US1][US4] `engine.rs`: spectrum subscription (analyser per output, `next_wait` cap, off when paused or without a sink) against the
  `SpectrumAnalyser` interface; EQ over gapless, crossfade, smart transition and the live fixture. Tests: gapless with EQ = one stream
  through the chain; ≤ 10 messages/s over simulated time; sink removed, paused, stopped → tap off; wakeups with the panel closed as before
  (existing `wakes_rarely…` passes). Gates: `cargo test -p mixtape-audio`, clippy; `#[ignore]` speed tests written, not run

**Checkpoint**: the core works and is measured without a UI.

## Phase 4: Agent B — analysis, headphones, text (US4, US6, US7), parallel with A

- [X] T016 [P] [US4] `crates/audio/src/spectrum.rs`: `SpectrumAnalyser` (window by rate, 96 bands, interpolation where a band is
  narrower than a bin, tilt, scaling). Tests: sines at 30, 100, 1 000, 10 000 Hz peak in their band at 44.1/48/96/192 kHz; silence → 0;
  full scale ≤ 255; pink noise level within ±3 dB across bands 50 Hz–10 kHz
- [X] T017 [US4] `spectrum.rs`: `take` pacing. Tests in simulated time: ≥ 100 ms between messages, ≈ 30 frames/s, at most 4 frames
  (the oldest dropped), irregular and empty pushes, nothing before the first full window except zero-padded frames
- [X] T018 [P] [US6] `crates/headphones/examples/build_opra.rs` and the logic in `src/import.rs`: jsonl → `opra.tsv` (plan «Headphone
  database»). Tests on a 20-line fixture: low-pass profile dropped, zero-gain band dropped, duplicate dropped, orphan product or vendor
  skipped with a count, tab/newline in a name replaced, output sorted and identical on a second run
- [X] T019 [US6] `crates/headphones/src/lib.rs`: `search`, `profiles`, `snapshot`. Tests: «zero red», «HD600» and «hd 600», vendor
  only, empty → nothing, one letter, 1 000 characters, Cyrillic; ordering; limit; unknown id; numbering of equal labels; profile order;
  a damaged line is skipped, not a panic
- [X] T020 [US6] `scripts/update-opra.ps1`: download to a temp folder, build, counts, refuse a drop over 5 %, clean up; parameters `-Source
  <file>` (offline run) and `-Force`
- [X] T021 [US6] Offline run of T020 on a fixture file: good, truncated and shrunken input (refused, the old file untouched)
- [X] T022 [US6] Run the script once, commit `crates/headphones/data/opra.tsv` and `data/README.md` (source, date, licence, changes).
  Tests over the real file: every line parses, every band passes the limits of the plan, every profile has an author, counts = header, file < 4 MB; `#[ignore]`
  release test: search < 50 ms
- [X] T023 [US6] `THIRD-PARTY-NOTICES.md` section «Bundled data» (plan «Licence»); logo into `ui/src/assets/opra.png`
- [X] T024 [P] [US7] `crates/audio/src/eq_text.rs`: `parse`, `format`. Tests: AutoEq sample, `OFF`, decimal comma, missing number, `LS`/`HS`
  without Q (0.71), `LS 12dB` and unknown types reported as skipped, CRLF, junk, > 64 KiB refused, 200 filters cut to 20, `NaN`, format →
  parse equal. Gates: tests and clippy of `mixtape-headphones`, `cargo test -p mixtape-audio spectrum eq_text`

## Phase 5: Agent U — curve editor (US1, US4, US5), parallel with A and B — hard: gestures and drawing

- [X] T025 [P] [US1] `ui/src/lib/eq/curve.ts`: response, headroom, audible, scales, SVG path. Tests: golden file ≤ 1e-3 dB at
  every rate; x/y scales invert; scale grows to ±24 when a dot or the curve passes 12; empty curve = straight line
- [X] T026 [US1] `ui/src/lib/eq/edit.ts`: move, nudge, limits, `valueText`, `History`. Tests: every key of the plan's table; ±12 by
  dragging, ±24 by field; simple view ignores sideways; one drag = one step; 51 steps drop the first; redo cleared by a new edit; value text in EN/UK/RU
  incl. minus and zero
- [X] T027 [US5] `edit.ts`: add, remove, set type/frequency/Q/on, wheel. Tests: 13th band refused; removing the last band; selection after a
  removal; rubbish in a field keeps the old value; editing a built-in preset → `preset: null`
- [X] T028 [US1][US2][US3] `ui/src/lib/stores/eq.svelte.ts` (plan interface). Tests with a fake `invoke` and fake timers: ≤ 1 `eq_apply` per 33 ms
  with the last value always sent; `eq_save` only on commit, in order, only the newest waiting one; failed save → toast, state kept; edit
  while off turns on; own presets add/rename/delete/50 limit/empty name; `eq:output` updates the rate; compare released on close and blur;
  reopening re-reads the settings
- [X] T029 [US1][US5] `ui/src/lib/ui/eq/EqCurve.svelte`: SVG curve, correction line, dots, pointer capture, Shift, double-click, Alt+click, wheel,
  menu, keyboard with `stopPropagation` only for handled keys. Tests (SSR + handler functions): roles and values of the dots, no sideways
  cursor in simple view, hollow dot out of range, a handled key is stopped, Space and K pass through
- [X] T030 [P] [US4] `ui/src/lib/eq/spectrum.ts`: `FramePlayer`. Tests: interpolation between frames, 100 ms delay, late and missing messages
  (falls to 0, no jump), 1–4 frames per message, release time
- [X] T031 [US4] `ui/src/lib/ui/eq/EqSpectrum.svelte`: canvas, one animation loop, subscription effect (plan «Spectrum»), curve added to the
  bands, reduced motion default. Tests of the pure «should subscribe» function: closed, hidden, paused, switched off, reduced motion; cleanup calls stop
  once. Gates: `pnpm --dir ui check`, `test`

## Phase 6: Agent S — session (US1, US2, US6), wave 2

- [X] T032 [US1] `crates/player/src/player.rs`: real pass-throughs, `PlayerEvent::Output` (also in preview). Test: `EngineEvent::Output` →
  one player event, state untouched
- [X] T033 [US1][US2] `crates/session/src/commands/eq.rs`: `EqSettings` load and sanitise (plan). Tests: table of bad inputs (too many
  bands, NaN, names, 51 presets, 33 outputs, duplicate outputs, unknown preset); damaged and newer-version JSON → defaults, stored value not
  overwritten; round-trip
- [X] T034 [US1] `eq_get`, `eq_apply`, `eq_save`, `eq_compare`. Tests: apply writes nothing to the database, save does not
  touch the engine, get without an output → `None`, mapping to `EqConfig` (correction off, strength)
- [X] T035 [US1][US6] `crates/session/src/state.rs`: settings applied in `engine()` and `handoff_in()`; `events.rs`: `eq:output`. Tests: event JSON; a
  value saved by «the other app» is used at the next hand-off (temp db)
- [X] T036 [US4] `eq_spectrum`, `eq_spectrum_stop`. Tests: a second channel replaces the first; stop twice; no engine running → no error, and the
  engine is not started
- [X] T037 [US6] `crates/session/src/commands/headphones.rs`: search, profiles, `eq_credit_open` (two fixed URLs, `explorer.exe` by
  full path like `open_in_explorer`). Tests: mapping to `EqBand`, limit 50, the URL table; nothing is launched in tests
- [X] T038 [US7] `eq_text_parse`, `eq_text_format`. Gates: `cargo test -p mixtape-player -p mixtape-session`, clippy for both, bindings
  unchanged against T006

## Phase 7: Agent V — panel (US1–US3, US5–US7), wave 2, parallel with S

- [X] T039 [US1] i18n `ui/src/lib/i18n/{en,uk,ru}/eq.ts` and the `index.ts` files, texts of the plan's table (skill `i18n-keys`). Test: same keys in
  the three languages, plural forms 1/2/5/11/21
- [X] T040 [US1] `EqPanel.svelte` and its mount in `App.svelte`: layout, focus in and back, Esc, switch, expert switch, headroom line, reset, undo
  keys. Tests (SSR): dialog label, headroom text, simple vs expert content, off state
- [X] T041 [US3] Compare button (hold, keyboard, click without hold, every release path). Tests of its small state machine: each path
  ends in «released»
- [X] T042 [US2] `EqPresets.svelte`: chips, «Custom», save through `prompt`, rename and delete in the context menu. Tests: active chip, no
  menu on built-ins
- [X] T043 [US5] `EqBandFields.svelte`: type, frequency, gain, Q, on, delete for the selected dot. Tests: labels, limits, disabled «add» at 12
- [X] T044 [US6] `HeadphonePicker.svelte` and the headphones row: search (150 ms debounce, stale answers dropped), models, profiles, strength, remove,
  attribution. Tests: author larger and before OPRA, both links, empty/none/loading states, no output, answer order
- [X] T045 [US7] `EqImport.svelte`: paste, choice of target (his curve takes at most 12), skipped lines, copy as text. Tests: both targets,
  bad text, more than 12 for the curve
- [X] T046 [US1] Buttons in `MiniPlayer.svelte` and `FullscreenPlayer.svelte`, row in `Settings.svelte`. Tests: present, bright when on, hidden
  class in the narrow island bar
- [X] T047 [US1] `hotkeys.ts` (E, `fullLayoutOnly`, shortcuts list). Tests: toggles, ignored while typing, with Ctrl/Alt and in the mini window
- [X] T048 [US1] `ui/src/lib/ipc/mock.ts`: all commands, moving spectrum, a linked K11 correction, `scene=eq`, `eq=expert|picker|empty`. Gates:
  `pnpm --dir ui check`, `test`

## Phase 8: After merge (orchestrator, once)

- [X] T049 Merge order F → A → B → U → S → V, one by one; then `cargo clippy --workspace --all-targets -- -D warnings`,
  `cargo test --workspace`, `pnpm --dir ui check`/`test` (separate parts, through the hang watchdog)
- [X] T050 Speed tests in release (`--ignored`), the numbers written into this file: SC-004 (32 bands ≤ 1 %, in a fade ≤ 2 %, one spectrum frame
  ≤ 0.3 ms), SC-007
- [X] T051 Mutation check (skill `mutation-check`): `eq.rs`, `eq_stage.rs`, `spectrum.rs`, `edit.ts`, session sanitising; close survivors with
  tests
- [X] T052 Code review of the diff by `opus-5.6-medium`, focus on the callback rules
- [X] T053 (2026-12-26: screenshots checked, nothing cut; 2026-12-30: the 60 fps check while dragging closed by the owner's word, not measured) Screenshots from the mock (skill `ui-screenshots`), 3 languages: simple, expert, picker, over the full-screen player, 940×600, the
  island's narrow frame, reduced motion; 60 fps check while dragging. Then `show-whats-new` for the owner
- [X] T054 (closed by the owner 2026-12-25) Owner listens (no agent plays sound), on a build started when he agrees: dragging and presets on bass-heavy music, compare, seek, crossfade
  and smart transition, live broadcast, K11 ↔ another output, Zero Red profiles and strength (SC-008); preset values corrected from
  his words, `eq_presets.rs`, small steps of about 1 dB
- [X] T055 (2026-12-30: installer 59.2 MB in 0.13.0, 59.9 MB in 0.14.0, +0.7 MB; RAM closed by the owner's word, not measured) RAM with the panel closed and open, installer size (SC-006); `clean-cache` dry run
- [X] T056 Release (skill `mixtape-release`, minor version) and `specs/001-mixtape-mvp/STATUS.md`. Island: OPRA entry in its
  `THIRD-PARTY-NOTICES.md`, `mixtape-sync.ps1 -Accept`, check of the panel in its frame
  Island code (review 2026-12-23): the clean-up of `MixtapeFrame.svelte` must call `plugin:mixtape|eq_spectrum_stop` and
  `plugin:mixtape|eq_compare {on: false}`: a removed frame runs no clean-up of its own, so the engine would keep analysing

## Measured (2026-12-23)

- T049: 2 209 Rust tests and 764 UI tests pass, clippy and svelte-check clean.
- T050: 32 bands 0.77 % of a core, 1.23 % during a permanent fade; headphone search 0.4–14 ms.
- T051, UI part: 46 mutants, 43 caught at first, the other 3 after new tests.
- T051, Rust part: 26 mutants, 25 caught; the one left changes nothing (`.min(0.0)` in the compare gain).
- T052: two reviews (audio core; session and UI), 7 findings fixed, one accepted (plan D8).

## Dependencies

T001 → F (T002–T006) → A (T007–T015) ∥ B (T016–T024) ∥ U (T025–T031) → S (T032–T038) ∥ V (T039–T048) → T049–T056.
Inside A: T007 → T008, T009 → T010 → T011 → T012, T013 → T014 → T015. A's T015 uses B's analyser only through its interface; its
tests that need real frames run after the merge (T049). Inside B: T018 → T020 → T021 → T022; T019 on a fixture before T022.
Inside U: T025, T026 → T027 → T028 → T029; T030 → T031. Inside V: T039, T040 first.

**MVP**: US1–US3 (F, A, U, S without T036–T038, V without T043–T045). Each of US4, US5, US6, US7 can be left out without touching the
rest; if time is short, cut US7 first.

## Coverage

| Requirement | Tasks |
| --- | --- |
| FR-001, FR-003, FR-004 | T009, T011, T015 |
| FR-002 | T002, T007, T008 |
| FR-005 | T010 |
| FR-006 | T011, T013, T052 |
| FR-007, FR-008 | T007, T008, T025, T040, T041 |
| FR-009 | T011, T015 |
| FR-010 | T014, T035 |
| FR-011 | T040, T046, T047 |
| FR-012 | T026, T029, T040, T043 |
| FR-013 | T004, T007, T025 |
| FR-014 | T026, T029, T041, T043 |
| FR-015 | T026, T028, T040 |
| FR-016, FR-017 | T012, T015, T017, T030, T031, T036 |
| FR-018 | T026, T039 |
| FR-019 | T028, T033, T034, T035 |
| FR-020 | T003, T028, T042, T054 |
| FR-021, FR-023 | T018–T022, T037, T044 |
| FR-022 | T022, T023, T044, T056 |
| FR-024 | T024, T038, T045 |
| FR-025 | T002, T016, T019, T024 |
| SC-001, SC-002, SC-003, SC-005 | T009, T010, T013, T028 |
| SC-004, SC-006, SC-007 | T050, T053, T055 |
| SC-008 | T054 |
