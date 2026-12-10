# Implementation Plan: Mix from selected tracks

**Branch**: `011-multi-seed-mix` | **Date**: 2026-12-10 | **Spec**: [spec.md](spec.md)

## Summary

A new shared module `mixtape_sync::radio_mix` owns the whole radio path for `1..=MAX_SEEDS` seeds:
seed preparation (dedupe, twins, spread), fetching one radio per seed behind a small `RadioSource`
trait, the round-robin blend with id / clip → audio / same-song dedupe, continuation of every feed, and
turning the result into the player's `MixPage`. `MixSession` learns several feeds (serde-compatible: feed 0
stays in today's fields). The PC's `mix_start` and `top_up` become thin callers of it; a new command
`mix_start_seeds` plays the seeds at once and swaps in the blend. The UI adds a selection model to the one
shared `TrackList`, a selection bar and selection actions in the row menu. The phone (`specs/023`) calls the
same module after a core tag bump.

## Technical Context

**Language/Version**: Rust stable (2024), Svelte 5 + TypeScript

**Primary Dependencies**: existing only (`mixtape-sync` already depends on `mixtape-yt`, `mixtape-library`,
`mixtape-player`). No new crates or npm packages.

**Storage**: none new. The blended `MixSession` rides the existing queue snapshot (`#[serde(default)]` field).

**Testing**: `cargo test -p mixtape-yt -p mixtape-player -p mixtape-sync -p mixtape-session` with recorded `next`
fixtures (`crates/yt/tests/fixtures/`) and a fake `RadioSource`; vitest for the selection model; no network,
no windows, no sound (CLAUDE.md). One live probe example (`cargo run -p mixtape-sync --example blend_probe`)
is an owner/after-merge check, not part of the test suite.

**Target Platform**: Windows 10/11 x64; Android 8+ via the phone repo

**Performance Goals**: SC-001 (seeds start with no added wait), SC-002 (blend ≤ 5 s), SC-005 (2 500-row range ≤ 2 s)

**Constraints**: no change to cold start; one-seed mix unchanged; selection state is plain index sets
(no per-row proxies in virtualized lists)

**Scale/Scope**: ~4 files in shared crates, ~3 in `crates/session`, ~8 in `ui/`

## Constitution Check

| Principle | Check |
|---|---|
| I. Performance | Seeds play before any network call; radios ≤ 2 in flight; selection is an index set + ranges, O(1) per row render; range resolve fetches only missing pages. ✅ |
| II. UI as product | Bar with count, actions, spinner while resolving, toasts for partial / failed / offline cases; keyboard: Ctrl/Shift-click, Ctrl+A, Esc; shortcuts listed. ✅ |
| III. Local-first | Selection, play and queue actions work offline; the mix degrades to playing the seeds. ✅ |
| IV. YouTube behind one boundary | Only existing `InnerTube::radio` / `radio_more` calls, through `yt`. ✅ |
| V. Simple personal app | One module, one trait for tests, no new dependency; the one-seed path becomes the same code. ✅ |
| VI. Clean-room | Nothing from Liner. ✅ |

## Decisions

- **D1 `MAX_SEEDS = 5`, spread not refused.** Cost is one `next` per seed to start and per top-up; 5 at 2 in
  flight ≈ 3 round trips. More than 5 → `spread(ids, 5)`: indices `round(i·(n−1)/(k−1))`, first and last
  always in. A 40-row Shift range still gives a mix that represents the range.
- **D2 Shared module, not per-shell code.** Today `mix_start`/`page_of`/`top_up` are duplicated in the PC
  session and the phone's `mix.rs`. `radio_mix` takes `&impl RadioSource` (implemented for `InnerTube`), `&Db`,
  `&CoverStore`, `&reqwest::Client`, and a `source_of: &dyn Fn(&TrackId) -> TrackId` (the PC's `AudioMap`; the
  phone passes identity or its own map). Both shells shrink to calls; the album-end feature calls
  `start(&[last_track])`. `page_of` moves here as `pub async fn page_of(http, db, covers, RadioPage) -> Result<MixPage>`
  and stays the one converter: the PC's `home.rs` (`mix_start_playlist`) and `mix_select_chip` and the phone's
  `mix.rs` call it instead of their copies. The module needs no account (the phone makes radios without one);
  the PC's `need_account` stays in its commands.
- **D3 Seeds first, play at once.** `Player::play_seeds(seeds)` queues the seeds with `QueueContext::Mix(seeds[0])`
  and plays; `Player::start_blend(seeds, page)` later sets `seeds + blend`, keeping the current track and its
  index when it is one of the seeds (the owner may have skipped to seed 2 meanwhile) and keeping upcoming
  `Origin::User` items (added with «Играть далее» / «В очередь» meanwhile) right after the current track, before the
  blend. `PLAY_REQUESTS` drops a late blend. Only the selection action plays first: the track menu's «Включить микс»
  (`mix_start`) keeps today's flow (fetch, then `start_blend(&[id], page)`, which equals `start_mix`; an error leaves
  the queue alone), and the album-end autoplay (013) calls `radio_mix::start` without playing anything.
- **D4 Round-robin by page position.** `interleave(feeds)`: turn t takes item t of every feed in seed order.
  Dedupe runs over the interleaved list, first occurrence wins, so a track in several radios lands at its
  earliest turn. No weighting.
- **D5 Dedupe keys.** A candidate is dropped if (a) its id, (b) `source_of(id)`, or (c) its `SongKey` (title,
  first artist, duration) is `same_song` with any key in the avoid set at `PAIR_TOLERANCE_MS`. The avoid set
  starts with the seeds (ids, sources, keys) plus, for continuation, the queue's current items read from the
  library. The radio's own seed row (or its audio twin for a clip seed) drops out by the same rule, replacing
  today's title-only check in `mix_start`.
- **D6 Feeds in `MixSession`, serde-compatible.** Feed 0 stays in `seed` / `playlist_id` / `continuation` (so
  saved queues and older devices read a blended mix as a one-radio mix); feeds 1.. go to
  `#[serde(default, skip_serializing_if = "Vec::is_empty")] more_feeds: Vec<Feed>`. `seen` stays the id set.
  Nothing in the tree uses `deny_unknown_fields`, so an older device ignores `more_feeds`. The peer carry
  (`mixtape_sync::peer::carry`) is input from another device: `validate` checks every feed seed `is_safe()` and
  `more_feeds.len() < MAX_SEEDS`; `to_snapshot` drops feeds whose seed `keep` rejects (feed 0 rejected → the next
  kept feed becomes feed 0; none kept → no mix, as today).
- **D7 `MoreRequest` becomes a list of cursors.** `MoreRequest { generation, cursors: Vec<Cursor> }`,
  `Cursor { feed: usize, playlist_id, continuation }` — every feed that still continues. `accept_more` takes
  `MorePage { tracks, updates: Vec<CursorUpdate> }`. Breaking for shells by design: both move to
  `radio_mix::more`. `can_continue()` = any feed continues.
- **D8 Chips only for one seed.** `start` keeps the first radio's chips when `seeds.len() == 1`; a blend has
  `chips = []`, so the UI hides the row. `select_chip` on a blend returns `None`.
- **D9 Failures degrade to the seeds.** Per-seed radio errors are collected, not fatal. All failed: the shell
  keeps the seeds' queue and maps the errors: any `Auth` → auth handling; all `Network` → offline toast; else
  «не собрался». `Blend::failed` lists seeds without a radio for the toast.
- **D11 Coordination with 013 (album-end autoplay).** Both touch `mix.rs` / `player.rs` and ship in one core tag
  (planned `v0.10.0`). 013's working name `radio_page(st, seeds)` is this plan's `radio_mix::start`; whichever lands
  first extracts it, the other only calls it. 013's `MixSession::continue_from` builds a one-feed session
  (`more_feeds` empty) and its `Accept::More(MoreRequest)` carries one cursor in the new shape; its shell loop calls
  `radio_mix::more`. `play_seeds` and `start_blend` call `autoplay.reset()` like `start_mix_from` (013). 013 adds
  `QueueView.mix_seed: Option<TrackId>`; this plan's count is named `mix_seed_count` so the two never collide.
- **D12 `Send` futures.** Shells spawn the fetch on the async runtime, so `RadioSource` methods are declared
  `fn radio(&self, seed: &TrackId) -> impl Future<Output = Result<RadioPage, YtError>> + Send` (not bare `async fn`),
  and `start` / `more` are generic over `S: RadioSource + Sync`.
- **D10 Selection model in the UI, by row index.** `Selection { indices: Set<number>, ranges: [from, to][], anchor }`
  per `TrackList` instance, cleared on navigation (`router` change), `rows` identity change, `Paged.reset`, Esc.
  Ids resolve on action: `resolveIds(rows, selection, limit)` loads missing pages via a new `Paged.range(from, to)`.
  Index keys keep duplicates of a playlist distinct and survive virtualization.

## Interfaces

Shared crates (this repo):

- `mixtape_player::mix`:
  - `pub struct Feed { pub seed: TrackId, pub playlist_id: Option<String>, pub continuation: Option<String> }`
  - `MixPage { tracks, chips, continuation, playlist_id, more_feeds: Vec<Feed> }` (`Default`)
  - `MixSession::seeds() -> Vec<TrackId>`, `MixSession::is_blend() -> bool`, `more_feeds` field per D6,
    `MixSession::retain_feeds(keep: &dyn Fn(&TrackId) -> bool) -> Option<Self>` (for the carry, D6)
  - `MoreRequest { generation, cursors: Vec<Cursor> }`, `Cursor { feed, playlist_id, continuation }`,
    `MorePage { tracks: Vec<TrackId>, updates: Vec<CursorUpdate { feed, playlist_id: Option<String>, continuation: Option<String> }> }`
  - `begin_more(remaining) -> Option<MoreRequest>`, `accept_more(generation, MorePage) -> Vec<TrackId>`
- `mixtape_player::Player`: `play_seeds(seeds: Vec<TrackId>)`, `start_blend(seeds: Vec<TrackId>, page: MixPage)`
  (one seed → today's `start_mix` semantics), `mix_accept_more(generation, MorePage)`; `QueueView` gains
  `mix_seed_count: Option<u32>` (`#[ts(optional)]`, seed count while a mix runs) for the header.
- `mixtape_sync::radio_mix` (new):
  - `pub const MAX_SEEDS: usize = 5; pub const IN_FLIGHT: usize = 2;`
  - `pub trait RadioSource { fn radio(..) -> impl Future<Output = Result<RadioPage, YtError>> + Send; fn radio_more(&self, playlist_id: &str, continuation: &str) -> impl Future<..> + Send; }` + `impl for InnerTube` (D12)
  - `pub async fn page_of(http, db, covers, radio: RadioPage) -> Result<MixPage, AppError>` (moved from the PC, D2)
  - pure: `spread(ids: &[TrackId], k) -> Vec<TrackId>`; `interleave(feeds: Vec<Vec<YtTrack>>) -> Vec<YtTrack>`;
    `Avoid { ids, keys }` with `Avoid::add(id, key)`, `Avoid::admit(&YtTrack, source_of) -> bool`
  - `prepare_seeds(db, ids: &[TrackId], source_of) -> Seeds { picked: Vec<TrackId>, selected: usize, local: usize, duplicates: usize }`
    (dedupe by id / source / twin with library metadata, drop non-YouTube ids from radio seeding but keep them
    in `queue_seeds`, then `spread`)
  - `async fn start<S: RadioSource>(src, http, db, covers, seeds: &[TrackId], source_of) -> Result<Blend, BlendError>`;
    `Blend { page: MixPage, failed: Vec<TrackId> }`; `BlendError { kind: NoRadio | Offline | Auth, failed }`
  - `async fn more<S: RadioSource>(src, http, db, covers, req: &MoreRequest, queued: &[TrackId], source_of) -> Result<MorePage, YtError>`
    (all cursors fetched ≤ 2 in flight; one failed feed keeps its cursor and is retried next time; all failed → the first error)
  - `MixStartReport { seeds: u32, selected: u32, failed: u32, local_only: bool, outcome: Outcome, reason: Option<SeedsOnlyReason> }`,
    `Outcome = Blend | SeedsOnly`, `SeedsOnlyReason = Offline | NoAccount | NoRadio | LocalOnly` (serde camelCase + ts-rs,
    like `sources.rs`); pure `report(&Seeds, Result<&Blend, &BlendError> | skipped reason) -> MixStartReport`, so both
    shells map outcomes the same way

PC (`crates/session`, `ui/`):

- `crates/session/src/commands/mix.rs`: `mix_start(track_id)` → `start_seeds(vec![track_id])`; new
  `#[tauri::command] mix_start_seeds(track_ids: Vec<TrackId>) -> CmdResult<MixStartReport>` (report type from
  `radio_mix`, so the phone returns the same shape);
  `top_up` → `radio_mix::more`; the local `page_of` removed, `home.rs` and `mix_select_chip` call `radio_mix::page_of`.
- `crates/sync/src/peer/carry.rs`: per-feed `validate` and `to_snapshot` filter (D6).
- `ui/src/lib/stores/selection.ts` (pure) + `selection.svelte.ts` (reactive per list); `Paged.range(from, to)` in
  `paged.svelte.ts`; `TrackList.svelte` / `TrackRow.svelte` selected state and modifiers;
  `ui/src/lib/ui/SelectionBar.svelte` (in `App.svelte` above the mini player); `trackMenu.ts`
  `selectionMenu(ids)`; `player.mixSeeds(ids)` in `player.svelte.ts`; `QueuePanel.svelte` header for `mixSeedCount`;
  i18n `ui/src/lib/i18n/{ru,uk,en}/selection.ts`; `hotkeys.ts` + `Shortcuts.svelte` entries (Ctrl+A in a list, Esc).

## Rules

- Start: `prepare_seeds` → none left → error «нечего играть»; `play_seeds(queue_seeds)` at once; if no YouTube
  seed → toast «только из треков YouTube Music», done; offline (`st.online` false) or no account → outcome
  `seedsOnly` with the reason, no request sent; else `start` → `start_blend` unless superseded; report drives the
  toast (`spread`, `failed`, outcome).
- Blend: `interleave(radio pages in seed order)` → `Avoid::admit` (seeds and their twins pre-added) → `MixPage`
  with `tracks = blend`, feed 0 in the old fields, feeds 1.. in `more_feeds`, chips only for one seed.
- Continuation: unchanged trigger (`LOW_WATER = 5`, on queue change); `begin_more` returns every continuing
  cursor; `more` blends their pages with `Avoid` = queue items; `accept_more` filters by `seen`, updates cursors.
- UI selection: plain click = play + clear; Ctrl-click toggle + anchor; Shift-click range from anchor (no anchor →
  from the clicked row only); Ctrl+A when the list has focus or hover; Esc via `escapeLayer` while a selection
  exists; clear on route change, list reload, after any selection action. The bar shows «Выбрано: N»; the mix
  button disabled without an account (reason tooltip). A Ctrl/Shift `mousedown` on a row calls `preventDefault` so
  the browser does not select text; a modified click on the playing row selects it instead of pausing. Rows not
  loaded yet (`rows.get(i)` undefined) can be in a range; they resolve on action.

## Tests

- `mixtape-player` (`mix.rs`, `player.rs`): serde of a blend round-trips; an old saved session (no `more_feeds`)
  loads as one feed; a blend serialized and read by a struct copy without `more_feeds` still parses; `begin_more`
  lists only continuing feeds, `None` when none or loading; `accept_more` updates each cursor, drops stale
  generations, filters `seen`; `can_continue` with feed 0 done and feed 2 alive; `select_chip` on a blend → `None`;
  `start_blend` keeps the current seed at its index (current = seed 2), restarts when nothing plays; one-seed
  `start_blend` equals today's `start_mix` queue; `QueueView.mix_seed_count`; a user item added between `play_seeds` and `start_blend` stays right after the current track; `play_seeds` and `start_blend` reset autoplay (when 013 has landed).
- `mixtape-sync::radio_mix` with a fake source and fixture pages: `spread` (n < k, n = k, 7 → 5, 12 → 5, first
  and last kept, k = 1); `interleave` (equal, uneven, one empty feed, one feed); `Avoid` (same id, clip → audio
  via `source_of`, «Song (Official Video)» vs «Song» within 30 s, live version kept, different artist kept);
  `prepare_seeds` (1 seed; same id twice; clip + its audio version; 7 seeds → 5; only local ids; mixed local +
  YouTube); `start`: 1 seed = today's page and chips; 3 seeds round-robin order; seed rows and twins absent; a
  seed with `Unavailable` → in `failed`, others blended; all `Network` → `Offline`; any `Auth` → `Auth`; all
  radios identical → each track once; chips empty for 2+; feeds recorded in order; `more`: blends 3 cursors, one
  failing keeps its cursor, all failing → error, avoids items already queued and their twins, empty last page
  ends that feed; requests never exceed `IN_FLIGHT` (counter in the fake).
- `mixtape-yt`: `RadioSource for InnerTube` is a pass-through (compile-level); existing radio fixture tests green.
- `mixtape-session`: `mix_start_seeds` report mapping (blend / seeds only / local only / spread) with a fake
  source seam; `mix_start` single seed unchanged; superseded request drops the blend.
- UI vitest: `selection.ts` (toggle, range both directions, range over unloaded indices, Ctrl+A, clear on reset,
  duplicates by index, resolve order = list order, limit 5 000), `Paged.range` loads only missing pages and keeps
  order, `TrackRow` click with/without modifiers, `SelectionBar` renders count and hides at 0, Esc clears and an
  open menu closes first, route change clears.
- After merge (once): workspace build, clippy, tests; mutation check of `radio_mix::{spread, interleave, Avoid,
  start, more}` and `MixSession::{begin_more, accept_more}`; live probe `blend_probe` with the owner's cookies
  (no audio).
- `mixtape-sync::peer::carry`: a state whose second feed seed is unsafe → `Invalid`; `MAX_SEEDS` + 1 feeds →
  `Invalid`; `to_snapshot` with `keep` rejecting feed 1 drops it and keeps the rest; rejecting feed 0 promotes feed 1;
  rejecting all → no mix; a one-feed state is unchanged (existing tests green); wire round trip of a blend.
- `mixtape-session` home and chip paths: the existing tests stay green after the switch to `radio_mix::page_of`.

## Order and agent split

1. **Core** (one agent, crates `player`, `sync`, `yt`): mix feeds, `radio_mix`, player methods. Merge, workspace
   gates, core tag for the phone (skill `core-release` in `../mixtape-android`).
2. In parallel after the core merge: **PC backend** (`crates/session`) and **PC UI** (`ui/`) on disjoint trees;
   **Phone** (`../mixtape-android`, `specs/023`) on the tag.
3. After merge: full gates, mutation check, owner checks, PC release (minor: new feature), phone release.

## Complexity Tracking

| Addition | Why | Simpler alternative rejected because |
|---|---|---|
| `RadioSource` trait | test the blend without network, reuse for the album-end radio | a fake HTTP server per test is heavier and slower |
| `MoreRequest` shape change | one top-up for N feeds | a second "extra feeds" request type keeps two code paths in every shell |
| Per-feed carry validation | a peer's state is untrusted input | trusting `more_feeds` would let a peer push unsafe ids into the queue fetcher |
