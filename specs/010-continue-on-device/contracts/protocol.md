# Contract: peer protocol revision 2 (continue on device)

Extends `crates/sync/src/peer/wire.rs` (framing, handshake and encryption unchanged; see its module doc).

## Negotiation

- `wire::VERSION` stays `1`. `wire::REV` goes `1 → 2`. Revision 2 = live connection + transfer.
- `Session::rev()` is already the lower of both `Hello.rev`s. Every rule below applies only when
  `rev() >= 2`; below that both sides behave exactly as revision 1 (exchange, recent searches,
  unpair, pairing). A rev-2 client never sends a rev-2 message to a rev-1 server and vice versa.
- Each side remembers the other's announced `rev` (`peer_store` setting `peer_rev`, written after
  every handshake, both on the PC and the phone) so the UI can say «Обновите Mixtape на …»
  without a connection.
- `Msg` gains a catch-all `#[serde(other)] Unknown` variant. On a live connection an `Unknown`
  frame is ignored; anywhere a specific reply is expected it stays a `Protocol` error, as today.
  (Builds from before this revision don't have it; that's why everything is behind `rev`.)

## New `Msg` variants (JSON tag `t`, camelCase)

| Message | Direction | When | Answer |
|---|---|---|---|
| `watch { state: Option<PlayState> }` | client → server, first encrypted frame | open a live connection instead of an exchange | `watching { state: Option<PlayState> }` |
| `watching { state }` | server → client | accepts the live connection | — |
| `state { state: PlayState }` | both | the sender's play state changed (≤ 1/s, newest wins) | — |
| `ping { at: Option<u64> }` | both, every 30 s of silence | heartbeat; `at` = live position of the current item, ms | `pong` |
| `pong` | both | answers `ping` | — |
| `transfer { id: u64, state: PlayState }` | both | "take over and play" | `transferDone` with the same `id` |
| `transferDone { id: u64, result: TransferResult }` | both | the receiver restored the state and started loading (not after sound) | — |

`TransferResult` = `{ "ok": true }` or `{ "ok": false, "reason": Refuse }`, where
`Refuse` = `"nothing"` (no item it can play) · `"busy"` (it has a transfer of its own in flight,
or one is already being restored) · `"invalid"` (failed validation below) · `{ "failed": "<text>" }`
(any other error, already localised by the receiver).

Rules:

- A live connection is one TCP session kept open. Either side may send any of the messages above
  in any order after `watching`; frames stay strictly sequential per direction (the per-direction
  nonce counter), so `Session` is split into a sending and a receiving half (`Session::split`).
- No frame for 75 s (`DEAD_AFTER`) → the connection is dead; the side that notices closes it.
  `PING_EVERY` = 30 s.
- The server keeps at most one live connection per paired device; a new `watch` from the same
  device replaces the old one (old one closed).
- `serve` with `watch` as the first frame returns `Served::Live(Live<S>)` and leaves the
  connection to the caller; the 60 s `SERVE_TIMEOUT` of the PC applies only until `serve` returns.
- A transfer is answered within `TRANSFER_TIMEOUT` = 10 s or counts as failed on the sender.
- A side that receives `transfer` while its own `transfer` waits for an answer replies
  `busy`; both senders then resume.
- The phone may open a live connection only to send one transfer (button pressed with no live
  connection); it closes it afterwards unless its rules say to keep one.

## `PlayState` (wire type, `mixtape_sync::peer::carry`)

```jsonc
{
  "v": 1,                      // payload version; unknown fields are ignored, missing ones default
  "stamp": 1733750000123,      // changes with every new state; random start per app run, then +1
  "status": "playing" | "paused" | "stopped",
  "playedAgoMs": 0,            // ms since it last played (0 while playing); a duration, never a time
  "items": [                   // at most MAX_ITEMS = 1000
    { "track": PeerTrack, "origin": "context" | "user" | "mix" }
  ],
  "current": 3,                // index into items, or null
  "positionMs": 90500,
  "repeat": "off" | "all" | "one",
  "shuffle": true,
  "originalOrder": [0, 2, 1],  // indices into items in the pre-shuffle order, or null
  "context": QueueContext,     // as in mixtape_player::queue (kind/id)
  "mix": MixSession | null     // mixtape_player::mix::MixSession as serialised in the stored snapshot
}
```

- `PeerTrack` is the existing `mixtape_library::peer_store::PeerTrack` (id, title, artists, album,
  duration_ms), the same record synced plays carry.
- Built from `Player::snapshot()`: the window is the current item, up to `BEFORE = 200` items
  before it and the rest after it up to `MAX_ITEMS`; `originalOrder` is rebuilt for the window.
- Validation on receive (`invalid` when broken): `items.len() <= MAX_ITEMS`; `current` and every
  `originalOrder` index in range; `originalOrder` a permutation of the indices when present;
  track ids non-empty and at most 64 chars; text fields at most 1 000 chars. Frames stay under the
  existing `MAX_FRAME` (8 MB).
- Restoring (`carry::to_snapshot(state, keep)`): `keep(&TrackId) -> bool` says whether this
  device can play an id (a YouTube Music video id, or a track it has with a local file). Items not
  kept are dropped, `current` moves to the next kept item (position 0) or the state is refused
  with `nothing`; `originalOrder` is filtered to kept items; the mix is dropped when its seed was
  dropped; the position is clamped to the track's duration − 1 s. Queue uids are new on the
  receiver.

## Remembered peer state (`carry::Remembered`, settings key `peer_play_state`)

`{ state: PlayState, heardAt: i64 (this device's ms), lostAt: Option<i64>, lastAt: Option<u64> }`
— `lastAt` is the newest `ping.at` heard. Written on every `state`, `watching`, `watch` and
`ping`; `lostAt` set when the live connection closes. Cleared on unpairing.

## Hint rule (`carry::hint`, pure)

Input: `Remembered`, whether the link is up, this device's `playing` flag and its own
"last played" (ms, own clock), the dismissed stamp, now. A hint is offered when all hold:

1. the state has a current item;
2. not (status `playing` and link up);
3. the other device's last activity, `heardAt − playedAgoMs` (or `lostAt` / `heardAt` when it was
   playing), is within `HINT_WINDOW` = 12 h of now and later than this device's last playback;
4. this device isn't playing;
5. `stamp` ≠ dismissed stamp.

Position offered: `positionMs`, or for a playing state the newest `lastAt` plus the time from its
heartbeat to `lostAt` (or to now while still up), clamped to the track's duration − 1 s.

## Host interface (`carry::Host`, implemented by `crates/session` and `mixtape-android`)

```rust
pub trait Host: Send + Sync + 'static {
    /// The current play state (from `Player::snapshot()` plus status and stamp).
    fn state(&self) -> Option<PlayState>;
    /// Take over `state` and play; returns once the player accepted it.
    fn take_over(&self, state: PlayState) -> Result<(), Refuse>;
    /// The other side's state changed or was heard (also called on connect and on close).
    fn heard(&self, remembered: &Remembered, link_up: bool);
}
```

`carry::drive(live, host, outbox)` runs a live connection: heartbeats, dead detection,
coalescing of outgoing states, answering transfers through `host.take_over`, and pairing
outgoing transfers with their answers; `outbox` is an `mpsc` of `Out::{State, Transfer{reply}}`.
It returns when the connection ends.
