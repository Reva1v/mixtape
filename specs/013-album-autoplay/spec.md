# Feature Specification: Autoplay after the queue ends

**Feature Branch**: `013-album-autoplay`
**Created**: 2026-12-10
**Status**: Draft
**Input**: owner: playback must not stop after an artist's album ends; it continues with a radio (mix) from the LAST
song of the album, like YouTube Music's autoplay, without repeating the album's tracks already in the queue. Works on
the PC and the phone (the phone's interface is mixtape-android spec 025).

## What exists today (2026-12-10)

- The queue (`crates/player/src/queue.rs`) ends when `peek_next(true)` has nothing: on a natural end `Player::on_engine`
  (`EngineEvent::Ended`, `last`) sets the status `Idle` at position 0; «next» on the last track does nothing
  (`queue.advance(false)` is `None`); a last track that cannot load (`start_current`) or fails in the engine
  (`EngineEvent::Error`) ends in `stop_idle()`.
- «Включить микс» (PC `crates/session/src/commands/mix.rs` `mix_start`, phone `src-tauri/src/mix.rs` `mix_start`)
  fetches a radio (`yt.radio(seed)`), drops a clip seed's audio twin by title, stores the tracks (`page_of`) and
  replaces the queue (`Player::start_mix` → `MixSession`, `QueueContext::Mix`). A running `MixSession` keeps itself
  fed: on every `QueueChanged` the shell's `top_up` asks `Player::mix_begin_more` (≤ `LOW_WATER` = 5 tracks left) and
  appends the next page as `Origin::Mix` items, skipping ids it already handed out (`seen`). PC: a network failure with
  ≤ 1 track left shows the «mix:offline» toast. The PC needs a YouTube Music account for mixes (`need_account`), the
  phone does not.
- A chip switch (`mix_accept_chip`) keeps only the played items and the current one in `seen`; queue items that stay
  (user-queued, or a non-mix part ahead) may come back in the chip's page.
- Phone: status `idle` stops the foreground `PlaybackService`, drops the Wi-Fi lock and audio focus
  (`MediaPlugin.update`, `Snapshot.active` = playing | loading | buffering).
- spec 011 (multi-seed mix, written in parallel) moves the whole radio path into a shared module
  `mixtape_sync::radio_mix` (`RadioSource`, `Avoid` dedupe by id / clip→audio source / same song at
  `PAIR_TOLERANCE_MS`, `start`, `more`) and changes `MoreRequest` to a list of cursors.

## Scope

Every finite queue: an album, a playlist, an artist's tracks, the library, liked songs, a single track from search,
a recognised track. Not a queue that already is a mix (`QueueContext::Mix` or a running `MixSession`), which never
ends. Why all of them: the owner named albums, but the problem («the music just stops») and the cure are the same for
any finite queue, and YouTube Music's autoplay applies to all of them; a per-context rule would only add a setting
nobody asked for. The setting below turns it off for everyone who prefers silence.

## User Scenarios & Testing *(mandatory)*

### User Story 1 - The album flows into a mix (Priority: P1)

The owner plays an album. While its second-to-last track plays, a radio from the album's last track is fetched and
appended after it. The last track blends into the first mix track exactly as two tracks of any queue do (gapless,
crossfade or smart transition, per the settings), and the mix then goes on for as long as he listens, fed like any mix.
No track of the album comes back in the mix.

**Why this priority**: it is the feature.

**Independent Test**: player tests with a fake shell: a 5-track album emits one `AutoplayDue`, when track 4 starts,
seeded with track 5; the accepted page is appended as `Origin::Mix`; the first mix track is the lined-up successor of
track 5. `radio_mix` tests with a fake `RadioSource`: album tracks and their twins never reach the page.

**Acceptance Scenarios**:

1. **Given** an album of N ≥ 2 tracks plays with repeat off, **When** track N−1 starts, **Then** a radio seeded with
   track N is requested once and its tracks are appended after track N.
2. **Given** the radio arrived, **When** track N ends, **Then** the first mix track follows without a gap (or with the
   configured blend) and the queue keeps growing from then on like a mix.
3. **Given** the radio returns queue tracks (or their twins: the same song under another id, a clip of an audio track),
   **Then** they are left out; if a whole page is left out, up to 2 more pages are read; if none of them has a new
   track, playback ends as today.
4. **Given** a playlist, the library, liked songs or one search result, **Then** the same happens at its end.

### User Story 2 - The rules I set still hold (Priority: P1)

Repeat all keeps looping the album, repeat one keeps repeating the track, shuffle keeps shuffling the album, the sleep
timer still stops, and the owner's own queue edits win.

**Why this priority**: autoplay must never override an explicit choice.

**Independent Test**: the pure «is autoplay due» decision over repeat, context, status, remaining count, setting and
phase; queue tests for shuffle with appended mix items; player tests for edits and the sleep timer.

**Acceptance Scenarios**:

1. **Given** repeat all or repeat one, **Then** nothing is requested and the queue behaves as today.
2. **Given** repeat is switched off on the second-to-last or last track, **Then** autoplay becomes due at once.
3. **Given** shuffle is on, **Then** the seed is the track that plays last (the last item in play order); the mix part
   is appended after the album and is never shuffled into it; turning shuffle on after the mix was appended shuffles
   only the part before the first mix item.
4. **Given** the owner adds tracks («Play next» / «Add to queue») near the end, **Then** they play before the mix.
5. **Given** the owner removes every upcoming mix item, or presses «Clear» in the queue, while an album track plays,
   **Then** autoplay is dismissed for this queue: the mix stops feeding and nothing is appended until another queue
   starts.
6. **Given** «Autoplay» is off in the settings, **Then** the queue ends as today.
7. **Given** the sleep timer «until end of track» is armed on the last album track, **Then** playback stops after it
   and the mix does not start by itself.

### User Story 3 - I can see what comes next (Priority: P1)

In the queue panel a divider «Up next: mix from <last track title>» stands before the first appended track; the mix
chips («Знакомое», «Новое»…) appear as for any mix and switch only the mix part.

**Why this priority**: without it, strange tracks after an album look like a bug.

**Independent Test**: a pure UI helper places the divider before the first `Origin::Mix` item of a non-mix queue,
names the seed, and keeps drag indices right.

**Acceptance Scenarios**:

1. **Given** the mix was appended, **Then** the divider shows the seed's title; with the seed unknown, «Up next: mix».
2. **Given** a mix chip is picked, **Then** only the items after the divider are replaced; the album stays, and no
   album track comes back in the chip's page.
3. **Given** a queue that is a mix from the start, **Then** no divider is shown.

### User Story 4 - Nothing breaks when the radio cannot come (Priority: P1)

Offline, without an account (PC), or when YouTube Music makes no radio, the album ends exactly as it does today, without
an error toast.

**Why this priority**: autoplay is a bonus; its failure must not look like a playback error.

**Independent Test**: the player with a failing shell: phase `Failed`, the queue unchanged, `Idle` at the end, no
`PlayerEvent::Error` from autoplay.

**Acceptance Scenarios**:

1. **Given** the radio request fails, **Then** the album ends as today; a network failure is retried once when the
   network returns while the album still plays.
2. **Given** the last track ends while the radio is still loading (slow network, short track), **Then** the player
   waits in `Loading` (the phone's service stays in the foreground) until the page lands, then starts the first mix
   track; if the fetch fails or takes longer than `AUTOPLAY_TIMEOUT` = 20 s, it goes `Idle` as today.

### User Story 5 - The phone does the same (Priority: P2)

The decision, the waiting and the append live in `mixtape-player`; the fetch and the dedupe live in
`mixtape_sync::radio_mix`; the phone (mixtape-android 025) wires the event, the setting and the interface, and its
foreground service keeps playing through the transition with the screen off.

**Why this priority**: the owner listens to albums on the phone at least as often.

**Independent Test**: the core API is public in `mixtape-player` / `mixtape-sync`; the phone builds against the tag.

**Acceptance Scenarios**:

1. **Given** the phone is on the tag that ships this, **Then** it needs no autoplay logic of its own: only the fetch on
   `PlayerEvent::AutoplayDue` through `radio_mix`, the setting and the divider.

### Edge Cases

- An album of 1 track (or a single search result): autoplay is due as soon as it starts; the seed is that track. If
  that one track cannot play at all, it never starts and the queue stops as today (error toast, no autoplay).
- The last track is unplayable: if the mix was already appended, the usual error skip moves into the mix; if the radio
  is still loading, the player waits (US4.2); if autoplay failed, the queue stops as today.
- «Next» on the last track: with the mix appended it moves into the mix; while the radio is still loading it does
  nothing, as today (the fetch goes on).
- The page lands during the crossfade window of the last track: the existing stalled-successor path starts the first
  mix track right after the last one ends (a short gap instead of a blend); no new code.
- Double trigger (several `Started`/queue edits while loading, a restart of the same track, repeat toggled off and on):
  one request per queue; a second `begin` while `Loading` returns nothing; a page for an older generation is dropped.
- The owner starts another album while the radio loads: the old page is dropped (generation bumped by every queue
  replacement: `play_tracks`, `start_mix*`, 011's `play_seeds`/`start_blend`, `restore_snapshot`).
- The owner pauses while the player waits at the end: the page is appended and its first track becomes current,
  loaded paused; nothing plays until Play.
- The app restarts with the album paused on its last track: nothing is fetched until Play (autoplay is only due while
  playing).
- A queue restored or carried with the mix part already in it keeps it; a restored `MixSession` keeps feeding it; a
  carried queue without a session shows the divider without a seed title and autoplays again at its end, deduplicated
  against the whole queue.
- The setting is turned off after the mix was appended: the appended part stays (it is in the queue, removable) and
  keeps feeding as a mix; nothing new is started by autoplay.
- The current track is a mix item: the queue is now a mix in all but context; «Clear» and removals keep it feeding,
  as for mixes.
- Droplet Island and any host that never calls `set_autoplay(true)`: no change (off by default in the core).

## Requirements *(mandatory)*

### Functional Requirements

- **FR-001**: Autoplay is due when it is enabled, the queue is not a mix, repeat is off, the status is `Playing`,
  `Buffering` or `Loading`, at most `AUTOPLAY_AHEAD` = 1 item is left after the current one in play order, and the
  phase is `Idle`. Then the core emits one `PlayerEvent::AutoplayDue(AutoplayRequest { seed, generation })`, seed = the
  last queue item.
- **FR-002**: The shell fetches the radio through 011's shared path: `mixtape_sync::radio_mix::after_queue` (a
  one-seed `start` whose `Avoid` set is pre-filled with every queue item: id, clip→audio source, same-song key at
  `PAIR_TOLERANCE_MS`); a page left empty by the dedupe leads to at most `MAX_EMPTY_PAGES` = 2 continuation reads.
  The whole fetch is bounded by `AUTOPLAY_TIMEOUT` = 20 s.
- **FR-003**: Appended tracks are `Origin::Mix`; the queue context stays as it was; a `MixSession` (seed = the last
  queue item, `seen` = the queue plus the page) is installed, so chips, continuation pages, the offline fallback and the
  snapshot work as for mixes. A chip switch keeps every item that stays in the queue in `seen`.
- **FR-004**: The successor is lined up by the existing `refresh_next` (stream opened ahead, crossfade, gapless within
  an album, smart transitions); autoplay adds no audio path of its own.
- **FR-005**: Repeat all/one, the sleep timer and user queue edits keep their behaviour; removing all upcoming mix
  items or «Clear» while a non-mix item is current dismisses autoplay and drops the autoplay `MixSession`; shuffle
  never mixes the mix part into the part before it.
- **FR-006**: A failure or an empty result leaves the queue as it was and ends playback as today, with no toast; a
  `Network` failure retries once when the network returns while autoplay is still due.
- **FR-007**: When the queue runs out (natural end, last track unplayable) while the phase is `Loading`, the player
  waits in status `Loading` instead of `Idle`; the page then starts the first mix track (or loads it paused if the
  owner paused meanwhile); a failure ends in `Idle`. Not when the sleep timer stopped playback or `MAX_SKIPS` was hit.
- **FR-008**: The setting «Autoplay» («Автопродолжение»), default on, in Settings → Playback, with a hint; stored in
  `Prefs.autoplay` and applied with the other playback preferences. On the PC it needs a connected account (as
  «Включить микс»); without one it is skipped silently and the hint says so. The phone needs none.
- **FR-009**: The queue panel shows the divider «Up next: mix from …» before the first mix item of a non-mix queue;
  `QueueView.autoplay_seed` carries the seed for its title. Strings in en/ru/uk.
- **FR-010**: The core API (`Player::set_autoplay`, `autoplay_accept`, `autoplay_failed`, `autoplay_retry`,
  `autoplay_dismiss`, `PlayerEvent::AutoplayDue`, `QueueView.autoplay_seed`, `radio_mix::after_queue`,
  `autoplay::AUTOPLAY_TIMEOUT`) is public; the phone mirrors the wiring in mixtape-android 025.
- **FR-011**: Offline tests cover the decision, the dedup, the phases, the waiting, the queue rules and the UI helper
  (see plan). No test plays sound, opens a window or goes online.
- **FR-012**: Depends on spec 011's core phase (`radio_mix`, `RadioSource`, `Avoid`, the cursor `MoreRequest`). If
  013's core is built first, it creates the one-seed subset of `radio_mix` (trait, `Avoid`, `after_queue`) and 011
  extends it; never two radio paths.

### Key Entities

- **Autoplay phase**: `Idle` → `Loading { seed }` → `Active` | `Failed { retry }` | `Dismissed`; plus `waiting`
  (the queue ran out during `Loading`); reset to `Idle` with a new generation whenever the queue is replaced.
- **Autoplay request**: seed track id + generation.

## Success Criteria *(mandatory)*

- **SC-001**: In player tests, a 5-track album requests exactly one radio, at track 4, seeded with track 5; repeat
  all/one request none.
- **SC-002**: In `radio_mix` tests, no returned track equals, maps to (clip→audio) or is a twin of a queue track.
- **SC-003**: In tests, the first mix track is handed to the engine as the successor of the last album track (no `Idle`
  between them); a late page after the end starts it from `Loading`, never from `Idle`.
- **SC-004**: Owner's live check: an album with crossfade on ends into a mix without a pause; the divider names the last
  track; offline the album just stops (PC; phone in 025 with the screen off).

## Assumptions

- Owner decisions (2026-12-10, not re-asked): seed = the LAST song of the album; behaviour like YouTube Music
  autoplay; no album repeats. Scope decided: any finite queue (album, playlist, single track), not only albums.
  Order decided: 011 core first, then 013.
- Defaults chosen here: all finite queues; request when 1 track is left (a whole track of slack for the radio and the
  successor's stream); wait at most 20 s at the end; 2 extra pages; with shuffle the seed is the last track in play
  order (what actually plays last, as YouTube Music does).
- Waiting in `Loading` instead of a 15 s «late start from `Idle`» (the stopped draft's idea): on the phone `idle`
  stops the foreground service and cuts the network with the screen off, so a start from `Idle` would often fail;
  `Loading` keeps the service and needs no timer in the core (the shell's timeout bounds it).
- The dedupe lives in 011's `Avoid` (one rule for mixes and autoplay); the player only filters ids.
- The setting is worth having: some albums (live sets, classical, audiobook-like) are meant to end in silence, and it
  costs one switch; default on because the owner asked for the behaviour.
- «Next» while loading does nothing (as today) rather than waiting: with the request one track early this is rare.
- No toast on failure: the owner asked for «stop as today».
- Droplet Island gets the core with the tag and stays off until it opts in; no island UI here.
- Live listening checks are the owner's: agents play no audio.
