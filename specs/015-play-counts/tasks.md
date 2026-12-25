# Tasks: Play counts on songs

**Input**: [spec.md](spec.md), [plan.md](plan.md)

**Tests**: required. Every new behaviour gets tests, edge cases included (owner's rule): unknown and partial count
texts, a missing count never erases a stored one, a newer count replaces, zero plays hidden, a row without artists, a
narrow row truncating the counts first, old JSON without the new fields. No network in tests (saved fixtures, rows built
with `json!`, temp db), nothing that opens windows or plays sound (CLAUDE.md).

**Agents**: two implementers in parallel on disjoint trees (skill `parallel-agents`, worktrees off `015-play-counts`):

- **Agent R** — Rust, `crates/*` only. Runs `cargo check -p` / `cargo test -p` / `cargo clippy -p` for the crates it
  touches; no workspace build.
- **Agent U** — `ui/` only. Codes against the binding fields agreed in the plan (`Track.ytPlays?: number`,
  `Track.myPlays: number`, `PlaysChanged { trackId, myPlays }`), hand-writing those two binding files exactly as ts-rs
  prints them; agent R's regeneration (T014) must produce the same bytes.

## Format: `[ID] [P?] [Story] Description`

## Phase 1: Setup (orchestrator)

- [X] T001 Branch `015-play-counts` from `main`; agents R and U in worktrees off it. Check which of 014/015 merges first
  (plan, «Migration number»); agent R writes `013_yt_plays.sql` either way

---

## Phase 2: Agent R — `crates/yt` (US1)

- [X] T002 [US1] `crates/yt/src/plays.rs` (new, pure, `pub mod plays` in `lib.rs`): `play_count(&str) -> Option<u64>`
  per plan (number + optional multiplier + required count word; integer arithmetic; ru/uk/en words; views count)
- [X] T003 [US1] Tests in `plays.rs`: every form in plan «Tests» (`Some` list and `None` list: no word, «нет
  просмотров», «No views», empty, year, «23 трека», duration, unknown multiplier, decimal without multiplier, two
  decimal marks, overflow, NBSP and narrow NBSP groups, attached multiplier); a fixture sweep: every string matching
  `прослушиван|просмотр` in `crates/yt/tests/fixtures/*.json` parses to `Some` (fails listing the first string that
  does not)
- [X] T004 [US1] `crates/yt/src/api.rs` `YtTrack.plays: Option<u64>`; `plays: None` in every `YtTrack { .. }` literal of
  the workspace (`yt`, `sync`, `session`, tests and examples included; `cargo check --workspace --all-targets` is the
  one allowed wide check, `check` only)
- [X] T005 [US1] `crates/yt/src/parse.rs` `list_item_track`: `plays` = first run in flex columns 1.. that `play_count`
  accepts
- [X] T006 [US1] Tests in `parse.rs`: the existing album row (count in col 2) → `Some(10_000_000)`, artists empty; album
  row with the count in col 1 → same, artists empty; artist top-song row (title / linked artists / album / count
  column) → plays, artists and album all right; «Artist • 12M plays» in one column → 12 000 000 and the artist kept;
  playlist row without a count → `None`; clip row «207 млн просмотров» → `Some(207_000_000)`; existing
  `playlist_row` still passes with `plays == None`

## Phase 3: Agent R — `crates/library`, `crates/core` (US1, US2)

- [X] T007 [US1] `crates/library/migrations/013_yt_plays.sql` (two nullable columns, comment header as 012/013 style:
  why, ADD only); `db.rs`: `M::up` entry, `SCHEMA_FLOORS` entry `11`, the floors doc line («13: ADD only»)
- [X] T008 [US1] Tests in `db.rs`: a schema-12 database migrates to 13, keeps its rows, gains `yt_plays`/`yt_plays_at`
  as NULL, `user_version` 13, stored floor 11; `SCHEMA_FLOORS` length matches the slice and its last entry is 11; adapt
  `a_schema_12_database_keeps_its_version_and_gains_the_floor` (it migrated with the whole slice) the way 014's branch
  did (`MIGRATIONS_SLICE[..12]`)
- [X] T009 [US2] `crates/core/src/model.rs` `Track.yt_plays: Option<u64>`, `Track.my_plays: u32` with the plan's serde /
  ts attributes; `yt_plays: None, my_plays: 0` in every `Track { .. }` literal of the workspace
- [X] T010 [US2] Tests in `crates/core`: `Track` JSON without `ytPlays`/`myPlays` reads `None`/0; serialised `None`
  has no `ytPlays` key; `Some(1_200_000)` serialises as a JSON number
- [X] T011 [US1][US2] `crates/library/src/repo.rs`: `set_yt_plays`, `play_count`; `tracks_by_ids` selects `t.yt_plays`
  and `COALESCE(p.play_count, 0)` via `LEFT JOIN play_stats p`
- [X] T012 [US1][US2] Tests in `repo.rs`: `set_yt_plays(None)` keeps a stored 10; `Some(5)` after `Some(10)` → 5 with a
  newer `yt_plays_at`; unknown id → no row created, `Ok`; `u64::MAX` clamps to `i64::MAX`; `upsert_track` of a stored id
  leaves `yt_plays`; `tracks_by_ids`: `yt_plays` round-trips, never played → `my_plays` 0, two `record_play` → 2,
  `peer_store::merge_events` of 3 phone plays → 3 (+ local ones), order of `ids` kept, unknown ids skipped, twin `liked`
  unchanged (existing test still green); `play_count` unknown id → 0

## Phase 4: Agent R — `crates/sync`, `crates/session` (US1, US2)

- [X] T013 [US1] `crates/sync/src/sources.rs` `save`: `repo::set_yt_plays(t, &tr.id, tr.plays, now)` after
  `upsert_track`, one `now` per save; tests in `sources.rs` (temp db, temp `CoverStore`, `store_tracks_now` and `save`
  with a `Collected` holding a `YtAlbum`; no network): stored with counts; a second write without counts keeps them; a
  third with new counts replaces; album then top-songs write of the same id keeps the latest; read via `tracks_by_ids`
- [X] T014 [US2] `crates/session/src/events.rs`: `PlaysChanged { track_id, my_plays }` (`Serialize`, `TS`, export,
  camelCase); the `PlayerEvent::Played` arm emits `plays:changed` with `repo::play_count` after the autosave; test:
  `PlaysChanged` JSON is `{"trackId":"…","myPlays":3}`. Regenerate the ts-rs bindings (`cargo test -p mixtape-core -p
  mixtape-session` writes `ui/src/lib/ipc/bindings/`); commit only `Track.ts` and `PlaysChanged.ts` changes (diff
  against agent U's hand-written files at merge)
- [X] T015 [US1] D1 (plan; drop if the owner says no): `crates/session/src/state.rs` `Session.plays_read:
  Mutex<HashSet<AlbumId>>`; `crates/session/src/commands/library.rs` pure `should_read_plays(&AlbumPage, reachable,
  &mut HashSet<AlbumId>) -> bool` and the background `store_album(.., false)` + `emit_changed_local(.., Albums)` in
  `album_get` (answer first, never wait); tests of `should_read_plays`: complete album without counts → true once, then
  false; one track with a count → false; not reachable → false (and not remembered, so a later online open reads);
  non-`MPRE` id → false; incomplete album → false; empty album → false. A test that `save` on an album already in the
  library (liked track, downloaded track, `in_library`) keeps the like, the state, the library flag and `track_count`
- [X] T016 `cargo test -p mixtape-yt -p mixtape-core -p mixtape-library -p mixtape-sync -p mixtape-session`, `cargo
  clippy` for the same crates `--all-targets -- -D warnings`, `cargo check -p mixtape`

---

## Phase 5: Agent U — `ui/` (US1, US2), in parallel with Phases 2–4

- [X] T017 [P] [US1][US2] `ui/src/lib/ipc/bindings/Track.ts` (`ytPlays?: number, myPlays: number` after `liked`) and
  `ui/src/lib/ipc/bindings/PlaysChanged.ts`, in ts-rs's exact format (header comment, imports, doc comments from the
  plan's Rust docs); `myPlays: 0` in every `Track` literal under `ui/` that `svelte-check` flags (mock, tray mock,
  tests)
- [X] T018 [P] [US1][US2] `ui/src/lib/ui/playCounts.ts`: `compactCount(n, tag)`, `fullCount(n, tag)` with cached
  formatters; `playCounts.test.ts`: 0, 999, 1 000, 1 234, 45 000, 1 200 000, 1 900 000 000 in en-US / ru-RU / uk-UA
  (spaces normalised: NBSP/narrow NBSP → space) give «1.2M», «45K», «1,2 млн», «45 тыс.», «45 тис.», «1,9 млрд»,
  below 1000 the plain number; `fullCount(1234567)` → «1,234,567» / «1 234 567»
- [X] T019 [US2] `ui/src/lib/stores/playCounts.svelte.ts`: live map + `myPlays(track)` (`max` rule), subscribed once
  where the player store subscribes to events; tests: event raises the shown number; an event for another id changes
  nothing; a lower event value never lowers it; a reloaded list with a higher value wins
- [X] T020 [US1][US2] `ui/src/lib/ui/TrackCounts.svelte` (new) per plan (YouTube count with tooltip, headphones icon +
  personal count with tooltip, « · » only between shown parts and after `lead`, `tnum`); `TrackRow.svelte` line 2 uses it
  (prop `counts = true`, one truncating line); `QueuePanel.svelte` queue rows' line 2 uses it; `TrackList.svelte` passes
  `counts`; `Stats.svelte` passes `counts={false}`
- [X] T021 [US1][US2] Tests (SSR as the existing `TrackRow.test.ts`): `TrackCounts` — nothing rendered without counts;
  ytPlays only; myPlays only; both in the order YouTube · mine; `ytPlays: 0` and `myPlays: 0` hidden; `lead` false →
  no leading separator; tooltips (`title`) carry the full number and the right plural (ru 1, 2, 5, 11, 21; uk 1, 2, 5;
  en 1, 2); the live store value is shown over a lower `track.myPlays`. `TrackRow` — no counts → no separator, no icon
  in line 2; with counts they sit inside the one `truncate` element after the artists (a narrow row cuts them first);
  a track without artists → no leading separator; `counts={false}` hides both
- [X] T022 [P] [US1][US2] i18n (skill `i18n-keys`): `ui/src/lib/i18n/{en,ru,uk}/ui.ts` `trackRow.ytPlays(n, full)`,
  `trackRow.myPlays(n)` with the plan's texts; same shape in all three
- [X] T023 [US1][US2] `ui/src/lib/ipc/mock.ts`: `myPlays` (0 and 3–40) on mock tracks, `ytPlays` (312 … 1.9 billion) on
  album and artist-top tracks; the mock's end-of-track emits `plays:changed` for the finished track (so
  `show-whats-new` shows the live update)
- [X] T024 `pnpm --dir ui check`, `pnpm --dir ui test`

---

## Phase 6: After merge (orchestrator, once)

- [X] T025 Merge R then U into `015-play-counts`; regenerate bindings and confirm `git diff ui/src/lib/ipc/bindings` is
  empty (agent U's hand-written files equal ts-rs output); then workspace `cargo clippy --workspace --all-targets -- -D
  warnings`, `cargo test --workspace`, `pnpm --dir ui check`, `pnpm --dir ui test`
- [X] T026 (2026-12-25, pages read as a guest; it found that the album of a top song in column 3 was lost, fixed) [US1] SC-001/SC-002 data: with the owner's account, capture one artist page and one album page response
  (`crates/yt/examples/browse_probe.rs`, ids only, no cookies in the files) into `crates/yt/tests/fixtures/
  browse_artist.json` / `browse_album.json`; a test parses every song row's `plays` and checks a few against the page
  text. If capture is not possible now, note it in STATUS and keep the `json!` rows
- [X] T027 Mutation check (skill `mutation-check`) on `crates/yt/src/plays.rs`, the count scan in `list_item_track`,
  `repo::set_yt_plays`, `ui/src/lib/ui/playCounts.ts`; kill survivors with tests
- [X] T028 (2026-12-25: 20 000 rows 126 ms with the counts, 120 ms without, after the index of migration 017; before it about two minutes with 1 800 likes, because of the liked-twin check, not the counts) SC-004: time `repo::tracks_by_ids` over 20 000 ids on the synth library
  (`crates/library/examples/synth_library.rs`) on `main` and on the branch; the difference stays within the constitution
  budgets (library search ≤ 50 ms, screen open unchanged to the eye)
- [X] T029 (closed by the owner 2026-12-25) Owner's preview (skill `show-whats-new`, mock data) then live check (agents play no audio): 3 artist pages and
  3 albums show YouTube's numbers (SC-001); a play raises «🎧 n» in the open list; a narrow window cuts the counts
  first; the two numbers are told apart at a glance (SC-003)
- [X] T030 Migration order with 014 (plan, «Migration number»): whichever of 014/015 merges into `main` second
  renumbers its file and extends the other's db tests; then skill `clean-cache` (dry run first); release per
  `mixtape-release` (minor: new feature)
- [X] T031 Phone follow-up: note in the mixtape-android backlog the tag and the plan's «Android tag» list (deps bump,
  literals, `plays:changed`, its row layout); the phone's spec is written there, not here

## Dependencies

- T001 → Phases 2 and 5 in parallel (disjoint: `crates/` vs `ui/`).
- Agent R: T002 → T003; T002 → T004 → T005 → T006; T007 → T008; T009 → T010; T009 + T007 → T011 → T012; T004 + T011
  → T013; T009 + T011 → T014; T013 → T015; all → T016.
- Agent U: T017 → T018, T019, T022 (parallel) → T020 → T021; T017 → T023; all → T024.
- T016 + T024 → T025 → T026–T029 → T030 → T031.
