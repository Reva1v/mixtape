# Bug Fix: in a room the music stops and starts again and again

- **Slug**: room-stutter
- **Assessment**: [assessment.md](assessment.md)
- **Branch**: `fix/room-stutter`

## Changes

1. `crates/player`: in a room a paused load is fetched too, and a pause holds the stream on its way instead of dropping it.
2. `crates/room/src/host.rs`: a picked track is «waiting» until the host hears it; then all start together. A track that
   follows by itself is still without a gap.
3. `crates/room/src/follow.rs`: going on from a pause uses the delay of a jump, not of a load; delays above 500 ms teach
   nothing; the space between corrections in one track doubles from 10 s to 160 s.

The messages did not change: old and new versions still meet, but the whole fix needs it on both sides.

## Tests

`crates/room/tests/room.rs` has players over a network now (finding a stream, running dry, a network gone for a while) and counts the
interruptions; `follow_tests.rs` and `player_guide_tests.rs` hold the rules.
