# Feature Specification: Sleep timer

**Feature Branch**: `009-sleep-timer`
**Created**: 2026-12-09
**Status**: Draft
**Input**: owner: a sleep timer in the shared player core (so the phone reuses it) and its PC interface: 15/30/45/60
minutes, a custom time, «until the end of the track», a smooth fade-out before the pause, cancel, the remaining time
visible. The phone's interface is mixtape-android spec 022.

## User Scenarios & Testing *(mandatory)*

### User Story 1 - Fall asleep to music (Priority: P1)

The owner picks «30 minutes» in the player bar. The button shows the time left. In the last 30 seconds the music
fades out smoothly, then playback pauses at the position it reached. Nothing else changes: the queue, the volume
setting and the position are kept, and «Play» continues from there at the normal volume.

**Why this priority**: it is the feature.

**Independent Test**: the timer logic with a fake clock: fade start, pause at the deadline, volume untouched; the
audio fader with a fake output device.

**Acceptance Scenarios**:

1. **Given** music plays, **When** the owner picks 15, 30, 45 or 60 minutes, **Then** the button shows the time left
   counting down, and at that time playback is paused after a 30-second fade.
2. **Given** the timer paused playback, **When** the owner presses Play, **Then** the track continues from where it
   paused, at the volume set before.
3. **Given** a timer runs, **When** the owner picks another time, **Then** it replaces the old one (a running fade
   comes back up within a second).

### User Story 2 - Stop after this track (Priority: P1)

The owner picks «Until end of track». The current track plays to its natural end without fading or blending into the
next one; then playback stops, with the next track of the queue ready (paused at its start), so «Play» continues the
queue.

**Why this priority**: the most common choice for albums and audiobooks-like listening; it must ignore crossfade and
smart transitions to be useful.

**Independent Test**: timer logic: while it is armed no successor is lined up, and the end of the track pauses on
the next queue item.

**Acceptance Scenarios**:

1. **Given** crossfade or smart transitions are on, **When** «Until end of track» is armed, **Then** the current track
   ends without overlapping the next one and playback stops.
2. **Given** the owner skips to another track while it is armed, **Then** playback stops at the end of the track that
   is playing then.
3. **Given** the current track is the last of the queue, **Then** playback ends as it does today.
4. **Given** nothing is loaded, **Then** «Until end of track» is not offered (disabled).

### User Story 3 - Change my mind (Priority: P1)

The owner can see the time left at any moment and cancel the timer from the same menu. Cancelling during the fade
brings the volume back up smoothly.

**Why this priority**: a timer that cannot be seen or stopped is a trap.

**Independent Test**: cancel before and during the fade; the view in the playback state disappears.

**Acceptance Scenarios**:

1. **Given** a timer runs, **When** the owner opens the menu, **Then** «Turn off timer» is there and the remaining time
   is shown on the button.
2. **Given** the fade has started, **When** the owner cancels, **Then** the volume returns to normal within a second
   and playback continues.

### User Story 4 - A custom time (Priority: P2)

«Custom…» asks for minutes (1 to 720) and starts the timer.

**Why this priority**: the four presets cover most nights.

**Independent Test**: input validation at 0, 1, 720, 721 and non-numbers.

**Acceptance Scenarios**:

1. **Given** the owner types 90, **Then** the timer runs for 1 h 30 min and shows `1:30:00` counting down.
2. **Given** the owner types 0, 721 or letters, **Then** the start button stays disabled with a hint.

### User Story 5 - The phone uses the same timer (Priority: P2)

The phone's interface (mixtape-android 022) calls the same core functions and reads the same timer state, so both apps
behave identically.

**Why this priority**: the owner falls asleep with the phone more often than with the PC.

**Independent Test**: the core API and the state type are public in `mixtape-player`; the phone builds against the tag.

**Acceptance Scenarios**:

1. **Given** the phone is on the tag that ships this, **Then** it can arm, cancel and read the timer without its own
   timer logic.

### Edge Cases

- The owner pauses by hand while a timer runs: the timer keeps counting; at its end there is nothing to pause and it
  just ends. Pressing Play during the fade window continues the fade from full volume over the time that is left.
- The owner changes the volume during the fade: the new volume is respected, the fade still goes to silence.
- A track change, crossfade or smart transition happens during the fade: the fade covers both tracks and continues.
- The deadline falls in the middle of a crossfade: playback pauses there; Play resumes the blend.
- The PC slept past the deadline: on waking, playback is paused at once without a fade.
- A mix (radio) session: the timer does not stop the mix from loading more tracks while playing; after the pause the
  mix is kept as it is.
- Repeat one with «Until end of track»: stops after the current play.
- «Until end of track» armed while paused: stays armed; it fires when the track ends after Play.
- A track fails while «Until end of track» is armed: the usual skip happens and the timer applies to the track that
  then plays.
- The app restarts or the engine is let go (park), or playback is handed over to Droplet Island: the timer is gone.
- The system clock is changed by hand: the timer follows the wall clock (accepted, rare).

## Requirements *(mandatory)*

### Functional Requirements

- **FR-001**: The timer offers 15, 30, 45 and 60 minutes, a custom 1–720 minutes, and «until end of track».
- **FR-002**: A time-based timer fades the sound out over its last 30 seconds (over half the time if shorter) and then
  pauses playback; the volume setting is never changed by the fade.
- **FR-003**: «Until end of track» lets the playing track end naturally without a crossfade, smart transition or
  gapless successor, then pauses on the next queue item at its start (or ends the queue as today).
- **FR-004**: Arming a timer replaces any running one; cancelling restores the full level within 1 second.
- **FR-005**: The timer state (kind, deadline, whether it is fading, the chosen minutes) is part of the playback state
  both apps already receive; it changes only on arm, cancel, fade start and end. The remaining time is computed by
  the interface.
- **FR-006**: Manual Pause/Play do not cancel the timer (see Edge Cases).
- **FR-007**: The timer is not saved: a restart, a park of the engine or a hand-off to the island ends it.
- **FR-008**: The PC shows a timer button in the player bar and the full-screen player, with the remaining time when
  armed (`mm:ss`, or `h:mm:ss` over an hour), a menu (presets, Custom…, Until end of track, Turn off timer) reachable
  by keyboard, and a hotkey `Z` that opens the menu; all strings in en/ru/uk.
- **FR-009**: The core exposes arm, cancel and read functions and the state type publicly in `mixtape-player`; the PC
  wraps them in IPC commands that the phone mirrors with the same names and payloads.
- **FR-010**: Offline tests cover the timer logic with a fake clock (presets, custom bounds, fade start, deadline,
  cancel, replace, manual pause, sleep past the deadline, end-of-track decisions) and the audio fader with a fake
  output device. No test plays sound or opens a window.

### Key Entities

- **Sleep request**: «after N minutes» (1–720) or «end of track».
- **Sleep state**: kind, deadline (unix ms, time-based only), fade start, chosen minutes, fading flag.

## Success Criteria *(mandatory)*

- **SC-001**: In tests with a fake clock, a 15-minute timer starts its fade at 14:30 and pauses at 15:00, ±0.1 s of
  timer resolution.
- **SC-002**: In tests, the volume setting before and after a timer-ended pause is identical.
- **SC-003**: In tests, no successor is handed to the audio engine while «until end of track» is armed.
- **SC-004**: Owner's live check: 15-minute timer with crossfade on fades smoothly and pauses; «until end of track»
  with smart transitions on stops cleanly; cancel during the fade restores the volume (PC; phone in 022).

## Assumptions

- No user to ask; defaults chosen: 30-second fade, custom range 1–720 minutes, hotkey `Z`, manual pause keeps the timer
  counting, «end of track» stops on the next item paused rather than going idle.
- Not persisted: the player always starts paused after a restart, so a restored timer would have nothing to stop, and
  a timer surviving a crash or update could pause music hours later unexpectedly.
- The hand-off between the app and Droplet Island does not carry the timer (the giving side pauses anyway); carrying it
  can follow later without changing the core API.
- «End of track» does not fade: the track's own ending is the fade.
- Droplet Island and the tray menu get no timer interface in this feature; the island receives the core with the same
  tag and may add one later.
- The phone's interface, its notification and its IPC wrappers are mixtape-android 022; this feature only fixes the
  core API, state type, command names and payloads, and the tag to use.
- Live listening checks are the owner's: agents play no audio.
