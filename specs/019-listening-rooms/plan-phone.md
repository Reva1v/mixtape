# Plan: rooms on the phone, core side, and the QR code on the PC (2026-12-25)

Phone side: `mixtape-android/specs/030-listening-rooms/` (spec, plan, tasks). Rules: [decisions.md](decisions.md), then [spec.md](spec.md).
Owner, 2026-12-25: «Создавать и входить. Всё как на ПК: открыть комнату со своей очередью, войти по приглашению (вставить, «Поделиться» в
Mixtape или QR-код), права, заявки. Плюс QR-код приглашения на ПК.»

Marks: **[V]** read in our code or in the library's binary or docs, **[?]** to be shown by a task.

## D1. One room, two shells: new crate `crates/room-app`

`crates/session/src/room` moves there: actor, deck, net, text, tests, the view types and open / join / leave. It has no Tauri [today the only
ties are `tauri::async_runtime`, `Session`, `events::toast_info`, `tracks_word`, `Prefs` **[V]**]. Depends on `core`, `library`, `player`, `sync`,
`room`, `room-link`, `tokio`, `ts-rs`, `getrandom`. Rejected: a copy on the phone (constitution IV there forbids it); the phone using
`mixtape-session` (Windows, SMTC, yt-dlp); putting it into `crates/room` (that one stays free of sockets and tokio).

```rust
pub trait Shell: Send + Sync + 'static {
    fn room(&self) -> &RoomState;                    // lives in the shell's state, Default
    fn deck(&self) -> Result<Deck, AppError>;        // blocking; refuses: preference off, a game's fragment plays
    fn runtime(&self) -> tokio::runtime::Handle;
    fn show(&self, view: RoomView);                  // any thread, must not block
    fn toast(&self, text: String);
    fn complete(&self, tracks: Vec<TrackId>);        // covers and names; stops when !room().is_open()
    fn now_ms(&self) -> u64 { /* Instant since first use */ }   // monotonic; the phone's also counts sleep
}
pub fn status(s: &dyn Shell) -> RoomView;
pub fn check(text: &str) -> Result<RoomInvite, AppError>;                         // connects to nothing
pub async fn open(s: Arc<dyn Shell>, name: String) -> Result<RoomView, AppError>;
pub async fn join(s: Arc<dyn Shell>, text: String, name: String) -> Result<RoomView, AppError>;
pub fn leave(s: &dyn Shell);                                                      // blocking, 3 s at most
pub fn invite_link(s: &dyn Shell) -> Option<String>;                              // the https link alone, host only

impl RoomState {                       // as today: is_open, queue_changed, press, leave; and
    pub fn admit(&self, id: u32, allow: bool); pub fn remove(&self, id: u32); pub fn rights(&self, host_only: bool);
    pub fn system_pause(&self) -> bool;    // true: the room took it (always for an admitted guest); false: the shell pauses as always
    pub fn system_resume(&self) -> bool;
    pub fn unhold(&self) -> bool;          // the user pressed play while held
    pub fn is_held(&self) -> bool;
    pub fn network_changed(&self);
}
```

`RoomView` gets one field: `held: boolean`. Everything else of the contract in [plan.md](plan.md) stays, bindings included.

On the PC `crates/session/src/room.rs` becomes the `Shell` for `Session` and the thin `room_*` commands. Feature `rooms` of `mixtape-session`
now means `dep:mixtape-room-app`; off by default there, so Droplet Island still has neither the code nor iroh. Behaviour, commands, event names
and texts on the PC do not change.

## D2. A pause made by the system stops only that member (FR-018)

Today a guest with rights who gets `pause` pauses everybody, and a host's pause is the room's pause **[V]**. The PC never calls the new functions.

- **Guest**: two new presses. `Aside`: own pause at once, whatever his rights, also while loading or away. `Back`: ends his own pause and returns to
  the common place; **never asks the host**, also when the room was paused meanwhile (`Play` would then start it for all, so it cannot be used).
- **Host with at least one guest**: his player is the room's clock, queue, autoplay and gapless order. It therefore **plays on muted** («held»), and
  the plan needs no second logic. Rejected: a plan that runs without the player (it would have to repeat track ends, skipping, autoplay and mixes).
  Price: data and battery during a call. **He is held also while the room is paused or idle** (review, 2026-12-30): otherwise a guest's «play»
  would make this phone sound during the call (spec US3.1).
- Host without guests: an ordinary pause (`false`). Alone and nothing playing, but the room took the pause before, which the system
  has not ended (the last guest left during the call): `true` again, so that the shell starts nothing afterwards.
- **An admitted guest never gets `false`** (review, 2026-12-26): the shell's «pause» would become `Ask Pause` for the whole room. Also while the
  host loads, the room is paused (then he stays silent though somebody resumes it) or he paused himself, by the sleep timer too (then nothing
  changes). The resume never asks `Play`. A room too busy to answer within a second still takes a guest's pause when its turn comes; a host's
  unanswered pause is dropped, not carried out after the shell did its own.
- A host's hold ends only by `system_resume`, `unhold` (his own «play»: unmuted and playing), the end of the room, or the last guest
  leaving. In the last two cases the player is **paused first, then unmuted**: no sound may start by itself after a call.
  A pause made meanwhile, by a guest, by him or by the sleep timer, leaves the room paused and him still held; `system_resume` then only
  unmutes and starts nothing (US3.2, FR-104). A guest's hold also ends by his own pause or the sleep timer.
- `Player::set_muted(bool)` over a new engine command, with a 50 ms ramp, separate from volume and from the sleep fader (that one resets on play).
  Never saved. Muted time is not listening: no plays, no listens; the play in progress is closed on muting.

## D3. Network changes

`RoomState::network_changed` → `Host` / `Guest::network_change()` of `room-link`, through a `Notify` that `net::serve` and `net::stay` wait on.
The guest's clock is measured anew. A dead link is dropped before the new dial (iroh #4600). iroh's docs say Android does not tell native code
about network changes, and that calling this is harmless **[V]**.

A dial that hangs is started anew.

**Silence rule** (2026-12-26). Without a relay iroh keeps a connection «open» for minutes after the other side went into flight mode, so
`network_change()` alone is not enough. The host sends its plan every 10 s and an admitted guest now pings every 10 s (the ping every 0.15.0 host
answers; the clock keeps 24 samples, so the best one is still taken from the last 4 minutes). A side that hears nothing for more than 25 s drops the
link: the guest dials again, the host keeps the member's place for 2 minutes as after a normal cut. A guest of 0.15.0 pings every 30 s only, so his
greeting says nothing of `beats` and the host gives him 75 s. Nobody is judged before admission: a waiting guest and the host say nothing to each other. A silent link is closed without waiting for the other
side, and dialled again only when it is gone. After a gap of over 5 s between two ticks (the device slept) what waits is read first: 3 s of grace.

## D4. QR code on the PC

- Content: the `https://github.com/Reva1v/mixtape#room=…` link alone, not the whole message and never `mixtape://` (owner's rule).
- `qrcode` 0.14 is already a dependency for pairing **[V]**: `qr_svg` moves from `session/commands/peer.rs` to `mixtape_sync::qr::svg`, with the
  dependency; both PC codes and the phone use it. Level M, falling back to L when it does not fit.
- Black on white with the 4-module quiet zone, on a white card **in every theme**: inverted codes are not read by all scanners.
- Not in `RoomView` (it is sent often): command `room_qr() -> string | null` (SVG), host only. The panel shows it by a button, under the invitation.
  A usual link (about 190 characters) is some 55 modules: 224 px gives 4 px each.

## D5. Risk first

`crates/room-link/examples/room_host.rs`: a PC room without a player (real `room::host::Host`, a fixed deck, admits everybody), `--local` or through
n0. The phone's probe build joins it. See 030 plan, D9. **No further phase starts before that works.**

## Constitution

I: nothing runs without a room; tick 10 a second as now. IV: only ids. V: exception 2.0.0; the new crate replaces a copy, no new third-party
dependency. VI: not touched. No migration: 017 (index only) is already in main.

## Risks

| Risk | Answer |
|---|---|
| Moving 1 700 lines breaks the PC's rooms | Move first, as a commit of its own with unchanged tests; behaviour only in later commits |
| Muting leaks into ordinary playback | One flag, off by default, tests on every way out of «held» |
| The island gets iroh | Gate: `cargo tree` of a build without the feature has no `iroh`; the island builds |
