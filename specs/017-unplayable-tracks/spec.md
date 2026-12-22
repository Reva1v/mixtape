# Feature Specification: Tracks YouTube will not play, and audio from the PC

**Feature Branch**: `017-unplayable-tracks`
**Created**: 2026-12-19
**Status**: Draft
**Input**: owner 2026-12-19, with a phone screenshot: he tapped «ural mountains» (fvvk, mizu; `baAsUR851Eg`) on the
phone and got «Ошибка воспроизведения: Оно было удалено в связи с нарушением авторских прав по запросу, отправленному
пользователем Believe Distribution Service.»; playback stopped. «музыку удалена но она у меня всё равно есть … нужно как-то
это обрабатывать … не запускать песню». The track is downloaded on the PC (`tracks.state = 'downloaded'`,
`media_files.path = library/baAsUR851Eg.webm`), not on the phone, which streamed it from YouTube. Owner decisions
the same day (approved, build both): (1) remember tracks YouTube refuses for good, grey them with a short reason, skip
them in the queue with one toast; (2) the phone takes the file from the paired PC when YouTube refuses. This feature is
the shared-crate half plus the PC; the phone's half is `../mixtape-android/specs/028-unplayable-tracks`.

## What exists today (2026-12-19)

- **Phone streams** go through `DirectResolver` (`crates/yt/src/direct.rs`): InnerTube `player` as the clients of
  `clients.json`, tried in order; `parse_player_with` turns a `playabilityStatus` other than `OK` into
  `YtError::Unavailable(reason)` (YouTube's own text, in the request's `hl`), or `RateLimited` for an English bot check.
  The most telling error of all clients wins (`telling`).
- **PC streams** go through the chain (`crates/yt/src/chain.rs`): direct first, yt-dlp (`resolver.rs`) for the rest;
  «direct never decides that a track cannot be played». yt-dlp stderr lines are mapped by `resolver::classify` to
  `Unavailable` with a canonical reason in the app language («Blocked by the copyright holder», «Video removed»,
  «Private video», …), `Auth`, `RateLimited` or `Tool`. `pick_error` merges the two tiers.
- **Captured 2026-12-19** (`player`, signed out, gl UA), the owner's track `baAsUR851Eg`: every client answers
  `status: "ERROR"`, `reason` hl=ru «Оно было удалено в связи с нарушением авторских прав по запросу, отправленному
  пользователем Believe Distribution Service.», hl=en «It was removed following a copyright removal request by Believe
  Distribution Service». A non-existent id: `ERROR`, «Видео недоступно» / «This video is unavailable». yt-dlp
  (`tools/yt-dlp.exe -j`): `ERROR: [youtube] baAsUR851Eg: Video unavailable. It was removed following a copyright
  removal request by Believe Distribution Service` → today `classify` → `Unavailable("Blocked by the copyright holder")`.
- **The player** (`crates/player/src/player.rs`): a track without audio on disk is opened through the
  `StreamProvider` (`prefetch.rs`, `Opened = FnOnce(Result<Source, String>)`); a failure becomes
  `EngineEvent::Error`, which emits `PlayerEvent::Error("Ошибка воспроизведения: …")` (a toast per failure) and skips
  forward, giving up after `MAX_SKIPS` (3) failures in a row. Nothing is remembered: the same track fails again the next
  time, and prefetch resolves it again.
- **PC ↔ phone** (`crates/sync/src/peer`, spec 007/010/012): the phone dials the PC (port 47821, mDNS, last address,
  Tailscale address); a handshake with the paired key (PSK → HKDF → ChaCha20-Poly1305 frames, max 8 MiB); an unknown
  device is refused before anything else. Messages carry plays, recent searches, verdicts and the live play state —
  never audio. Revision `REV = 3`.
- Track rows reach every list through `repo::tracks_by_ids` (`Track` in `crates/core/src/model.rs`); `TrackState`
  `broken` means «downloaded, file missing».

## User Scenarios & Testing *(mandatory)*

### User Story 1 - A removed track is skipped, not a dead end (Priority: P1)

The queue reaches a track YouTube refuses for good (copyright takedown, removed, private, not in this country, age
gate, members or Premium only) and the device has no audio for it. The player marks it, shows one short toast and plays
the next track. Afterwards the track sits greyed in lists, the queue and the player with a short reason, and the queue
passes over it without asking YouTube again.

**Independent Test**: player tests with a fake provider that answers «unplayable (copyright)» for one id: the queue
moves on, one `Skipped` event, the mark is stored; a second pass skips it without calling the provider.

**Acceptance Scenarios**:

1. **Given** a queue A, X, B where X has no audio and YouTube says «removed after a copyright request», **When** A ends,
   **Then** B plays, exactly one toast names X and the reason, X is marked for 7 days, no «Ошибка воспроизведения».
2. **Given** X is marked, **When** the queue reaches X again (repeat, a new mix), **Then** B starts without any request
   for X, and one toast says X was skipped.
3. **Given** five marked tracks in a row before B, **When** the queue reaches them, **Then** B plays and one toast says
   five tracks were skipped.
4. **Given** X is marked, **When** the user taps X itself in a list or the queue, **Then** the player tries X again
   (a re-check); if it plays, the mark is gone; if YouTube refuses again, the mark is renewed, one toast, and the queue
   goes on to the next track.
5. **Given** X is marked and X has audio on disk (downloaded or cached), **Then** X is shown normally and plays from the
   file; a marked track is never skipped while its file exists.
6. **Given** the network is down or YouTube asks for a bot check, **When** a track fails, **Then** nothing is marked and
   today's behaviour (error toast, skip, stop after 3) stays.

### User Story 2 - Why a track is grey (Priority: P1)

The owner sees which tracks will not play and why, in the app's language, without opening anything.

**Acceptance Scenarios**:

1. **Given** a marked track in a library list, a playlist, an album, search results or the queue, **Then** the row is
   dimmed and line 2 shows a short reason («Удалено правообладателем», «Видео удалено», «Приватное видео», «Недоступно в
   вашей стране», «Ограничение по возрасту», «Только для спонсоров канала», «Только YouTube Premium») instead of the play
   counts; hovering shows YouTube's full text.
2. **Given** the player shows a marked track (tapped to re-check), **Then** the reason is under the title until it
   plays or fails.
3. **Given** 7 days pass, **Then** the track is no longer grey (the mark expired) and is tried again when reached.

### User Story 3 - The PC hands its file to the phone (Priority: P1)

The core gives the phone one call that asks the paired PC for a track's audio file and stores it as the phone's own
download; the PC answers it. The phone's use of it (when, toasts, menu) is `028`.

**Acceptance Scenarios**:

1. **Given** the PC has `library/baAsUR851Eg.webm` and the phone is paired, **When** the phone asks for
   `baAsUR851Eg`, **Then** the phone holds an identical file (size and SHA-256 match) under its own `library/`, the track
   is `downloaded` there with the PC's loudness values, and its mark is cleared.
2. **Given** the PC has no file for the track (remote, or `broken`), **Then** the phone gets «not on the computer» and
   nothing is written.
3. **Given** a device that is not paired, **Then** the PC refuses before reading any request; no file is opened.
4. **Given** a PC build without this feature, **Then** the phone learns «the computer needs an update» before asking.
5. **Given** the connection drops mid-file or the checksum differs, **Then** the partial file is deleted and the track
   stays as it was.

### Edge Cases

- A transient failure never marks: network errors, timeouts, rate limits and bot checks (any language), a dead sign-in,
  yt-dlp crashing or out of date, «requested format is not available», a premiere not started, «not available on this
  app» (one client's refusal), `LIVE_STREAM_OFFLINE`, `CONTENT_CHECK_REQUIRED`.
- One direct client refusing with a client-specific reason while another gives a URL: the track plays, no mark.
- PC: the direct tier says `ERROR` but yt-dlp fails transiently (rate limit, network) → no mark (the chain stays
  conservative); yt-dlp crashes (`Tool`/`Parse`) → direct's permanent reason wins and marks.
- yt-dlp's «Sign in to confirm your age» is an age gate, not a dead sign-in (today it is wrongly `Auth`).
- A clip played as its audio version (`audio_source`): the mark is on the queue's track id; the reason is whatever the
  resolved video said.
- The mark is written only for a track row that exists; a track with a media file is never marked (and a later
  download or file from the PC clears the mark).
- Repeat-all with every track marked: one pass, then the player stops with one toast «nothing in the queue can be
  played»; no endless loop. Repeat-one on a marked track: tried once, then stop with the toast.
- Gapless successor: a marked next track is never handed to the engine; the one after it is.
- A prefetch (resolving ahead) that meets a permanent refusal marks the track at once, so the queue shows it grey
  before it is reached.
- Discovery previews: an unplayable card is still replaced as today; the mark is written as well.
- Downloads: a download job that fails permanently marks the track (lists grey it) and the job fails with the short
  reason; a transient failure keeps today's retry.
- Fetch from the PC: a track id that is not a plain 11-character id, a stored path that is absolute, holds `..`, points
  outside `library/` or `cache/` (also via a symlink), is not a regular file, or is over 512 MiB → «not on the
  computer» (the PC logs why). The phone never sends a path.
- The PC serves at most 2 files at once; a third request is answered «busy» at once (the phone retries later).
- Marks do not travel between devices: the PC (yt-dlp, signed in) may play what the phone's signed-out clients cannot,
  and the other way round.

## Requirements *(mandatory)*

### Functional Requirements

- **FR-001**: A stream or download failure is either *unplayable* (permanent: copyright, removed, private, region, age,
  members only, Premium only) or transient. Only the YouTube boundary decides which, from YouTube's status and text in
  en/uk/ru (constitution IV).
- **FR-002**: An unplayable failure of a track with no audio on this device marks the track: kind, YouTube's text, time.
  The mark lives 7 days; a successful start of the track, a download or a file from the PC clears it.
- **FR-003**: Every track row carries its fresh mark (none when the track has audio on disk); lists, the queue and the
  player show it dimmed with the kind's short label in the app language and YouTube's text as a tooltip.
- **FR-004**: The player never tries a marked track it reaches by advancing (end of track, «next», «previous», skip,
  autoplay, the gapless successor); it passes over it without a network request. A track the user picks directly is
  tried again.
- **FR-005**: Skips of unplayable tracks give one toast per run of skips (one title and reason, or a count), not one per
  track, and no «Ошибка воспроизведения»; they do not count toward the 3-failure stop.
- **FR-006**: The PC answers a paired phone's request for one track's audio file by track id, only from its `library/`
  and `cache/` directories, over the existing encrypted pairing connection; anything else is refused.
- **FR-007**: The core stores a received file as the receiving device's own download, verified by size and checksum,
  with the sender's loudness; a failed transfer leaves nothing behind.
- **FR-008**: The phone and PC keep talking to builds without the feature (the file request is a new protocol revision).
- **FR-009**: All new texts exist in EN, UK and RU.

### Key Entities

- **Unplayable**: kind (copyright, removed, private, region, age, members only, Premium only) + YouTube's text.
- **Mark**: a track's Unplayable + when it was seen; one per track; expires after 7 days.
- **Served file**: a track's audio as the PC holds it: container, size, checksum, loudness, source video id.

## Success Criteria *(mandatory)*

- **SC-001**: The owner's case: with `baAsUR851Eg` in a queue on the PC with its file renamed away (or any takedown
  track not downloaded), the next track starts within 2 s of the previous one ending, with one toast; the track is grey
  everywhere afterwards.
- **SC-002**: A queue with 10 marked tracks in a row is passed in under 150 ms, with zero network requests for them.
- **SC-003**: No transient failure in the test suite leads to a mark (every transient kind in Edge Cases has a test).
- **SC-004**: A 10 MB file crosses home Wi-Fi from PC to phone in under 5 s and is byte-identical.
- **SC-005**: Workspace tests green, no window or sound.

## Assumptions

- 7 days is long enough not to retry dead tracks daily and short enough to notice a reinstated one; an explicit tap
  re-checks at any time.
- Region, age, members and Premium are treated like takedowns: the owner cannot fix them from the app, and the file
  from the PC (or the 7-day expiry) covers the rest.
- The PC does not take files from the phone (out of scope). A bulk «copy all PC downloads to the phone» is out of scope.
