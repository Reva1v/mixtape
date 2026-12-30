# Implementation Plan: Rooms hide addresses, an invitation is one link

**Spec**: [spec.md](spec.md) | **Constitution**: 2.1.0 (rule on addresses changed with this feature); no violations.

- `crates/room` `invite.rs`: `Invite.hidden`; version byte 1 = direct, 2 = hidden; link prefix
  `https://reva1v.github.io/mixtape/#room=`, old markers still read.
- `crates/room-link`: `Options.relay_only` clears the IP transports, so there is no address to give away.
- `crates/room-app`: `Shell::direct()` (default `false`); host `relay_only = !direct`, guest
  `relay_only = invite.hidden || !direct`; `RoomView.invite` is the link alone.
- `crates/session`: preference `rooms_direct`; room links raise `link://room`. `src-tauri/links.rs` never hands a
  room link to the island.
- `ui`: notices, the setting, `openInvite`.
- `docs/index.html`: the page, served by GitHub Pages from `main:/docs`; strict CSP, no outside resources.

**Rejected**: a server of our own (constitution I); hiding only the candidates in messages (iroh still opens direct
paths); joining by itself when the link opens (anyone could pull a person into a room with a link).

## Measured delay

2026-12-30, live over n0, both ends on this PC, `members_of_a_hidden_room_never_see_an_address`: no direct path and no
address of the other member on either side. Round trip in the two parts of the test: median 75 ms and 72 ms, worst
206 ms and 335 ms. Two people far from each other or on a mobile network were not measured.
