# Feature Specification: Mix from selected tracks

**Feature Branch**: `011-multi-seed-mix`

**Created**: 2026-12-10

**Status**: Draft

**Input**: Owner: «сделать так, чтобы можно было собрать микс из разных песен, то есть к примеру я выбираю 3 трека и по ним собирается микс». Owner decision (settled, not to be re-asked): multi-select in every track list — Ctrl/Shift-click on the PC, long press on the phone — in the library, playlists, albums, search and artist pages, then an action «Микс из выбранных»; play / add to queue for the selection too where it is cheap. Works on the PC and the phone.

**Scope across repos**: YouTube Music has no radio over several seeds, so the blend (fetch each seed's radio, interleave, dedupe, continue) is built in this repo's shared crates (`mixtape-yt`, `mixtape-player`, `mixtape-sync`) and used by the PC app (`crates/session`, `ui/`). The phone builds its selection UI and wiring in `../mixtape-android` (`specs/023-multi-seed-mix`) against a core tag. Droplet Island embeds `mixtape-session` and gets the PC behaviour with the new core; nothing island-specific is built. A later feature (specs 013: the queue ends → radio from its last track) reuses the same entry point with one seed, so the entry point takes `1..=N` seeds and one seed gives exactly today's «Включить микс» page. 011 and 013 share the next core tag (planned `v0.10.0`) and both touch `crates/player/src/mix.rs`; the coordination is in plan D11.

## Clarifications

### Session 2026-12-10

No owner was available beyond the decision above; each question was settled with the default below and is repeated under Assumptions.

- Q: How many seeds at most? → A: 5 (`MAX_SEEDS`). Each seed costs one `next` call to start and one per top-up; at 2 calls in flight 5 seeds start in about the time of 3 calls (≈ 2–4 s), and past 5 each seed's share of the mix is too thin to hear. A larger selection is allowed; the mix takes 5 seeds spread evenly over it and says so.
- Q: What plays first? → A: The seeds themselves, in list order, at once (before any radio arrives); then the blended radio. The owner hears what he picked, and nothing waits on the network.
- Q: Does a selection of one track behave like «Включить микс»? → A: Yes, identically, chips included. Chips are offered only for one seed: a chip filters one radio, and applying one seed's chip to a blend would mislead.
- Q: Where does a selection live? → A: In the list it was made in. Leaving the screen, a list reload (library changed) or Escape clears it. No selection across screens.
- Q: What does a plain click do while some rows are selected? → A: What it does today (plays from that row) and clears the selection. Ctrl-click toggles a row, Shift-click selects a range from the last Ctrl/plain-selected row (the anchor).
- Q: Tracks without a YouTube Music id (local imports)? → A: Played as seeds but they seed no radio. A selection of only such tracks plays them and says a mix needs YouTube Music tracks.

## User Scenarios & Testing *(mandatory)*

### User Story 1 - Mix from a few chosen tracks (Priority: P1)

In the library the owner Ctrl-clicks three songs. A bar appears above the player: «Выбрано: 3» with «Микс из выбранных». He presses it: the first of the three starts at once, the other two follow, and then the queue fills with songs from the three radios taken in turn (one from each), without repeats and without other versions of the three songs. As the queue runs low it keeps growing from all three radios, as a normal mix does.

**Why this priority**: this is the feature as the owner described it.

**Independent Test**: with an account connected, Ctrl-select 3 tracks of different artists in the library, press «Микс из выбранных», open the queue: the 3 seeds first, then tracks alternating among the three radios, no id twice, no clip of a seed; play near the end of the queue (or skip forward) and see more tracks appended.

**Acceptance Scenarios**:

1. **Given** 3 YouTube Music tracks are selected, **When** the owner presses «Микс из выбранных», **Then** the first seed starts playing within the usual track-start time (the radios load in the background), the queue holds the 3 seeds in list order, and within 5 s the blended radio follows them.
2. **Given** the blend has arrived, **When** the owner looks at the queue after the seeds, **Then** tracks come from the three radios in turn (one from each, skipping a radio that ran out), each track once, and no other upload of a seed (clip, audio version, lyric video) appears.
3. **Given** the blended queue has 5 or fewer tracks left after the current one, **When** the player checks the mix (as today on every queue change), **Then** the next page of every radio that still continues is fetched, blended the same way and appended; tracks already in the queue are not added again.
4. **Given** a blended mix runs, **When** the owner opens the queue, **Then** its header reads «Микс из 3 треков» and no chips are shown.
5. **Given** the owner starts something else while the radios are still loading, **When** they arrive, **Then** they are dropped (the newer play wins, as with today's mix).
6. **Given** the app restarts during a blended mix, **When** the queue is restored, **Then** the mix keeps continuing from all its radios.

---

### User Story 2 - Select in any track list (Priority: P1)

The same selection works wherever tracks are listed: library (all tracks, liked, downloaded), playlist, album, search (library and YouTube Music results), artist page (popular, songs) and the stats top list. Ctrl-click toggles a row, Shift-click selects a range, Ctrl+A selects the whole list, Escape or ✕ clears it. Selected rows are highlighted; the bar shows the count and the actions.

**Why this priority**: the owner asked for selection «in any list»; without it the mix has no input.

**Independent Test**: in a long library list (several thousand tracks, virtualized and paged), click row 10, scroll far down and Shift-click row 2 500: the bar says «Выбрано: 2 491»; «В очередь» adds exactly those tracks in list order; Escape clears.

**Acceptance Scenarios**:

1. **Given** a track list, **When** the owner Ctrl-clicks a row, **Then** that row toggles selected, becomes the range anchor, and nothing plays.
2. **Given** an anchor row, **When** the owner Shift-clicks another row (above or below, also far away in a virtualized list whose middle pages were never loaded), **Then** every row between them inclusive is selected; rows not loaded yet are counted and resolved when an action runs.
3. **Given** a list has focus or the pointer is over it, **When** the owner presses Ctrl+A, **Then** every row of that list is selected (the page's other inputs keep their own Ctrl+A).
4. **Given** a selection, **When** the owner presses Escape, clicks ✕ on the bar, navigates to another screen or the list reloads, **Then** the selection clears and the bar hides; Escape closes an open menu or modal first (one layer per press).
5. **Given** a selection of 2 or more rows, **When** the owner right-clicks a selected row, **Then** the menu offers the selection actions (mix, play, play next, add to queue, add to playlist) for all selected tracks; right-clicking an unselected row shows that track's usual menu.
6. **Given** a selection, **When** the owner plain-clicks a row, **Then** it plays from that row as today and the selection clears.
7. **Given** a playlist with the same track twice, **When** both rows are selected, **Then** both rows show selected, «В очередь» adds the track twice (list order), and the mix uses it as one seed.

---

### User Story 3 - Play or queue the selection (Priority: P2)

The bar also offers «Играть», «Играть далее», «В очередь» and «В плейлист» for the selected tracks, in list order.

**Why this priority**: cheap (the queue and playlist commands already take lists) and expected next to a selection; not what the owner asked for first.

**Independent Test**: select 4 tracks across an album page, press «Играть далее»: the 4 tracks follow the current one in album order; «В плейлист» opens the playlist picker with the 4.

**Acceptance Scenarios**:

1. **Given** a selection, **When** «Играть» is pressed, **Then** the queue is replaced by the selected tracks in list order and the first plays.
2. **Given** a selection, **When** «Играть далее» / «В очередь» is pressed, **Then** the tracks are inserted after the current one / at the end, in list order, with the existing toast.
3. **Given** a selection, **When** «В плейлист» is pressed, **Then** the existing playlist picker opens with all selected tracks.
4. **Given** any of these actions ran, **When** it finishes, **Then** the selection clears.

### Edge Cases

- **One seed**: exactly today's «Включить микс» (same first page, chips, continuation); the clip seed's audio twin is dropped by the same twin rule as for a blend (it replaces today's title-only check).
- **Duplicate seeds**: the same id twice, or a clip and its audio version (the twin rule, or the library's clip → audio map) count as one seed; the first in list order is kept.
- **More than 5 selected**: 5 seeds spread evenly over the selection in list order (first and last always included); the seeds that aren't picked are not queued; a toast says «Микс по 5 из 12 выбранных».
- **A seed without a radio** (YouTube answers with no queue panel, the video is unavailable, a local import): the seed is still queued (the player skips what it can't play, as today); the blend uses the other radios; a toast says «Для 1 трека YouTube Music не собрал микс».
- **No radio at all** (every seed failed): the seeds keep playing as a plain queue; toast «Микс не собрался — играют выбранные треки» (or the auth / offline text below).
- **Offline at start**: the seeds start (downloaded or cached ones play, the rest are skipped by the player); no radio is fetched; toast «Нет связи — играют выбранные треки, микс не собрать». No offline library fallback at start (`mix_continue_local` stays for a running mix).
- **Offline during continuation**: today's behaviour: the existing «Нет связи — микс не продолжается» toast with «Продолжить из библиотеки».
- **All radios overlap heavily** (seeds by one artist): each track appears once, at its earliest turn; a short blend is fine; continuation keeps fetching while any radio continues; when no radio continues, the mix ends as today's does.
- **A radio runs out earlier** than the others: the turn skips it; the others continue.
- **Not signed in** (PC): «Микс из выбранных» is shown disabled with the existing «connect the account» reason; play / queue actions still work. Session lost during start → the existing auth handling.
- **Selection made of only local imports**: they play; toast «Микс собирается только из треков YouTube Music».
- **Huge Shift range** (thousands of rows): play / queue actions resolve every row (missing pages fetched) up to 5 000 tracks; above that the action says «Слишком много треков: выберите до 5 000». The mix needs only its 5 seeds' rows.
- **Rows still loading** when an action runs: the bar shows a short spinner while missing pages are fetched; an action that fails to fetch a page shows the error and keeps the selection.
- **List changes under the selection** (library sync adds or removes tracks, a playlist edit): the selection clears, since indices no longer point at the same tracks.
- **Queue panel and full-screen player**: not selectable in this version (the queue already has its own drag and remove).
- **A blended mix moved to the phone** (specs 010 carry): the phone with the new core keeps continuing all radios; an older phone continues the first seed's radio only (unknown fields are ignored).
- **Like, download, skip during a blend**: as in any mix; autosave rules unchanged.
- **Queue edited while the radios load** (the owner skipped to seed 2, or added a track with «Играть далее»): the blend keeps the playing seed where it is and keeps the owner's added tracks right after it; only the place after them is filled with the blend.
- **«Включить микс» from a track's menu** (one track, no selection): unchanged — the queue stays as it is until the radio arrives, then the mix replaces it; a failure leaves the queue alone with today's error. Only the selection action plays the seeds before the radio.
- **A peer sends a blended mix** (specs 010 carry): the extra feeds are checked like the first one (safe ids, at most `MAX_SEEDS` feeds); a feed whose seed this device can't play is dropped; a state with more feeds or bad ids is refused as invalid.
- **Autoplay after an album** (specs 013) running when a blend starts: the blend replaces the queue and resets autoplay, as any new play does.

## Requirements *(mandatory)*

### Functional Requirements

- **FR-001**: Every track list built on the shared track list (library, playlist, album, search, artist, stats, home top) MUST support selection: Ctrl-click toggle, Shift-click range from the anchor, Ctrl+A for the whole list, Escape / ✕ / navigation / list reload to clear.
- **FR-002**: Selected rows MUST be visibly marked and the selection MUST survive scrolling in virtualized and paged lists (keyed by row index of that list, not by rendered element).
- **FR-003**: While a selection exists, a bar MUST show the count and the actions «Микс из выбранных», «Играть», «Играть далее», «В очередь», «В плейлист», and ✕; right-clicking a selected row MUST offer the same actions.
- **FR-004**: «Микс из выбранных» MUST start the selected tracks at once (seeds, list order, duplicates and twins removed, at most 5 spread evenly), then replace what follows them with the blend when it arrives, keeping the track that plays.
- **FR-005**: The blend MUST fetch one radio per YouTube Music seed (at most 2 requests in flight), take tracks from the radios in turn, keep each track once (by id, by the library's clip → audio map, and by the same-song rule), and leave out every other upload of a seed.
- **FR-006**: A blended mix MUST continue: when 5 or fewer tracks remain, the next page of every radio that still continues is fetched and blended against what the queue already holds; stale pages (a newer play started) MUST be dropped.
- **FR-007**: One seed MUST behave as today's «Включить микс» (first page, chips, continuation); chips MUST NOT be offered for 2+ seeds.
- **FR-008**: The entry point in the shared crates MUST take `1..=MAX_SEEDS` seed ids and be usable by both apps and by later features (album end → radio from the last track) without UI assumptions.
- **FR-009**: Failures MUST degrade to playing the seeds: a seed without a radio is reported and skipped from the blend; no radio at all, offline or a lost session leave the seeds playing with a toast naming why.
- **FR-010**: A blended mix MUST be saved with the queue and restored after a restart with all its radios; old saved queues and states from older devices MUST still load (one-radio mix).
- **FR-011**: Play / play next / add to queue / add to playlist for a selection MUST use list order and keep duplicates of the list.
- **FR-012**: All new texts MUST exist in ru, uk and en.
- **FR-013**: A carried play state (specs 010) with a blended mix MUST be validated per feed (safe ids, at most `MAX_SEEDS` feeds) and filtered per feed by what the receiving device can play.
- **FR-014**: The shared entry point MUST NOT require an account (the phone makes radios without one); the PC gates it in its own command.

### Key Entities

- **Selection**: per track list: a set of row indices plus the anchor; resolves to track ids in list order when an action runs.
- **Seed set**: 1..=5 distinct songs picked from a selection (ids in list order).
- **Feed**: one seed's radio: its playlist id and continuation token; a blended mix has one feed per seed that gave a radio.
- **Blend**: the round-robin merge of the feeds' pages minus the seeds, their twins and what was already handed out.

## Success Criteria *(mandatory)*

### Measurable Outcomes

- **SC-001**: From «Микс из выбранных» to the first seed's sound: same as playing that track today (no added wait).
- **SC-002**: The blend for 3 seeds follows the seeds within 5 s on home broadband in 9 of 10 tries.
- **SC-003**: In the first 30 blended tracks for 3 seeds of different artists, each radio contributes at least 8 (round-robin holds when radios don't overlap).
- **SC-004**: 0 repeated ids and 0 twins of a seed in a blended queue across 3 pages of continuation (unit tests on recorded fixtures plus one live probe).
- **SC-005**: Shift-selecting 2 500 rows of a paged library list and adding them to the queue takes ≤ 2 s on the owner's PC library (~20k tracks).
- **SC-006**: One-seed mixes are unchanged: the existing mix tests stay green without edits to their expectations (except the title-only clip check replaced by the twin rule).

## Assumptions

- `MAX_SEEDS = 5` (reasons under Clarifications). A larger selection is spread, not refused. Decided by the owner (2026-12-10): more than 5 selected → 5 spread evenly, with a toast.
- Seeds play first, in list order; the blend follows them. YouTube's own radio starts with the seed too.
- Round-robin, not weighted (decided by the owner, 2026-12-10): every seed counts the same. A track in several radios appears once, at its earliest turn.
- Twins are judged by the existing same-song rule (`library::twins`, the 30 s pairing tolerance, version marks must agree), so a live or remix version of a seed stays in; a false twin costs one dropped track.
- No chips for blends; the queue header shows the seed count instead.
- Selection is per list and per screen, not kept across navigation; the queue panel is not selectable.
- Plain click keeps playing from the row (today's behaviour); Spotify-style "click selects, double-click plays" is not adopted.
- Selection resolves at most 5 000 tracks for play / queue actions.
- Offline start does not fall back to library tracks; the existing offline continuation stays for running mixes.
- Droplet Island gets the behaviour with its next core move; nothing island-specific.
