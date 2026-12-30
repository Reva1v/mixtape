# Feature Specification: Rooms hide addresses, an invitation is one link

**Feature Branch**: `020-hidden-addresses` | **Created**: 2026-12-30 | **Phone side**: `mixtape-android/specs/031-hidden-addresses`

**Input** (owner, 2026-12-30): make rooms safer so that people do not see each other's IP address; «Скопировать
приглашение» copies only a link; a friend opens the link and Mixtape opens on the invitation.

## User stories

### US1 - Members do not see each other's IP address (P1)

1. **Given** default settings, **when** a room is opened, **then** its members talk through the connection service
   only and nobody's address reaches another member.
2. **Given** «Прямое соединение» is on for the host and a guest, **when** the guest joins, **then** they may connect
   directly, and both were told before connecting that the address is seen.
3. **Given** a room that hides addresses, **when** an app of version 0.16 or older gets its invitation, **then** it
   asks to update and does not connect (it would show its address).
4. **Given** a direct room, **when** a guest with the default settings joins, **then** the guest's address stays hidden.

### US2 - An invitation is one link (P1)

1. «Скопировать приглашение» puts exactly one `https://` link on the clipboard, nothing around it.
2. The link opens a page that opens Mixtape on the invitation; «Войти» is still pressed by the person.
3. Without Mixtape the page offers the Windows and Android downloads.
4. With Droplet Island running, a room link still opens in Mixtape.

### Edge cases

- The invitation arrives while in a room: that room is shown, the invitation is not joined.
- Rooms are turned off: the app says so.
- The link is cut: the page and the app say that it is damaged; the page never passes it on.
- The setting changes while a room is open: it applies to the next room.

## Requirements

- **FR-001** Hidden by default on both sides; one preference, off, turns direct connections on.
- **FR-002** The invitation says whether the room is hidden; hidden ones carry format version 2.
- **FR-003** The notice before connecting matches what will really happen.
- **FR-004** The page asks nothing of the network, stores nothing, and keeps the invitation out of requests.
- **FR-005** Old invitations (format 1, the old link) are still read.

## Success criteria

- **SC-001** In a live room over the service, no member's connection has a direct path or an address of another member.
- **SC-002** The added delay is measured before the release and written into the plan.

## Assumptions

- The service (n0) still sees addresses; the notice and the README say so.
- Both kinds of room need the service to start; the direct connection only lowers the delay.
