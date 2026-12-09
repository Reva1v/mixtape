# Feature Specification: Library polish — audio instead of clips, removing tracks, the playing mix on Home

**Feature Branch**: `008-library-polish`
**Created**: 2026-12-09
**Status**: Draft
**Input**: STATUS.md («Ранее» items 2 and 3, «Известные мелочи»): some liked tracks are music videos without an
album — play and download the official audio version instead, automatically (owner decision), with a way back to
the clip; «Удалить из библиотеки» in the track menu is inactive; Home does not show which mix card is playing
(the player remembers only the seed, not the playlist id).

## User Scenarios & Testing *(mandatory)*

### User Story 1 - A liked clip plays as its audio version (Priority: P1)

The user liked a song on YouTube Music through its music video. In Mixtape that track used to play the video's
soundtrack: an intro, skits, a different mix, sometimes worse sound, no album. Now Mixtape finds the official
audio version of the same song by itself and plays and downloads that instead. The track keeps its place in
Liked and in playlists, and the like on YouTube Music stays on the clip. The track menu offers to go back to the
clip, and from there back to the audio version.

**Why this priority**: it changes what the user hears on every play of those tracks; the other two stories are
smaller fixes.

**Independent Test**: on saved YouTube Music responses (a clip whose queue panel carries an audio counterpart, a
clip without one but with a matching song in search, a clip with only a live or remix song nearby), the lookup
picks the right audio id or none; on a test database, the download and stream of the clip go to that id, and a
sync re-run keeps the choice.

**Acceptance Scenarios**:

1. **Given** a liked track that is a music video and YouTube Music pairs it with an audio version of the same
   song, **When** the background check reaches it, **Then** its next play streams the audio version and its
   download (new or existing) is the audio version.
2. **Given** such a track is already downloaded as the clip, **When** the audio version is found, **Then** the
   audio version is downloaded in the background and replaces the clip's file only once complete; until then,
   and offline, the clip's file keeps playing.
3. **Given** a track playing as its audio version, **When** the user picks «Use the music video» in its menu,
   **Then** it plays and downloads as the clip from then on, and «Use the audio version» brings the audio back.
4. **Given** the user switched a track back to the clip, **When** the 12-hour sync runs again or the app
   restarts, **Then** the track stays on the clip.
5. **Given** a clip whose only nearby songs are another version (live, remix, cover, sped up) or another artist's
   song with the same title, **When** it is checked, **Then** no audio version is used and the clip plays as before.
6. **Given** a track switched to its audio version, **When** the user unlikes or likes it, **Then** the like
   changes on the clip in YouTube Music, not on the audio version.
7. **Given** YouTube Music answers «too many requests» during the check, **Then** checking pauses and resumes
   later; downloads and playback are not held up by it.

---

### User Story 2 - «Remove from library» works (Priority: P1)

The user right-clicks a downloaded track and picks «Remove from library». Its file is deleted from disk, it
leaves the library lists, and a toast with «Undo» appears. The next sync does not download it again even though
it is still liked or in a mirrored playlist; it stays there and plays by streaming. «Download» brings it back.

**Why this priority**: the menu item is visible and dead today; without a tombstone the 12-hour sync would undo
the removal anyway.

**Independent Test**: on a test data folder, remove a downloaded liked track that is also in a mirrored
playlist; check the file, rows and job queue; run the sync save path with the track in the liked list and the
playlist; then undo and check everything is back.

**Acceptance Scenarios**:

1. **Given** a downloaded track, **When** the user picks «Remove from library», **Then** its audio file is gone
   from the library folder, it is no longer in Library → Tracks, its album and artist pages no longer count it as
   downloaded, and a toast «Removed from library» with «Undo» shows.
2. **Given** the toast is still visible, **When** the user clicks «Undo», **Then** the file, its loudness and
   analysis, and the track's place in the library are back as before, without any download.
3. **Given** a removed track that is liked and in a mirrored playlist, **When** the sync runs, **Then** it is not
   queued for download; it stays liked, stays in the playlist and plays by streaming.
4. **Given** a removed track, **When** the user picks «Download» on it (or downloads its album or playlist with
   the collection's «Download» button), **Then** it is downloaded and later syncs keep it.
5. **Given** a removed track that is streamed and played in full several times, **When** the autosave count is
   reached, **Then** it does not move back into the library on its own.
6. **Given** the track being removed is playing, **When** it is removed, **Then** playback goes on without a gap
   or error; its next play streams.
7. **Given** a download of the track is queued or running, **When** it is removed, **Then** the download stops
   and leaves the queue.

---

### User Story 3 - Home shows the mix that is playing (Priority: P2)

The user starts a mix from a Home card («My Mix 1», «Discover Mix»…). While that mix is the queue, its card is
marked as playing, the same way a playing track card is. Switching a chip of that mix keeps the mark; starting
anything else removes it.

**Why this priority**: a visual fix; nothing breaks without it.

**Independent Test**: unit tests on the mix session (the source survives pages, chips and a restart) and a UI
test that the card whose playlist id equals the session's source is `current`.

**Acceptance Scenarios**:

1. **Given** the user started the mix of a Home card, **When** Home is shown, **Then** that card, and only that
   card, is marked as playing.
2. **Given** the mix is running, **When** more pages load or the user picks a chip, **Then** the mark stays on
   the same card.
3. **Given** the app is restarted with the mix restored, **When** Home loads, **Then** the card is marked again.
4. **Given** the user plays an album or starts a mix from a track, **Then** no mix card is marked.

### Edge Cases

- A clip that is itself the audio version (YouTube marks it as a song): nothing to look up, never checked again.
- A clip with an album already (official video attached to an album): not a candidate.
- An existing library row from before this feature, kind unknown: checked once if it has no album; the check
  also records whether it is a clip.
- No audio version found: checked again after 30 days; a network error or rate limit is not a «not found».
- The audio version later disappears (removed video, region block): its download or stream fails like any other
  track; the menu still offers «Use the music video».
- The user liked both the clip and its audio version: both stay separate tracks; each plays its own row's choice.
- A cached (streamed) clip when the audio version is found or the user switches: the cached copy is forgotten, the
  next play streams the chosen version; a cached copy of the wrong version is never moved into the library.
- Removing a track whose file is already missing (`broken`): the rows and tombstone are written, nothing to delete.
- Undo after the file was purged (more than 10 minutes, or after a restart): «Undo» is gone; «Download» works.
- Removing a SoundCloud/Bandcamp track: same as YouTube; it then plays only if its source can still be streamed.
- Removing a local folder import (`local…` id): not offered (the item stays disabled); local imports are a dev
  path and their files are the user's own.
- Removing the audio-version track of a clip: only that row is affected.
- The playing mix card is in a shelf that was refreshed (new feed): the mark follows the playlist id; if the card
  is no longer in the feed nothing is marked.

## Requirements *(mandatory)*

### Functional Requirements

**Audio instead of clips (US1)**

- **FR-001**: Mixtape MUST record for each YouTube track whether it is a song (audio) or a music video when
  YouTube Music says so, and keep that across syncs.
- **FR-002**: A track is a candidate for the audio check when it is a YouTube track in the library (liked, in a
  mirrored or local playlist, downloaded or queued for download), is a music video (or of unknown kind without an
  album), the user has not chosen the clip, it has not been checked in the last 30 days, and it is not removed.
- **FR-003**: The check MUST first ask YouTube Music for the clip's own audio pairing; only without one it MAY
  search songs by title and artist.
- **FR-004**: An audio version MUST be accepted only when it is the same song: the same title once video marks are
  dropped («Official Video», «Music Video», «Clip», «Lyric Video», «Visualizer», «HD/4K»…), the same version marks
  on both sides (live, remix, acoustic, cover, sped up, slowed, instrumental…), the same first artist (ignoring
  «VEVO», « - Topic»), and a length within 30 s for a YouTube pairing or 10 s for a search hit. The rule reuses the
  library's twin rule (same title and first artist) and extends it with these marks and tolerances.
- **FR-005**: When an audio version is used, streaming, prefetching, downloading and the loudness lookup of the
  track MUST use the audio version's id; the track's id, title, artists, like, playlists and statistics stay on the
  clip; the length shown in lists is the audio version's.
- **FR-006**: An existing library file of the clip MUST be replaced by the audio version through a background
  download, keeping the old file playable until the new one is complete; a cached copy of the wrong version MUST
  be dropped and never promoted into the library.
- **FR-007**: The track menu MUST offer «Use the music video» for a track playing as its audio version and «Use
  the audio version» for one switched to the clip; the choice is applied as in FR-005/FR-006 and is never changed
  by sync, restart or a later check.
- **FR-008**: Checks MUST run in the background with their own pacing (one at a time, 1–3 s pauses, backoff on
  rate limit), at most 100 per run, triggered after app start, after each sync and when a download job reaches an
  unchecked candidate; they MUST NOT delay the first sound of a play.

**Removing tracks (US2)**

- **FR-009**: «Remove from library» MUST be active for downloaded and broken tracks that are not local imports.
- **FR-010**: Removing MUST delete the track's audio file from the data folder (via a trash folder, see FR-012),
  forget its file record, mark it as not downloaded, stop and drop its download jobs, and leave the track row,
  like, playlist entries, play history and statistics in place.
- **FR-011**: Removing MUST leave a tombstone: sync, autosave after plays and other passive paths MUST NOT queue
  or promote the track again. Only an explicit user action clears it: «Download» on the track, the collection
  «Download» buttons, or liking the track in Mixtape after it was not liked.
- **FR-012**: For 10 minutes after removal the file MUST stay recoverable in a trash folder so «Undo» restores the
  track exactly (file, file record, loudness, analysis, downloaded state) without a download; after that, or at the
  next start, the trash file is deleted and the tombstone stays.
- **FR-013**: The UI MUST show a toast «Removed from library» with «Undo» (8 s); failures show an error toast and
  change nothing.
- **FR-014**: Files outside the app data folder MUST NEVER be deleted.

**Playing mix on Home (US3)**

- **FR-015**: A mix started from a playlist id (a Home mix card) MUST remember that id as its source for its whole
  life: across continuation pages, chip switches and a restart with the queue restored.
- **FR-016**: Home MUST mark the mix card whose playlist id equals the running mix's source as current; no card is
  marked when no such mix runs.

### Key Entities

- **Track audio source**: per track — its kind (audio, video, unknown), the found audio version's id (if any),
  the user's preference (automatic or clip) and when it was last checked.
- **Audio file source**: per file record — which video id the file was taken from, so a file of the wrong version
  is recognised.
- **Tombstone**: per removed track — when it was removed, and, during the undo window, the trash file and the file
  record needed to restore it.
- **Mix source**: the playlist id a mix session was started from.

## Success Criteria *(mandatory)*

- **SC-001**: On the saved-response set (at least 8 clips: paired, unpaired with a search match, live/remix
  lookalikes, other artist with the same title, «VEVO»/«Topic» artist names) the lookup picks the expected audio id
  or none in every case.
- **SC-002**: After a sync and an app restart, 100% of user choices «Use the music video» are kept.
- **SC-003**: A removed track is not downloaded again by any number of sync runs; «Undo» within 8 s restores it
  with no network request.
- **SC-004**: Startup stays within 1.5 s and the first sound of a stream within the existing budget with 100
  unchecked candidates in the library (the check is not on that path).
- **SC-005**: The playing Home mix card is marked within one UI update of the mix starting and after a restart.
- **SC-006** (owner check): on the owner's library, liked clips play their audio versions; switching back to a clip
  works; a removed track stays removed after the next sync; the playing mix card is marked.

## Assumptions

Resolved without the owner (no one to ask); each is a default that can be changed later.

- **Automatic, no prompt**: the audio version is used as soon as it is found (owner decision); there is no
  per-library setting to turn the feature off — the per-track menu is the way back.
- **Scope of candidates**: only library tracks (liked, playlists, downloads). Search results and mix tracks are left
  as the user picked them; mixes already take the audio side of YouTube's pairs.
- **Identity stays on the clip**: the clip row is the library item; the audio version is stored as a plain catalog
  row only to know its id, length and loudness. Lists show the clip's title and cover, the audio version's length.
- **No badge**: no extra icon in lists; the menu item names the current version.
- **Both liked**: if the user liked both the clip and its audio version, both stay and may both be downloaded.
- **Removing ≠ unliking**: «Remove from library» deletes the download only; «Remove from liked» stays a separate
  item. A removed liked track stays in Liked and plays by streaming.
- **Tombstones are per device** and are not synced to the phone; they never expire.
- **Undo window**: 8 s toast; the trash keeps the file 10 minutes; a restart purges the trash.
- **Local imports** (`local…`): removal not offered, as they are a dev path and their files are the user's own.
- **Single track only**: no multi-select removal and no removal from album/playlist menus in this feature.
- **Android**: the shared crates get the new columns and rules (the migration runs there too), but wiring the
  check and the removal into the phone app is a separate piece of work in `mixtape-android`.
- **Home only**: only Home mix cards are marked; the queue panel already shows the mix.
