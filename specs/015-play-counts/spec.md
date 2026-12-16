# Feature Specification: Play counts on songs

**Feature Branch**: `015-play-counts`
**Created**: 2026-12-16
**Status**: Draft
**Input**: owner 2026-12-16: «нужно где-то добавить показатель того, сколько прослушиваний у песен»; on the phone in
the empty right side of the artist page «Популярное» rows (owner's screenshot), on the PC «придумай». Owner decisions
the same day: show **both** numbers (YouTube's play count where YouTube gives it, and the owner's own plays), and on
the PC put the number **under the title**, on the second line next to the artist («Дайте танк (!) · 1,2 млн»), not in
a separate column. The phone's interface is a mixtape-android spec written after the PC release.

## What exists today (2026-12-16)

- YouTube Music sends a play count in song rows of an artist's top songs and of an album's track list (e.g.
  «12M plays»). The parser reads those rows (`crates/yt/src/parse.rs` `list_item_track`) and throws the count away;
  on album pages it only uses it to tell that column 1 holds no artists.
- An album page reads its tracks from the library database (`album_get` → `album_page`); YouTube's album is read once
  into the database (`catalog::fill_album`) when the page is not known in full. The artist page «Популярное» shows
  `catalog.top` straight from YouTube.
- The owner's own plays are recorded per track (`play_stats.play_count`, and `play_events` from every device, merged
  between PC and phone, spec 007). Stats shows them only as top lists, never in a track row.
- A track row (`ui/src/lib/ui/TrackRow.svelte`) shows the title on line 1 and the artists on line 2; the phone row
  has the same two lines and an empty right side.

## User Scenarios & Testing *(mandatory)*

### User Story 1 - How popular a song is on YouTube (Priority: P1)

On an artist's page («Популярное») and on an album's page, the owner sees under each song how many times it was
played on YouTube Music: on the PC «Дайте танк (!) · 1,2 млн», on the phone the same number on the row's right side.

**Why this priority**: it is what the owner asked for.

**Independent Test**: parser tests on saved YouTube fixtures (artist top songs, album track list) read the count of
every row; a UI test renders a row with a count and one without.

**Acceptance Scenarios**:

1. **Given** an artist page whose top songs came with play counts, **When** it opens, **Then** every song row shows
   its YouTube count in compact form after the artists.
2. **Given** an album read from YouTube with play counts, **When** its page opens (also later, offline), **Then**
   every track row shows its count; the count is the one YouTube sent last.
3. **Given** a track YouTube never gave a count for (a rare row, a local file, a track known only from a playlist,
   the library or search), **Then** the row shows no YouTube number and no placeholder, and its layout is the same as
   today. A track whose count was read once (e.g. on its album page) shows it in every list.
4. **Given** the count is hovered on the PC, **Then** a tooltip gives the full number in words
   («1 234 567 прослушиваний на YouTube»).

---

### User Story 2 - How often I played it (Priority: P1)

In any track list (library, liked, playlist, album, artist, search results of library tracks, queue), a song the owner
has played shows his own play count after the YouTube one, marked with a small headphones icon so the two numbers
are never confused: «Дайте танк (!) · 1,2 млн · 🎧 15».

**Why this priority**: the owner chose «both»; his own plays exist already and are useful in every list.

**Independent Test**: a library test returns the play count with a track; a UI test renders a row with a personal
count, with both counts, and with zero plays.

**Acceptance Scenarios**:

1. **Given** a track played 15 times across PC and phone, **Then** its rows show «🎧 15» (icon, not emoji) in every
   list.
2. **Given** a track never played, **Then** no personal number is shown.
3. **Given** the owner finishes a play on the PC, **Then** the count in the visible lists grows without reopening the
   screen. Plays that arrive from the phone by sync show the next time a list loads.
4. **Given** the personal count is hovered on the PC, **Then** a tooltip says «Вы слушали 15 раз».

---

### User Story 3 - The phone shows the same (Priority: P2)

The phone gets the counts from the shared crates at the PC release tag and shows the YouTube count on the right side
of a row (the owner's marked area) and the personal count after the artists, as on the PC.

**Why this priority**: the owner asked on the phone first, but the phone builds on the PC tag.

**Independent Test**: the parsed count and the track's play count are public in the shared crates; the phone builds
against the tag.

**Acceptance Scenarios**:

1. **Given** the phone is on the tag that ships this, **Then** the artist page «Популярное» rows show the YouTube
   count on the right.

### Edge Cases

- YouTube sends the count in the account's language («12 млн прослушиваний», «12M plays», «1,2 тыс.», «12K»,
  «1.2B», «3 456») and sometimes only «нет просмотров» / no text: every known form parses, an unknown text gives no
  count (never a wrong one).
- An album already in the library has no counts stored, and its page is complete, so it is never read from YouTube
  again by itself: when its page opens online and none of its tracks has a count, the album is read from YouTube once in
  the background (at most once per album per app run) and the page fills in. No other request is made only for counts
  (plan, decision D1, to be confirmed by the owner).
- YouTube writes «просмотров» / «views» instead of plays for clips in the same place: that number is shown the same way.
- «нет просмотров» / «No views» gives no count, so nothing is shown (as for zero).
- The same song as a clip and as an audio track (two ids): each row shows the count YouTube sent for that row.
- A narrow window: the second line is truncated from the end as today; the counts go after the artists, so the
  counts are cut first and the artists stay visible.
- Many artists on line 2: the counts stay on the same line after them and are cut by the same end truncation.

## Requirements *(mandatory)*

### Functional Requirements

- **FR-001**: The YouTube boundary MUST read the play count of every song row that carries one (artist top songs,
  album track list) in every language the account may use, as a whole number.
- **FR-002**: A YouTube count read for a track MUST be remembered with the track, so its album page shows it offline
  and after a restart; a newer count from YouTube replaces the older one. A missing count never erases a known one.
- **FR-003**: A track row MUST show the YouTube count, when known, after the artists on line 2 in compact locale form
  (ru «1,2 млн», «45 тыс.»; uk «1,2 млн», «45 тис.»; en «1.2M», «45K»; below 1000 the plain number).
- **FR-004**: A track row MUST show the owner's own play count (all devices) after the YouTube count, with a headphones
  icon, only when it is above zero.
- **FR-005**: Both numbers MUST have a tooltip with the full number and what it means, in the app's language.
- **FR-006**: The personal count MUST update in open lists after a play is counted on the PC, without reopening the
  screen; plays merged from the phone show the next time a list loads.
- **FR-007**: Showing counts MUST NOT add any network request beyond one background re-read of a library album whose
  tracks have no count yet (once per album per app run, edge cases), and MUST NOT slow lists down: a list of 20 000
  tracks scrolls at 60 fps as today.
- **FR-008**: The phone MUST be able to read both numbers from the shared crates at the release tag.

### Key Entities

- **YouTube play count**: a whole number YouTube Music gave for a track, with the time it was read; belongs to the
  track.
- **Personal play count**: how many plays of the track were counted on all the owner's devices (existing stats).

## Success Criteria *(mandatory)*

- **SC-001**: On 3 real artist pages and 3 real album pages, every song row YouTube shows with a count shows the same
  number (rounded to the compact form) in Mixtape.
- **SC-002**: No row shows a wrong count: every count text in the saved fixtures parses, each count form (ru, uk, en;
  thousands, millions, billions, grouped digits) parses to the exact number in a test table, and every unknown text
  gives no count.
- **SC-003**: The owner can tell at a glance which number is YouTube's and which is his own (owner's live check).
- **SC-004**: Library scrolling and screen open times stay within the constitution budgets.

## Assumptions

- The PC personal count is shown in every list, the YouTube count only where YouTube gave one; the owner's answer
  «оба» with «YouTube там, где он есть, и мои отдельно» is read that way.
- The Stats screen's rows keep their own period play count and show neither new number; Home shelf cards and album /
  playlist cards get no counts. Track lists elsewhere (Home «top», Discover finds, search results, queue) are track
  rows and show what is known.
- The count is not a sort option in the library in this feature.
- The phone's own layout details (font, exact right-side placement) are decided in its mixtape-android spec.
