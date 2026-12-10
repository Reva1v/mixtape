# Implementation Plan: «Поиск новых интересов» (discovery game)

**Branch**: `012-discovery-game` | **Date**: 2026-12-10 | **Spec**: [spec.md](spec.md)

## Summary

A pure ranking module `mixtape_library::discover` (candidates, taste, filter, score, rank, preview
window) with its SQL side `mixtape_library::discover_store` (taste from `play_events`/likes/verdicts,
the verdict table, «Находки»). `mixtape_sync::discover` gathers candidates from InnerTube behind a small
trait and builds a pool; verdicts ride the stats-sync exchange as peer revision 3. `mixtape_player` gains
a preview mode (fragment, no logging, queue stashed in memory). The PC adds `commands/discover.rs` and a
`Discover` screen with swipe cards; the phone (`../mixtape-android/specs/024-discovery-game`) builds its
own screen on the same core after a tag bump.

## Technical Context

**Language/Version**: Rust stable (2024), Svelte 5 + TypeScript

**Primary Dependencies**: existing only. No new crates (the pure module lives in `mixtape-library`,
which has no Tauri/GUI dependency and already holds `picks` and `twins`), no npm packages.

**Storage**: migration `012_discover.sql` (table `discover_verdicts`; take the next free number at merge
time if another feature lands a migration first); settings keys `discover_finds_playlist`,
`discover_round_size`, `discover_peer_cursor` (JSON map device → seq).

**Testing**: `cargo test -p mixtape-library -p mixtape-sync -p mixtape-player -p mixtape-session`; fake
`DiscoverSource` with recorded shelves/radio fixtures; duplex peer sessions; vitest for the deck state
machine. No network, no windows, no sound (CLAUDE.md). One live probe example
(`cargo run -p mixtape-sync --example discover_probe -- .secrets/cookies.txt`) is an owner / after-merge
check, not part of the suite.

**Target Platform**: Windows 10/11 x64; Android 8+ via the phone repo

**Performance Goals**: SC-001 (≤ 6 s cold pool, ≤ 1 s cached), SC-002 (next fragment ≤ 1.5 s); ranking a
300-candidate pool against a 20 000-play taste ≤ 50 ms (bucketed by artist key)

**Constraints**: nothing on cold start (the pool is built on «Начать»); only the round's cards (N +
reserve) are written as `remote` stubs, never the whole pool; previews never touch `queue_snapshot`

**Scale/Scope**: ~5 files in shared crates, ~3 in `crates/session`, ~8 in `ui/`

## Constitution Check

| Principle | Check |
|---|---|
| I. Performance | Pool built off the start-up path, ≤ 14 calls ≤ 2 in flight; next card's stream prefetched while the current plays; ranking is in-memory and bucketed. ✅ |
| II. UI as product | Drag with spring-back, fling, buttons, keys, undo, progress, reason chip, summary; loading / empty / offline / unplayable states each worded. ✅ |
| III. Local-first | Verdicts and «Находки» are local and work offline; sync is direct device-to-device. Previews need the network (stated, card disabled offline). ✅ |
| IV. YouTube behind one boundary | Only existing `InnerTube` calls (`home_feed`, `browse_shelves`, `radio`) through `yt`, wrapped by a trait in `sync`. ✅ |
| V. Simple personal app | One pure module, one trait, one table, one peer revision; no new dependency. ✅ |
| VI. Clean-room | Nothing from Liner. ✅ |

## Decisions

- **D1 Pure core in `mixtape-library`.** It needs `twins::SongKey`/`same_song`, which live there; the crate
  builds without Tauri and its tests run in seconds (`picks.rs` precedent). A new crate would have to
  depend on `mixtape-library` anyway.
- **D2 Sources and weights.** Affinity: `ArtistRadio` 0.5 per distinct seed artist (cap 1.0), `LikedRadio`
  0.4, `HomeForYou` 0.6, `Mood` 0.3, `NewRelease` 0.2, `Chart` 0.15; sum capped at 1. Popularity: chart
  `1 − (rank − 1)/100` (min 0.2), new release 0.7, home 0.4, radio 0.2. Novelty: 1.0 for an unknown
  artist, 0.6 for 1–7 plays. `score = (0.55·affinity + 0.45·popularity) · novelty · long_penalty
  + jitter(seed, id) ∈ [0, 0.05)`. Constants in one place, tests assert orderings, not numbers.
- **D3 Preview window is a pure rule.** `preview_window(duration_ms) -> (start_ms, len_ms)`: `< 75 s` →
  `(0, duration)`; else `start = clamp(floor_s(0.30·d), 25 s, d − 40 s)`, `len = 30 s`. YouTube's «most
  replayed» heatmap would be better but needs an extra WEB `next` call per card and is not exposed for
  every track; a later revision may pass an optional peak into the same function.
- **D4 Preview mode in the player, not a fake queue.** A queue item with a new `Origin`/`QueueContext`
  would leak into the saved snapshot and into specs 010's carried state (older phones would refuse it).
  The player keeps `preview: Option<Preview { stash: Snapshot, until_ms, generation }>`: listens, play
  counts, `Played`/`Listened` events, snapshot saves, mix top-ups and carry state pushes are off while
  it is set. `PlayerEvent::PreviewEnded { track_id, generation }` is new (hosts must match it — the phone
  shell too).
- **D5 Stash restored paused.** `end_preview(Restore)` calls the existing `restore_snapshot(stash, false)`;
  `end_preview(Drop)` is used when the summary starts finds or something else starts playing. A crash in
  preview leaves the DB snapshot untouched, so the next start restores the old queue by itself.
- **D6 Verdicts sync as revision 3.** Same shape as recent searches (rev 1): after `Recent`, the client
  sends `Verdicts { rows, upto }` with rows whose local `seq` > the cursor it holds for this peer; the
  server merges, answers with its own delta and `upto`; each side stores the other's `upto` as its cursor
  only after the answer arrives (a lost answer resends, merge is idempotent). Newer `at` wins per track;
  ties: find beats skip. ≤ 2 000 rows per frame, the rest next exchange.
- **D7 Played = global.** `play_events` already merges across devices (specs 007), so the taste built on
  either device covers both. Played keys also include `tracks.play_count > 0` rows (plays from before the
  log existed).
- **D8 Only the round is stored.** Candidates live in memory; `sources::store_tracks` writes the N cards
  plus reserve when the round starts (they need rows for covers, the player and the playlist).
- **D9 «Находки» is a local playlist.** `playlists::create` with the localised title on first find, id kept
  in `discover_finds_playlist`; missing id → recreate. Phone and PC get the same content through D6.
- **D10 Mix from finds.** Calls the multi-seed entry point of `specs/011` (`mix_start_seeds`) when merged;
  otherwise `mix_start` on the first find. Whichever lands second wires the other.

## Interfaces

Shared crates (this repo):

- `mixtape_library::discover` (new, pure):
  - `enum SourceKind { ArtistRadio, LikedRadio, HomeForYou, Mood, NewRelease, Chart }`;
    `struct SourceHit { kind, rank: u16, seed_artist: Option<String> }`.
  - `struct Candidate { id: TrackId, title, artists: Vec<String>, duration_ms: u64, is_video: bool, hits: Vec<SourceHit> }`.
  - `struct Taste { played_ids: HashSet<String>, played_keys: Vec<SongKey>, liked_ids, liked_keys, verdict_ids, verdict_keys, artist_plays: HashMap<String, u32>, artist_likes: HashMap<String, u32>, top_artists: Vec<String> }` (artist keys normalised as `twins::same_artist` compares).
  - `struct Rules { heard_plays: u32 /*8*/, heard_likes: u32 /*3*/, per_artist: usize /*1*/ }`, `Rules::widened()`.
  - `enum Drop { Played, Liked, Judged, HeardArtist, Duplicate, NotYouTube }`; `fn filter(Vec<Candidate>, &Taste, &Rules) -> (Vec<Candidate>, BTreeMap<Drop, u32>)`; `fn merge_hits(Vec<Candidate>) -> Vec<Candidate>` (same id or song key → one candidate, hits joined, audio preferred).
  - `enum Reason { LikeArtist(String), NewRelease, Chart(u16), ForYou, Popular }`; `struct Ranked { candidate, score: f32, reason }`; `fn rank(Vec<Candidate>, &Taste, &Rules, seed: u64) -> Vec<Ranked>`; `fn round(&[Ranked], n: usize, reserve: usize, per_artist) -> (Vec<Ranked>, Vec<Ranked>)`.
  - `fn preview_window(duration_ms: u64) -> (u64, u64)`; constants `ROUND_SIZES = [10, 15, 20]`, `MIN_ROUND = 5`, `RESERVE = 5`, `SKIP_TTL_MS = 180 d`, `PREVIEW_MS = 30 000`.
- `mixtape_library::discover_store` (new, SQL): `fn taste(conn, now) -> Result<Taste>`; `enum Verdict { Find, Skip }`; `fn judge(conn, &TrackId, Verdict, at, device) -> Result<()>`; `fn unjudge(conn, &TrackId) -> Result<()>`; `fn finds_playlist(conn, title) -> Result<PlaylistId>`; `fn add_find(conn, &TrackId, title) / remove_find`; `struct PeerVerdict { id, verdict, at, title, artist, duration_ms }`; `fn changed_since(conn, seq, limit) -> (Vec<PeerVerdict>, upto)`; `fn merge(tx, &[PeerVerdict], finds_title) -> Result<u32>`; cursor get/set per peer device.
- `mixtape_sync::discover` (new): `trait DiscoverSource { home(&self) -> Vec<HomeShelf>; shelves(&self, browse_id) -> Vec<HomeShelf>; moods(&self) -> Vec<CategoryGroup>; mood(&self, params) -> Vec<HomeShelf>; radio(&self, seed) -> RadioPage }` (async, `Result`) implemented for `InnerTube`; `struct Seeds { top_artist_tracks: Vec<(String, TrackId)>, liked: Vec<TrackId> }` from `discover_store`; `async fn gather(src, seeds, widened: bool) -> Vec<Candidate>` (budget 14 calls); `struct Pool { built_at, ranked, widened, report }`; `async fn build_pool(src, db, now, seed) -> Result<Pool>` (gather → merge_hits → filter → rank; widen once when `< n + RESERVE` pass); `fn yt_to_candidate(YtTrack, SourceHit)`.
- `mixtape_sync::peer`: `REV = 3`; `Msg::Verdicts { rows: Vec<PeerVerdict>, upto: i64 }`; exchange sends/merges after `Recent` when `rev() >= 3`.
- `mixtape_player`: `Player::preview(&self, id: TrackId, from_ms, until_ms) -> u64 /*generation*/`; `Player::preview_replay()`, `Player::preview_full()` (seek 0, `until = None`); `Player::end_preview(EndPreview::{Restore, Drop})`; `Player::is_previewing()`; `PlayerEvent::PreviewEnded { track_id, generation }`.

PC (`crates/session`, `src-tauri`, `ui/`):

- `crates/session/src/commands/discover.rs` (new): `DiscoverState` in `Session` (pool cache, current round, generation, reserve); commands `discover_status() -> DiscoverStatus { online, guest, roundSize, finds }`, `discover_start(size) -> Round { id, cards: Vec<Card>, short: bool, emptyHistory: bool }` / error kinds `Offline`, `Empty { report }`, `discover_play(roundId, trackId)`, `discover_replay()`, `discover_full()`, `discover_judge(roundId, trackId, verdict) -> Progress`, `discover_undo(roundId) -> Option<Card>`, `discover_end(roundId) -> Summary { finds: Vec<Track>, judged, playlistId }`, `discover_close()` (restore stash), `discover_play_finds(roundId)`, `discover_mix_finds(roundId)`; events `discover:preview { trackId, state: loading|playing|ended|failed }`, `discover:replace { roundId, failed, card: Option<Card> }`. `Card { track: Track, reason: Reason, startMs, lenMs }` with ts-rs export.
- Player-event hook (`crates/session/src/events.rs`): `PreviewEnded` → `discover:preview ended`; `Error` while previewing → replacement path instead of the usual toast.
- Carry (specs 010): `carry_send` refuses while previewing; `Host::state` reports the stash.
- `ui/`: route `{ name: "discover" }` in `stores/router.svelte.ts`; `screens/Discover.svelte` (start, deck, summary, empty/offline states); `lib/ui/SwipeCard.svelte` (pointer drag, rotate ±12°, threshold 30 % width or fling 0.6 px/ms, spring back); pure `lib/stores/discoverDeck.ts` + `discoverDeck.test.ts`; `lib/stores/discover.svelte.ts` (IPC, events); Home card in `screens/Home.svelte`; keys in `lib/stores/hotkeys.ts` (game screen captures ←/→/Space/Backspace/Esc first) and `lib/ui/Shortcuts.svelte`; i18n `lib/i18n/{ru,uk,en}/discover.ts`.

## Rules

- Start: offline → `Offline`; pool cached < 30 min and not drained → reuse; else `build_pool`. Passing `< MIN_ROUND` after widening → `Empty { report }`. Round = top N by `round()` with `per_artist = 1` (2 if short) + `RESERVE`; store their rows; `discover_play` the first.
- Preview: `preview(id, start, start + len)`; resolve the next card's stream in the background as soon as the current one plays. A newer `discover_play`/verdict bumps the generation; events of older generations are ignored.
- Verdict: only for the round's current card (else ignored, returns current progress); `judge` + for a find `add_find`; advance; the last card → summary. Undo: last judged card of this round → `unjudge` (+ `remove_find` if it was added this round).
- Failure (resolve error or engine error while previewing): no verdict; replace with the next reserve card; reserve empty → mark the round short and continue with the next card or end.
- Close: `end_preview(Restore)` unless the summary started finds (`Drop`). Something else starting playback during the game (another screen, tray) → round ends, `Drop`.
- Media keys while previewing: play/pause only (`next`/`prev` no-ops in preview mode).

## Tests

- `discover` (pure): `preview_window` (0, 30 s, 74 s, 75 s, 3:30, 20 min, `u64::MAX` guard); `merge_hits` (same id twice, clip + audio twin → audio kept with both hits); `filter` each `Drop` alone (played by id, by audio id, by song key with video marks; liked twin; find; skip at 179 d vs 181 d; artist 7 vs 8 plays, 3 likes; widened 16; non-YouTube id); `rank` orderings (two sources > one; top-artist radio > chart filler; chart #1 > #90; new release > radio filler at equal affinity; lightly-known artist below unknown; long track penalty), determinism per seed, different seed → different order among near ties; `round` (per-artist 1, relaxed to 2 when short, reserve taken after the round, fewer than N, zero).
- `discover_store`: taste from a fixture DB (plays on two devices, `play_count` without events, likes, verdicts, artist counts); `judge` replaces, `unjudge`; `finds_playlist` creates once, recreates after delete, survives rename; `add_find` idempotent; `changed_since` paging and `upto`; `merge` newer-wins, tie → find, merged find adds to playlist once, an older find doesn't re-add a removed track, unknown track stored as stub.
- `sync::discover`: fake source — empty history → only home/charts/new releases called; with history → top-artist radios called with YTM ids only; budget never above 14; widening triggered once when short; source errors (one radio fails, home fails) still give a pool from the rest; all sources fail → error; everything filtered → empty pool with a report.
- `peer`: rev negotiation 3/2, 2/3, 3/3; a rev-2 peer never sees `Verdicts`; delta exchange both ways over duplex; lost answer → resend next time, no duplicates; 2 500 rows → two exchanges; existing exchange/live tests green with `REV = 3`.
- `player`: preview logs nothing (`Listened`/`Played` never emitted, `play_events` unchanged) even past 30 s; snapshot key unchanged; `PreviewEnded` at `until`; `preview_full` plays past it; `end_preview(Restore)` gives back the queue paused at its position; `Drop` keeps the preview track loaded-and-stopped; mix top-up not requested; next/prev ignored; a second `preview` bumps the generation.
- `session`: with a fake player/source: offline → `Offline`; empty → `Empty`; verdict for a stale card ignored; double verdict → one row; undo; failure → replacement without verdict, reserve empty → short; close restores, play finds drops; carry refused while previewing.
- UI vitest (`discoverDeck`): state machine idle → loading → card → summary; input during exit animation ignored; swipe while loading accepted; undo at the first card disabled; key map; drag threshold vs fling; summary wording K = 0 / K ≥ 1.
- Owner checks: a few rounds on the PC (fragments heard at a good point, no old songs), phone round then sync, verdicts on both.

## Order and agent split

1. **Core** (one agent, `mixtape-library`, `mixtape-player`): `discover`, `discover_store`, migration, preview mode. **Sync** (second agent, `mixtape-sync`, after the library types are fixed): `discover`, peer rev 3. Merge, workspace gates, core tag for the phone (skill `core-release` in `../mixtape-android`; take the next `-android.N`, shared with 011/013 if they ship together).
2. In parallel after the core merge: **PC** (`crates/session`, `src-tauri`) and **PC UI** (`ui/`) against the interfaces above; **Phone** on the tag.
3. After merge: full gates, mutation check on `discover` and the rev-3 exchange, owner checks, releases (PC minor, phone minor).

## Complexity Tracking

| Addition | Why | Simpler alternative rejected because |
|---|---|---|
| Player preview mode | fragments must not log plays, overwrite the saved queue or reach carried state | a normal queue item logs a 30 s play and leaks into snapshots |
| Peer revision 3 | verdicts must be global like plays | without it skips return on the other device and «Находки» differ |
