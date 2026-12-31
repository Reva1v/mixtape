# Feature Specification: The sign-in window remembers the account

**Branch**: `023-remembered-account` | **Created**: 2026-12-31 | **State**: a probe on the PC first, shown to the owner

**Input** (owner, 2026-12-31): signing in must be easier than typing the account every time, and everything after it must
be exactly as now, Home included. The sign-in through the browser (022) was dropped: its Home differs.

## User stories

### US1 - Choose the account (P1)

1. The first sign-in is as now. The next one shows Google's list of accounts; the remembered one is chosen, not typed.
2. Home, likes, playlists and everything else are those of the present sign-in.
3. Another account can be added or an old one removed on Google's own page.

### US2 - Nothing is kept against the person's will (P1)

1. «Отключить» forgets the remembered accounts too. A session that ended by itself does not.
2. Mixtape's own session is not shared with the window: the YouTube cookies leave the window once Mixtape has them.

## Open until the probe

- Whether Google asks for the password again when the account is chosen.
- Whether the session taken from a window that remembers lives as long as one from a private window.
- The phone (`LoginActivity`): the same, after the PC's answer.
