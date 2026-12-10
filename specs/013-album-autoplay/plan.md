# Plan: Autoplay after the queue ends

Spec: [spec.md](spec.md). The phone's wiring and interface: mixtape-android spec 025, against the tag below.

## Dependency on 011 (multi-seed mix)

011's core phase creates `mixtape_sync::radio_mix` (`RadioSource`, `Avoid`, `start`, `more`), the cursor-shaped
`MoreRequest`/`MorePage` and feeds in `MixSession`. 013 reuses all of it and adds one function, `after_queue`, next to
`start`. Order: 011 core (011 T002–T016) merges first, then 013 core. If 013 must go first, its core agent creates the
one-seed subset of `radio_mix` exactly as 011's plan names it (`RadioSource` + `impl for InnerTube`, `Avoid`,
`after_queue`) and 011 extends that file; there is never a second radio path. 011's `QueueView.mix_seeds` header logic
applies only to a `Mix` context (an autoplay session is a one-seed session in a non-mix context).

## Interfaces

- `crates/player/src/autoplay.rs` (new, pure, `pub mod autoplay`, re-exported from `lib.rs`):
  - Constants: `AUTOPLAY_AHEAD: usize = 1`, `AUTOPLAY_TIMEOUT: Duration = 20 s` (used by the shells).
  - `AutoplayRequest { seed: TrackId, generation: u64 }` (Clone, Debug, PartialEq).
  - `Facts { is_mix: bool /* QueueContext::Mix or a MixSession exists */, repeat: Repeat, active: bool /*
    Playing | Buffering | Loading */, remaining: usize, last: Option<TrackId> }` — filled by the player under its lock.
  - `Phase = Idle | Loading { seed } | Active | Failed { retry: bool } | Dismissed`.
  - `Autoplay { enabled: bool /* default false */, phase, generation, waiting: bool, retried: bool }`:
    `set_enabled(bool)`; `reset()` (queue replaced: `Idle`, new generation from `mix::next_generation()` made
    `pub(crate)`, `waiting = false`, `retried = false`); `due(&Facts) -> bool`; `begin(&Facts) ->
    Option<AutoplayRequest>` (due → `Loading`); `accepts(generation) -> bool` (`Loading` and same generation);
    `appended()` (→ `Active`); `failed(generation, network: bool)` (→ `Failed { retry: network && !retried }`);
    `retry(&Facts) -> Option<AutoplayRequest>` (`Failed { retry: true }`, still due except for the phase → `Loading`,
    `retried = true`); `dismiss()` (→ `Dismissed`, `waiting = false`); `ran_out() -> bool` (in `Loading`: sets
    `waiting`, returns true); `take_waiting() -> bool`.
- `crates/player/src/mix.rs`: `pub(crate) fn next_generation`; `MixSession::continue_from(seed, page, queued:
  &[TrackId]) -> (Self, Vec<TrackId>)` — `seen` pre-filled with the queue, the seed not returned, page order kept;
  later `accept_more` keeps skipping them. `start_from` unchanged.
- `crates/player/src/queue.rs`: `shuffle_upcoming` in a non-`Mix` context shuffles only `[current + 1, first Origin::Mix
  after it)`; `pub fn mix_items_ahead(&self) -> usize` (upcoming `Origin::Mix` items).
- `crates/player/src/player.rs`:
  - `Inner.autoplay: Autoplay`; `PlayerEvent::AutoplayDue(AutoplayRequest)` (new variant).
  - `fn check_autoplay(&self)`: builds `Facts`, calls `begin`, emits `AutoplayDue` after the lock is dropped. Called at
    the end of: `Started`, `edit_queue`, `set_repeat`, `set_shuffle`, `set_autoplay`, `play()`.
  - `fn queue_ran_out(&self)`: replaces `stop_idle` / the `last` branch where the queue has nothing after the current
    item: if `autoplay.ran_out()` → status `Loading`, emit state (position kept); else today's code. Called from the
    `Ended` `last` path unless the sleep timer decided `StopOnNext`, from `start_current` when `advance(false)` is
    `None` (not when the `MAX_SKIPS` loop is exhausted), and from the `Error` path when `advance(false)` is `None` with
    `skips <= MAX_SKIPS`.
  - `pub fn set_autoplay(&self, on: bool)`.
  - `pub fn autoplay_accept(&self, generation: u64, page: MixPage)`: stale → nothing; `continue_from(seed, page,
    queued)`; no tracks → `failed(gen, false)` and, if waiting, `stop_idle`; else `inner.mix = Some(session)`,
    `appended()`, `edit_queue(|q| q.append_mix(tracks))` (lines up the successor); if `take_waiting()`: status
    `Loading` → `advance(false)` + `QueueChanged` + `start_current(0)`; `Paused` → `advance(false)` +
    `load_track(id, 0, false)`.
  - `pub fn autoplay_failed(&self, generation: u64, network: bool)`: stale → nothing; `failed`; if waiting →
    `stop_idle`.
  - `pub fn autoplay_retry(&self)` (network back): `retry` → emits `AutoplayDue`.
  - `pub fn autoplay_dismiss(&self)` (queue «Clear»): if the current item is not `Origin::Mix` → `dismiss()`, and in
    `Active` `inner.mix = None`.
  - After every `edit_queue`: `Active`, context not `Mix`, current item not `Origin::Mix`, `mix_items_ahead() == 0` →
    `inner.mix = None`, `dismiss()` (so `top_up` stops refilling).
  - `mix_accept_chip`: `kept` = every item `replace_upcoming_mix` keeps (index ≤ current or origin ≠ `Mix`), not only
    the played ones — no album or user track comes back in a chip page (also right for plain mixes).
  - `reset()` in `play_tracks`, `start_mix_from` (and 011's `play_seeds`/`start_blend`), `restore_snapshot`.
  - `QueueView.autoplay_seed: Option<TrackId>` (`#[ts(optional)]`, `#[serde(skip_serializing_if = "Option::is_none")]`):
    the `MixSession` seed when the context is not `Mix`. `QueueView` is `Serialize` only.
  - The phase is not saved: a restored queue with a `MixSession` is a mix, one without starts `Idle`.
- `crates/sync/src/radio_mix.rs` (011's module): `pub const MAX_EMPTY_PAGES: usize = 2`;
  `pub async fn after_queue<S: RadioSource>(src, http, db, covers, seed: &TrackId, queued: &[TrackId], source_of) ->
  Result<MixPage, BlendError>` — `start` for one seed with `Avoid` pre-filled from `queued` (ids, sources, library
  keys; the seed is in `queued`); while the admitted list is empty and a continuation exists, at most
  `MAX_EMPTY_PAGES` `radio_more` reads; nothing admitted → `BlendError { kind: NoRadio }`; errors map as in `start`
  (`Offline` for network, `Auth`). Chips and the cursor come from the last page read.
- `crates/session/src/commands/mix.rs` (PC): `pub fn autoplay(st: &Arc<Session>, req: AutoplayRequest)`: no account →
  `autoplay_failed(gen, false)`, no network call; else spawns `tokio::time::timeout(AUTOPLAY_TIMEOUT,
  radio_mix::after_queue(&*st.yt, …, &req.seed, &player.queued_ids(), &|id| st.audio…))` → `autoplay_accept` in
  `blocking`; `Offline` or elapsed → `autoplay_failed(gen, true)`; `Auth` → `yt_error` path (`auth_failed`) +
  `autoplay_failed(gen, false)`; other → `autoplay_failed(gen, false)`. No toast, no `PLAY_REQUESTS`.
- `crates/session/src/events.rs`: `PlayerEvent::AutoplayDue(req) => mix::autoplay(st, req)`.
- `crates/session/src/net.rs` `set_online(true)`: also `player.autoplay_retry()` (via `running_player`).
- `crates/session/src/commands/player.rs` `queue_clear`: `autoplay_dismiss()` before `clear_upcoming`.
- `crates/session/src/commands/settings.rs`: `Prefs.autoplay: bool`, `true` in `Default` (old stored prefs read `true`
  through the struct's `serde(default)`); `apply_engine` → `player.set_autoplay(self.autoplay)`.
- `crates/player/tests/shutdown.rs`: its exhaustive `match` on `PlayerEvent` gains the arm.
- `ui`:
  - `ui/src/lib/stores/queueRows.ts` (new, pure): `queueRows(items, context, autoplaySeed)` → rows (entries plus one
    `{ kind: "divider", title: string | null }` before the first `origin === "mix"` item when `context.kind !== "mix"`;
    title = the seed's track title from `items`, else `null`) and `toQueueIndex(row)` / `toRow(index)` for drag, the
    current row and `scrollToIndex`.
  - `ui/src/lib/ui/QueuePanel.svelte`: renders `shown` through `queueRows`; the divider row (same `ROW` height, not
    draggable, not a drop slot, `role="separator"`, key `-1`); chips as today (shown whenever `view.chips`).
  - `ui/src/screens/Settings.svelte` (Playback): `Switch` «Autoplay» with its hint.
  - i18n: `ui/src/lib/i18n/{en,ru,uk}/base.ts` `queue.autoplayFrom(title)`, `queue.autoplay`;
    `ui/src/lib/i18n/{en,ru,uk}/screens.ts` `settings.playback.autoplay`, `settings.playback.autoplayHint`.
    en «Autoplay» / «When an album or playlist ends, a mix from its last track plays on. Needs a YouTube Music
    account.»; ru «Автопродолжение» / «Когда альбом или плейлист закончится, играет микс по его последнему треку.
    Нужен аккаунт YouTube Music.»; uk «Автопродовження» / «Коли альбом чи плейлист закінчиться, грає мікс за його
    останнім треком. Потрібен акаунт YouTube Music.»; divider en «Up next: mix from {title}» / «Up next: mix», ru
    «Далее: микс по «{title}»» / «Далее: микс», uk «Далі: мікс за «{title}»» / «Далі: мікс».
  - ts-rs bindings `QueueView.ts`, `Prefs.ts` regenerated; `ui/src/lib/ipc/mock.ts`: `prefs.autoplay`, a mock queue
    with an album part and a mix part.

## Rules

- Due ⇔ `enabled && !is_mix && repeat == Off && active && remaining ≤ AUTOPLAY_AHEAD && phase == Idle &&
  last.is_some()`. A restored paused queue fetches nothing until Play.
- Seed = the last queue item (play order). With shuffle this is the last track to play; with user items at the end,
  the last of them.
- Fresh tracks = `after_queue`'s page (no queue id, no clip→audio pair, no same-song twin) minus ids the player
  already has (`continue_from`). Non-empty → `Active`. Empty → `Failed { retry: false }`.
- `failed(gen, network)` → `Failed { retry: network }`; `retry` fires at most once per queue.
- Waiting: set only by `queue_ran_out` in `Loading`; cleared by `reset`, `dismiss`, accept, failure. While waiting the
  status is `Loading`; a `Started` of any track (the owner jumped) clears it.
- Repeat all/one: never due; switching repeat off re-checks. An appended mix stays when repeat is switched on later.
- «Next» on the last track while `Loading`: unchanged (nothing happens).
- After `Active`, the regular `MixSession` path takes over (`top_up` on `QueueChanged`, chips, «mix:offline» with the
  local fallback when the mix itself runs dry later).
- Events: one `AutoplayDue` per queue (plus at most one retry); no extra `State` emits besides the waiting `Loading`.

## Android tag

The phone pins every `mixtape-*` crate to one tag (now `v0.9.0`; PC is at `v0.9.4`). This feature changes
`mixtape-player` (autoplay, `PlayerEvent::AutoplayDue`, `QueueView.autoplay_seed`, the shuffle and chip rules) and
`mixtape-sync` (`radio_mix::after_queue`); the session and UI parts are PC-only. The phone needs the first PC tag that
ships both (planned `v0.10.0`, shared with 011 if they ship together) and bumps all `mixtape-*` deps together (skill
`core-release` in `../mixtape-android`). `PlayerEvent` gains a variant: the phone's exhaustive `match` in
`src-tauri/src/events.rs` must add the arm (025's first task).

## Constitution

I: no new thread or timer in the core (the shell's timeout bounds the wait); one event per queue end; the decision is
a few comparisons under the existing lock. II: one divider row and one switch; states: off, loading (nothing shown, or
the player's loading state at the very end), appended (divider), failed (as today). III: offline the album ends as
today. IV: only `radio`/`radio_more` through `yt`. V: no dependency; the logic sits in the shared crates so the phone
has no copy; the radio fetch is 011's path. VI: not touched.

## Risks

- R1: the radio of the last track often starts with that track or its album version: covered by `Avoid` (id, source,
  twin) and the 2 extra pages.
- R2: a very short last track with a slow network: covered by requesting one track early and by waiting in `Loading`.
- R3: phone with the screen off: `Loading` keeps `Snapshot.active` true, so the service, the Wi-Fi lock and audio focus
  stay; 025 checks it live.
- R4: 011 and 013 both touch `radio_mix.rs`, `mix.rs`, `player.rs`, `QueueView`: 013 core starts after 011 core merges
  (or owns the subset, see Dependency).

## Tests

- `crates/player/src/autoplay.rs`: `due` truth table (disabled, mix context, mix session, repeat Off/All/One, Playing /
  Buffering / Loading vs Paused / Idle, remaining 0/1/2, each phase, no last item); `begin` twice → second `None`;
  `reset` bumps the generation, `accepts(old)` false; `failed(network)` → one `retry`, a second `failed(network)` →
  no retry; `failed(other)` → no retry; `dismiss` then `due` false; `ran_out` only in `Loading`; `take_waiting` once.
- `crates/player/src/mix.rs`: `continue_from` skips queued ids and the seed, keeps page order, an empty result when the
  page is all queued, later `accept_more` still skips them.
- `crates/player/src/queue.rs`: shuffle on in an album queue with mix items keeps the mix items last and in order;
  shuffle off restores the album order with the mix after it; in a `Mix` context shuffle still shuffles everything
  ahead; `mix_items_ahead` counts only upcoming ones.
- `crates/player/src/player.rs` (test sink, fake streams, temp db, as the existing tests; no sound): 5-track album →
  one `AutoplayDue { seed: t5 }` when t4 starts; repeat all/one → none; repeat switched off on t5 → due at once;
  album of 1 track → due on its `Started`; double trigger (t4 `Started` twice, an edit, a repeat toggle while
  `Loading`) → one event; accept appends `Origin::Mix` and lines up the first as the successor of t5
  (`pending_next`/`next_request`), context kept, `autoplay_seed == t5`, `remaining()` grows; page arrives after t5
  ended → status was `Loading` (never `Idle`) and the first mix track starts; paused while waiting → loaded paused,
  not playing; failure while waiting → `Idle`, queue unchanged, no `PlayerEvent::Error`; last track fails to load with
  the mix appended → plays the mix; with autoplay `Loading` → waits; with autoplay failed → `Idle`; «next» on t5 while
  `Loading` → nothing; «Play next» near the end goes before the mix; removing every upcoming mix item while t5 plays →
  `mix()` is `None`, later end `Idle`, no further `AutoplayDue`; removing them while a mix item plays → session kept;
  `autoplay_dismiss` in `Loading` → the late page is dropped; `play_tracks` while loading → the late page is dropped
  (`Stale`); page of only known ids → `Failed`, nothing appended; disabled → nothing; restored paused queue on its last
  track → nothing until `play()`; sleep «until end of track» on t5 while `Loading` → `Idle` after t5, the page is only
  appended; chip switch after autoplay → album tracks ahead are not in the chip's fresh tracks.
- `crates/player` serde: `QueueView` with `autoplay_seed: None` has no `autoplaySeed` key.
- `crates/sync` `radio_mix::after_queue` (fake `RadioSource`, temp db): queue ids dropped; a clip of a queue track
  (via `source_of`) dropped; «Song (Official Video)» twin of a queue track dropped; a live version kept; first page all
  queue tracks → reads page 2; pages 1–3 all queue tracks → `NoRadio` after exactly 3 calls; no continuation →
  `NoRadio`; network error → `Offline`; auth → `Auth`.
- `crates/session`: `Prefs` JSON without `autoplay` reads `true`; `Prefs::default().autoplay`; `autoplay` without an
  account calls `autoplay_failed` without a network call (fake source seam); `queue_clear` dismisses.
- `ui` (vitest): `queueRows` — no divider in a mix context, none without mix items, divider before the first mix item
  with the seed's title, `null` title when the seed is not in the queue, user items before the mix stay above the
  divider, `toQueueIndex`/`toRow` round-trip around the divider, the divider is never a drag source or target; the
  Settings switch reads and writes `prefs.autoplay`.
- After merge (once): workspace build, clippy, tests; mutation check of `autoplay.rs`, `continue_from`,
  `shuffle_upcoming`, `after_queue`.
- Live, owner: SC-004 on the PC; the phone's in 025.
