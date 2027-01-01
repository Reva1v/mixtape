# Feature Specification: Better rooms

**Feature Branch**: `feat/better-rooms` | **Created**: 2027-01-01 | **Status**: in progress | **PC and phone**

**Input** (owner, 2027-01-01, after an evening in rooms): on the PC the music of one or the other kept stopping and going
on at once; on the phone joining is hard and fails, one person who opens the link twice is shown as two people, a track
was «unavailable» for him while it played for his girlfriend. «Сделать намного лучше и удобнее, чтобы сразу быстро подключало.»

## User stories

### US1 - Getting in is quick and works (P1)

1. **Given** an invitation, **when** the person presses «Войти», **then** he is in the room without waiting for the host
   to press anything, unless the host asked to let people in by hand.
2. **Given** the first try to connect fails, **when** the network answers a moment later, **then** he still gets in, without
   pressing again.
3. **Given** he is in a room, **when** he opens the same invitation again, **then** that room is shown and nothing else happens.
4. **Given** he is in another room, **when** he opens an invitation on the phone, **then** one press leaves the old room and enters the new one.
5. **Given** the host turned on «Спрашивать, кого впускать», **then** every new person waits for the host as before.

### US2 - One person is one member (P1)

1. **Given** a member whose app was closed, restarted or left, **when** he joins the same room again, **then** he takes
   his old place: one line in the list, no new request.
2. **Given** two rooms, **then** nothing in them shows that it was the same device.
3. **Given** a member removed by the host, **when** he comes again, **then** he is refused in this room.
4. **Given** the host declined a request, **then** the person may ask again after half a minute.

### US3 - Synchronisation does not interrupt the music (P1)

1. **Given** a member is up to 1.5 seconds away from the common place, **then** he is brought back without a break in the sound.
2. **Given** a short stall of the host, **then** the others hear no break.
3. **Given** a longer stall of the host, **then** he catches up with the others instead of moving all of them back.
4. **Given** somebody seeks, skips or pauses, **then** everybody follows at once, as before.

### US4 - One failed load does not take the track away (P1)

1. **Given** a track fails to load for a member, **then** it is tried again by itself and he joins the common place when it works.
2. **Given** it keeps failing, **then** he sees that it is unavailable and the tries become rare and stop.

### Edge cases

- Older apps on the other side: they join, and keep their old behaviour (a new identity each time, jumps).
- Two knocks of one device while waiting: one request.
- The person cancels while the app is trying again: nothing connects later.

## Requirements

- **FR-001** Whoever has the invitation enters at once by default; a switch of the host brings the asking back, and is remembered.
  This replaces FR-005 of spec 019.
- **FR-002** Connecting is tried again by itself for up to 45 seconds; a damaged invitation fails at once.
- **FR-003** A device has one identity per room, unrelated between rooms.
- **FR-004** Differences up to 1.5 s are removed by a change of speed of at most 1 %; only larger ones by a jump.
- **FR-005** A failed load is tried again at most 5 times per track, with growing pauses.
- **FR-006** Corrections, stalls and failures in a room are written to the log, without names, addresses or secrets.

## Success criteria

- **SC-001** From «Войти» to being in the room: under 5 s in a normal network.
- **SC-002** In a simulated hour with stalls under 1.5 s on either side nobody's sound is interrupted by synchronisation.
- **SC-003** After a stall of 1 s both are within 100 ms again in 2 minutes.
- **SC-004** Any number of returns of one device leaves one member.

## Assumptions

- The invitation is a secret of its own; whoever got it was meant to come in, and the host can remove him.
- The owner's word «сразу быстро подключало» is taken as consent to enter without the host's press.
