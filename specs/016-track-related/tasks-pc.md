# Tasks: «О треке» on the PC

**Input**: [spec.md](spec.md) («The PC»), [plan-pc.md](plan-pc.md). The contract there is fixed: a needed change goes to the
orchestrator, not into the other agent's files.

Tests are part of each task: offline, no windows, no sound. R and U run in parallel, each in its own worktree from P01.

## Phase 0: before the agents (orchestrator)

- [X] P01 Copy the 11 generated types of the contract from `../mixtape-android/src/lib/bindings/` to
  `ui/src/lib/ipc/bindings/`, commit, branch both worktrees from it. After that the files belong to R

## Set R: Rust

Files, nobody else's: `crates/sync/src/{related.rs,lib.rs}`, `crates/win/src/lib.rs`,
`crates/session/src/commands/{related.rs,mod.rs,catalog.rs}`, `crates/session/{src/lib.rs,build.rs}`,
`src-tauri/capabilities/default.json`, `ui/src/lib/ipc/bindings/*` (generated).
Checks: `cargo test` and `cargo clippy --all-targets -- -D warnings` with `-p mixtape-sync -p mixtape-win -p mixtape-session`.

- [X] R01 `crates/sync/src/related.rs`, `lib.rs`: view types and `to_page`, moved from the phone; pairs become `CoverJob`.
  Tests: the phone's mapping tests; no thumbnail and an empty URL → no key, no job; details without an album use the
  current track's key; no-break spaces; the empty page; absent fields are left out of the JSON
- [X] R02 `related.rs`: `RelatedCache`. Tests: miss → `Ask`; hit returns page and cover jobs; another language is a miss;
  the 21st pushes out the least recently used; a read page survives; same key replaces; `local…`, `sc…`, `bc…` ids →
  `NotYoutube` even if kept; an 11-character id starting with `local` → `NotYoutube`
- [X] R03 `related.rs`: `web_url`. Tests: the phone's accepted and refused lists (`javascript:`, `file:`, `intent:`,
  `mixtape:`, spaces, control characters, nothing after `//`, `HTTPS://` accepted)
- [X] R04 `crates/win/src/lib.rs`: `open_url` accepts `http://` and `https://` in any case, through a pure check. Tests on the
  check only, never opening a browser: both schemes, upper case, `file:`, empty, a path to an `.exe`
- [X] R05 `commands/catalog.rs`: `cover_sink` becomes `pub(crate)`. `commands/{related.rs,mod.rs}`: `track_related`, `open_url`
  by the plan, the flow behind a seam (the read and the cover start passed in). Tests: `NotYoutube` → empty page, the read
  never called; `Ask` → read once, second call from the cache; an error is returned and the next call reads again; covers
  are asked for on a hit too; the cache key uses the language taken before the read; `open_url` with a bad link → `invalid`
- [X] R06 Register both commands: `crates/session/src/lib.rs`, `build.rs`, `src-tauri/capabilities/default.json`. Test in
  `related.rs`, as `eq.rs` does: handler, command list and capabilities agree
- [X] R07 Run the tests to regenerate the bindings; the diff against P01 is comments at most, otherwise tell the orchestrator

## Set U: interface

Files, nobody else's: everything under `ui/src` except `ui/src/lib/ipc/bindings/`. Checks: `pnpm -C ui check`,
`pnpm -C ui test`. Works against the mock only, no Rust build.

- [X] U01 `lib/i18n/{en,uk,ru}/related.ts` and the three `index.ts`; `lib/i18n/related.test.ts`. Tests: same shape in three
  languages, none empty; ru/uk forms for 1, 2, 5, 11, 21 and a short number (1000+)
- [X] U02 `lib/ui/related.ts`, `related.test.ts`: the pure functions. Tests: the phone's `related.test.mjs` cases; empty
  sections left out; «more from» without albums and a blank «about» dropped; unparsed numbers fall back to YouTube's line;
  an unknown badge keeps its text; non-YouTube ids → `local`; `network` → `offline`, other kinds → `error`
- [X] U03 `lib/stores/related.svelte.ts`, `related.test.ts`: `RelatedView`. Tests: a late answer of the previous track is
  dropped, also when it is an error; the same id and language does not ask twice; a new language does; `retry` after an
  error; the network's return reloads only from `offline`; a non-YouTube id never calls the core
- [X] U04 `lib/stores/layout.svelte.ts`, `hotkeys.ts` if needed, `layout.test.ts`: `side`, `toggleSide(kind)`, `toggleLyrics()` =
  `toggleSide("lyrics")`; `lyrics` is removed. Tests: opens the player with that side when closed; the other kind switches,
  the same kind closes; opening the player resets it; «T» from «О треке» goes to the lyrics
- [X] U05 `lib/ui/relatedActions.ts`, `relatedActions.test.ts`. Tests: `link_track` before any player call; its failure →
  a toast and no player call; two quick clicks → only the last plays; the playing row toggles; a room guest → `play`, not a
  mix; «Включить микс» is the first menu item; the menu has «О треке» and share
- [X] U06 `lib/ui/RelatedRows.svelte`, `lib/ui/AboutTrack.svelte`, `AboutTrack.test.ts`: sections, all states, motion by the
  plan's table. Tests (server render): order of the seven sections; only the present ones; each state's text; «Повторить»
  only for offline and error; no album → the details' cover is not a button; links are buttons, plain runs are not; the
  queue button has a label
- [X] U07 `screens/FullscreenPlayer.svelte`, its test, `lib/ui/LyricsPanel.svelte`: title button, the switch (`role="tablist"`,
  arrow keys), stacked contents, LRCLIB bar lower. Tests: the title is a button with the label; one tab selected per
  `side`; no panel without `side`; the panel's motion and place are one element for both contents; existing tests pass
- [X] U08 `lib/stores/router.svelte.ts`, `App.svelte`, `screens/About.svelte`, `lib/ui/trackMenu.ts`, `trackMenu.test.ts`,
  `screens/About.test.ts`: route, page, menu item. Tests: the item follows «Перейти к исполнителю», mix stays first; disabled
  for `local…` and `sc…`; offered for a broadcast and an unplayable track; choosing it closes the full-screen player and
  goes to the route; the header renders without a request, also without a cover or artist
- [X] U09 `lib/ipc/mockRelated.ts`, `mock.ts`, `mockRelated.test.ts`: both commands, scenes and `about=` states; `link_track` answers
  with the asked row's title. Tests: every state gives the shape or error it names; `offline` succeeds the second time
- [X] U10 Look at every scene in a headless browser: 1280×800, 940×600 and 900×600 with the island look; en, uk, ru; reduced
  motion. Compare the switch's and the column's boxes before and after switching (SC-P03); fix what jumps, overlaps or
  is cut. Report the screenshots' paths

## Phase M: merge (orchestrator)

- [X] M01 Merge R, then U; workspace `cargo test`, `cargo clippy --workspace --all-targets -- -D warnings`, `pnpm -C ui check`,
  `pnpm -C ui test`, `pnpm -C ui build`
- [ ] M02 (2026-12-26: the three `.ts` files done, survivors have tests; the two Rust files left) Mutation check of `crates/sync/src/related.rs`, `commands/related.rs`, `related.ts`, `related.svelte.ts`, `relatedActions.ts`
- [X] M03 Code review of the merged diff; show the owner the scenes (skill `show-whats-new`), fix his remarks
- [ ] M04 Island (`../../Droplet-projects/droplet-island`): the two permissions in `src-tauri/capabilities/mixtape-embed.json`, build,
  release with the Mixtape version
- [ ] M05 Release notes: «О треке» in the full-screen player (click the title) and in every song's menu; the lyrics' LRCLIB
  bar is a little lower. Minor version, `mixtape-release`, `STATUS.md`, `clean-cache` dry run
- [ ] M06 Live check by the owner: SC-P01, a source link, the island
- [ ] M07 Phone, later, in its own repository: new core tag, use `mixtape_sync::related`, delete the copies

## Order

P01 → (R01 → R02 → R03 → R05 → R06 → R07; R04 any time) and (U01 → U02 → U03; U04; U05 → U06 → U07, U08 → U09 → U10) → M.

## After the owner's look (2026-12-26)

- [X] A01 The page looks as the full-screen player with the panel open (`screens/About.svelte`)
- [X] A02 The equalizer beside the player is a third tab of the side panel; its button is a setting, off by default
- [X] A03 «⋯» ends with «Настроить панель…»: which actions are buttons in the player bar (`lib/ui/barActions.ts`, `Prefs.bar`)

M01, 2026-12-26: clippy clean; 2450 of 2451 Rust tests, the one left (`seek_into_a_missing_region_buffers`, a 100 ms limit) passes alone
12 times out of 12; 923 interface tests.
