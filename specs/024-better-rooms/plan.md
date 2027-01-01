# Plan: better rooms

No message changes: 0.18 and 0.19 meet in one room. What is fixed on one side helps that side.

| Part | Change |
|---|---|
| `crates/audio` | `Engine::set_rate` (0.99…1.01): a cubic varispeed on the decode head (`nudge.rs`), bit-exact again at 1; `Timeline` keeps the rate's segments, so positions stay those of the track |
| `crates/player` | `guided_rate`; back to 1 when the room ends |
| `crates/room` follow | up to 1.5 s: `Follow::rate()`, from 80 ms on, off below 30 ms; above: a jump as before. No jumps at track borders |
| `crates/room` guest | retries of a failed item after 2, 5, 15, 30, 60 s; while the stream is being found the asked place moves along |
| `crates/room` host | admits at once unless `ask_first`; one stranger per key; a declined key waits 30 s; a pure stall over 1.5 s: the host's player jumps to the plan, once a minute at most |
| `crates/room-link` | `Options::key` |
| `crates/room-app` | identity = SHA-256(device seed, host key, secret), the seed in the library's settings; dialling up to 45 s, 10 s a try; `RoomInvite.current`; `room_ask` |
| PC and phone UI | the switch «Спрашивать, кого впускать»; the same invitation shows the room; the phone goes to another room by one press |
