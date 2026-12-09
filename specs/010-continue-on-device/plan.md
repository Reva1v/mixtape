# Implementation Plan: Continue playback on the other device

**Branch**: `010-continue-on-device` | **Date**: 2026-12-09 | **Spec**: [spec.md](spec.md) | **Contract**: [contracts/protocol.md](contracts/protocol.md)

## Summary

Peer protocol revision 2 adds a live connection (phone dials, PC holds it) that carries play states,
heartbeats and transfers. The payload, its validation, the conversion to and from the player's
snapshot, the hint rule and the connection loop are pure code in `mixtape-sync` (`peer::carry`),
shared by the PC (`crates/session`) and the phone (`../mixtape-android`). The player already has
`snapshot()` / `restore_snapshot()` from the island hand-off (specs 005); it gains queue parts
accessors and "last played ago". The PC adds a button, a tray item and a hint; the phone adds the
live connection lifecycle, a button and a hint.

## Technical Context

**Language/Version**: Rust stable (2024), Svelte 5 + TypeScript, Kotlin only if the phone's playback service needs a hook (not expected)

**Primary Dependencies**: existing only. `mixtape-sync` gains a dependency on the workspace crate `mixtape-player` (no cycle: player depends on core, library, audio). No new external crates or npm packages.

**Storage**: two `settings` keys on each device: `peer_play_state` (remembered peer state, JSON) and `peer_rev`; no migration

**Testing**: `cargo test -p mixtape-sync -p mixtape-player -p mixtape-session`, `tokio::io::duplex` sessions with `tokio::time::pause` for heartbeats, vitest for UI state; Android `cargo test` in `src-tauri`; no network, no sound

**Target Platform**: Windows 10/11 x64; Android 8+ (phone repo)

**Performance Goals**: SC-001 (≤ 3 s cached, ≤ 5 s streamed); state messages ≤ 1/s; heartbeat every 30 s

**Constraints**: cold start untouched (the hint is computed after `app_ready` from a stored setting); idle RAM unchanged (one extra TCP session, a ≤ 1 000-item state kept once)

**Scale/Scope**: ~6 files in shared crates, ~8 in the PC app, ~8 in the phone app

## Constitution Check

| Principle | Check |
|---|---|
| I. Performance | Nothing on the start-up path; states only on change (≤ 1/s), positions ride the 30 s heartbeat; the receiver reuses `restore_snapshot`, so a cached track meets the 150 ms switch budget once loaded. ✅ |
| II. UI as product | Button with ready / sending / unreachable / update-needed states, toasts for every outcome, a dismissable hint with cover and position; tray item; keyboard: the button is focusable and has a shortcut listed in Shortcuts. ✅ |
| III. Local-first | Direct device-to-device only (FR-014); a hint works from the stored state with the other device offline; streaming of missing tracks uses the existing stream cache. ✅ |
| IV. YouTube behind one boundary | No YouTube calls added; tracks the receiver lacks are stored as stubs and played through the existing stream path (`yt`). ✅ |
| V. Simple personal app | No new dependency; one more peer revision instead of a new channel; no push service. The new intra-workspace edge `sync → player` is the only structural change, justified below. ✅ |
| VI. Clean-room | Nothing from Liner. ✅ |

Post-design re-check: same, no deviations.

## Decisions

- **D1 Live connection from the phone.** The PC only listens (specs 007); the phone already dials it. Making the phone listen would need a second port, a phone-side firewall story and its own discovery; a long-lived client session reuses the existing handshake, keys and discovery. Cost: the PC can reach the phone only while the phone keeps the session (spec Assumptions).
- **D2 Revision 2, not version 2.** `VERSION` stays 1 so every older build still exchanges; `REV = 2` gates the new frames (as `REV = 1` gated recent searches). `Msg::Unknown` (`#[serde(other)]`) makes the next additions harmless on live connections.
- **D3 Own wire type, not `Queue`/`Snapshot` JSON.** `Queue`'s fields are private and its uids are local; a wire type with indices is validated, windowed (1 000) and decoupled from player refactors. The mix rides as `MixSession`, whose serde form is already persisted in the stored snapshot, so it is stable enough.
- **D4 `mixtape-sync` depends on `mixtape-player`.** Conversion `Snapshot ↔ PlayState` must be shared by both apps and needs the player types; the alternatives (duplicate conversion in both shells, or move the wire type into `mixtape-player`, which knows nothing of peers) are worse.
- **D5 Pause first, resume on failure.** The sender pauses before sending, so the position is exact and the two never play together; a refusal or 10 s silence resumes it.
- **D6 Every state carries the whole queue, but only on change.** Then the hint (and a transfer accepted from a hint) works when the other device is gone. Changes are rare; positions travel in the heartbeat.
- **D7 Relative times only.** `playedAgoMs` and heartbeat positions are durations; the receiver stamps with its own clock (`heardAt`, `lostAt`).
- **D8 Keep, don't confirm.** The receiver plays without a prompt; one pairing per device, so "which device" is fixed (multi-pairing rule recorded in spec Assumptions only).
- **D9 Phone lifecycle.** Live connection while visible, or while the playback service runs, or ≤ 10 min after playback stopped in the background; Wi-Fi only. The `mediaPlayback` foreground service already exempts the app from Doze network limits while it plays; no new foreground service type.
- **D10 Naming.** Code says `carry` (module `peer::carry`, commands `carry_*`, events `carry:*`) so it doesn't clash with the island `handoff` module in `crates/session/src/handoff`.

## Interfaces

Shared crates (this repo) — full shapes in the contract:

- `mixtape_sync::peer::wire`: `REV = 2`; `Msg::{Watch, Watching, State, Ping, Pong, Transfer, TransferDone, Unknown}`; `Session::split() -> (SessionTx, SessionRx)`.
- `mixtape_sync::peer::exchange`: `Served::Live(Live<S>)` from `serve`; `pub async fn watch(stream, db, address, state) -> Result<Live<S>, PeerError>` (client); `PeerError::Outdated` when `rev() < 2`; `peer_rev` written after each handshake.
- `mixtape_sync::peer::carry` (new): `PlayState`, `CarryItem`, `Status`, `Refuse`, `TransferResult`, `from_snapshot(&Snapshot, status, played_ago, tracks: &dyn Fn(&TrackId) -> Option<PeerTrack>, stamp) -> PlayState`, `validate(&PlayState)`, `to_snapshot(PlayState, keep) -> Result<Snapshot, Refuse>`, `Remembered` + `remember/remembered/forget`, `hint(...) -> Option<Hint>`, `Host`, `Out`, `drive(...)`, constants `MAX_ITEMS`, `BEFORE`, `PING_EVERY`, `DEAD_AFTER`, `TRANSFER_TIMEOUT`, `HINT_WINDOW`.
- `mixtape_player`: `Queue::to_parts()` / `Queue::from_parts(QueueParts)` (items, current, repeat, shuffle, original order as indices, context); `Player::played_ago() -> Option<Duration>` (`None` while playing, measured from when status left Playing); `Status` mapping helper.
- `mixtape_library::peer_store`: tracks of a received state stored as stubs with the existing `remote` path used by `merge` (expose `store_tracks(tx, &[PeerTrack])` if it isn't public).

PC (`crates/session`, `src-tauri`, `ui/`):

- `crates/session/src/commands/carry.rs` (new): `CarryState` in `Session` (live link handle, outbox, remembered state, dismissed stamp, in-flight flag); `impl carry::Host` over the player; commands `carry_status() -> CarryStatus`, `carry_send() -> CmdResult<()>`, `carry_accept_hint() -> CmdResult<()>`, `carry_dismiss_hint(stamp)`; events `carry:status` (`{paired, peerName, reachable, peerOutdated, sending}`), `carry:hint` (`Option<CarryHint>`), `carry:result` (`{ok, reason?}`); player-event hook that pushes `Out::State` on play/pause/stop/track/queue/seek.
- `crates/session/src/commands/peer.rs`: `answer` hands `Served::Live` to `carry::run_link` (outside `SERVE_TIMEOUT`); unpair clears the remembered state.
- `src-tauri/src/tray_menu.rs`: `TrayAction::Continue`; `tray_menu_snapshot` carries the carry status.
- `ui/src/lib/stores/carry.svelte.ts` + pure `ui/src/lib/stores/carryView.ts` (button label/disabled/reason, hint visibility on visible-after-5-min); `ui/src/lib/ui/ContinueButton.svelte` in `MiniPlayer.svelte` and `screens/FullscreenPlayer.svelte`; `ui/src/lib/ui/ContinueHint.svelte` above the mini player in `App.svelte`; `ui/src/lib/trayMenu/TrayMenu.svelte` item; shortcut in `stores/hotkeys.ts` + `ui/Shortcuts.svelte`; i18n `ui/src/lib/i18n/{ru,uk,en}/carry.ts` (+ tray).

Phone (`../mixtape-android`):

- `src-tauri/Cargo.toml`: all `mixtape-*` lines → the new core tag.
- `src-tauri/src/carry.rs` (new): live link lifecycle (open on visible / playing on Wi-Fi via `peer.rs` discovery and key reveal, keep 10 min after background stop, reconnect with backoff 5 s → 60 s), `impl carry::Host` over the player (events.rs/media.rs hooks), commands `carry_status`, `carry_send` (dials on demand when no link, 8 s budget), `carry_accept_hint`, `carry_dismiss_hint`; events as on the PC.
- `src-tauri/src/peer.rs`: expose `addresses`/key reveal helpers to `carry.rs`; hold the live link apart from the 15-minute exchange; `peer_rev` shown in status.
- `src-tauri/src/media.rs` / `events.rs`: visibility and playback-service hooks to `carry`.
- `src/lib/carry.svelte.ts` + pure helper with vitest; `src/components/ContinueButton.svelte` in `PlayerSheet.svelte` (+ ⋯ menu entry); `src/components/ContinueHint.svelte` in `App.svelte` above `MiniPlayer.svelte`; i18n ru/uk/en.

## Rules

- The button is shown only when paired; disabled when the queue is empty, the other side is unreachable (PC: no live link; phone: never pre-disabled, it dials on press) or outdated (`peer_rev < 2`).
- Sender: in-flight flag set → (phone without a link: dial + `watch` first, still playing) → pause → `Out::Transfer` → on `ok` stay paused, toast «Играет на <имя>»; on refuse / timeout / dial failure resume if it was playing, toast the reason.
- Receiver: in-flight flag set → `busy`; validate → `invalid`; `to_snapshot(keep)` → `nothing`; store stubs; `restore_snapshot(snapshot, true)`; answer `ok`; clear the flag.
- State pushes: coalesced, ≤ 1/s, newest wins; never before `watching`.
- Hint: evaluated on `app_ready` (PC, visible start only), on window shown after ≥ 5 min hidden, on phone cold start / resume after ≥ 5 min, and again when the first `watching`/`state` arrives within 15 s of that; hidden when local playback starts, the other side starts playing reachable, or on ✕ (stamp stored).

## Tests

- `mixtape-sync`:
  - wire: every new message round-trips; a rev-1 `Msg` set (old enum copy) still parses everything a rev-1 peer sends; `Unknown` swallows a future tag; old builds never see rev-2 frames (rev negotiation 2/1, 1/2, 2/2).
  - exchange: a rev-1 client exchanging with a rev-2 server is unchanged (existing tests stay green with `REV = 2`); `watch` against a rev-1 server → `Outdated` before any rev-2 frame; `watch` from an unknown device → `UnknownDevice`; `peer_rev` written on both sides.
  - carry: `from_snapshot` windowing (1, 50, 3 000 items; current at start, middle, end), shuffle original order rebuilt; `validate` (out-of-range current, bad permutation, 1 001 items, long strings, empty id); `to_snapshot` (local items dropped, current dropped → next at 0 ms, nothing kept → `nothing`, mix dropped with its seed, position clamp, repeat/shuffle/context kept); `hint` table (each of the five conditions false alone, playing-and-lost estimate, 12 h edge, local newer, dismissed stamp).
  - drive over duplex with paused time: watch → watching with states both ways; coalescing (10 states in 100 ms → 1–2 frames, last wins); transfer ok / refused / no answer → timeout; simultaneous transfers → both `busy`; ping/pong keeps it alive; 75 s silence → closed and `heard(.., false)`; `Unknown` frame ignored; a second `watch` replaces the first.
- `mixtape-player`: `to_parts`/`from_parts` round trip incl. shuffle and duplicates; `played_ago` none while playing, grows after pause.
- `mixtape-session`: `carry` host with a fake player: send pauses then resumes on refusal; receive restores and answers; status/outdated mapping; hint visibility after unpair cleared.
- PC UI vitest: `carryView` labels/disabled reasons for each status, hint shown/hidden rules (visible after 5 min, dismissed stamp, local play).
- Phone: `carry.rs` lifecycle state machine (visible / playing / background-stop timer / Wi-Fi off) as a pure function with tests; vitest for its view helper.
- Owner checks (quickstart): two-machine and on-device flows, battery, version mismatch.

## Order and agent split

1. **Core** (one agent, crates `sync`, `player`, `library` only): wire, exchange, carry, player parts. Merge, workspace gates, tag `v0.8.1-android.20` (skill `core-release` in the phone repo; next after `.19`).
2. In parallel after the core merge: **PC** (crates `session`, `src-tauri`) and **PC UI** (`ui/`) against the contract; **Phone** (`../mixtape-android`) on the tag.
3. After merge: full gates, mutation check on `carry` and the wire changes, owner checks, releases: PC `0.9.0`, phone next minor, then the phone moves from the `-android` tag to `v0.9.0`.

## Complexity Tracking

| Addition | Why | Simpler alternative rejected because |
|---|---|---|
| `mixtape-sync → mixtape-player` edge | shared `Snapshot ↔ PlayState` conversion for both apps | duplicating it in two shells drifts; the player must not know peers |
| Long-lived peer session | the PC must reach a phone that only dials out | a phone-side listener needs a port, discovery and firewall work on the phone |
