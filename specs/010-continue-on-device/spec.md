# Feature Specification: Continue playback on the other device

**Feature Branch**: `010-continue-on-device`

**Created**: 2026-12-09

**Status**: Draft

**Input**: Owner decision: a button «Продолжить на телефоне» on the PC and «Продолжить на ПК» on the phone. The other device takes over the queue, the current track, the position (and the mix with its chip, if one runs) and starts playing; the sender pauses. Plus: when the app opens on one device and the other one played recently and is now paused or stopped, a hint «Играло на ПК — продолжить?». Transport: the existing PC ↔ phone link of the stats sync (`mixtape_sync::peer`: QR pairing, mDNS, then known addresses including Tailscale).

**Scope across repos**: the protocol, the payload and the rules live in this repo's shared crates (`mixtape-sync`, `mixtape-player`) and are used by the PC app (`crates/session`, `ui/`). The phone side is built in `../mixtape-android` against a core tag and is tracked from this spec, as in `specs/004-open-shared-links`. Droplet Island embeds `mixtape-session`; it gets the PC behaviour when it moves to the new core, nothing island-specific is built here.

## Clarifications

### Session 2026-12-09

No owner was available; each question was settled with the default below and is repeated under Assumptions.

- Q: Does the receiving device ask for confirmation before it starts playing? → A: No. The owner said «starts playing»; both devices are his and paired.
- Q: What happens to the receiver's own queue? → A: It is replaced, as the island hand-off (specs 005) already does.
- Q: Which device is offered when several are paired? → A: A device holds one pairing today (the phone one PC, the PC one phone; a new pairing replaces the old). The button names that one device. The rule for a future multi-pairing build is in Assumptions.
- Q: How can the PC reach the phone, which only dials out? → A: The phone keeps a live connection to the PC while the app is on screen or its playback service runs; the PC sends over it. Without that connection the PC button says the phone is not reachable.
- Q: How recent is "played recently" for the hint? → A: Within the last 12 hours, and later than this device's own last playback.
- Q: Volume? → A: Not carried; each device keeps its own.
- Q: Tracks the receiver doesn't have? → A: YouTube Music tracks are streamed (and stored as library stubs like synced plays). Local files of the sender are left out of the receiver's queue.

## User Scenarios & Testing *(mandatory)*

### User Story 1 - Continue on the phone from the PC (Priority: P1)

The owner listens on the PC and is about to leave. He presses «Продолжить на телефоне» in the player bar (or in the tray menu when the window is hidden). The PC pauses at once; the phone, where Mixtape is open or its media notification is showing, starts the same track from the same second, with the same queue after it, the same shuffle and repeat, and the mix that was running keeps adding tracks with the same chip. The PC shows «Играет на <имя телефона>».

**Why this priority**: this is the feature as the owner described it, in the direction he uses most (leaving the desk).

**Independent Test**: with both on home Wi-Fi and the phone app open, play an album track on the PC at 1:30, press the button, check the phone plays that track from about 1:30 with the album after it and the PC is paused.

**Acceptance Scenarios**:

1. **Given** the PC plays a queue and the phone is reachable, **When** the owner presses «Продолжить на телефоне», **Then** the PC pauses, and within 3 seconds the phone starts the current track at the PC's position (±1 s), with the same upcoming tracks in the same order, shuffle and repeat.
2. **Given** a mix runs on the PC with a chip selected, **When** playback moves to the phone, **Then** the phone's queue shows the same mix tracks, the same chip is selected, and when the queue runs low the phone adds more tracks of that mix.
3. **Given** the phone's app is in the background and its playback service runs (playing something else or paused with the media notification), **When** the PC sends, **Then** the phone starts playing without being opened and its media notification shows the new track.
4. **Given** the phone is not reachable (app closed, phone away, Wi-Fi off), **When** the owner looks at the button, **Then** it is shown disabled with «Телефон не на связи: откройте Mixtape на телефоне», and pressing it (or the tray item) changes nothing.
5. **Given** the phone refuses or doesn't answer within 10 seconds, **When** the transfer fails, **Then** the PC resumes from where it paused (if it was playing) and shows why: «Телефон не ответил» / «На телефоне нечего играть: локальные файлы не переносятся» / the phone's error.
6. **Given** the PC window is hidden in the tray, **When** the owner picks «Продолжить на телефоне» in the tray menu, **Then** the same thing happens and the window stays hidden.

---

### User Story 2 - Continue on the PC from the phone (Priority: P1)

The owner comes home with music playing on the phone and presses «Продолжить на ПК» in the phone's player. The phone finds the PC (as the stats sync does), pauses, and the PC (window open, minimised or in the tray) starts the same track from the same second with the same queue and mix.

**Why this priority**: the other half of the owner's request; symmetric with story 1.

**Independent Test**: play a playlist on the phone, press the button at home with Mixtape running on the PC in the tray, check the PC plays it from the same point and the phone is paused.

**Acceptance Scenarios**:

1. **Given** the phone plays and Mixtape runs on the PC (window or tray), **When** the owner presses «Продолжить на ПК», **Then** the button shows progress, the phone pauses, and within 3 seconds after the PC is found the PC plays the same track at the same position with the same queue, shuffle, repeat and mix.
2. **Given** the PC can't be found within 8 seconds (PC off, asleep, Mixtape closed, other network without Tailscale), **When** the search ends, **Then** the phone keeps playing (it never paused) and shows «ПК не найден: запустите Mixtape на компьютере».
3. **Given** the PC is in the tray, **When** it receives, **Then** it plays without showing the window.
4. **Given** the PC was playing something else, **When** it receives, **Then** its queue is replaced by the phone's.

---

### User Story 3 - Hint to continue where the other device stopped (Priority: P2)

The owner paused music on the PC in the evening and opens Mixtape on the phone the next morning (or the other way round). Above the mini player a hint appears: «Играло на ПК — продолжить?» with the track's cover, title and the second it stopped at. «Продолжить» starts that queue here from that second; ✕ hides the hint. The hint never shows when the other device is playing right now (the button covers that) or when this device played more recently.

**Why this priority**: convenience on top of stories 1–2; useful but not what the owner asked for first.

**Independent Test**: pause on the PC, close the phone app, open it: the hint shows the PC's track; press «Продолжить»: the phone plays it from the paused second.

**Acceptance Scenarios**:

1. **Given** the other device paused or stopped within the last 12 hours, later than this device last played, and this device isn't playing, **When** the app opens (cold start, or back to the front after 5 minutes or more away), **Then** the hint shows the other device's name, the track and the position.
2. **Given** the hint is shown, **When** the owner presses «Продолжить», **Then** this device restores the other device's queue, track, position, shuffle, repeat and mix and plays.
3. **Given** the hint is shown, **When** the owner presses ✕ or starts anything else, **Then** the hint goes away and doesn't come back for that same stopped state.
4. **Given** the other device is playing now and is reachable, **When** the app opens, **Then** no hint shows.
5. **Given** the other device was last seen playing and then went out of reach (the owner left home with the PC still playing), **When** the phone app opens away from home, **Then** the hint shows with «Играло на ПК» and the position estimated up to the moment the connection dropped; it works without reaching the PC.
6. **Given** the other device is not reachable now, **When** the owner accepts a hint, **Then** this device plays from the remembered state; nothing is sent to the other device.

---

### User Story 4 - Old versions stay calm (Priority: P1)

The owner updates only one of the devices. Nothing breaks: stats sync keeps working, and the button tells him what to update instead of failing.

**Why this priority**: the two apps update separately (GitHub releases, in-app updater); a protocol change must not break the existing sync.

**Independent Test**: new PC with the previous phone release (and the reverse): stats sync still exchanges; the new side's button reads «Обновите Mixtape на телефоне» / «… на ПК».

**Acceptance Scenarios**:

1. **Given** a new phone and an old PC, **When** they meet, **Then** the play log and recent searches are exchanged as before and the phone's button reads «Обновите Mixtape на ПК» (disabled).
2. **Given** an old phone and a new PC, **When** the phone syncs, **Then** the sync works as before and the PC's button reads «Обновите Mixtape на телефоне» (disabled).
3. **Given** a later build adds a message this build doesn't know, **When** it arrives on a live connection, **Then** it is ignored and the connection stays up.

### Edge Cases

- **Local files**: queue items that are local files of the sender (no YouTube Music id) and are not in the receiver's library are left out; if the current track is one of them, the receiver starts the next item it keeps at 0:00; if it keeps nothing, it refuses with «нечего играть» and the sender keeps playing.
- **Track not in the receiver's library**: it is added as a stub with title, artists, album and duration (as synced plays are) and streamed; a downloaded copy on the receiver plays locally.
- **Stream unavailable on the receiver** (private upload, region): the receiver's player skips it as it does today; the sender has already paused.
- **Huge queue**: at most 1 000 items travel: up to 200 before the current one and the rest after it.
- **Shuffle on**: the receiver keeps the shuffled order and can still turn shuffle off back to the original order (items left out are left out of that order too).
- **Mix whose continuation no longer works on the receiver**: the queue that arrived still plays; the mix falls back to its existing "more failed" handling.
- **Mix seeded by a local file that was left out**: the mix is dropped, the queue stays.
- **Both devices press the button at the same moment**: each gets the other's transfer while waiting for its own; both refuse with «занято», both resume; nothing is lost.
- **A second transfer while one is in flight on the same device**: refused as busy.
- **Unpaired on one side**: the live connection is refused like any sync connection; buttons hide once the pairing is gone; a hint from the old pairing is discarded.
- **Clock difference between devices**: no absolute times cross the wire; "how long ago" is sent as a duration and stamped with the receiver's own clock.
- **Position past the end of the track**: clamped to the track's length minus 1 s.
- **Nothing playing on the sender** (empty queue): the button is disabled.
- **PC asleep or Mixtape fully closed on the PC**: unreachable; the phone says so. If the island's music module owns the playback and runs the new core, it answers instead of the app.
- **Phone paused in the background for long**: Android may stop the playback service and cut its network; then the PC can't reach it (story 1, scenario 4). The phone keeps the live connection for 10 minutes after playback stops in the background, then closes it.
- **Phone on mobile data**: no live connection is kept (battery); «Продолжить на ПК» still tries all known addresses, including Tailscale.
- **Listens and scrobbles**: the sender ends its listen at the pause, the receiver starts a new one; a track split across devices may count as two partial plays. No extra scrobble logic.

## Requirements *(mandatory)*

### Functional Requirements

- **FR-001**: Each app MUST show «Продолжить на <имя устройства>» (PC: player bar, full-screen player, tray menu; phone: player sheet and its ⋯ menu) only when a pairing exists, naming the paired device.
- **FR-002**: The button MUST be disabled with a reason when the queue is empty, the other device is not reachable («не на связи»), or the other device runs a version without this feature («Обновите Mixtape на …»).
- **FR-003**: Pressing the button MUST pause the sender once the other device is connected (never during the search for it), send the playback state, and resume the sender if the receiver refuses or doesn't answer within 10 s; on success the sender stays paused and shows «Играет на <имя>».
- **FR-004**: The playback state MUST carry: queue items (track id, title, artists, album, duration, how it got into the queue), the current item, the position, shuffle with the original order, repeat, the queue's context, and the mix session with its chip; it MUST NOT carry volume or absolute timestamps.
- **FR-005**: The receiver MUST replace its queue with the received one, store unknown tracks as library stubs, leave out items it can't play (sender-local files), start the current (or next kept) item at the received position and play, without asking.
- **FR-006**: The receiver MUST accept playback state only from the paired device over the pairing-key-authenticated channel; anything else MUST be refused as the sync refuses it today.
- **FR-007**: The phone MUST keep a live connection to the PC while the app is on screen or playing, and for 10 minutes after playback stops in the background, on Wi-Fi only; it MUST find the PC the way the stats sync does (mDNS, last good address, code addresses, manual address).
- **FR-008**: Over the live connection each side MUST tell the other its playback state when it changes (play, pause, stop, track change, queue change, seek; at most once per second) and its position at least every 30 s while playing (in the heartbeat when nothing else was sent); each side MUST remember the other's last state across restarts.
- **FR-009**: A dead live connection MUST be noticed within 75 s (heartbeat every 30 s) and the button MUST switch to «не на связи».
- **FR-010**: The hint MUST show on app open (cold start, or back to the front after ≥ 5 min away) when the other device's remembered state has a track, it is not playing-and-reachable, its last activity is within 12 h and later than this device's last playback, and this device isn't playing; it MUST NOT show again for the same state after ✕ or after local playback starts.
- **FR-011**: Accepting the hint MUST restore the remembered state (position estimated up to when the other device was last heard if it was playing) and play; it MUST work with the other device unreachable.
- **FR-012**: The protocol change MUST be negotiated: devices that don't announce it never receive the new messages, and their stats sync MUST work unchanged; unknown future messages on the live connection MUST be ignored.
- **FR-013**: On the PC, receiving MUST work with the window open, minimised or hidden in the tray, and MUST NOT show the window.
- **FR-014**: Nothing MUST leave the two devices: no cloud relay, no push service.
- **FR-015**: All new texts MUST exist in ru, uk and en on both apps.

### Key Entities

- **Play state**: what a device is playing: queue items with track metadata, current item, position, shuffle and original order, repeat, context, mix session, status (playing / paused / stopped), "last played ago", and a stamp that changes with every new state.
- **Live connection**: the phone-initiated, encrypted, long-lived session between the paired devices that carries play states, transfers and heartbeats.
- **Transfer**: a one-time request "take over this play state and play", answered with done or a refusal reason.
- **Remembered peer state**: the other device's last play state, when it was heard (by this device's clock), and whether the connection is up; drives the button and the hint.
- **Hint**: the offer to continue the remembered peer state, dismissable per state stamp.

## Success Criteria *(mandatory)*

### Measurable Outcomes

- **SC-001**: On home Wi-Fi with the live connection up, from the button press to sound on the receiver: ≤ 3 s for a downloaded or cached track, ≤ 5 s for a streamed one (95th percentile over 20 tries).
- **SC-002**: The receiver starts within ±1 s of the sender's position in 20 of 20 tries.
- **SC-003**: The queue that arrives has the same tracks in the same order as the sender's (window of 1 000 around the current one), checked on queues of 1, 50 and 3 000 items.
- **SC-004**: 0 regressions of the stats sync against the previous release of the other app (both directions of version mismatch).
- **SC-005**: A device without the pairing key can't start, stop or read anything on the other device (0 accepted messages in the test suite's foreign-key cases).
- **SC-006**: The phone's live connection costs ≤ 1% battery per hour above the same playback without it, screen off (owner's Android battery stats over 1 hour).
- **SC-007**: The hint appears within 2 s of the app becoming visible when it applies, and never when the other device is playing and reachable.

## Assumptions

- The receiver doesn't ask; it plays at once (owner's wording). No setting to turn receiving off in this version.
- The receiver's previous queue is replaced and not kept (same as the island hand-off).
- One pairing per device, as today. If a later build allows several, the button offers the device with a live connection heard most recently; with none reachable, the one that played last. Not built now.
- The PC can't dial the phone; the phone only dials out and keeps the live connection. There is no way to wake a phone whose app and playback service are gone (no push service, FR-014); story 1 then reports «не на связи».
- Live connection only on Wi-Fi; the manual «Продолжить на ПК» tries every known address on any network (Tailscale included).
- After the phone's playback stops in the background, the live connection stays up for 10 minutes, then closes; Android may cut it earlier when it stops the playback service.
- "Recently" for the hint = 12 hours. "App open" = cold start or back to the front after at least 5 minutes away.
- The hint doesn't pause the other device when accepted; if the PC is still playing at home while the phone continues outside, the PC keeps playing until the owner stops it.
- Volume stays per device. Equaliser and output device are not touched.
- Mix continuation tokens are reused as they are; both devices normally use the same YouTube Music account. If a token fails on the receiver, the existing mix fallback applies.
- A listen split across devices may log as two partial plays and, rarely, scrobble twice; accepted.
- Droplet Island hosting `mixtape-session` behaves as the PC app once it moves to the new core; that move is the island's own task.
