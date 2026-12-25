# Tasks: Tracks YouTube will not play, and audio from the PC

**Input**: [spec.md](spec.md), [plan.md](plan.md)

**Tests**: required for every behaviour, edge cases included (owner's rule). Headless only: temp dbs, fixtures,
`tokio::io::duplex`, fake providers and resolvers; nothing opens a window, plays sound or calls YouTube (except the
one-off probe in T003, which only prints).

**Agents** (each checks and tests only its own crates: `cargo check -p`, `cargo test -p`, `cargo clippy -p
<crate> --all-targets -- -D warnings`; no workspace build; worktrees off the feature branch):

| Agent | Type | Crates / files | Tasks | Wave |
| --- | --- | --- | --- | --- |
| **F** (foundation) | `sonnet-5.5-high` | `crates/core`, `crates/library`, `crates/yt`; the `unplayable: None` sweep in every crate | T002–T014 | 1 |
| **U** (PC UI) | `sonnet-5.5-medium` | `ui/` only (hand-written bindings) | T030–T038 | 1 (parallel with F) |
| **L** (player) | `sonnet-5.5-high` | `crates/player`; `crates/session/src/streaming.rs`, `events.rs` | T015–T022 | 2 |
| **P** (peer fetch) | `sonnet-5.5-high` | `crates/sync` (`peer/*`, `downloader.rs`); `crates/session/src/commands/peer.rs` | T023–T029 | 2 (parallel with L) |

L and P start from F's merged branch; they share no file (`session`: L owns `streaming.rs`/`events.rs`, P owns
`commands/peer.rs`; the downloader `Hooks::unplayable` emit in `events.rs` is L's, P only adds the trait method).

## Phase 1: Setup (orchestrator)

- [X] T001 Branch `017-unplayable-tracks` from `main`; worktree for F and U. Check 014's state: if `014-live-streams`
  is merged, the migration is `015_track_unplayable.sql`; if not, F writes `015_…` anyway and the second branch to
  merge renumbers (plan «Migration number»)

## Phase 2: Agent F — types, classification, marks (foundation, blocks L and P)

- [X] T002 `crates/core/src/model.rs`: `UnplayableKind` (`as_str`/`parse`/`label` with `tr`), `Unplayable`,
  `Track.unplayable` (plan). Tests: JSON round-trip, `Track` without the field deserialises, `skip_serializing_if`,
  `as_str`/`parse` for all 7 kinds and `parse("x") == None`, labels non-empty and distinct per language
- [X] T003 `crates/yt/examples/playability_probe.rs` + fixtures `crates/yt/tests/fixtures/playability_*.json`:
  `baAsUR851Eg` ru/en (status `ERROR`, the Believe text), a missing id ru/en, and private / region / age examples in
  ru/uk/en if the implementer finds public ids (record which in the fixture file name); noise keys stripped as in 016
- [X] T004 `crates/yt/src/playability.rs` (new, pure): `Verdict`, `classify_status`, the word table (plan). Tests: every
  table row in en/ru/uk, the fixtures' texts, case-insensitivity, `UNPLAYABLE` with an unknown reason → `Transient`,
  `LOGIN_REQUIRED` bot check in ru/uk/en → `BotCheck`, `LIVE_STREAM_OFFLINE`/`CONTENT_CHECK_REQUIRED`/`""` →
  `Transient`, «age» only as a word («page» does not match)
- [X] T005 `crates/yt/src/lib.rs`: `YtError::Unplayable`, `unplayable()`, `From<YtError> for AppError`; `resolver.rs`
  `clone_err`. Audit every `YtError::Unavailable` match in the workspace (list in the commit message); resolver
  consumers treat `Unplayable` as final. Tests: Display = label in each language, `unplayable()` some/none
- [X] T006 `crates/yt/src/direct.rs`: `parse_player_with` via `classify_status`, reason ≤ 300 chars, `telling` = 4 for
  `Unplayable`, the client loop stops at the first `ERROR`. Tests: fixtures → `Unplayable(Copyright)` with the ru/en
  text; missing id → `Removed`; a fake 3-client run `[UNPLAYABLE «not on this app», ERROR, OK]` → stops at 2 with
  `Unplayable`; `[UNPLAYABLE odd, OK]` → stream; bot check → `RateLimited`
- [X] T007 `crates/yt/src/resolver.rs` `classify` (plan) and `retry_anonymously` false for `Unplayable`. Tests: the real
  line «Video unavailable. It was removed following a copyright removal request by Believe Distribution Service» →
  `Copyright` with that text; «Sign in to confirm your age» → `Age` (not `Auth`); «…is not available on this app» →
  transient; «Requested format is not available» → transient; private/members/premium/geo/terminated; every existing
  `classify` test still passes (texts where kept); a fake runner shows no anonymous retry after `Unplayable` and still
  one after `Tool`
- [X] T008 `crates/yt/src/chain.rs` `pick_error` (plan D3). Tests: table of (direct, yt-dlp) pairs incl. `Unplayable`
  vs `Tool`/`Parse`/no-data (direct wins), vs `RateLimited`/`Network`/`Auth` (yt-dlp wins), yt-dlp `Unplayable` kept
- [X] T009 `crates/library/migrations/015_track_unplayable.sql`, `db.rs` (`M::up`, `SCHEMA_FLOORS`). Tests: migration
  from the previous version keeps rows; table exists; cascade on track delete
- [X] T010 `crates/library/src/unplayable.rs` (new): `UNPLAYABLE_TTL_MS`, `mark`, `clear`, `get`, `fresh_among`
  (plan). Tests: mark without a track row / with a media file → false, nothing written; upsert refreshes time and
  reason; `get` at TTL−1 ms some, TTL+1 ms none; stale rows deleted by the next `mark`; unknown kind string → none;
  `fresh_among` with 1 200 ids across chunks; `clear` twice
- [X] T011 `crates/library/src/repo.rs`: `tracks_by_ids` fills `unplayable` (fresh, state `remote`/`broken`);
  `put_media_file` clears the mark. Tests: remote marked → some; downloaded/cached marked → none; broken → some;
  expired → none; `put_media_file` clears; order and other fields unchanged
- [X] T012 Every `Track { .. }` literal in the workspace gets `unplayable: None` (core, library, player, sync, session,
  examples, tests); `cargo check -p` per touched crate, then once `cargo check --workspace --all-targets` (F is alone
  in wave 1 on Rust, so this one workspace check is allowed)
- [X] T013 Regenerate ts-rs bindings (`Unplayable.ts`, `UnplayableKind.ts`, `Track.ts`) and compare with U's
  hand-written ones (must be byte-identical; fix whichever is wrong)
- [X] T014 F's gates: `cargo test -p mixtape-core -p mixtape-library -p mixtape-yt`, clippy for the three

## Phase 3: Agent L — skip and toast (US1, US2)

- [X] T015 [US1] `crates/player/src/prefetch.rs`: `OpenError`, `From<String>`/`From<&str>`, new `Opened`; `window`
  helpers leave marked tracks out (`upcoming_remote` takes a `skip: impl Fn(&TrackId) -> bool`). Tests: marked ids
  excluded, order kept, has-audio still excluded
- [X] T016 [US1] `crates/player/src/player.rs`: `PlayerEvent::{Unplayable, Skipped}`, `Inner.skip_run`, open failure
  with `unplayable` → mark + run + advance (no `Error`, no `skips` count). Tests (fake provider, temp db): spec US1
  scenario 1 (one `Skipped`, no `Error`, mark stored); transient failure → today's `Error` path and stop after 3
- [X] T017 [US1] Advancing selection passes over marked tracks (plan D7): `start_current` loop, `next`, `prev`,
  end of track, gapless successor (`queue_ran_out`/`refresh_next`), autoplay. Tests: scenario 2 (no provider call for
  X); scenario 3 (five in a row → `Skipped { count: 5 }`); `prev` over a marked one; the marked successor is never
  `set_next` to the engine; repeat-all with all marked → one pass, `Idle`, the «nothing playable» toast; repeat-one
  marked → tried once (explicit restore) then stop; a marked track with a media file plays
- [X] T018 [US1] Explicit picks are tried (`play_tracks` start, `start_mix*` seed, `jump`, `restore_snapshot`). Tests:
  scenario 4 both ways (plays → mark cleared + `Unplayable { None }`; refuses again → mark renewed, one toast, next
  plays)
- [X] T019 [US1] `Player::note_unplayable` (mark, event, successor re-lined) and `Started` of a streamed marked track →
  `clear` + `Unplayable { None }`. Tests: note on the lined-up successor → the engine gets the one after; note on a
  track with a file → no event; flush of the run on `Started`, on stop and on a new `play_tracks`
- [X] T020 [US1] Preview (discovery) path: an unplayable preview failure marks too, behaviour otherwise unchanged.
  Test: the existing preview tests pass; the mark is written
- [X] T021 [US2] `crates/session/src/streaming.rs`: `open` builds `OpenError` from `YtError`; prefetch's resolve errors
  with `unplayable()` call `on_unplayable` (new constructor arg, wired to `Player::note_unplayable` where the player is
  built). Tests: the existing fake resolver answering `Unplayable` → `done(Err)` carries the kind; prefetch calls the
  hook once per id
- [X] T022 [US2] `crates/session/src/events.rs`: `Skipped` → info toast; `Unplayable` and the downloader hook →
  `track:unplayable` (`UnplayableChanged { trackId, unplayable? }`, TS export). Tests: payload JSON shape; `Skipped`
  never goes through `toast_error`; L's gates: `cargo test -p mixtape-player -p mixtape-session`, clippy

## Phase 4: Agent P — file from the PC (US3)

- [X] T023 [US3] `crates/sync/src/peer/wire.rs`: `REV = 4`, `Fetch`, `FileHead`, `FileChunk`, `FileEnd`, `NoFile`
  (plan). Tests: serde round-trip of each; a rev-3 peer sees them as `Unknown`; `Session.rev()` 4 only when both say 4
- [X] T024 [US3] `crates/sync/src/peer/fetch.rs` `servable_file` (D9). Tests (temp root): `library/x.webm` ok;
  `cache/x.m4a` ok; absolute path; `library/../mixtape.db`; `other/x.webm`; a directory; missing file; state `remote`
  and `broken`; size over `MAX_FETCH_BYTES` (sparse file or a lowered limit in a test helper); symlink escaping the root
  (`#[cfg(unix)]`); non-safe track id
- [X] T025 [US3] `send_file` and `serve_rev` → `Served::Fetch`; `Fetch` below rev 4 → protocol error. Tests over
  `duplex`: head, chunks (≤ 1 MiB), end with the right SHA-256; `None` → `NoFile { NotHere }`
- [X] T026 [US3] `fetch_into_library` (client): rev check, part file, size + SHA-256, rename, `put_media_file`
  (`Library`, `downloaded`, loudness, `source_id`), mark cleared; `library_name` in `downloader.rs` made `pub(crate)`.
  Tests against `serve`: spec US3 scenarios 1–5 — identical bytes, row, loudness, mark gone; `NoFile` → nothing; corrupt
  chunk / wrong hash / short stream / dropped connection → no file, no part, no row; rev-3 server → `Outdated`;
  unpaired device refused before `Fetch` is read; empty file; 1 MiB and 1 MiB + 1 bytes; an existing cached copy is
  replaced (old path deleted as `store_download` does)
- [X] T027 [US1] `crates/sync/src/downloader.rs`: `Unplayable` resolve error → `unplayable::mark`, `Hooks::unplayable`
  (default no-op), job failed with the kind's label, no requeue. Tests: fake resolver `Unplayable` → job failed, mark
  stored, hook called once; `RateLimited` → requeued as today, no mark
- [X] T028 [US3] `crates/session/src/commands/peer.rs`: `Served::Fetch` → task under `FETCH_TIMEOUT` (5 min) with
  `Semaphore(2)`; busy → `NoFile { Busy }`; info log. Test: the busy decision as a pure fn; a served fetch over
  `duplex` in a session test if the existing harness allows, else covered by T026
- [X] T029 [US3] P's gates: `cargo test -p mixtape-sync -p mixtape-session`, clippy for both

## Phase 5: Agent U — PC interface (US2), parallel with F

- [X] T030 [P] [US2] `ui/src/lib/ipc/bindings/{Unplayable,UnplayableKind,UnplayableChanged}.ts`, `Track.ts`
  (`unplayable?: Unplayable`), exactly as ts-rs prints them (copy the style of the existing files)
- [X] T031 [P] [US2] i18n `ui/src/lib/i18n/{en,uk,ru}/ui.ts` `unplayable.*` (7 labels + «Skipped» texts are Rust-side);
  same keys in all three (skill `i18n-keys`)
- [X] T032 [US2] `ui/src/lib/stores/unplayable.svelte.ts` + subscription at app start. Tests: live `Some` beats the
  list value, `null` clears it, another id unaffected
- [X] T033 [US2] `TrackRow.svelte`: dimmed, label instead of `TrackCounts`, tooltip = reason, still clickable. Tests
  (SSR like `TrackRow.test.ts`): marked/unmarked markup, no counts when marked, tooltip text
- [X] T034 [US2] `QueuePanel.svelte` row: same as T033. Test
- [X] T035 [US2] `FullscreenPlayer.svelte`, `MiniPlayer.svelte`: label under the title while the current track is
  marked. Tests in the existing test files
- [X] T036 [US2] `DownloadButton.svelte`: disabled with the label as tooltip for a marked track. Test
- [X] T037 [US2] `ui/src/lib/ipc/mock.ts`: two marked tracks in the library (copyright, region), one in the queue;
  every other `Track` literal unchanged (field optional)
- [X] T038 U's gates: `pnpm --dir ui check`, `pnpm --dir ui test`

## Phase 6: After merge (orchestrator, once)

- [X] T039 Merge F, then U, then L and P (one by one); `cargo clippy --workspace --all-targets -- -D warnings`,
  `cargo test --workspace`, `pnpm --dir ui check`/`test`
- [X] T040 Mutation check (skill `mutation-check`) of `playability.rs`, `resolver::classify`, `unplayable.rs`, the
  player's skip selection, `servable_file`; close surviving mutants with tests
- [X] T041 (closed by the owner 2026-12-25) `show-whats-new` for the owner (greyed rows, reason, toast text); live SC-001 on the PC by the owner (no
  agent plays sound)
- [X] T042 Tag for the phone (plan «Android tag»), update `specs/001-mixtape-mvp/STATUS.md`, `clean-cache` dry run

## Dependencies

T001 → F (T002–T014) ∥ U (T030–T038) → L (T015–T022) ∥ P (T023–T029) → T039–T042 → mixtape-android 028.
Inside F: T002 → T005 → T006–T008; T002 → T009 → T010 → T011; T012 after T002; T003 before T004's fixture tests.
MVP: US1 + US2 (F, L, U); US3 (P) can ship in the same release or the next, the phone needs it for 028 US2.
