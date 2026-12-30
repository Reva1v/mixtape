# Bug Assessment: in a room the music stops and starts again and again

- **Slug**: room-stutter
- **Created**: 2026-12-30
- **Source**: the owner, listening with a friend: «it loads now at his side, now at mine, and stops the music»
- **Verdict**: valid
- **Severity**: high (rooms are hard to use)

## Symptom

After a track is picked both sides load by turns, and each load stops the sound of the other. Expected: one start for
everybody, and a hiccup of one is his own.

## Root Cause Hypothesis (read in the code; no log of the evening exists)

1. `Player::pause_now`: a pause while a guest's stream is opening threw it away. The room says «paused» whenever the
   host loads, so the guest fetched the same track anew after each such pause.
2. `Host::plan_from`: the plan said «playing» as soon as the player did, before any sound. The guests started, the host
   then buffered, and the plan was moved back under them.
3. `Follow`: a jump that waited for the network was remembered as the usual delay of a jump, so the next ones overshot;
   one who could not keep up was moved every 10 s.

The simulated players of the tests never loaded nor ran dry on the host's side, so nothing showed it.
