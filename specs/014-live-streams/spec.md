# Feature Specification: Live broadcasts (24/7 streams)

**Feature Branch**: `014-live-streams`
**Created**: 2026-12-10
**Status**: Draft
**Input**: owner (2026-12-10): the Home shelf «Слушать вместе» shows «SYNE Radio – 24/7», a YouTube live broadcast.
Play gives two toasts: «Ошибка воспроизведения: сервер ответил ошибкой 206» and «decode: unsupported feature: core
(probe): no suitable format reader found». Asked what to do, the owner chose «Сделать воспроизведение эфиров»: play 24/7
live streams for real (HLS), not just a clearer error. Owner (2026-12-10, after the first draft): the phone is in
scope too, «Сразу вместе с ПК».

## What exists today (2026-12-10)

- Every stream is treated as a finite file. The PC resolver is a chain (`crates/yt/src/chain.rs`): direct InnerTube
  clients first (`direct.rs::parse_player_with`, picks itag 251/140/250/249/139 from `adaptiveFormats`), yt-dlp
  (`resolver.rs`, `-f 251/140/…/bestaudio[ext=m4a] -J`, `parse_info` reads the selected format) for what direct cannot
  serve. Neither looks at `videoDetails.isLive`, `streamingData.hlsManifestUrl`, yt-dlp's `is_live` / `live_status` or a
  format's `protocol`.
- `crates/session/src/streaming.rs` (`AppStreams::begin`) resolves, asks `mixtape_sync::fetch::exact_len` for the file
  size, creates a `SparseCacheFile` of that size and fills it with ranged requests (`mixtape_sync::stream::StreamFill`);
  the finished file moves into `cache/`, gets R128 loudness and is analysed. `exact_len` needs `clen` or a
  `Content-Range` total; a live adaptive URL has neither, so a `206` without a total becomes `FetchError::Http(206)`:
  the first toast. When a link is an HLS playlist instead (a yt-dlp `m3u8` format), its text bytes reach symphonia,
  which finds no format reader: the second toast.
- `crates/audio`: the engine plays `Source`s whose opener is a file, a custom seekable stream or a sparse file; the
  decoder (symphonia: mkv, isomp4, aac incl. the ADTS reader, ogg, mp3; libopus) parks a stream that runs out of bytes
  and reopens it at the same frame later. No reader for HLS or MPEG-TS. A source without a duration plays, but
  `NeedNext` (lining up the successor) only fires once it has ended.
- `crates/player`: position, `duration_ms` (from the library row, then the engine's `Started`), seek, pause/resume,
  play counts (`record_play`), the listening log (`listen.rs`, by audible time), the sleep timer («until end of track»),
  autoplay (013) and the queue snapshot all assume a finite track.
- Home cards: two-row track cards carry no duration (`home.rs::two_row_track` sets `duration_ms: 0`); nothing marks a
  live card. The library has no notion of «live».
- UI: the Timeline / MiniPlayer progress use `durationMs` (0 → an empty bar that cannot be dragged); hotkeys seek by
  digits/arrows; the track menu offers «Download» for any remote track.
- Droplet Island embeds `mixtape-session` (and the player, sync, yt crates) by path.
- The phone (`../mixtape-android`) pins every `mixtape-*` crate to one git tag (now `v0.10.0`) and uses the same
  `mixtape-audio` engine, `mixtape-player` and `mixtape-sync` fill; its resolver is `mixtape_yt::direct::DirectResolver`
  alone (ANDROID_VR / visionOS / ANDROID_REEL clients from `clients.json`, tried in order, no yt-dlp). Its shell has its
  own `StreamProvider` (`src-tauri/src/streams.rs`, a port of the PC's `streaming.rs`, same `exact_len` path, so it has
  the same 206 failure), media bridge (`src-tauri/src/media.rs` → `MediaSnapshot` with `duration_ms`) to a Kotlin Media3
  `SimpleBasePlayer` (`RustPlayer.kt`: duration `TIME_UNSET` when 0, `COMMAND_SEEK_IN_CURRENT_MEDIA_ITEM` always on) in
  a foreground `PlaybackService` that stays up while the status is playing / loading / buffering, and its own Svelte UI
  (`PlayerSheet.svelte` with `Seek.svelte`, `MiniPlayer.svelte`, `TrackMenu.svelte`, `SleepTimer.svelte`).

## Scope

In: YouTube live broadcasts that are on air (24/7 radios, live sets) wherever a track can be played on the PC **and the
phone**: Home shelves, search, links, a liked live item, a queue that contains one. Their audio is played from the
live edge with a LIVE state instead of a timeline, the phone's notification and lock screen included. Both ship
together (one core tag). Droplet Island gets the audio for free (it embeds the session); its LIVE badge is a follow-up
in its repo. Out: rewinding inside the broadcast (DVR), recording/downloading a broadcast, upcoming premieres (they
keep today's «not started yet» error).

## Clarifications

### Session 2026-12-10

First answered by the spec author from the code; **the owner answered them on 2026-12-10**. They are decisions now.

- Q: What should Pause do on a live broadcast: stop and rejoin the live edge on Play, keep buffering and resume where
  it was paused, or only mute? → A: Stop and rejoin the live edge. A 24/7 radio is expected to behave like radio; a
  resume behind live would drift further behind with each pause, needs an unbounded buffer (or DVR rewind, out of
  scope) and the engine's park/reopen path cannot seek in a live stream. Cost: 1–3 s of joining after every Play.
  (FR-007, US2.2) **Owner: confirmed.**
- Q: Is the phone in scope, or a follow-up? → A (draft): follow-up. **Owner: changed — the phone is in scope, together
  with the PC («Сразу вместе с ПК»).** Detection (`direct.rs`), the HLS fetch (`mixtape-sync`) and the live buffer
  (`mixtape-audio`) are shared, so the phone adds only its shell wiring (provider, media bridge, Kotlin player, UI);
  both releases go out on the same core tag. (US6, FR-017, FR-019…FR-022)
- Q: How should live listening count in statistics and Last.fm? → A: The listening log counts audible time (so total
  listening time stays true); play counts / «full» plays are not touched (a broadcast has no end to complete); nothing
  is scrobbled to Last.fm and no «now playing» is sent once the item is known live (a radio is not one track;
  Last.fm's rule needs a duration anyway). (FR-014, US4.2–3) **Owner: confirmed.**
- Q: Is Droplet Island in scope? → A: Its audio yes, for free (it embeds `mixtape-session`); its LIVE badge reads the
  new optional `PlaybackState.live` and is a small follow-up in the island repo, outside this spec's write scope.
  (FR-017) **Owner: keep.**
- Q: How far behind the live edge should playback start: one segment (lowest delay) or three (HLS's recommended safety
  margin)? → A: Three segments (≈10–15 s behind real time), the HLS rule of thumb: it absorbs network hiccups without
  `Buffering`; delay does not matter for a radio. (FR-004, FR-006) **Owner: confirmed.**

## User Scenarios & Testing *(mandatory)*

### User Story 1 - A 24/7 radio plays (Priority: P1)

The owner presses play on «SYNE Radio – 24/7» on Home. After a few seconds of «loading» the broadcast plays from the
live edge and keeps playing for hours without gaps, with the usual volume, normalisation switch and output device.

**Why this priority**: it is the feature; today the item cannot play at all.

**Independent Test**: offline tests: the resolver turns saved player/yt-dlp answers of a live video into a live
stream link; the HLS playlist parser and the segment demuxer turn fixture playlists/segments into an AAC stream; the
live fill, driven by a fake HTTP server, appends segments in order and refreshes the playlist; the decoder plays a
live buffer built from fixture segments to the expected sample count.

**Acceptance Scenarios**:

1. **Given** a video that is live, **When** it is played, **Then** its audio starts within `LIVE_START_BUDGET` = 8 s on
   a normal connection, about three segments behind the live edge, and the player is `Playing` with `live = true`.
2. **Given** it plays, **When** the broadcast's playlist grows, **Then** new segments are fetched in sequence order,
   none twice, none skipped while the network is fine, and playback has no audible gap at segment joins.
3. **Given** the broadcast has an audio-only rendition, **Then** only it is fetched; **given** it has only muxed
   video+audio variants, **Then** the lowest-bandwidth variant is fetched and only its audio is decoded.
4. **Given** the stream link expires (HTTP 403/404 on the playlist, or its `expire` time is near), **Then** a fresh link
   is resolved and playback continues from the next unplayed segment (a gap of at most one segment if the new playlist
   does not overlap), without a toast.

### User Story 2 - The player shows it is live and offers only what makes sense (Priority: P1)

Instead of a timeline the mini player and fullscreen player show a LIVE badge and how long the owner has been
listening; there is nothing to drag. Pause stops the broadcast; Play rejoins it at the live edge. «Download» is not
offered; «Like», «Add to playlist», «Share» still work. The sleep timer offers minutes, not «until end of track».

**Why this priority**: a timeline of 0:00 / 0:00 and dead controls look broken.

**Independent Test**: player tests with a live fake source (seek ignored, pause stops the engine and defers a reload
at 0, play reopens); sleep-timer test (end-of-track refused while live); UI unit tests (Timeline / MiniPlayer render the
badge for `live`, hotkey seek does nothing, the track menu has no «Download» for a live track).

**Acceptance Scenarios**:

1. **Given** a live item plays, **Then** the Timeline and the MiniPlayer progress are replaced by a LIVE badge and the
   listened time; seek hotkeys, wheel and SMTC seeks do nothing.
2. **Given** a live item plays, **When** the owner pauses, **Then** audio stops at once and the network fill stops
   within `LIVE_IDLE_STOP` = 10 s; **When** he presses Play, **Then** playback restarts at the current live edge (not
   where it was paused).
3. **Given** a live item, **Then** its track menu has no «Download»; a download asked any other way (bulk download of a
   playlist that contains it, a job already queued) is refused for that item with «Live broadcasts can't be
   downloaded» and the rest of the batch goes on.
4. **Given** a live item plays, **Then** «until end of track» is disabled in the sleep timer (with a hint), and an
   already armed «until end of track» is refused at the moment a live item becomes current (the timer is cancelled and
   the owner is told).

### User Story 3 - Broadcasts that end, drop or change (Priority: P1)

The broadcast can stop, the network can drop, and a video that was live yesterday can be a normal video today.
Each case ends cleanly.

**Why this priority**: a 24/7 stream runs into all of these over a day.

**Independent Test**: live-fill tests with a fake server: `#EXT-X-ENDLIST`, a playlist that stops advancing, network
errors for N seconds, 403 then a fresh link; player tests: a live item whose link resolves to a normal file plays as a
finite track.

**Acceptance Scenarios**:

1. **Given** the broadcast ends (`#EXT-X-ENDLIST`, or the resolver reports it is no longer live), **Then** the buffered
   audio plays out, «The broadcast has ended» is shown, and the queue moves on as after a track end (with nothing after
   it the player goes `Idle`).
2. **Given** the network drops, **Then** the buffer plays out, the player shows `Buffering`, and the fill retries;
   **if** a segment arrives within `LIVE_OFFLINE_GIVE_UP` = 60 s, playback resumes at the live edge by itself;
   **otherwise** it stops with «The broadcast is unreachable: no network» and the queue behaves as after a playback
   error.
3. **Given** the playlist does not advance for `LIVE_STALL` = 6 target durations, **Then** the link is resolved
   again; not live any more → as US3.1; still live with a fresh playlist → playback continues; same stale playlist →
   as the unreachable case.
4. **Given** a track that was marked live (on a shelf or on an earlier play) now resolves to a normal file, **Then** it
   plays as an ordinary track (timeline, seek, download), and its live mark is cleared. **Given** a track not marked
   live resolves to a live stream, **Then** it plays live and gets the mark.
5. **Given** a broadcast that has not started (premiere, «live event will begin»), **Then** today's «not started yet»
   error stays.

### User Story 4 - Statistics, scrobbling, transitions and the queue stay sane (Priority: P2)

A live item in a queue starts after the previous track like any track, but without a crossfade into it; listening to
it counts as listening time but not as a «play» of a track; Last.fm gets nothing for it; autoplay does not try to
make a radio from it.

**Why this priority**: wrong stats and odd transitions are visible but not blocking.

**Independent Test**: player tests (no `record_play` for live, the listening log gets the audible time, the live
successor is not opened ahead, autoplay not due with a live last item); session tests (Last.fm sends neither «now
playing» nor a scrobble for live; Discord has no end time; SMTC gets no timeline).

**Acceptance Scenarios**:

1. **Given** a live item follows a track, **Then** the track plays to its end, then the live item joins (a short gap,
   no crossfade); a manual «Next» away from a live item may still blend briefly as for any manual switch.
2. **Given** the owner listened to a live item for 40 minutes, **Then** the listening log has one entry of ≈40 min
   for it (pauses excluded), its play count is unchanged and the queue snapshot saves position 0.
3. **Given** a live item plays, **Then** nothing is scrobbled (and no «now playing» once it is marked live), Discord shows the elapsed time without an end,
   and the Windows media overlay shows no timeline.
4. **Given** the last queue item is live, **Then** autoplay (013) is not due for it.
5. **Given** a live item is current, **When** the owner carries playback to the other device (PC ↔ phone), **Then**
   the queue is carried with the live item at position 0 and the receiving device joins it at the live edge.

### User Story 5 - I can tell a live card before pressing it (Priority: P3)

Cards and queue rows of items known to be live show a small LIVE badge instead of a duration.

**Why this priority**: helpful, not required: playing works without it.

**Independent Test**: yt parser test on a captured Home fixture with a live card; session test that a shelf live card
and a resolved live stream mark the track; UI tests for the badge on a shelf card and a queue row.

**Acceptance Scenarios**:

1. **Given** a Home card carries YouTube's live badge, **Then** the card shows LIVE.
2. **Given** an item was found live when it played, **Then** its queue row shows LIVE until it resolves as a normal
   video.

### User Story 6 - The same on the phone (Priority: P1)

The owner plays the same broadcast on the phone, from Home or a link. It joins the live edge, keeps playing with the
screen off for hours, and survives Wi-Fi ↔ mobile switches like any stream. The player sheet and the mini player show
the LIVE badge instead of the seek bar; the notification and lock screen show the title and cover with no seek bar
and no duration; Pause/Play there do what they do in the app. Everything US2–US5 say about disabled actions, errors,
stats and badges holds on the phone.

**Why this priority**: the owner asked for both at once («Сразу вместе с ПК»); the phone is where he listens most.

**Independent Test**: core tests (shared with the PC) plus phone shell tests: `streams.rs` with a fake resolver
answering `Hls` and a fake live server opens a live source and refuses a non-current live id; `media.rs` sends
`live: true`, `duration_ms: 0` and drops position-only updates; a Kotlin JVM test maps a live snapshot to a dynamic
media item without the seek command; UI tests for the badge in the sheet and the mini player.

**Acceptance Scenarios**:

1. **Given** the phone is on the core tag that ships this, **When** a live item is played, **Then** it plays as on the
   PC (FR-001…FR-015), resolved by the direct clients alone.
2. **Given** a live item plays with the screen off, **Then** the foreground service, Wi-Fi lock and audio focus stay
   for as long as it plays, buffers or joins; Pause releases them as for any pause.
3. **Given** a live item plays, **Then** the notification and lock screen show no seek bar and no duration (a live
   item), and a seek from a headset, watch or the system does nothing.
4. **Given** no direct client returns a live playlist for a broadcast, **Then** the phone shows «No playable stream for
   this broadcast» (the same message as the PC's yt-dlp path) and the queue moves on as after an error.

### Edge Cases

- A live item is the only queue item and repeat-one is on: when the broadcast ends, the reload resolves the video again
  (ended → as US3.1, Idle; became a normal video → it plays as a file).
- A live item sits in the middle of an album queue: nothing is pre-fetched for it; at its turn it joins live.
- The owner skips into a live item and out again within seconds: the fill stops (no reader for `LIVE_IDLE_STOP`).
- Two windows/hosts (PC app and Island) never play at once; nothing special.
- The playlist uses relative segment URIs, a master playlist, or both kinds of variant: all resolved against the
  playlist URL.
- A segment fails three times while the network is otherwise fine: it is skipped (a short gap), the next one is fetched.
- The fill falls behind (the next needed media sequence is no longer in the playlist): it jumps to three segments
  behind the live edge and logs the gap.
- A segment in a format other than MPEG-TS with AAC or raw ADTS (e.g. fragmented MP4): the item fails with «This
  broadcast's format isn't supported» (one toast, the queue moves on as after an error).
- A live item restored from the snapshot at start: restored paused at position 0; Play joins the live edge.
- Sample rate changes between segments (rare): the decoder follows the ADTS header, as today for a rate change.
- Normalisation: no file is measured; the YouTube loudness value is used when the player answer has one, else 0 dB.
- Droplet Island and the phone on an old tag never see `Container::Hls`; the phone moves to the new tag only together
  with its live wiring (FR-022), so its range fetcher never receives an HLS link.
- The phone switches networks mid-broadcast: the fill's ordinary retries and the give-up apply (FR-011); no special
  case.

## Requirements *(mandatory)*

### Functional Requirements

- **FR-001 (recognise)**: The resolver reports a live stream when the video is on air: direct path —
  `videoDetails.isLive == true` or (`isLiveContent` and `streamingData.hlsManifestUrl` present and no format has
  `contentLength`); yt-dlp path — `is_live == true` or `live_status == "is_live"`. The answer is a stream link of kind
  HLS (the master or a media playlist URL), duration 0, no size, the expiry from the URL. Upcoming / post-live videos
  keep today's errors. A live video never yields an adaptive file URL (the 206 cause).
- **FR-002 (yt-dlp choice)**: For a live video the yt-dlp path ignores the selected format and picks from `formats`:
  an audio-only `m3u8*` format with the highest `abr` (itag 234 before 233), else the `m3u8*` format with the lowest
  `tbr`. None → `Unavailable` with «No playable stream for this broadcast».
- **FR-003 (variant choice)**: Given a master playlist, the audio-only rendition (`#EXT-X-MEDIA TYPE=AUDIO`) with the
  highest itag-known bitrate is used, else the `#EXT-X-STREAM-INF` variant with the lowest `BANDWIDTH`.
- **FR-004 (fetching)**: Starting point: the last `LIVE_START_SEGMENTS` = 3 segments of the media playlist. The
  playlist is reloaded every target duration (half of it after a reload brought nothing new, per HLS); segments are
  fetched one at a time in media-sequence order, deduplicated by sequence number, retried `RETRIES` = 3 times with
  backoff, then skipped. Falling out of the window jumps to the live edge (FR edge case).
- **FR-005 (decoding)**: Segments are demuxed to an AAC ADTS byte stream (MPEG-TS: the first AAC audio PID from the
  PMT; raw ADTS passes through; anything else fails the item with the format error). The stream goes into an in-memory
  live buffer the engine reads without blocking; the existing symphonia ADTS reader decodes it. No new dependency.
- **FR-006 (buffer and latency)**: Playback starts once `LIVE_START_SEGMENTS` are buffered; the buffer keeps the
  unread audio plus the newest `LIVE_START_SEGMENTS` segments (so a new reader starts at the live edge without a
  refetch) and drops the rest; memory stays under `LIVE_MAX_BUFFER` = 4 MiB. While the buffer is empty the player
  shows `Buffering`.
- **FR-007 (pause)**: Pause on a live item stops the engine and keeps the item current at position 0; Play reopens it
  at the live edge. A live fill with no reader for `LIVE_IDLE_STOP` = 10 s stops. Opening a live item always reads from
  the live edge: a fill still running is reused (a new reader starts at its newest `LIVE_START_SEGMENTS` segments), a
  stopped one is started anew.
- **FR-008 (no seek, no download, no cache)**: Seek on a live item is ignored by the player; no disk cache, no
  loudness measurement, no analysis; the downloader and `track_download` refuse live items with «Live broadcasts can't
  be downloaded»; likes, playlists and sharing are unchanged.
- **FR-009 (live state)**: `PlaybackState.live` (omitted when false) is true while the current item plays or loads as
  live; set from the library's live mark when an item loads and corrected when its source opens. `duration_ms` is 0 for
  a live item. `QueueEntry.live` and the Home shelf track item carry the mark for badges.
- **FR-010 (live mark)**: The library remembers which tracks were last seen live (`live_tracks`). The resolver result
  sets or clears the mark on every stream open and download attempt; a Home card with the live badge sets it; a card
  without the badge does not clear it.
- **FR-011 (errors)**: Stream ended → normal end of the item (the queue moves on, or `Idle` with nothing after it)
  and a neutral toast «The broadcast has ended». No segment for `LIVE_OFFLINE_GIVE_UP` = 60 s → playback error «The
  broadcast is unreachable: no network». Link expiry → silent re-resolve (FR-012). Unsupported segment format →
  playback error «This broadcast's format isn't supported». All in en/uk/ru.
- **FR-012 (refresh)**: On HTTP 403/404/410 of the playlist or within 10 min (the resolver's expiry margin) of its `expire`, the provider
  invalidates and re-resolves the id; a live answer retargets the fill (any variant), a non-live answer ends the
  stream as in FR-011; a failed resolve is retried within `LIVE_OFFLINE_GIVE_UP`.
- **FR-013 (transitions)**: A live item is never opened as the lined-up successor and never crossfaded into
  automatically; no `NeedNext` lead exists for it (it has no end). A manual switch away from it keeps the short manual
  blend.
- **FR-014 (stats)**: The listening log records live listening by audible time (as any play); `record_play` (play
  counts, «full» plays) is never called for a live item; Last.fm never gets a scrobble, and no «now playing» for an
  item already marked live (the very first play of an unmarked broadcast may show «now playing» until it is found
  live, then it is dropped without a scrobble); Discord gets
  no end time; SMTC gets no timeline (position/duration not set while live).
- **FR-015 (sleep, autoplay, carry)**: «Until end of track» cannot be armed while the current item is live and is
  cancelled (with a toast) when a live item becomes current; autoplay is not due when the last queue item is live;
  carrying a live current item to the other device carries it at position 0 (both devices play live).
- **FR-016 (UI)**: LIVE badge (accent-red dot + «LIVE» / «ЭФИР» / «НАЖИВО») with the listened time replaces the
  Timeline in the fullscreen player and the progress bar in the MiniPlayer; seek hotkeys/wheel inert; the sleep menu's
  «until end of track» disabled with a hint; the track menu hides «Download» for live items; Home cards and queue rows
  of live items show the badge instead of a duration. Strings in en/ru/uk; the mock IPC has a live Home card and a
  live playing state.
- **FR-017 (hosts)**: Droplet Island needs no change to play broadcasts (it embeds the session); its badge is a
  follow-up in its repo. The phone is in scope (FR-019…FR-022).
- **FR-019 (phone: resolving)**: The phone resolves broadcasts with `DirectResolver` only: a client whose answer is
  live but has no `hlsManifestUrl` counts as a failed client and the next one is tried; when none has it, the error is
  «No playable stream for this broadcast». If the fixture capture (plan T002) shows that none of the current
  `clients.json` clients returns `hlsManifestUrl` for live, a client that does is added to `clients.json` (data, not
  logic) and used only after the others failed.
- **FR-020 (phone: playing)**: The phone's `StreamProvider` (`src-tauri/src/streams.rs`) gets the same live branch as
  the PC's (`LiveBuffer` + `LiveFill`, no live successor ahead, live mark set/cleared, re-resolve on expiry, slot gone
  when the fill ends, `live:ended` event); the core player rules (seek, pause, stats, sleep, autoplay) come with the tag.
- **FR-021 (phone: system media)**: `MediaSnapshot` carries `live`; for a live item the Kotlin player publishes a
  dynamic, live media item (no duration) without the seek-in-item command, so the notification and lock screen show no
  seek bar; system seeks are ignored by the core anyway. The service stays in the foreground while live audio plays,
  buffers or joins (status playing / buffering / loading), as today.
- **FR-022 (phone: UI and release)**: The phone UI mirrors FR-016 (LIVE badge instead of `Seek` in the player sheet
  and the progress in the mini player, no «Download» in the track menu, no «until end of track», LIVE pill on shelf
  cards and queue rows, `live:ended` toast; strings in en/ru/uk). The phone moves all `mixtape-*` dependencies to the
  release tag that ships this core (the PC's next minor) in the same change that adds FR-020…FR-022, and both apps are
  released together.
- **FR-018 (tests)**: Offline tests with fixtures and fake HTTP cover detection, variant choice, playlist parsing and
  refresh, demuxing, the live buffer, the fill (refresh, end, stall, network drop, expiry), the player rules and the UI
  helpers (see plan), on the PC and the phone shell. No test goes online, plays sound or opens a window.

### Key Entities

- **Live stream link**: the resolver's answer with kind HLS: playlist URL, chosen itag (or 0 for a master), expiry.
- **Media playlist**: target duration, media sequence, segments (sequence, duration, URI), end flag.
- **Live buffer**: in-memory ADTS bytes with absolute offsets, segment start offsets, an end state (open / ended /
  failed with a reason), reader count.
- **Live mark**: track id + when it was last seen live, in the library.

## Success Criteria *(mandatory)*

- **SC-001**: The owner plays «SYNE Radio – 24/7» from Home and hears it within 8 s; it plays for 2 hours without a
  gap, a toast or growth of the app's memory beyond 10 MB over its start.
- **SC-002**: In tests, a fixture broadcast of 20 segments plays through the live buffer to exactly the sum of its
  segments' frames, with segments in order and none repeated, across two playlist refreshes and one link expiry.
- **SC-003**: In tests, every failure case (ended, stalled, offline for 60 s, unsupported format) ends in the specified
  state and message, and a «was live, now a normal video» track plays as a finite file with its timeline.
- **SC-004**: While live, the UI never shows a 0:00 timeline, never offers «Download» or «until end of track», and the
  listening log and play counts follow FR-014.
- **SC-005**: On the phone the owner plays the same broadcast for 1 hour with the screen off: it keeps playing, the
  notification shows it as live with no seek bar, and Pause/Play from the lock screen stop and rejoin it.

## Assumptions

- Owner decisions (2026-12-10): play broadcasts for real (HLS), not just a better error; the five Clarifications above
  (pause = stop and rejoin; the phone together with the PC; time counts, plays and scrobbles do not; Island audio now,
  badge later; 10–15 s behind live).
- Defaults chosen here, beyond the Clarifications above: no DVR rewind; no crossfade into live (the successor of a
  finite track cannot be opened ahead without starting a live fill minutes early); carry between devices keeps a live
  item at position 0 (both play live); autoplay never seeds from a live item.
- YouTube live HLS segments are MPEG-TS with AAC (audio-only renditions itag 233/234, muxed variants 91–96). The first
  implementation task captures real fixtures to confirm; if they are fMP4, FR-005 changes to the isomp4 path (risk R1 in
  the plan).
- Live checks with sound are the owner's; agents play no audio.
