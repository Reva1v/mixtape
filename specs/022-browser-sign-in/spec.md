# Feature Specification: Sign in through the normal browser

**Feature Branch**: `022-browser-sign-in` | **Created**: 2026-12-31 | **Phone side**: `mixtape-android/specs/033-browser-sign-in`

**Input** (owner, 2026-12-30): on the PC and on the phone, signing in opens in the browser, and there you choose your
account instead of typing it. On 2026-12-31 the owner agreed to a simpler personal Home with this sign-in and to the
present sign-in window staying as the second way.

## User stories

### US1 - Sign in with the account already in the browser (P1)

1. **Given** no account, **when** «Войти через браузер» is pressed, **then** the person's normal browser opens Google's
   page; the account is chosen there, not typed, and there is no code to compare or enter (owner, 2026-12-31).
2. **Given** access was allowed in the browser, **when** the person looks at Mixtape, **then** it is signed in by itself
   and shows the account's name and picture; nothing is copied back by hand.
3. **Given** the sign-in was refused, cancelled or its time ran out, **then** Mixtape says which one it was and offers
   to start again.
4. **Given** the browser did not open, **then** the address can be copied from Mixtape.
5. The second way, the present sign-in window, is one press away, with a line on what it gives in addition.

### US2 - The person's music is there (P1)

1. After the sign-in the liked songs, playlists, albums and artists of the account appear in the library, complete,
   as with the present sign-in.
2. A like and its removal in Mixtape reach YouTube Music; one made elsewhere reaches Mixtape.
3. Mixes, radio, search, album, artist and mood pages work.
4. Changes to playlists reach YouTube Music. If YouTube does not take them from this sign-in, the action is not offered
   as if it worked: the app says that it needs the second way.

### US3 - A personal Home (P2)

1. Home shows the personal shelves YouTube gives this sign-in («Послушать ещё раз», «Недавно слушали», «Миксы для вас»…),
   in the look of the present shelves.
2. When no personal shelf comes, Home shows its own shelves without an empty hole or an error.

### US4 - The sign-in lasts, and its end is clear (P1)

1. The sign-in renews itself with no action by the person, also after days with the app closed.
2. When Google ends it, Mixtape says so once and offers one button that repeats the browser sign-in; the library,
   downloads and settings stay.
3. «Выйти» removes the sign-in from this device. Other devices stay signed in; the access itself is withdrawn on
   Google's page of connected apps.

### US5 - Nobody loses what they have (P1)

1. After the update a person signed in the present way stays signed in, with the same Home.
2. Changing from one way to the other with the same account keeps the library as it is.

### Edge cases

- No network, or it goes away while waiting for the browser: waiting goes on for 10 minutes.
- «Войти» is pressed twice, or the window is closed and opened again: one attempt is valid, the one shown.
- The account chosen is not on the test list, or the limit of people is reached: Google refuses, Mixtape says that the
  second way works.
- Another account is chosen than before: handled as a change of account is today.
- The phone puts Mixtape to sleep while the browser is in front: on return the sign-in finishes.
- The window and Droplet Island share the account: both see the sign-in and its end, and do not break it for each other.

## Requirements

- **FR-001** The browser sign-in is the main button in every place that offers signing in, on PC and phone.
- **FR-002** Mixtape never sees the password; it asks only for access to YouTube.
- **FR-003** The saved sign-in is protected on disk at least as well as the present one and never appears in a log,
  a diagnostic text or a room.
- **FR-004** One account at a time: a finished sign-in of one kind replaces the other; an unfinished one changes nothing.
- **FR-005** Pages of the catalogue are asked for without the account.
- **FR-006** What this sign-in cannot do is said where it matters, not found out by an error.
- **FR-007** All texts in Russian, Ukrainian and English; both homes, the window and the island, look right.
- **FR-008** The key of Mixtape at Google is not in the repository.

## Success criteria

- **SC-001** With one account in the browser, signing in takes at most five presses, Google's warning included, and under a minute.
- **SC-002** On the owner's account the number of liked songs, playlists, albums and artists equals that of the present
  sign-in.
- **SC-003** After a day with the app closed the first request succeeds with no sign-in.
- **SC-004** An account signed in before the update is still signed in after it, on PC and phone.

## Assumptions

- While Mixtape's key at Google is in test mode, only listed people can sign in, for 7 days at a time. Publishing the
  key lifts both within a limit of 100 people before Google's check. The owner decides this before the release.
- Tracks YouTube plays only to a signed-in person (age limits) may need the second way.
- The key's secret was seen in a work log and is replaced before the release.
