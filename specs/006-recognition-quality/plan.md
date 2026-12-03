# Plan: Распознавание треков, которое работает хорошо

Spec: [spec.md](spec.md). Builds on specs 002 (PC) and mixtape-android specs 011 (phone).

## Interfaces

- `crates/recognize` (shared by both apps, pure, no app state):
  - `ATTEMPTS: [u64; 5] = [4, 8, 12, 16, 20]`, `LISTEN_SECONDS = 20`, `window(pcm) -> &[i16]` (last 12 s).
  - `is_silent(pcm) -> bool`: RMS below −60 dBFS.
  - `is_derivative(&RecognizedSong) -> bool`: sped up, slowed, boosted, nightcore, 8D, karaoke, cover, tribute,
    «made famous by», «in the style of» in title or artist.
  - `Answers`: `hear(song) -> Option<RecognizedSong>` (a song to show now), `last() -> Option<RecognizedSong>`
    (the first derivative answer, shown when listening ends).
  - `pick_track(&RecognizedSong, &[Candidate]) -> Option<usize>`: `Candidate { title, artists }` from the top 5.
    Title fits = equal after dropping brackets, «feat.» parts and punctuation, or one contains the other.
    Score: title fits (required) + artist overlaps; candidates with a version mark (cover, karaoke,
    instrumental, remix, sped up, slowed, live…) that the Shazam title lacks are dropped. If no title fits,
    the first candidate whose artist overlaps (Shazam may transliterate the title). Else `None`.
- `mixtape_audio::capture`: keeps the last `LISTEN_SECONDS` s (older samples drop off the front).
- `session::commands::recognize::listen`: the shared schedule, silence skip, `Answers`, `pick_track`.
- Phone (`mixtape-android`): `mixtape-recognize` as a git dependency at the new tag, its own copy of the
  algorithm removed; `listen` uses the same helpers; `Recorder.kt` opens `VOICE_RECOGNITION` first, then `MIC`,
  for `LISTEN_SECONDS` s.

## Rules

- At most 5 Shazam requests per run, none for a silent window; 429 ends the run with `Limited` (already so).
- The derivative rule only delays: a run never ends with nothing when Shazam named something.
- The phone and the PC share the signature code, so SC-005 holds by construction (one source).

## Constitution

I: no new work outside listening, the capture buffer grows from 14 to 20 s of mono (≈2 MB at 48 kHz).
III–IV: Shazam stays outside `yt`, YouTube Music search still goes through `yt`. V: no new dependency.
VI: SongRec is GPL-3.0, already noticed.

## Tests

- `crates/recognize`: silence threshold (silence, quiet music at −45 dBFS, noise floor), window of the last 12 s,
  schedule, derivative marks (positives and lookalikes such as «Cover Me Up», «Slow Dancing»), `Answers` on
  «derivative then original», «only derivative», «original at once», `pick_track` on cover first, longer
  Shazam title, transliterated artist, no fit.
- `crates/audio`: capture keeps the newest 20 s.
- Live, manual: `receval` bench (scratchpad) on the far and worst conditions; owner's check of the three sources.
