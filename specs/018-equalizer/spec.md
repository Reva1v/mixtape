# Feature Specification: Equalizer

**Feature Branch**: `018-equalizer` (from `main`, after `014-live-streams` is merged)
**Created**: 2026-12-22
**Status**: Draft
**Input**: owner 2026-12-22: «сделать крутой эквалайзер сначала только для пк, потом возможно и для телефона … сделать
большой ресёрч … и потом реализовать через спек кит флоу». Decisions: [decisions.md](decisions.md) (they win over
[research.md](research.md)).

## What exists today (checked in the code 2026-12-22, branch with 014 merged in)

- There is no equalizer. `Equalizer.svelte` is the «now playing» bars animation, unrelated; it keeps its name.
- Sound path: the engine thread decodes, resamples to the device rate, applies the normalisation gain, mixes
  crossfades and pushes **one** stereo stream into a 300 ms ring. The device callback pops it, applies pause ramp,
  volume, flush ramp and sleep fader, and writes to the device. Normalisation is before the ring, volume after it.
- Every source goes through that ring: files, tracks still downloading, discovery previews and live broadcasts
  (`SourceOpener::Live`, spec 014).
- The output is reopened when the default device changes, fails or stalls, and after 30 s of pause it is closed.
- The Mixtape app and Droplet Island run the same `crates/session` on the same database, each with its own engine;
  only one of them plays at a time.

## User Scenarios & Testing *(mandatory)*

### User Story 1 - Shape the sound while it plays (Priority: P1)

The owner presses E (or the equalizer button), a panel opens with a curve and five dots. He drags a dot up or down and
hears the change at once, without clicks. One switch turns the whole thing off and the music is exactly as before.

**Independent Test**: render a known signal through the output callback with no device; compare the measured frequency
response with the formula, and the «off» output with today's samples.

**Acceptance Scenarios**:

1. **Given** music plays and the panel is open, **When** he drags «Bass» to +6 dB, **Then** the bass changes while he
   drags (within 100 ms of each movement, plus the device's own buffer), with no click, pause or jump in level.
2. **Given** the equalizer is on, **When** he turns it off, **Then** within 20 ms the output is bit-for-bit what the
   player gives without the feature.
3. **Given** the equalizer is off, **When** he moves a dot or picks a preset, **Then** it turns on by itself.
4. **Given** a curve is set, **When** the app restarts, a track changes (gapless, crossfade, smart transition), he
   seeks, or a live broadcast plays, **Then** the same curve applies, with no gap and no leftover bass from before the
   seek.
5. **Given** the panel has focus on a dot, **When** he presses ↑, **Then** the dot goes up 0.5 dB, a screen reader says
   «Bass, 80 hertz, plus 0.5 decibels», and the player volume does not change.
6. **Given** a wrong move, **When** he presses Ctrl+Z, **Then** the previous curve is back; one drag is one step.

### User Story 2 - Presets (Priority: P1)

He picks a ready preset or saves his own.

**Acceptance Scenarios**:

1. **Given** the panel, **When** he picks «More bass», **Then** the dots move to its values and the sound follows
   without a click.
2. **Given** a preset is chosen, **When** he moves a dot, **Then** the choice becomes «Custom»; the preset is unchanged.
3. **Given** a custom curve, **When** he saves it as «Evening», **Then** it is in the list after a restart and can be
   renamed and deleted (built-in ones cannot).

### User Story 3 - Compare fairly (Priority: P1)

Boosting lowers the overall level (so nothing clips), which makes any curve seem worse than «off». Holding «Compare»
plays the flat sound at the same loudness.

**Acceptance Scenarios**:

1. **Given** «More bass» is on, **When** the panel is open, **Then** it says «Headroom −4.5 dB» and why.
2. **Given** a curve is on, **When** he holds «Compare», **Then** he hears the music without the curve at a matched
   loudness; on release the curve returns. Both switches are click-free.
3. **Given** he holds «Compare», **When** the window loses focus or the panel closes, **Then** the curve returns.

### User Story 4 - See the music (Priority: P2)

A live spectrum of the playing music moves behind the curve from the moment the panel opens.

**Acceptance Scenarios**:

1. **Given** music plays, **When** the panel opens, **Then** the spectrum is moving within 300 ms, at the display's rate.
2. **Given** the panel is closed, the window hidden or the music paused, **Then** nothing is computed or sent for it.
3. **Given** he switches the spectrum off in the panel, **Then** it stays off next time.

### User Story 5 - Expert view (Priority: P2)

The expert switch unlocks everything else on the same curve: frequency, width (Q), type, adding and deleting dots,
exact numbers.

**Acceptance Scenarios**:

1. **Given** expert view, **When** he drags sideways, turns the wheel over a dot, or double-clicks empty space, **Then**
   frequency changes, Q changes, a dot is added (at most 12).
2. **Given** a curve made in expert view, **When** he returns to the simple view, **Then** the sound and the curve stay
   the same; dots there move only up and down.
3. **Given** a selected dot, **Then** type, frequency, gain, Q, on/off and delete are ordinary form controls reachable
   by Tab, so nothing needs the mouse.

### User Story 6 - Correction for my headphones (Priority: P2, last step of v1)

He links a headphone model to the current output once. Its correction from the bundled OPRA database is applied under
his own curve whenever that output is used.

**Acceptance Scenarios**:

1. **Given** the output «FiiO K11», **When** he types «zero red», **Then** Truthear Zero Red models appear; picking one
   lists its profiles with the author and the measurement source; picking a profile applies it, offline.
2. **Given** a profile is linked to the K11, **When** Windows switches to another output, **Then** the correction is gone
   from the first sound there; back on the K11 it returns from the first sound. His own curve applies on both.
3. **Given** a profile, **When** he moves «Strength» to 50 %, **Then** the correction is half as strong in dB.
4. **Given** the picker, **Then** the profile's author is credited prominently, and OPRA with its logo, a sentence about
   it, a link and the licence.

### User Story 7 - Bring a profile as text (Priority: P3, first to cut)

He pastes a parametric profile in the plain text format of AutoEq / squig.link, for a headphone OPRA lacks.

**Acceptance Scenarios**:

1. **Given** the text of an AutoEq `ParametricEQ.txt`, **When** he pastes it, **Then** it becomes the correction for this
   output or his own curve, as he chooses; lines that were not understood are listed by number.
2. **Given** any curve, **When** he presses «Copy as text», **Then** pasting it back gives the same curve.

### Edge Cases

- Output rate 44.1, 48, 96, 192 kHz: the curve is computed for the actual rate; the drawn curve is that one.
- A headset in call mode (16 kHz): a dot at or above 0.45 of the rate is left out of the sound and shown as «not audible
  on this output».
- Device changes in the middle of a drag or of «Compare»: the newest settings apply to the new device from its first
  frame.
- Changes while paused, or while the device is closed: they are in force from the first frame after resume.
- Dragging for minutes at 30 changes per second: the newest one always wins; the queue to the audio thread cannot block.
- Seek and manual skip: filters restart from silence. The ring runs dry (slow download, end of the queue): the same.
- Extreme settings (12 dots at +24 dB, Q 20, 10 Hz): output stays finite; the headroom value grows accordingly.
- A non-finite sample in or out: the filters are reset and that frame passes unfiltered; the sound never stays silent.
- Volume 100 %, normalisation off, a master at full scale: rare overs above full scale are bent by the existing soft
  limiter instead of clipping. It works only while the equalizer changes the sound.
- Sleep timer fade, mute, crossfade, smart transition (which cuts bass by itself): all work on top of the equalizer.
- Stored settings damaged or from a newer version: defaults, a warning in the log, no crash.
- No output device, or its name cannot be read: his curve applies, the headphone section explains that no output is known.
- Two outputs with the same name share one correction. Windows' «2- » prefix for a re-plugged device is ignored.
- The same settings are edited in the Mixtape window and later the island plays: the island uses the saved ones.
- Nothing is playing: the panel works, the spectrum is empty.
- Import of junk, 1 MB of text, `NaN`, decimal commas, `OFF` filters, more than 20 filters: refused or trimmed with a
  message; never a crash.

## Requirements *(mandatory)*

### Functional Requirements

**Sound**

- **FR-001**: The equalizer processes the already mixed stream once, on the output side, so it covers every source
  (files, streams, previews, live broadcasts) and every transition without knowing about them.
- **FR-002**: It is the sum of two layers: *his curve* (one for all outputs) and *headphone correction* (one per output),
  at most 12 + 20 bands. Band types: peak, low shelf, high shelf.
- **FR-003**: Order: loudness normalisation → crossfade → equalizer with automatic headroom → pause/volume/sleep fader →
  soft limiter → device. The limiter runs only while the equalizer changes the sound.
- **FR-004**: Off, or with no effective bands, the output is bit-exact with today's.
- **FR-005**: Every change (drag, preset, on/off, compare, strength, bands added) is click-free and never interrupts
  the music.
- **FR-006**: The audio thread takes no lock, allocates and frees nothing, and writes no log.
- **FR-007**: Headroom is computed automatically from the real sum of both layers and shown; there is no manual preamp.
- **FR-008**: «Compare» plays the flat sound at the estimated loudness of the curve, never above the original level. It
  is never saved.
- **FR-009**: After a seek, a manual skip or a dry ring nothing of the old signal is left in the filters; at gapless
  joins and crossfades the filters keep running.
- **FR-010**: Device and sample rate changes take effect from the first frame of the new output, with that output's
  correction.

**Interface**

- **FR-011**: The panel opens and closes with E, a button in the player bar and in the full-screen player, and from
  Settings → Playback; Esc closes it. It does not cover the player controls and the app stays usable under it.
- **FR-012**: Simple view (default): on/off, presets, a curve with dots that move vertically, headroom, compare, reset.
  Expert view adds the rest (US5). Both edit the same data. There is no 10-slider view.
- **FR-013**: The curve drawn is the response computed for the current output rate, within 0.05 dB of what is played.
- **FR-014**: Everything is usable from the keyboard and by a screen reader (US1.5, US5.3); keys used by the panel do not
  reach the player.
- **FR-015**: Undo and redo inside the panel, 50 steps, one per gesture.
- **FR-016**: The spectrum is on when the panel opens; it stops completely when the panel is closed, the page hidden or
  playback paused. Rust sends at most 10 messages per second; the interface interpolates.
- **FR-017**: With «reduce motion» in Windows the spectrum is off until he turns it on, and dots and curves jump instead
  of animating.
- **FR-018**: All texts exist in EN, UK and RU.

**Data**

- **FR-019**: Settings survive a restart and are shared by the Mixtape app and the island. Dragging does not write to
  disk; the release of the dot does.
- **FR-020**: Built-in presets: Flat, More bass, Less bass, More treble, Less treble, Vocals, Warm, Quiet listening
  (values in plan.md; tuned by the owner by ear). Own presets: up to 50.
- **FR-021**: Headphone profiles come from a bundled OPRA snapshot: search by model, all variants with author and source,
  strength 0–100 %, no network at run time.
- **FR-022**: OPRA data is credited as CC BY-SA 4.0 asks, in the picker and in `THIRD-PARTY-NOTICES.md`, with the changes
  we made to it.
- **FR-023**: The bundled snapshot is produced by a script run by hand and committed; neither builds nor tests use the
  network.
- **FR-024** (P3): Import and export of the plain text parametric format.
- **FR-025**: The core (chain, presets, spectrum, text format, headphone search) has no Windows- or Tauri-specific code,
  so the phone can use it later.

### Key Entities

- **Band**: type, frequency, gain, Q, on/off.
- **His curve**: up to 12 bands and the preset they came from (or «Custom»).
- **Preset**: name and bands; built-in or own.
- **Output correction**: output name, the chosen profile (who, what, bands copied), strength, on/off.
- **Headphone model / profile**: OPRA product; its variants by author and measurement.

## Success Criteria *(mandatory)*

- **SC-001**: Measured response matches the formula within 0.01 dB from 20 Hz to 20 kHz at 44.1, 48, 96 and 192 kHz.
- **SC-002**: In the click test (low sine at −6 dBFS, any change, 24 phases) energy above 6 kHz stays below −90 dBFS.
- **SC-003**: From a dot's movement to the first changed sample: at most 100 ms, excluding the device buffer.
- **SC-004**: CPU: 32 bands at 48 kHz cost at most 1 % of one core (2 % during a change); closed panel and equalizer off
  cost nothing measurable; the open panel with spectrum adds at most 1 % of a core in Rust and keeps 60 fps.
- **SC-005**: Zero allocations in the callback, proven by a test, including changes and flushes.
- **SC-006**: Idle RAM stays under the constitution's 150 MB; the closed feature adds under 1 MB. The installer grows by
  at most 1 MB.
- **SC-007**: Headphone search answers in under 50 ms.
- **SC-008**: The owner, by ear: no clicks while dragging and switching presets on bass-heavy music; compare sounds
  equally loud; switching outputs switches the correction.

## Clarifications

### Session 2026-12-22 — answered by the owner

- PC first, core portable. Correction lives in Mixtape; Equalizer APO on this PC is ignored entirely. OPRA profiles in
  v1, last. One curve with dots, simple and expert. Spectrum on at once. We propose presets, he tunes them.

### Session 2026-12-22 — «default, owner may change»

- Q: Is his own curve per output or shared? → One for all outputs; only the headphone correction is per output.
- Q: Does the on/off switch also cover the correction? → Yes, one switch for all; the correction has its own as well.
- Q: What happens when he edits while it is off? → It turns on.
- Q: Off or on after installing? → Off, «Flat».
- Q: Where does it live? → A floating panel above the player bar; button in the bar and full-screen player; hotkey E.
- Q: What is «off» in compare? → No curve and no correction, at matched loudness.
- Q: How far do dots go? → ±12 dB by dragging; numeric fields to ±24 dB, the scale grows.
- Q: Keep text import/export although APO is ignored? → Yes as P3, only as a way to bring profiles; first to cut.
- Q: Presets per track, album or genre; linear phase; balance, crossfeed? → Not in v1.
- Q: Do settings travel to the phone? → No; the phone has no equalizer yet.

## Assumptions

- `014-live-streams` is merged first; live sources need nothing special (they pass the same ring).
- The headphone behind an analogue output cannot be detected; he links it once.
- Built-in presets may change between versions; a chosen preset is stored with its bands, so his sound does not.

## Out of scope

Phone interface, detection of Equalizer APO, `GraphicEQ`/convolution import, cut/notch filters, left/right curves,
balance, mono, crossfeed, true-peak limiter, sync of settings between devices.
