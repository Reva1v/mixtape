# Bug: a track whose file is gone never plays

**Reported** 2027-01-01, Android 0.16.0: «Ошибка воспроизведения: io: No such file or directory (os error 2)» on one track of an EP;
the same track plays on another phone. Probably also the «unavailable for me, works for my girlfriend» of the room test (024).

**Verdict**: valid, by reading the code; not reproduced, no phone log (the phone was not connected).

**Cause**: `media_files` has a row whose file does not exist. `Player::source` (crates/player/src/player.rs, ~517) builds
`Source::file` from the row without looking at the disk, so the provider of streams is never asked; every try fails the same way, in a
room too (the five retries of 024 hit the same row). The PC runs `integrity::check` at start (crates/session/src/state.rs, 119); the
phone never does (`mixtape-android/src-tauri/src/state.rs`, ~75).

**Unknown**: what removed the file. Candidates: `cache_lru::evict` deletes files inside a transaction that may not commit;
Android's backup restoring `library.db` without `cache/` (the manifest does not turn `allowBackup` off).

**Fix**
1. Player: a file that is surely not there (`NotFound`, not «cannot tell») drops its cache row and the track is streamed; a library row
   becomes `broken` as the integrity check does, and is streamed where there is a provider. Also for the successor.
2. Phone: `integrity::check` at start, as on the PC.
3. Look at both candidates above; log the dropped rows.

**Tests**: a cache row without a file streams; a library row without a file; the successor; in a room; an unreadable folder drops nothing.

**Workaround**: play another track, then Profile, «Очистить кэш» (eviction forgets rows without files; the current track and the next are kept).
