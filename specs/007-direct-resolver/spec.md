# Feature Specification: Direct stream links first on the PC, yt-dlp as the safety net

**Feature Branch**: `007-direct-resolver`
**Created**: 2026-12-09
**Status**: Draft
**Input**: owner: on the PC, get stream links the way the phone does (direct requests to YouTube, no yt-dlp)
and keep every current yt-dlp path as a fallback («обязательно оставь запасные варианты»).

## Today

The PC turns a track into an audio link with yt-dlp (plus deno for YouTube's JavaScript challenge): one process per
batch of up to 5 tracks, with the account cookies, retried anonymously when the signed-in run fails, and starting
anonymous for 30 minutes after such a rescue (0.4.3–0.4.5, `.specify/bugs/ytdlp-page-reload`). Every uncached track
waits for a process start, and YouTube breaking yt-dlp's signed-in clients has already stopped all playback once.
The phone has asked YouTube directly since mixtape-android 005 (`DirectResolver`, clients in `clients.json`), with no
helper process at all.

## User Scenarios & Testing *(mandatory)*

### User Story 1 - A track that is not cached starts sooner (Priority: P1)

The owner plays a track that is neither downloaded nor cached. The link comes from a direct request, without starting
yt-dlp, so the sound starts sooner than today.

**Why this priority**: it is the point of the feature: speed on every first play, prefetch and download.

**Independent Test**: unit tests with a local fake YouTube: a direct answer serves the track and yt-dlp is not run;
the owner's probe example compares the time to a link for direct and yt-dlp on the same tracks.

**Acceptance Scenarios**:

1. **Given** a public track and direct requests working, **When** it is played, **Then** its link comes from a direct
   client and no yt-dlp process starts.
2. **Given** the next tracks of the queue are not cached, **When** prefetch runs, **Then** their links come from direct
   requests as well.
3. **Given** a download is queued, **When** the downloader takes it, **Then** the link comes the same way.

### User Story 2 - Nothing that plays today stops playing (Priority: P1)

When the direct path cannot give a link (YouTube asks the client to prove it is not a bot, the track needs the
account: own uploads, age-restricted, Premium-only, members-only, or a client was broken by YouTube), the track
still plays through yt-dlp, exactly as today, with the same cookie and anonymous variants.

**Why this priority**: the owner's explicit requirement; a regression here is worse than no speed-up.

**Independent Test**: fake YouTube answering each failure kind; a fake yt-dlp script records that it was run and
with which variant.

**Acceptance Scenarios**:

1. **Given** every direct client fails for a track, **When** it is played, **Then** yt-dlp resolves it with the
   current rules (cookies first or anonymous first, cross-retry).
2. **Given** a direct link was given but googlevideo refuses it right away (403), **When** the player or the
   downloader asks for a fresh link, **Then** that track goes to yt-dlp instead of the same direct client.
3. **Given** 3 tracks in a row could not be served directly but yt-dlp served them, **When** more tracks are resolved
   in the next 15 minutes, **Then** they go straight to yt-dlp, and the direct path is tried again after that.
4. **Given** both direct and yt-dlp fail, **When** the error is shown, **Then** it is the most telling reason of the
   two (for example «Private video» rather than «returned no video data»), and a dead sign-in is still reported as
   a dead sign-in.

### User Story 3 - The owner can see and choose where links come from (Priority: P2)

The log says for every resolved track which way served it (direct client name, yt-dlp with cookies, yt-dlp
anonymous). Settings has a «Stream links» choice: «Automatic» (direct first, the default) or «yt-dlp only» (today's
behaviour), and a line naming the way that served the last track.

**Why this priority**: an escape hatch if direct links misbehave in a way tests cannot see, and a way to tell the
owner what happened without reading logs.

**Independent Test**: the setting switches the resolver without a restart; the status command returns the last way.

**Acceptance Scenarios**:

1. **Given** «yt-dlp only», **When** a track is played, **Then** no direct request is sent.
2. **Given** a track was served by «Android VR 1.61», **When** Settings is open, **Then** the line says it was a
   direct link from that client.

### User Story 4 - yt-dlp updates keep working (Priority: P2)

The yt-dlp version line, the new-version notice and the verified auto-update with rollback (spec 003 and its
`auto-update.md`) keep working although yt-dlp now runs less often.

**Why this priority**: yt-dlp stays the safety net, so it has to stay current.

**Independent Test**: existing tests of the update flow pass unchanged; the batch hook still fires for every
yt-dlp run made as a fallback, and never for a direct resolve.

**Acceptance Scenarios**:

1. **Given** a newer yt-dlp is released, **Then** the notice and the auto-update behave as before.
2. **Given** an updated yt-dlp fails fallback runs where the previous one works, **Then** it is rolled back as before.

### Edge Cases

- Two parts of the app ask for the same track at once (player start and prefetch): one resolve, both get its answer.
- A track whose direct link died within two minutes of being given is not sent back to direct again for this run of
  the app (and those count towards the 15-minute pause of the direct path).
- A track that only yt-dlp could serve is remembered: later resolves in the same run of the app skip direct for it.
- A refreshed link for a track that is half streamed must have the same format (itag); otherwise the stream starts
  over instead of mixing two files.
- No network: direct fails fast with a network error, yt-dlp is still tried once (as today); the error shown is
  «No connection».
- The account is signed out: direct is unaffected (it never uses cookies), yt-dlp runs anonymously as today.
- Droplet Island builds on the same session code: it gets the same behaviour from the same tag.
- The setting is changed while a resolve runs: that resolve finishes the old way, the next one uses the new choice.

## Requirements *(mandatory)*

### Functional Requirements

- **FR-001**: Streaming, prefetch and downloads resolve links through one chain: direct clients in `clients.json`
  order, then the current yt-dlp resolver with all its variants (cookies, anonymous retry, 30-minute anonymous-first
  window, batches of 5, the updated or the bundled exe).
- **FR-002**: Any direct failure for a track (bot check or 429, YouTube's own refusal, no plain URL, network, broken
  answer) passes that track to yt-dlp. The direct path never decides that a track cannot be played.
- **FR-003**: The direct path is paused for 15 minutes after 3 tracks in a row that direct could not serve (after
  one `visitorData` refresh on a bot check) or whose direct link was refused right away, while yt-dlp served them. A
  direct success resets the count. The pause and its end are logged.
- **FR-004**: A track that yt-dlp served after direct failed, or whose direct link was refused within 2 minutes, is
  sent straight to yt-dlp for the rest of the app's run (at most 2,000 remembered tracks, oldest dropped).
- **FR-005**: Direct requests carry a `visitorData` taken from YouTube once and refreshed at most once a minute after
  a bot check (as on the phone); they never carry the account cookies.
- **FR-006**: Each resolved track is logged once at info level with the way that served it and the time it took;
  cache hits are not logged.
- **FR-007**: Settings → Playback has «Stream links: Automatic / yt-dlp only» (default Automatic), applied without a
  restart, and a line with the way that served the last track.
- **FR-008**: The yt-dlp batch hook (update rollback) fires only for real yt-dlp runs; the yt-dlp version, notice,
  auto-update, rollback, revert and the SoundCloud/Bandcamp imports keep using the same yt-dlp resolver.
- **FR-009**: When both ways fail, the error shown is yt-dlp's, except that a yt-dlp tool/parse/«no data» error gives
  way to direct's own unavailability reason from YouTube.
- **FR-010**: Offline tests cover the chain order, every fallback trigger, the per-track memory, the 15-minute pause,
  the refused-link rule, sharing of concurrent resolves, the setting and the error choice. No test goes online.
- **FR-011**: A probe example lets the owner compare, on chosen tracks, which way serves each one, how long it takes,
  and whether googlevideo hands out the first bytes. It never plays audio.

### Key Entities

- **Way (tier)**: direct with a client name, yt-dlp with cookies, yt-dlp anonymous.
- **Direct pause**: until when the direct path is skipped.
- **Per-track memory**: tracks sent straight to yt-dlp, with when they were added.

## Success Criteria *(mandatory)*

- **SC-001**: In tests, a public track served by the fake direct API never starts yt-dlp.
- **SC-002**: In tests, every failure kind of US2 ends in a working link from the fake yt-dlp.
- **SC-003**: Owner's probe on 10 public tracks: at least 9 served directly, median time to a link at most a third of
  yt-dlp's on the same tracks.
- **SC-004**: Owner's live check: own upload, an age-restricted track and a public track all play with the account
  connected; with «yt-dlp only» they play as in 0.8.x.
- **SC-005**: All existing yt-dlp resolver and update tests pass unchanged.

## Assumptions

- No user to ask; defaults chosen: 3 failures and 15 minutes for the direct pause, 2 minutes for a «refused right
  away» link, 2,000 remembered tracks, the setting under Playback. They are constants, easy to tune after the probe.
- Direct clients stay anonymous on the PC too. Sending the account cookies to these clients is not tried: it is how
  yt-dlp's signed-in clients got broken, and yt-dlp already covers the tracks that need the account.
- The chain and the per-track memory live in memory only; every start tries direct first again.
- The client list (`clients.json`) and the format preference (Opus 160k, then AAC 128k) are the phone's; the PC keeps
  «High» quality for streams and downloads.
- `visitorData` comes from the same `next` request the phone uses, sent by a separate InnerTube client without
  cookies, so the direct clients never see anything tied to the account.
- The Android app needs no change: it already resolves directly. The shared `Visitor` moves into `mixtape-yt` so the
  phone can switch to it later; that switch is not part of this feature.
- Live measurements are the owner's: agents measure nothing online and play no audio.
