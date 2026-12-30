# Tasks: Mix from selected tracks

**Input**: [spec.md](spec.md), [plan.md](plan.md)

**Tests**: required. Every new behaviour gets tests, edge cases included (owner's rule): 1 seed, duplicate seeds,
a seed with no radio / unplayable, all radios overlapping, offline, selection across virtualized / paged lists,
leaving selection on Escape / ✕ / navigation. No network in tests (recorded fixtures, fake `RadioSource`), nothing
that opens windows or plays sound (CLAUDE.md). The live probe and the app checks are owner checks.

**Agents**: each agent runs `cargo check -p` / `cargo test -p` only for its own crates (CLAUDE.md). The full
workspace build, clippy, tests and the mutation check run once after the merge. No agent builds while another
builds heavily. The orchestrator owns branches and commits; agents work in worktrees (skill `parallel-agents`).

**013 overlap** (plan D11): 013 (album-end autoplay) also edits `crates/player/src/{mix,player}.rs` and
`crates/session/src/commands/mix.rs`. If 013 is in flight, run its core part and this core part in one agent or
one after the other, never in parallel worktrees on the same files.

## Format: `[ID] [P?] [Story] Description`

## Phase 1: Setup

- [X] T001 Branch `011-multi-seed-mix` from `main` (orchestrator); agents work in worktrees off it (skill `parallel-agents`)

---

## Phase 2: Core — shared crates (blocks everything)

Crates `mixtape-player`, `mixtape-sync`, `mixtape-yt` only.

- [X] T002 [US1] `crates/player/src/mix.rs`: `Feed`, `MixPage.more_feeds` (`Default`), `MixSession.more_feeds` (`#[serde(default, skip_serializing_if = "Vec::is_empty")]`, feed 0 stays in `seed`/`playlist_id`/`continuation`), `seeds()`, `is_blend()`, `retain_feeds(keep)`; `start_from` takes the page's `more_feeds`; chips kept only when `more_feeds` is empty; `select_chip` → `None` on a blend
- [X] T003 [US1] `crates/player/src/mix.rs`: `MoreRequest { generation, cursors: Vec<Cursor> }`, `Cursor`, `MorePage`, `CursorUpdate`; `begin_more` returns every continuing feed; `accept_more(generation, MorePage)` updates the named cursors, filters `seen`, drops stale generations; `can_continue` = any feed; `more_failed` unchanged; `accept_chip` keeps taking a `MixPage` (one feed); re-export in `lib.rs`
- [X] T004 [US1] Tests in `crates/player/src/mix.rs`: blend serde round trip; a saved one-radio session JSON from before (fixture string) loads with no `more_feeds`; a blend JSON parses into a copy of the old struct (older phone/peer reads feed 0); `begin_more` lists only continuing feeds, `None` while loading or when all ended; `accept_more` with updates for 2 of 3 feeds, a stale generation, ids already `seen`, a feed whose page ends (`continuation: None`); `can_continue` with feed 0 ended and feed 2 alive; `select_chip` on a blend → `None`; `retain_feeds` (drop feed 1, drop feed 0 → feed 1 promoted with its cursor, drop all → `None`); one-feed behaviour of every existing test unchanged
- [X] T005 [US1] `crates/player/src/player.rs`: `play_seeds(seeds)` (queue = seeds, `QueueContext::Mix(seeds[0])`, `mix = None`, play from 0); `start_blend(seeds, page)` (queue = seeds + upcoming `Origin::User` items + page tracks; keeps the current track and its index if it is one of the seeds and playing, else starts at 0; one seed → today's `start_mix_from` behaviour); `mix_accept_more(generation, MorePage)`; `start_mix`/`start_mix_from` kept as one-seed wrappers; if 013's `autoplay` exists, `play_seeds`/`start_blend` call `autoplay.reset()`
- [X] T006 [US1] `crates/player/src/state.rs`: `QueueView.mix_seed_count: Option<u32>` (`#[ts(optional)]`, `#[serde(default)]`), filled from `MixSession::seeds().len()` where `chips` is filled; fix `QueueView` literals in tests
- [X] T007 [US1] Tests in `crates/player/src/player.rs` with the existing test player (test sink, no sound): `start_blend` while seed 2 plays keeps it at index 1 without restart; while paused / nothing plays starts seed 1; one seed equals `start_mix` queue and chips; `play_seeds` then `start_blend` keeps queue order seeds → blend; a track added with «play next» between the two stays right after the current one; `play_seeds` with one seed; `mix_accept_more` appends and skips `seen`; `QueueView.mix_seed_count` 1 / 3 / none
- [X] T008 [P] [US1] `crates/sync/src/radio_mix.rs` (new, `pub mod` in `lib.rs`): `MAX_SEEDS = 5`, `IN_FLIGHT = 2`, `trait RadioSource` with `Send` futures (plan D12) + `impl RadioSource for InnerTube` (pass-through to `radio` / `radio_more`), pure `spread`, `interleave`, `Avoid { ids, keys }` with `add` and `admit(&YtTrack, source_of)` (id, `source_of(id)`, `twins::same_song` at `PAIR_TOLERANCE_MS` with `SongKey` from title, first artist, duration; checked both ways since `same_song` is written clip → candidate)
- [X] T009 [US1] Tests for T008: `spread` (0, 1, n < k, n = k, 7 → 5 with the documented rounding, 12 → 5, first and last always in, order kept, k = 1); `interleave` (3 equal feeds, uneven lengths, one empty feed, single feed = identity, no feeds); `Avoid::admit` (same id, clip id mapped to the audio id by `source_of`, «Song (Official Video)» 3:40 vs «Song» 3:31 → twin, «Song (Live)» kept, same title other artist kept, lengths 31 s apart kept, duration 0 never a twin, «Artist - Topic» / «ArtistVEVO» same artist)
- [X] T010 [US1] In `radio_mix.rs`: move `page_of(http, db, covers, RadioPage) -> Result<MixPage>` here from `crates/session/src/commands/mix.rs` (same body: `sources::store_tracks`, chips mapped); `prepare_seeds(db, ids, source_of) -> Seeds { picked, queue_seeds, selected, local, duplicates }` (library metadata via `repo::track`; dedupe by id, source and twin keeping the first in list order; non-YouTube ids stay in `queue_seeds` but not in `picked`; `spread` to `MAX_SEEDS`; tracks missing from the library keep their id and dedupe by id only)
- [X] T011 [US1] Tests for T010 on an in-memory DB: 1 seed; the same id twice → 1; a clip and its mapped audio version → 1 (first kept); a clip and an unmapped audio upload with the same title/artist/length → 1; 7 distinct → 5 spread; 7 with 3 duplicates → 4, no spread; only local ids → `picked` empty, `queue_seeds` all; mixed local + YouTube; an id not in the library; empty input → empty `Seeds`
- [X] T012 [US1] In `radio_mix.rs`: `start(src, http, db, covers, seeds, source_of) -> Result<Blend, BlendError>`: `seeds` empty → error, more than `MAX_SEEDS` → `spread`; radios fetched ≤ `IN_FLIGHT` at once in seed order, per-seed errors collected in `failed`; `Avoid` pre-filled with the seeds; blend = `interleave` → `admit`; tracks stored through `page_of`'s `store_tracks`; `MixPage` with feed 0 in the old fields, feeds 1.. in `more_feeds`, chips only for one seed; all failed → `BlendError { kind: Auth if any Auth, Offline if all Network, else NoRadio }`; a page with no tracks after dedupe but a continuation still counts as a feed; no account check (plan D2)
- [X] T012a [US1] In `radio_mix.rs`: `MixStartReport`, `Outcome`, `SeedsOnlyReason` (serde camelCase, ts-rs export) and pure `report(...)` (plan Interfaces); tests: blend with 1 failed, all failed per kind, skipped offline / no account / local only, spread 7 → 5 (`seeds` 5, `selected` 7)
- [X] T013 [US1] In `radio_mix.rs`: `more(src, http, db, covers, req, queued, source_of) -> Result<MorePage, YtError>`: all cursors ≤ `IN_FLIGHT`, `Avoid` from the queued items' library metadata, blend as in `start`, an update per answered feed (a failed feed gets no update so it is retried), all failed → the first error
- [X] T014 [US1] Tests for T012–T013 with a fake `RadioSource` over recorded fixtures (reuse `crates/yt/tests/fixtures/` radio pages; add 2–3 trimmed `next` fixtures for other seeds if needed) and a temp DB/cover store: 1 seed → same tracks, chips and continuation as today's `mix_start` path minus the seed row; a clip seed whose radio starts with its audio twin → twin dropped; 3 seeds → round-robin order and seed rows absent; one seed `Unavailable` → in `failed`, the rest blended; one seed with no panel → same; all `Network` → `Offline`; one `Auth` → `Auth`; three identical radios → each track once; heavy overlap (2 of 3 identical) → no repeats; chips empty for 2+; feeds in seed order; the fake counts concurrent calls ≤ 2; 7 seeds → 5 fetched; `more` with 3 cursors, one failing (keeps cursor), all failing (error), a queued track and its twin filtered, an empty last page ends its feed
- [X] T015 [US1] `crates/sync/src/peer/carry.rs`: `validate` checks every `more_feeds` seed `is_safe()` and `more_feeds.len() < MAX_SEEDS`; `to_snapshot` uses `MixSession::retain_feeds(keep)` instead of `filter(|m| keep(&m.seed))`
- [X] T016 [US1] Tests in `crates/sync/src/peer/carry.rs` / `wire.rs`: unsafe second feed seed → `Refuse::Invalid`; 5 extra feeds → `Invalid`; `keep` rejecting feed 1 / feed 0 / all; existing one-feed tests green; wire round trip of a blended `PlayState`
- [X] T017 [P] `crates/sync/examples/blend_probe.rs`: live check (cookies path + 1..5 video ids → prints seeds, per-feed counts, first 30 blended titles with their feed, one continuation round); no audio; not run by agents — written and compiled, never run
- [X] T018 `cargo test -p mixtape-player -p mixtape-sync -p mixtape-yt` and `cargo clippy -p mixtape-player -p mixtape-sync -p mixtape-yt --all-targets -- -D warnings` green

**Checkpoint**: merge core to the feature branch; then T019.

- [X] T019 Core tag for the phone (skill `core-release` in `../mixtape-android`): merge core to `main`, tag the next core tag (check `git tag --sort=-v:refname`; planned `v0.10.0`, shared with 013 if it is ready), push; write the tag into `../mixtape-android/specs/023-multi-seed-mix/tasks.md` T001

---

## Phase 3: PC backend — `crates/session` (US1, US3)

- [X] T020 [US1] `crates/session/src/commands/mix.rs`: `mix_start_seeds(track_ids) -> CmdResult<MixStartReport>` per plan Rules (`prepare_seeds` with `st.audio` as `source_of`, `play_seeds` at once, then no request when offline / no account / no YouTube seed, else `radio_mix::start`, `PLAY_REQUESTS` check, `start_blend`); returns `radio_mix::report(..)`; failures map through `yt_error` (`Auth` → `account::auth_failed`)
- [X] T021 [US1] Same file: `mix_start(track_id)` keeps today's flow on the new code (`need_account`, `radio_mix::start(&[id])`, `NotFound` when the blend is empty, `PLAY_REQUESTS`, `start_blend`); `top_up` → `radio_mix::more` with `player.queued_ids()`, the `mix:offline` emit unchanged; delete the local `page_of`; `mix_select_chip` and `crates/session/src/commands/home.rs` (`mix_start_playlist`) call `radio_mix::page_of`; register `mix_start_seeds` in `commands/mod.rs` and `generate_handler!`
- [X] T022 [US1] Tests in `crates/session/src/commands/mix.rs` via a seam over `RadioSource` (no network, no audio device): report for blend / partial failure / all failed / offline (no request sent) / no account (no request sent, seeds queued) / only local / spread 7 → 5 / duplicates only → 1 seed; superseded request leaves the newer queue; one-seed `mix_start` produces the same queue as before and leaves the queue alone on error
- [X] T023 Regenerate ts-rs bindings (`MixStartReport`, `QueueView`) into `ui/src/lib/ipc/bindings/` the way the repo does it
- [X] T024 `cargo test -p mixtape-session` and `cargo clippy -p mixtape-session -- -D warnings` green; `cargo check -p mixtape`

---

## Phase 4: PC UI — `ui/` (US1, US2, US3)

- [X] T025 [P] [US2] Pure `ui/src/lib/stores/selection.ts`: `Selection` (`indices`, `ranges`, `anchor`), `toggle`, `extend(to)`, `all(count)`, `clear`, `has(i)`, `count()`, `ordered(count)` (list order, ranges merged), `resolveIds(rows, sel, limit = 5000)` (loads missing pages through `rows.range` when present, keeps duplicates, errors past the limit)
- [X] T026 [P] [US2] `ui/src/lib/stores/paged.svelte.ts`: `Paged.range(from, to): Promise<T[]>` (fetches only missing pages, in order, shares in-flight loads, respects the `reset` generation); `Fixed.range` synchronous; `RowSource` gains optional `range`
- [X] T027 [US2] Vitest `ui/src/lib/stores/selection.test.ts` + `paged.test.ts`: toggle on/off; Shift range down and up; Shift with no anchor; range into never-loaded pages (count right before load, ids right after); Ctrl+A on 0 / 1 / 20 000 rows; duplicates by index both kept; `ordered` merges overlapping ranges; resolve past 5 000 → error; `Paged.range` over loaded + missing pages fetches only the missing ones and keeps order; a failing page rejects and keeps the selection; `reset` during a range → stale result dropped — model and store tests are in `selection.test.ts`, `paged.test.ts`, `selectionStore.test.ts`; the T034 component cases are not here
- [X] T028 [US2] `ui/src/lib/stores/selection.svelte.ts`: one active selection at a time (`{ owner, rows, sel }`); a selection in another list replaces it; cleared on `router` change, on the owning list's `rows` identity change / `Paged.reset`, and after any selection action; `escapeLayer` registered while non-empty
- [X] T029 [US2] `ui/src/lib/ui/TrackList.svelte` + `TrackRow.svelte`: `selected` prop, `aria-selected`, highlight; click with Ctrl → toggle, Shift → extend, plain → play and clear; a modified `mousedown` prevents text selection; a modified click on the playing row selects (does not pause); Ctrl+A when the list has focus or the pointer is over it (not in inputs); right-click on a selected row with ≥ 2 selected → `selectionMenu`; existing row behaviour and `MiniPlayer.test.ts` stay green — right-click on a selected row with ≥ 2 selected opens `selectionMenu()` (live selection, resolved when an item is chosen); the click rule is the pure `rowClick` in `selection.ts`
- [X] T030 [US1] [US3] `ui/src/lib/ui/trackMenu.ts`: `selectionMenu(ids)` (mix, play, play next, add to queue, add to playlist via `playlistPicker.open(ids)`); `ui/src/lib/stores/player.svelte.ts`: `mixSeeds(ids)` calling `mix_start_seeds` and toasting from `MixStartReport` (spread «по 5 из N», failed count, seeds only, offline, only local, auth reason); play / queue use `play` with `PlaySource::Tracks` and `queue_add` — actions in `stores/selectionActions.svelte.ts` (one `run(action, ids?)` for the bar and the menu: ids in list order, duplicates kept, busy lock, `RangeStale` silent, `RowMissing` / `SelectionTooLarge` toasts, selection kept on error), `selectionMenu(ids?)` in `trackMenu.ts`, `player.mixSeeds` + pure `mixNotice` in `stores/mixSeeds.ts`
- [X] T031 [US1] [US3] New `ui/src/lib/ui/SelectionBar.svelte` in `ui/src/App.svelte` above the mini player: «Выбрано: N», «Микс из выбранных» (disabled with the account reason when not signed in), «Играть», «Играть далее», «В очередь», «В плейлист», ✕; spinner while ids resolve; an error keeps the selection; enter/leave transition — `SelectionBar.svelte` in the layout column above `MiniPlayer` (not floating, so toasts get `--bar-h` to stay above it); the playlist action keeps the selection until the picker is used
- [X] T032 [US1] `ui/src/lib/ui/QueuePanel.svelte`: header «Микс из N треков» when `mixSeedCount ≥ 2` (chips row already hides when empty) — title from the pure `queueTitle` in `mixSeeds.ts`
- [X] T033 [US2] `ui/src/lib/stores/hotkeys.ts` + `ui/src/lib/ui/Shortcuts.svelte`: Ctrl/Shift-click, Ctrl+A in a list, Esc clears the selection; Ctrl+A is not taken from inputs or the mini layout — the help lists a «Выбор треков» group (Ctrl/Shift + click, Ctrl+A, Esc) from `hotkeys.shortcuts()`, tested in `shortcutsHelp.test.ts`
- [X] T034 [US2] Vitest for components: `TrackRow` click with/without Ctrl/Shift (plays vs selects, the playing row with Ctrl selects); `SelectionBar` hidden at 0, count shown, mix disabled without account; Esc with an open context menu closes the menu first, the second Esc clears; route change clears; a list reload (`Paged.reset`) clears; `selectionMenu` items call the right IPC with ids in list order (mock IPC), duplicates kept for queue, one seed for the mix — no DOM in this repo's tests: `TrackRow` click rules are the pure `rowClick` (`rowClick.test.ts`); `SelectionBar` is rendered on the server (`SelectionBar.test.ts`: hidden at 0, count, mix disabled without an account); Esc-with-a-menu / route change / reset were already in `selectionStore.test.ts`; `selectionMenu` + actions in `trackMenu.test.ts` and `selectionActions.test.ts`; `mixSeeds.test.ts` covers every `MixStartReport` outcome. Not tested (needs a DOM): the right-click choice inside `TrackRow`
- [X] T035 [US1] Strings ru/uk/en in `ui/src/lib/i18n/{ru,uk,en}/selection.ts` (+ spread in each `index.ts`) with skill `i18n-keys`: bar, actions, toasts (spread, failed, seeds only, offline, only local, too many), queue header with plurals (`plural.ts`) — `selection` namespace in `i18n/{en,ru,uk}/selection.ts`
- [X] T036 Mock in `ui/src/lib/ipc/mock.ts` for `mix_start_seeds`; `pnpm -C ui check` and `pnpm -C ui test` green — `mix_start_seeds` in the dev mock (`?mix=offline|noRadio|local|failed` picks an outcome); `pnpm -C ui check` 0 errors, `pnpm -C ui test` green

---

## Phase 5: Phone

Tracked in `../mixtape-android/specs/023-multi-seed-mix/tasks.md`; starts after T019.

---

## Phase 6: Polish, owner checks, release

- [X] T037 Merge the PC agents' branches; full `cargo build`, `cargo clippy --workspace -- -D warnings`, `cargo test --workspace`, `pnpm -C ui check`, `pnpm -C ui test` (one run, after the merge)
- [X] T038 Droplet Island embeds `mixtape-session`: `cargo check` there against this branch (path dep as the island does it) so the `MoreRequest` change does not break it; release `-NoIsland` unless the island moves too
- [X] T039 (`MixSession` 2026-12-26 and `carry::validate` 2026-12-30: done; `radio_mix::*` skipped on 2026-12-30, the owner agreed to cut the list) Mutation check (skill `mutation-check`) of `radio_mix::{spread, interleave, Avoid::admit, prepare_seeds, start, more}`, `MixSession::{begin_more, accept_more, retain_feeds}` and `carry::validate`, once after the merge
- [X] T040 (2026-12-25, expired session: 1 seed 49 tracks, 3 seeds 147, 5 seeds blended in 11.4 s, an unavailable id is reported and the other two give 98) Live probe `blend_probe` with the owner's cookies (no audio): 1, 3 and 5 seeds, one unavailable id; record counts in this file
- [X] T041 (closed by the owner 2026-12-25) Owner checks (only with consent, sound is his): select 3 in the library → mix; Shift range in a long list → «В очередь»; album page selection → «Играть далее»; search results → mix; Esc / ✕ / navigation clear; offline start; restart mid-blend continues; carry a blend to the phone and back
- [X] T042 Run skill `clean-cache` (dry run first); release PC minor per `mixtape-release` (`scripts/release.ps1`); the orchestrator updates `specs/001-mixtape-mvp/STATUS.md`

---

## Dependencies

- T002–T018 block everything; inside: T002–T007 (player) before T012–T016; T008–T011 can start beside T002 (pure parts).
- T019 (tag) blocks the phone.
- Phase 3 and Phase 4 run in parallel after the core merge; Phase 4 writes against the plan's `MixStartReport` and regenerates bindings after T023.
- T037–T039 after Phases 3–4; T041 after T037; T042 last.

## Parallel plan

- Agent **A — core** (`sonnet-5.5-high`): T002–T018 (crates `player`, `sync`, `yt`). Then the orchestrator merges and does T019.
- Agent **B — PC backend** (`sonnet-5.5-medium`): T020–T024 (`crates/session`).
- Agent **C — PC UI** (`sonnet-5.5-high`, the selection model is the larger part): T025–T036 (`ui/` only).
- Agent **D — phone** (`sonnet-5.5-high`): `../mixtape-android` 023, after T019.
- B, C and D run at the same time on disjoint trees.

## Implementation strategy

MVP = core + `mix_start_seeds` + selection in `TrackList` + the bar with «Микс из выбранных» (US1 + US2). Play /
queue / playlist actions (US3) are the last slice (part of T030–T031) and ship in the same release unless they
slip.
