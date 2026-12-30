# Tasks: rooms on the phone, core side, and the QR code on the PC

[plan-phone.md](plan-phone.md). Phone tasks: `mixtape-android/specs/030-listening-rooms/tasks.md` (T…). Branch `019-phone-core`.
Tests are part of each task: no sound, no windows, no internet (`no-device`, `127.0.0.1`). An agent tests only its own crates; long commands go
through the watchdog. Who must change a contract of the plan stops and reports.

| Set | Agent | Files | Tasks | When |
|---|---|---|---|---|
| **K** probe | `sonnet-5.6-high` | `crates/room-link/{Cargo.toml,examples/}`, and the phone's T001–T003 | K01 | first, alone |
| **C** core | `sonnet-5.6-high` | `crates/{room,room-app,room-link/src,player,audio,sync}`, `crates/session/`, `Cargo.*`, generated bindings | C01–C10 | after K |
| **Q** PC QR | `sonnet-5.6-medium` | `ui/src/lib/{ipc/room.ts,ipc/mock*.ts,ui/room/*,i18n/*/room.ts}` | Q01–Q03 | with C, against the contract |

## K. Risk first

- [X] K01 `examples/room_host.rs`: `--local <addr>` or n0; prints the invitation (and the address when local), admits everybody, a fixed queue of 3 items whose plan
  runs; prints `joined`, `left`, clock samples; no names and no addresses of others in the output. Test (in `room-link`, 127.0.0.1): a `room::guest::Guest`
  gets in, receives the state and a pong; a wrong secret is refused

## C. Core

- [x] C01 Move `crates/session/src/room/{actor,deck,net,text,tests}.rs` and the view types to `crates/room-app` (plan D1), `tracks_word` with its tests to
  `mixtape-core`. One commit, nothing changes: the moved tests pass as they are, the generated bindings do not differ
- [x] C02 `Shell` and the free functions; `crates/session/src/room.rs` = `Shell` for `Session` + commands; feature `rooms`. Tests with a fake shell: a second `open` is
  refused; `leave` during `open` and during `join` leaves nothing open; a late start of an older turn is dropped; preference off and a running game
  refuse; `ended` is shown once; an open that fails gives the state `none`
- [x] C03 `now_ms` through the actor instead of `Instant`. Tests: a clock that jumps by 10 minutes (sleep) ends a guest away for over 2 minutes; one that stands still neither
  ends the room nor panics
- [x] C04 `crates/room/src/guest.rs`: `Press::Aside`, `Press::Back`. Tests: Aside with full rights sends no `Ask`; while loading, away, with an unavailable track, twice in a row;
  Back while the room plays → jumps to the common place; while the room is paused → stays paused and sends no `Ask`; Back without Aside →
  nothing; Toggle after Aside behaves as today; a track change during Aside → Back loads the new track
- [x] C05 `crates/audio` + `crates/player`: mute (plan D2). Tests with the fake output: silence after the ramp while the position goes on; gapless change, a seek and a reopened output
  stay muted; volume and sleep fader untouched, also a fade that runs meanwhile; not in the snapshot; no play and no listen while muted, counting goes on after
- [x] C06 `room-app`: `system_pause`, `system_resume`, `unhold`, `held` in the view. Tests (two players, real link): held host → the guest's plan plays on and the
  next track comes; host alone → `false`; before admission → `false`; a paused room → `false` for the host, `true` for an admitted guest (never `false` for him: also host loading, his sleep timer), who stays silent until the call ends; the last guest leaves, the room
  ends, a guest presses pause while held → paused, then unmuted, never audible; own pause while held pauses the room; sleep timer while held; no room → `false`
- [x] C07 `network_changed` (plan D3). Tests: the guest's clock is reset; ten calls in a second do no harm; after the end nothing happens; a cut link comes back without
  a new admission
- [x] C11 silence rule (plan D3, «Silence rule»): over 25 s without a message the side drops the link, the guest dials again, the host keeps the place; the guest
  pings every 10 s; 75 s for a guest of 0.15.0; not before admission. Tests: 24 s keep, over 25 s drop; return without a new admission; a quiet room; a waiting guest
- [x] C08 `mixtape_sync::qr::svg`, used by pairing too. Tests: begins with `<svg`; pure black and white, quiet zone 4; the pairing code is byte for byte as before; the longest
  invitation (553 characters) and an empty text; the matrix decodes back to the text (decoder as dev-dependency only, e.g. `rqrr`)
- [x] C09 `invite_link`, command `room_qr` (`lib.rs`, `build.rs`, permission, bindings). Tests: guest and no room → `null`; the decoded link passes `check` and names the
  host; the whole message is not in the code
- [X] C10 (2026-12-30: green; the Android check is the phone's clippy and APK build) Gates of the set: tests and clippy of the touched crates; `mixtape-session` without `rooms` has no `iroh` in `cargo tree`; `cargo check` of `room-app` for
  `aarch64-linux-android` and `x86_64-linux-android` (2026-12-26: not run here to the end, the
  owner of the job stopped it; the phone's APK build compiles the same crates for Android)

## Q. QR code on the PC

- [x] Q01 `roomQr()` in `ipc/room.ts`, `held: false` in the store's empty view and in the mock, a sample SVG in `mockRoom.ts`; a mock switch that makes it fail
- [x] Q02 Panel, page «host»: button «Показать QR-код» / «Скрыть QR-код» under «Скопировать»; white card, 224 px, `role="img"` with a name; unfolds like the other parts,
  its size reserved so nothing jumps; Esc folds nothing but closes the panel as today. Tests: asked for once per invitation; a new room drops the old
  code; an answer after closing is ignored; failure → a line of text, the invitation stays; the button works from the keyboard; no code for a guest
- [x] Q03 Texts ru / uk / en, among them «Наведите камеру в Mixtape на телефоне: «Войти в комнату» → «Сканировать»». The shape test covers them

## Merge and release (orchestrator)

- [X] M01 (2026-12-30: gates green; mutations skipped, the owner agreed to cut the list) Review C and Q, merge into `019-phone-core`, all gates once (workspace tests, clippy, `svelte-check`, vitest); mutations on C04–C07 and C09 only
- [X] M02 (2026-12-30: the phone and `room_guest` met through n0 on the emulator, both ways; memory and start time not measured) `a_room_through_the_public_service` (ignored by default) by hand; memory and start time without a room as before
- [X] M03 (2026-12-30: `mixtape-session` without `rooms` has no iroh; the QR is decoded by the core's test, not by the emulator's scanner) Droplet Island builds against the branch without iroh; the same QR shown in light and dark surroundings is read by the emulator's scanner code (T025)
- [X] M04 Merge to main; PC release 0.16.0 with the QR code; tag `v0.16.0-android.1` on the same commit. Pushing is the orchestrator's step
- [X] M05 `clean-cache` in both repositories; tick T12 in [tasks.md](tasks.md)

Order: K01 with T001–T003 → C and Q at once; the phone's F, N, U meanwhile (their table) → M01–M03 → M04 → the phone's release.
