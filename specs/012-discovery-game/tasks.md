# Tasks: «Поиск новых интересов» (discovery game)

**Input**: [spec.md](spec.md), [plan.md](plan.md)

**Tests**: required. Every new behaviour gets tests, edge cases included (owner's rule): empty history, too few candidates, all filtered, offline, a candidate unplayable mid-round, a swipe during loading, version mismatch of the sync. No network in tests (fake `DiscoverSource`, recorded fixtures, `tokio::io::duplex`), nothing that opens windows or plays sound (test engine sink). Live probes and device checks are owner checks.

**Agents**: each agent runs `cargo check -p` / `cargo test -p` only for its own crates (CLAUDE.md). The full build, clippy and tests run once after each merge; Rust mutation checks after the merge too. No heavy build of your own while agents build.

## Format: `[ID] [P?] [Story] Description`

## Phase 1: Setup

- [X] T001 Create branch `012-discovery-game` from `main`; agents work in worktrees off it (skill `parallel-agents`)

---

## Phase 2: Core — `mixtape-library`, `mixtape-player` (blocks everything)

- [X] T002 [US3] `crates/library/migrations/012_discover.sql` (next free number at merge time) + entry in `db.rs`: `discover_verdicts(track_id TEXT PRIMARY KEY, verdict TEXT NOT NULL CHECK (verdict IN ('find','skip')), at INTEGER NOT NULL, device TEXT NOT NULL, title TEXT NOT NULL, artist TEXT NOT NULL, duration_ms INTEGER NOT NULL, seq INTEGER NOT NULL)`, index on `seq`; no foreign key (a verdict outlives a pruned stub); test: migration on an existing v11 DB, schema check
- [X] T003 [P] [US3] New `crates/library/src/discover.rs` (export in `lib.rs`): types, constants and `preview_window` per plan Interfaces; `merge_hits`, `filter` with `Drop` report, `rank` (D2 weights, seeded jitter via `fastrand::Rng::with_seed`), `round`
- [X] T004 [US3] Tests in `discover.rs`: `preview_window` at 0 / 30 s / 74 s / 75 s / 3:30 / 20 min and overflow guard; `merge_hits` same id, clip + audio twin (audio kept, hits joined), different songs untouched; `filter` each `Drop` alone (played id, played audio id, played song key across video marks, liked twin, find, skip 179 d vs 181 d, artist 7 vs 8 plays, 2 vs 3 likes, widened 15 vs 16, non-YouTube id) and an all-filtered pool → empty with counts; `rank` orderings from plan Tests, same seed → same order, other seed → near ties reorder, never a dropped candidate; `round` per-artist 1, relaxed to 2 when short, reserve after the round, n > pool, empty pool
- [X] T005 [P] [US3] New `crates/library/src/discover_store.rs`: `taste` (plays from `play_events` all devices + `play_count > 0`, liked ids/keys, verdicts with skip TTL, artist plays/likes by normalised first artist, top artists of the last 90 days), `Verdict`, `judge` (upsert, bumps `seq`), `unjudge`, `finds_playlist` (setting `discover_finds_playlist`, recreate when missing), `add_find` / `remove_find`, `PeerVerdict`, `changed_since`, `merge` (newer `at` wins, tie → find; merged find → stub via `peer_store` path + `add_find`), peer cursor get/set
- [X] T006 [US3] [US5] Tests in `discover_store.rs` (in-memory DB): taste on an empty DB is empty and doesn't fail; plays on two devices both count; `play_count` without events counts; liked twin key present; skip older than 180 d excluded from taste; `judge` replaces find ↔ skip; `unjudge`; `finds_playlist` creates once, recreates after delete, keeps a renamed one; `add_find` twice → one row; `changed_since` limit and `upto`; `merge`: newer wins both ways, tie → find, merged find added once, a find already merged and removed by hand is not re-added by the same verdict, unknown track becomes a stub
- [X] T007 [P] [US1] `crates/player/src/player.rs`: preview mode per plan D4 (`preview`, `preview_replay`, `preview_full`, `end_preview(Restore|Drop)`, `is_previewing`, `PlayerEvent::PreviewEnded`); while previewing: no `Listened`/`Played`, no `record_play`, no `save_snapshot`, no `mix_begin_more`, `next`/`prev` no-ops
- [X] T008 [US1] Tests in `player.rs` with the test engine (no sound): 40 s of preview positions → no `Listened`, `play_events` empty, `queue_snapshot` setting unchanged; `PreviewEnded` at `until` with the current generation only; `preview_full` passes `until`; `end_preview(Restore)` gives back queue, current item and position paused; `Drop` keeps nothing stashed; second `preview` bumps generation and an older load's end is not reported; `next`/`prev` ignored; normal playback after `end_preview` logs listens again
- [X] T009 `cargo test -p mixtape-library -p mixtape-player`, `cargo clippy -p mixtape-library -p mixtape-player --all-targets -- -D warnings` (library part done: 264 tests green, clippy clean; player part open)

---

## Phase 3: Core — `mixtape-sync` (after T003/T005 types are fixed)

- [X] T010 [US3] New `crates/sync/src/discover.rs`: `DiscoverSource` + impl for `InnerTube` (`home_feed(None, 8)`, `browse_shelves("FEmusic_new_releases" | "FEmusic_charts", None, 6)`, `mood_categories` + `browse_shelves("FEmusic_moods_and_genres_category", params)`, `radio`); `yt_to_candidate` (tracks only; shelves classified as for-you / new / chart by source, chart rank = position); `gather` (top 5 artists → one radio each on their most played YTM track, 3 random liked → radios; widened: 4 more artist radios + 2 mood feeds; ≤ 14 calls, ≤ 2 in flight); `build_pool` (gather → `merge_hits` → `filter` → `rank`; widen once when fewer than `n + RESERVE` pass)
- [X] T011 [US3] [US4] Tests in `discover.rs` with a fake source and fixtures in `crates/sync/tests/fixtures/discover/`: empty history → only home/charts/new releases called and `empty_history` flagged; history → radios seeded by YTM ids only (local-file top tracks skipped); call budget ≤ 14 in widened mode; widening runs once and only when short; one radio failing and home failing still give a pool; all sources failing → error; everything filtered → empty pool with the report; a video and its audio from two shelves → one candidate
- [X] T012 [US5] `crates/sync/src/peer/wire.rs`: `REV = 3` (doc: 3 = discovery verdicts after `Recent`); `Msg::Verdicts { rows, upto }`; `crates/sync/src/peer/exchange.rs`: client sends its delta after `Recent` when `rev() >= 3`, server merges and answers with its delta; cursors stored only after the answer; ≤ 2 000 rows per frame
- [X] T013 [US5] Tests in `wire.rs` / `exchange.rs`: `Verdicts` round-trips; revision 3/2, 2/3, 3/3 (a rev-2 side never gets `Verdicts`, its plays and recent searches still exchange); delta both ways over duplex ends with the union and both «Находки» holding every find; answer lost (connection cut after the client's frame) → next exchange resends, no duplicate playlist rows; 2 500 changed rows → two exchanges; every existing exchange, pair, live-connection test green with `REV = 3`
- [X] T014 Example `crates/sync/examples/discover_probe.rs` (cookies path arg, prints the pool with reasons and the drop report; not run by agents against the owner's account without consent)
- [X] T015 `cargo test -p mixtape-sync`, `cargo clippy -p mixtape-sync --all-targets -- -D warnings` (sync part done: 365 tests green, clippy clean; `cargo check -p mixtape` runs after the merge)

**Checkpoint**: merge core to the feature branch; then T016.

- [X] T016 Core tag for the phone (skill `core-release` in `../mixtape-android`): merge to `main`, tag the next `-android.N` after the current one (`git tag --sort=-v:refname`), shared with 011/013 if they are ready together; push the tag

---

## Phase 4: PC app — `crates/session`, `src-tauri`

- [X] T017 [US1] New `crates/session/src/commands/discover.rs`: `DiscoverState` in `Session`; ts-rs types `DiscoverStatus`, `Round`, `Card`, `Reason`, `Progress`, `Summary`, `DiscoverError` kinds; commands from plan Interfaces; register in `commands/mod.rs` and `generate_handler!`
- [X] T018 [US1] Round flow per plan Rules: pool cache 30 min, `sources::store_tracks` for N + reserve, preview via `Player::preview`, stream prefetch of the next card through the existing resolver, generation guard, verdict only for the current card, undo, end, close (`Restore`), play finds / mix finds (`Drop`; `mix_start_seeds` from 011 when present, else `mix_start` on the first find)
- [X] T019 [US4] Failure path in `crates/session/src/events.rs` + `discover.rs`: `Error` or resolve failure while previewing → `discover:replace` with the next reserve card, no verdict, no error toast; reserve empty → round marked short; offline check from the session's net state → `Offline`
- [X] T020 [US1] Preview side effects: Discord presence, Last.fm now-playing and carry state pushes skip while `is_previewing()`; `carry_send` refuses with «Недоступно во время игры»; playback started from elsewhere during the game ends the round (`Drop`) and emits `discover:ended`
- [X] T021 [US1] [US4] Tests in `discover.rs` with fake player/source seams (no audio device, no network): offline → `Offline`; empty pool → `Empty` with report; short pool (5–9) → short round; verdict for a stale card ignored; two verdicts for one card → one row; swipe during loading (verdict before `playing`) advances and the stale `PreviewEnded` is ignored; undo of a find removes it from «Находки»; failure → replacement without verdict; reserve exhausted → short summary; close restores the stash paused; play finds drops it; carry refused while previewing
- [X] T022 Regenerate ts-rs bindings into `ui/src/lib/ipc/bindings/` the way the repo does it
- [X] T023 `cargo test -p mixtape-session`, `cargo clippy -p mixtape-session -- -D warnings`, `cargo check -p mixtape`

---

## Phase 5: PC UI — `ui/`

- [X] T024 [P] [US1] `ui/src/lib/ipc/discover.ts` (invoke wrappers, event listeners) and mock entries in `ui/src/lib/ipc/mock.ts`
- [X] T025 [P] [US1] Pure `ui/src/lib/stores/discoverDeck.ts`: states `idle | loading | card | failed | empty | offline | summary`, card token, `input(action)` (`find | skip | undo | end | replay | full | like`) → command or ignored, drag decision `decide(dx, vx, width)` (30 % or fling 0.6 px/ms), summary wording
- [X] T026 [US1] [US4] Vitest `ui/src/lib/stores/discoverDeck.test.ts`: transitions; input during exit animation ignored; verdict while loading accepted; undo disabled on the first card; K = 0 vs K ≥ 1 summary; drag 29 % slow → spring back, 31 % → verdict, short fast fling → verdict, vertical drag → nothing; replacement keeps index and total; short round label
- [X] T027 [US1] `ui/src/lib/stores/discover.svelte.ts` + `ui/src/lib/ui/SwipeCard.svelte` (pointer drag with mouse and touch, tilt, «В находки» / «Пропустить» stamps fading in with distance, spring back, fly-out) + `ui/src/screens/Discover.svelte` (start card with 10/15/20, deck with reason chip, progress, buttons ✕ / ↶ / ♥ / folder, «Ещё раз», «Слушать целиком», summary list with «Слушать все», «Микс из находок», «Открыть «Находки»», «Ещё раунд», empty and offline states); route `{ name: "discover" }` in `stores/router.svelte.ts`
- [X] T028 [US1] Home entry in `ui/src/screens/Home.svelte`: a card «Поиск новых интересов» with a short line («Новые песни под ваш вкус»), disabled with «Нужен интернет» offline (`stores/net.svelte.ts`) — `ui/src/lib/ui/DiscoverCard.svelte` (Home shows it under the quick picks), test in `DiscoverCard.test.ts`
- [X] T029 [US1] Keys: `ui/src/screens/Discover.svelte` captures ←/→/Space/Backspace/Esc/L before `handleHotkey` (capture-phase listener, only while the deck is shown); `ui/src/lib/stores/hotkeys.ts` + `ui/src/lib/ui/Shortcuts.svelte` gain a «Игра» group; check that the global ←/→ seek still works on every other screen
- [X] T030 [US1] Strings ru/uk/en in new `ui/src/lib/i18n/{ru,uk,en}/discover.ts` + `index.ts` with skill `i18n-keys` (title, start, sizes, loading, reasons, progress, buttons, toasts, summary, empty, offline, short, empty-history note, carry refusal)
- [X] T031 Component test `ui/src/screens/Discover.test.ts` with the IPC mock: start → card → right key → progress; Esc → summary; offline state; no audio — the repo has no DOM for components, so the screen is rendered on the server against the real store and a faked `$lib/ipc/discover`; keys go through the same `keyAction`
- [X] T032 `pnpm -C ui check` and `pnpm -C ui test` green

---

## Phase 6: After merge

- [X] T033 Full gates on the merged branch: `cargo test --workspace`, `cargo clippy --workspace --all-targets -- -D warnings`, `pnpm -C ui check`, `pnpm -C ui test`
- [X] T034 (2026-12-30: the verdicts exchange: every mutant caught; `crates/library`: 60 run, 50 caught, 3 timeouts, 7 did not build, none survived, the rest skipped on 2026-12-30, the owner agreed to cut the list) Mutation check (skill `mutation-check`) on `crates/library/src/discover.rs`, `discover_store.rs` and the rev-3 exchange; surviving mutants → tests
- [X] T035 Skill `clean-cache` (dry run first) per CLAUDE.md
- [X] T036 (closed by the owner 2026-12-25) Owner checks: `discover_probe` on his cookies; three rounds on the PC (fragments start at a sensible point, no known songs, keys and drag, undo, unplayable replacement); a phone round, then sync: verdicts and «Находки» equal on both
- [X] T037 Release PC (skill `mixtape-release`, minor), then the phone moves from the `-android` tag to the release tag

## Dependencies

- T002–T009 before T010–T015; T016 before the phone (`../mixtape-android/specs/024-discovery-game`).
- Phase 4 and Phase 5 in parallel after the core merge (contract = plan Interfaces + bindings from T022; UI uses the mock until then).
- `specs/011` merged → T018 uses `mix_start_seeds`; otherwise the single-seed fallback and a follow-up note in 011.
