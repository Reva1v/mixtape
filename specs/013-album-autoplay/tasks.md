# Tasks: Autoplay after the queue ends

**Input**: [spec.md](spec.md), [plan.md](plan.md)

**Tests**: required. Every new behaviour gets tests, edge cases included (owner's rule): album of 1 track, last track
unplayable, repeat all/one, shuffle, a radio that returns only album tracks or their twins, radio failure and offline,
queue edited near the end, double trigger, a late page, the sleep timer. No network in tests (fake `RadioSource`, test
sink, fake streams), nothing that opens windows or plays sound (CLAUDE.md). Live listening checks are the owner's.

**Agents**: each agent runs `cargo check -p` / `cargo test -p` only for its own crates (CLAUDE.md). The full workspace
build, clippy, tests and the mutation check run once after the merge. No agent builds while another builds heavily.

**Blocker**: Phase 2 starts after 011's core phase (011 T002–T016) is merged, or takes over the `radio_mix` subset
(plan, «Dependency on 011»). Agree which before T002.

## Format: `[ID] [P?] [Story] Description`

## Phase 1: Setup

- [X] T001 Branch `013-album-autoplay` from `main` after 011 core (orchestrator); agents in worktrees off it (skill
  `parallel-agents`)

---

## Phase 2: Core — `mixtape-player`, `mixtape-sync` (blocks everything)

- [X] T002 [US1] `crates/player/src/autoplay.rs` (new, `pub mod`, re-exports in `lib.rs`): `AUTOPLAY_AHEAD`,
  `AUTOPLAY_TIMEOUT`, `AutoplayRequest`, `Facts`, `Phase`, `Autoplay` with `set_enabled`, `reset`, `due`, `begin`,
  `accepts`, `appended`, `failed`, `retry`, `dismiss`, `ran_out`, `take_waiting` per plan; `mix::next_generation`
  becomes `pub(crate)`
- [X] T003 [US1][US2] Tests in `autoplay.rs`: `due` truth table (disabled; `Mix` context; mix session in an album
  context; repeat Off/All/One; Playing/Buffering/Loading vs Paused/Idle; remaining 0, 1, 2; each phase; empty queue);
  `begin` twice → `None` the second time; `reset` → new generation, `accepts(old)` false; `failed(gen, true)` → one
  `retry`, then `failed(gen, true)` again → no retry; `failed(gen, false)` → no retry; stale `failed` ignored; `dismiss`
  → never due until `reset`; `ran_out` false outside `Loading`; `take_waiting` true once
- [X] T004 [US1] `crates/player/src/mix.rs`: `MixSession::continue_from(seed, page, queued)` (011 feed shape, one
  feed); tests: queued ids and the seed skipped, page order kept, all-queued page → empty, a later `accept_more` page
  with a queued id skips it
- [X] T005 [US2] `crates/player/src/queue.rs`: `shuffle_upcoming` stops at the first upcoming `Origin::Mix` item in a
  non-`Mix` context; `mix_items_ahead()`; tests: shuffle on with an album of 8 + 5 mix items keeps the mix items last
  and in order (100 seeded runs); shuffle off restores album order then mix; mix appended while shuffled lands last
  and survives shuffle off; `Mix` context still shuffles everything ahead; `mix_items_ahead` ignores played mix items;
  current item being a mix item → shuffles the rest as today
- [X] T006 [US1][US4] `crates/player/src/player.rs`: `Inner.autoplay`, `PlayerEvent::AutoplayDue`, `check_autoplay`
  (after the lock) at the end of `Started`, `edit_queue`, `set_repeat`, `set_shuffle`, `set_autoplay`, `play()`;
  `set_autoplay`; `reset()` in `play_tracks`, `start_mix_from`, 011's `play_seeds`/`start_blend`, `restore_snapshot`
- [X] T007 [US1][US4] Same file: `queue_ran_out` in the `Ended` `last` path (not on sleep `StopOnNext`), in
  `start_current` when `advance(false)` is `None` (not when `MAX_SKIPS` ran out), in the `Error` path when
  `advance(false)` is `None`; waiting cleared on any `Started`
- [X] T008 [US1][US2] Same file: `autoplay_accept`, `autoplay_failed`, `autoplay_retry`, `autoplay_dismiss`; the
  dismiss-on-edit rule after `edit_queue` (drops `inner.mix`); `mix_accept_chip` keeps every surviving item in `kept`;
  `QueueView.autoplay_seed` (`crates/player/src/state.rs`, `#[ts(optional)]`, skipped when `None`);
  `crates/player/tests/shutdown.rs` gains the `AutoplayDue` arm
- [X] T009 [US1][US2][US4] Tests in `player.rs` with the existing test player (test sink, fake streams, temp db; no
  sound): 5-track album → one `AutoplayDue { seed: t5 }` at t4's `Started`; repeat all / one → none; repeat switched
  off while t5 plays → due at once; album of 1 track → due at its `Started`; a single unplayable track → no event,
  `Idle`; double trigger (t4 `Started` twice, an edit, repeat toggled Off→All→Off while `Loading`) → one event;
  accept → `Origin::Mix` items after t5, context `Album` kept, `autoplay_seed == t5`, first mix track is
  `pending_next` or `next_request`; page after t5 ended → status went `Loading` (never `Idle`), first mix track
  starts; paused while waiting → first mix track current, loaded paused; failure while waiting → `Idle`, queue
  unchanged, no `PlayerEvent::Error`; t5 fails to load with the mix appended → mix plays; with `Loading` → waits;
  with `Failed` → `Idle`; «next» on t5 while `Loading` → nothing moves; «Play next» on t4 → before the mix; removing
  all upcoming mix items while t5 plays → `mix()` `None`, end `Idle`, no new event; same while a mix item plays →
  session kept; `autoplay_dismiss` while `Loading` → late page dropped; `play_tracks` while `Loading` → late page
  dropped; page of only queued ids → nothing appended, `Failed`; disabled → no event; restored paused queue on its last
  track → no event until `play()`; sleep «until end of track» on t5 while `Loading` → `Idle`, the later page only
  appends; chip switch after autoplay → no album track among the chip's fresh tracks; shuffle on with the seed
  being the last item in play order; `QueueView` serde without `autoplaySeed` when `None`
- [X] T010 [P] [US1] `crates/sync/src/radio_mix.rs`: `MAX_EMPTY_PAGES`, `after_queue(src, http, db, covers, seed,
  queued, source_of)` reusing `start`'s fetch / `Avoid` / store code with `Avoid` pre-filled from `queued`
- [X] T011 [US1][US4] Tests for T010 with the fake `RadioSource` and a temp db: queue ids dropped; a clip of a queue
  track mapped by `source_of` dropped; «Song (Official Video)» twin of a queue track dropped; «Song (Live)» kept;
  first page all queue tracks → page 2 read and used; pages 1–3 all queue tracks → `NoRadio` after exactly 3 calls;
  page 1 empty without continuation → `NoRadio` after 1 call; `Network` → `Offline`; `Auth` → `Auth`; tracks stored
  in the library
- [X] T012 `cargo test -p mixtape-player -p mixtape-sync` and `cargo clippy -p mixtape-player -p mixtape-sync
  --all-targets -- -D warnings` green

**Checkpoint**: merge core to the feature branch; then T013 (phone tag) and Phases 3–4 in parallel.

- [X] T013 Core tag for the phone (skill `core-release` in `../mixtape-android`): merge core to `main`, next tag
  (`git tag --sort=-v:refname`; shared with 011 if both are ready), push; write the tag into
  `../mixtape-android/specs/025-album-autoplay/tasks.md` T001

---

## Phase 3: PC backend — `crates/session` (US1, US2, US4)

- [X] T014 [US1] `crates/session/src/commands/mix.rs`: `autoplay(st, req)` per plan (account check, `timeout(
  AUTOPLAY_TIMEOUT, radio_mix::after_queue(..))`, error mapping, no toast, no `PLAY_REQUESTS`);
  `crates/session/src/events.rs`: `AutoplayDue` arm
- [X] T015 [US4] `crates/session/src/net.rs`: `autoplay_retry()` on the network's return;
  `crates/session/src/commands/player.rs` `queue_clear`: `autoplay_dismiss()` first
- [X] T016 [US2] `crates/session/src/commands/settings.rs`: `Prefs.autoplay` (default `true`), `apply_engine` →
  `set_autoplay`
- [X] T017 Tests in `crates/session`: `Prefs` JSON without `autoplay` → `true`; default `true`; `autoplay` without an
  account → `autoplay_failed(gen, false)` and the fake source saw no call; elapsed timeout → `failed(gen, true)`;
  `Offline` → `failed(gen, true)`; `NoRadio` → `failed(gen, false)`; `queue_clear` during `Loading` → late page dropped
- [X] T018 Regenerate ts-rs bindings (`QueueView`, `Prefs`) into `ui/src/lib/ipc/bindings/` the way the repo does it
- [X] T019 `cargo test -p mixtape-session`, `cargo clippy -p mixtape-session -- -D warnings`, `cargo check -p mixtape`

---

## Phase 4: PC UI — `ui/` (US2, US3)

- [X] T020 [P] [US3] `ui/src/lib/stores/queueRows.ts`: `queueRows`, `toQueueIndex`, `toRow` per plan
- [X] T021 [US3] `ui/src/lib/stores/queueRows.test.ts`: mix context → no divider; no mix items → none; divider right
  before the first mix item with the seed's title; seed not in the queue → `null`; user items before the mix stay
  above it; a queue that is only mix items after the current album track; `toQueueIndex`/`toRow` round-trip for every
  index around the divider; the divider is never a drag source or drop target; current index maps past the divider
- [X] T022 [US3] `ui/src/lib/ui/QueuePanel.svelte`: rows from `queueRows`, divider row (`ROW` height, `role="separator"`,
  key `-1`, not draggable), drag / current / scroll through `toQueueIndex`/`toRow`
- [X] T023 [P] [US2] `ui/src/screens/Settings.svelte` (Playback): `Switch` «Autoplay» with its hint, bound to
  `prefs.autoplay`
- [X] T024 [P] i18n (skill `i18n-keys`): `ui/src/lib/i18n/{en,ru,uk}/base.ts` `queue.autoplayFrom`, `queue.autoplay`;
  `ui/src/lib/i18n/{en,ru,uk}/screens.ts` `settings.playback.autoplay`, `autoplayHint` (texts in plan); same shape in
  all three
- [X] T025 `ui/src/lib/ipc/mock.ts`: `prefs.autoplay: true`, a mock queue with an album part, a divider case and chips
- [X] T026 `pnpm --dir ui test`, `pnpm --dir ui check`

---

## Phase 5: After merge (orchestrator, once)

- [X] T027 Workspace `cargo build`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`;
  `pnpm --dir ui test`
- [X] T028 (2026-12-26: `autoplay.rs`, `continue_from`, `shuffle_upcoming` and `Player::autoplay_*` done, survivors have tests; `radio_mix::after_queue` 2026-12-30: none survived) Mutation check (skill `mutation-check`) on `crates/player/src/autoplay.rs`, `MixSession::continue_from`,
  `Queue::shuffle_upcoming`, `radio_mix::after_queue`; kill survivors with tests
- [X] T029 (closed by the owner 2026-12-25) [US1][US3][US4] Owner's live check (agents play no audio): an album with crossfade on ends into a mix
  without a pause; the divider names the last track; chips change only the mix part; shuffle + album; offline the album
  just stops; the setting off → stops
- [X] T030 Skill `clean-cache` (dry run first); release per `mixtape-release` (minor: new feature)

## Dependencies

- 011 core → T002–T012 → T013 → phone 025.
- T012 → Phase 3 and Phase 4 in parallel (disjoint trees: `crates/session` vs `ui/`); T018 before T022.
- Phases 3–4 → Phase 5.
