# Tasks: Library polish — audio instead of clips, removing tracks, the playing mix on Home

Spec: [spec.md](spec.md), plan: [plan.md](plan.md). Every task that adds behaviour adds tests for it in the same
change, including the edge cases listed in plan.md → Tests; tests never touch the network, open windows or play
sound. Agents check and test only their own crates (`cargo check -p` / `cargo test -p`); the workspace gates run
once after the merge (T024).

Lanes (disjoint files): **A** = `crates/library` + `crates/yt`,
**B** = `crates/player` + Home UI + `session/commands/home.rs`, **C** = `crates/sync` + `crates/session` (except
`home.rs`) + track menu UI. A and B run in parallel; C starts after A is merged.

## Phase 1: Foundation (lane A)

- [x] T001 [A] `crates/library/migrations/011_audio_source_and_tombstones.sql` and its line in `db.rs` (re-check the
  latest number on `main` first); test: a database at 010 migrates, old rows get `audio_pref = 'auto'` and NULLs
- [x] T002 [P] [A] [US1] `crates/library/src/twins.rs`: `clean_title`, `version_marks`, `same_artist`, `same_song`,
  tolerances; point the `TWIN_OF_T` doc here; tests per plan (marks, live/remix, VEVO/Topic, other artist,
  tolerance boundaries, Cyrillic, empty artist)
- [x] T003 [P] [A] [US1] `crates/yt/src/radio.rs`: `seed_versions` (pure) + `Yt::seed_versions`; trimmed fixtures
  `next_clip_paired.json`, `next_clip_unpaired.json`, `next_seed_is_audio.json`; tests: paired, unpaired, seed is
  audio, seed as counterpart, seed missing

## Phase 2: US1 core (lane A)

- [x] T004 [A] [US1] `crates/library/src/audio_source.rs`: `Kind`, `set_kind`, `candidates`, `needs_check`,
  `set_found`, `set_not_found`, `set_is_audio`, `set_pref`, `current_source`, `sources`, `versions`,
  `set_file_source`; tests: every candidate condition on/off, 29 vs 31 days, tombstoned, `local…`, queued first
- [x] T005 [A] [US1] `crates/library/src/repo.rs`: `put_media_file`/`register_cached` reset `source_id`;
  `tracks_by_ids` length of the current source; `track_loudness` prefers the source's YouTube loudness; tests:
  `upsert_track` keeps `video_kind` and `audio_*`, length and loudness follow the source and the preference
- [x] T006 [A] [US1, US2] `crates/library/src/jobs.rs`: tombstone check in `enqueue` (`manual` clears it),
  `enqueue_replace`; `crates/library/src/cache_lru.rs`: `promote_for` + `Promote`, old `promote` unchanged in meaning;
  tests per plan
- [x] T007 [A] [US1] `audio_source::apply_source_change` → `Followup`; tests: no file, wrong cache file (forgotten,
  path returned), wrong library file (replacement queued, file kept), right file (nothing)

## Phase 3: US2 core (lane A)

- [x] T008 [A] [US2] `crates/library/src/removal.rs`: `can_remove`, `remove`, `restore`, `purge_trash`, `clear`,
  `is_removed`, `UNDO_WINDOW_MS`; tests in a temp dir: downloaded, broken, local refused, file outside the root never
  moved, restore in window, restore after purge, restore after re-download, purge keeps tombstone, failed
  transaction moves the file back, running job id returned, queued/paused/failed jobs dropped
- [x] T009 [A] Lane A gates: `cargo test -p mixtape-library -p mixtape-yt`, clippy on both, commit

## Phase 4: US3 (lane B, parallel with A)

- [x] T010 [P] [B] [US3] `crates/player/src/mix.rs`: `source` field (`serde(default)`), `start_from`, `source()`;
  tests: source kept through `accept_more`, `select_chip`/`accept_chip`, serde round trip, old snapshot without the
  field → `None`, `start` → `None`
- [x] T011 [B] [US3] `crates/player`: `Player::start_mix_from`, `start_mix` delegates; `QueueView.mix_source`
  (`ts(optional)`, bindings regenerated); test: queue view carries the source while the mix runs and drops it when
  an album replaces the queue
- [x] T012 [B] [US3] `crates/session/src/commands/home.rs`: `mix_start_playlist` passes `Some(playlist_id)`
- [x] T013 [B] [US3] UI: player store `mixSource` from the queue view; `Home.svelte` marks the matching mix card;
  `lib/ipc/mock.ts` gives the dev mock a running mix; vitest: only the matching card is `current`, none without a
  mix, track cards unchanged
- [x] T014 [B] Lane B gates: `cargo test -p mixtape-player`, clippy, `pnpm -C ui check`, `pnpm -C ui test`, commit

## Phase 5: US1 wiring (lane C, after A is merged)

- [x] T015 [C] [US1] `crates/sync/src/audio_source.rs`: `AudioMap`, `MappedResolver`; tests with a fake `Resolve`:
  `resolve_one`, `resolve_batch` (mixed mapped and plain ids), `cached`, `invalidate`, results keyed by original ids
- [x] T016 [C] [US1] same file: `decide` (pure), `Lookup` trait, `check` and `Checker` (own `Pacer`, cap 100, one
  sweep at a time, 429 stops the run); tests with a fake `Lookup` on a test database: paired, search hit, live/remix
  lookalike miss, other artist miss, seed is audio, network error and 429 write nothing (and back the pacer off),
  found audio row stored as `remote`, sweep stops at 100; `decide` covers at least the 8 SC-001 cases
- [x] T017 [C] [US1] `crates/sync/src/sources.rs`: `set_kind` on save; test: a sync save re-run after
  `set_pref(clip)` and after `set_found` keeps both, and a `Unknown` kind does not erase a known one
- [x] T018 [C] [US1, US2] `crates/sync/src/downloader.rs`: inline `check_now` for unchecked candidates, file name
  `library/{id}~{source}.{ext}` + `set_file_source`, replacement keeps the old file until commit, `promote_for(..,
  Download)`, `cancel_track`; tests with a fake `Resolve` and fake `Lookup`: order check → resolve, names, old file deleted only after
  commit, cancelled job leaves no `.part`, tombstoned cached track not promoted
- [x] T019 [C] [US1, US2] `crates/session`: construct `AudioMap`/`MappedResolver`/`Checker` (`state.rs`,
  `background.rs`: purge trash at start, sweep 60 s after start and after each sync), `streaming.rs` loudness through
  the map, commands `track_set_audio_version`, `audio_versions`, `library_remove`, `library_restore` (+ `lib.rs`,
  `build.rs`), `track_download`/`catalog_download`/`track_set_liked`/`autosave` per plan Rules; tests for the pure
  parts (which promote reason and tombstone rule each path uses) where they can run without Tauri
- [x] T020 [C] [US1, US2] UI: `lib/stores/audioVersions.svelte.ts`; `trackMenu.ts` remove (`canRemove`), undo toast,
  version items; i18n en/uk/ru keys from plan (en is the reference shape); dev mock answers the new commands; vitest:
  menu for owned, broken, local, remote, audio and clip versions; undo calls `library_restore`; expired undo shows
  `restoreExpired`
- [x] T021 [C] Lane C gates: `cargo test -p mixtape-sync -p mixtape-session`, clippy, `pnpm -C ui check`, `pnpm -C ui test`, commit

## Phase 6: Merge and checks (orchestrator)

- [X] T022 (2026-12-25: as a guest, the cookies in `.secrets` have expired: 8 clips, 3 paired, 5 left alone because the lengths differ, all right; the installed app has 35 pairs, none more than 15 s apart) Live probe without sound or windows: `cargo run -p mixtape-sync --example audio_e2e -- .secrets/cookies.txt
  <clipId>…` (new example in lane C, ignored by default tests) prints the decision for 8+ real clips from the owner's
  likes; compare with SC-001's expected list, fix rules in `twins.rs` if needed
- [x] T023 STATUS.md: close «Клип → аудио-версия», «Удалить из библиотеки», «подсветка играющего микса»; note the
  phone follow-up (wire `Checker` and removal in `mixtape-android` after a `mixtape-sync` tag)
- [x] T024 Workspace gates after the merge: `cargo clippy --workspace --all-targets -- -D warnings`,
  `cargo test --workspace`, `pnpm -C ui check`, `pnpm -C ui test`; mutation check on `twins.rs`, `removal.rs`,
  `audio_source.rs` (library and sync) and `mix.rs`; SC-004 by review: no check, sweep or trash purge
  of more than the trash folder on the start or play path (the cold-start and first-sound measurement opens the
  window and plays sound, so it is part of the owner check T026); `clean-cache` dry run
- [x] T025 Release per `mixtape-release` (minor bump: new behaviour), `-NoIsland` unless the island needs the new
  `start_mix_from`
- [X] T026 (closed by the owner 2026-12-25) Live, owner (SC-006): liked clips play the album sound; «Use the music video» and back; remove a liked
  track (also the one playing: no gap), wait for or run the sync, it stays removed and streams; «Undo»; the playing Home mix card is marked and stays
  marked after a chip and a restart; cold start and first stream sound within budget (quickstart «Результаты»)

## Dependencies

T001 → T004–T008. T002, T003 in parallel with T001. T009 closes lane A. Lane B (T010–T014) is independent.
T015–T021 need lane A merged (T009). T022–T026 after both lanes are merged, in order.
