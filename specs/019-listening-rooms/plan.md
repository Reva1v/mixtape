# Plan: rooms in Mixtape for PC, first version (2026-12-25)

Rules and reasons: [spec.md](spec.md), [design.md](design.md), [decisions.md](decisions.md) (the last wins).
Constitution: V has the rooms exception (2.0.0); I, III: nothing of this runs without an open room; IV: only track ids are used.

## Scope

In: open a room, invitation text, admission, everyone / host only, shared queue with names, following, return after a break
(2 min), remove a member, own queue back on leaving. PC only, 4 people at most.
Out for now: QR code, the phone, the island, notifications outside the window, a room surviving a restart of the host.

## Switching it off

- Cargo feature `rooms` of `mixtape-session` (off by default, so the island has neither the code nor iroh) and of `mixtape`
  (in its `default`). A release without rooms = remove it from `default`. Commands exist only with the feature;
  `host_caps` then contains `rooms`, and the interface shows nothing without it.
- In the app: preference `rooms` (default on). Off: no button, and an open room ends.

## Parts

| Place | What |
|---|---|
| `crates/room`, `crates/room-link` | from the spike, as they are; `tools/room-probe` is not taken over |
| `crates/player` | guided mode: the user's actions go to a gate instead of the player; `guided_*` calls move it; no autoplay, crossfade, skipping of failed tracks or saving of the queue meanwhile, so the own queue survives even a crash |
| `crates/session/src/room` | host, guest, commands |
| `ui` | «Слушать вместе» in «⋯», the room panel, the join form, names in the queue, the setting |

The host's player is the source of truth and is not changed. Queue item id on the wire = the host's queue `uid`; a guest builds
his queue with the same uids. Every queue change is sent as a whole `state` (100 items at most, fewer if the frame would
exceed 64 KB), not as deltas.

## Contract with the interface

Commands (`invoke(name, args)`), all fail with `AppError` whose `message` is already translated:

- `room_status() -> RoomView`
- `room_open({ name }) -> RoomView` — opens a room with what plays now; `phase` goes `opening` → `hosting`
- `room_check({ text }) -> RoomInvite` — reads an invitation out of pasted text, connects to nothing
- `room_join({ text, name }) -> RoomView` — `connecting` → `waiting` → `following`
- `room_leave()` — ends the room (host) or leaves it (guest, also while connecting); a guest gets his own queue back
- `room_admit({ id, allow })`, `room_remove({ id })`, `room_rights({ hostOnly })` — host only

Event `room:changed` with a `RoomView` on every change. Ordinary commands (`player_toggle`, `queue_add`, ...) stay the same in a
room: the core sends them to the host. Toasts («Аня: пауза») come from the core.

```ts
type RoomPhase = "none" | "opening" | "hosting" | "connecting" | "waiting" | "following" | "reconnecting";
type RoomMember = { id: number; name: string; host: boolean; me: boolean;
  state: "listening" | "loading" | "paused" | "unavailable" | "offline"; relay: boolean };
type RoomRequest = { id: number; name: string };
type RoomView = { phase: RoomPhase; hostName?: string; invite?: string /* the whole text to copy */;
  members: RoomMember[]; requests: RoomRequest[]; hostOnly: boolean; canControl: boolean; unsynced: boolean;
  unavailable: boolean /* this track cannot play here */; addedBy: Record<string, string> /* queue uid -> name */;
  ended?: string /* once, after a room ended not by the user: the reason, translated */ };
type RoomInvite = { hostName?: string };
```
