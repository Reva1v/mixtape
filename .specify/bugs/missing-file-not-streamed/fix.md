# Fix: a track whose file is gone is never streamed

- `crates/library/src/integrity.rs`: `is_gone`, `present_file` put a record without its file right when it is asked for.
- `crates/player/src/player.rs`: `source()` goes through it, so such a track is streamed; `has_audio()` tells the truth.
- Phone `src-tauri/src/state.rs`: the check of files runs at every start, as on the PC.

Commit 00e7bdf; PC 0.19.1, Android 0.16.1 (core v0.19.0-android.3).
