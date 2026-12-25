# Plan: «О треке» on the PC

Spec: [spec.md](spec.md), «The PC». Parser: done (`mixtape_yt::related`). Reference: `../mixtape-android/src-tauri/src/related.rs`,
`src/lib/related.ts`, `src/components/{TrackRelated,RelatedRows}.svelte`.

## Decisions

- **P1 — shared logic goes to `crates/sync/src/related.rs`.** The phone already depends on `mixtape-sync`, which has `yt`,
  `ts-rs` and `CoverJob`. `yt` would mix UI types into the YouTube boundary; a new crate is not worth it. Moved: view types,
  `to_page`, cache, `web_url`. Shells keep only the command, their error mapping and their cover fetching. The PC leaves the
  phone repository alone; its later step is to bump the tag, delete the copies and export the bindings from the shared types.
- **P2 — one cache, in Rust.** The UI keeps none: a cached answer comes in a few ms, before the delayed skeleton, and
  `restoreScroll` (App.svelte) already waits for content to grow. An entry holds the page and its cover jobs, so a hit
  also restores covers the cleanup removed.
- **P3 — two new commands only.** A row's song may be missing from the library, so every action first calls the existing
  `link_track` (returns the stored row or reads and stores it), then the existing player call. A row click uses
  `player.mixSeeds([id])` (`mix_start_seeds`): the song starts at once, also without an account, radio or network for the
  mix. `mix_start` would refuse without an account.
- **P4 — `isYtmTrack` decides «nothing to ask»**, not the phone's `local` prefix: the PC also has `sc…` and `bc…` ids. Rust
  uses `mixtape_library::likes::is_youtube_track`.
- **P5 — `layout.side: "lyrics" | "about" | null` replaces `layout.lyrics`.** One value, so both can never be open and the
  column follows `side !== null`. Not saved; reset when the player opens, as today.
- **P6 — the switch belongs to the panel, not to either content**: `FullscreenPlayer` draws it at `top-[18px]`, 32 px high,
  centred in the right half. The lyrics' LRCLIB bar sits there today; it moves to `top-[58px]`, plain lyrics start lower
  (`padding-top: 104px`). This moves an existing control and is visible to the owner.
- **P7 — the page's route carries its header** (`title`, `artist`, `coverKey`): menu and rows know them, so the header is
  there on the first frame, also offline, with no request.
- **P8 — `open_url` takes any web address**, like the phone, because sources vary. It accepts only `http(s)://` without
  spaces or control characters. `mixtape_win::open_url` today takes lowercase `https://` only; it learns `http://` (YouTube
  sends the licence link that way) and any letter case.

## Contract (fixed; both agents build against it)

```rust
// crates/session/src/commands/related.rs
#[tauri::command] pub async fn track_related(state: St<'_>, id: TrackId) -> CmdResult<RelatedPage>;
#[tauri::command] pub async fn open_url(url: String) -> CmdResult<()>;
```

| Command | Args | Answer | Errors (`AppError.kind`) |
| --- | --- | --- | --- |
| `track_related` | `{ id }` | `RelatedPage`; the empty page for a non-YouTube id (no request) or when YouTube has no page | `network` offline; others as `YtError` maps |
| `open_url` | `{ url }` | `null` | `invalid` not a web link; `internal` Windows refused |

Permissions: `mixtape:allow-track-related`, `mixtape:allow-open-url`. Covers arrive after the answer through the existing
`covers:ready` event. No event of its own. `related` never needs `need_catalog`: it works signed out.

Types: the phone's, names and JSON unchanged (camelCase, absent instead of null): `RelatedPage`, `RelatedRow`, `BadgeView`,
`BadgeKind`, `PlaylistCardView`, `ArtistCardView`, `AlbumCardView`, `MoreFromView`, `DetailsView`, `AboutView`, `LinkRun`.
Task P01 puts their generated `.ts` files in place before the agents start.

```rust
// crates/sync/src/related.rs (pub mod related)
pub fn to_page(r: TrackRelated, current: &TrackId) -> (RelatedPage, Vec<CoverJob>);
pub const CACHE_MAX: usize = 20;
#[derive(Clone)] pub struct Entry { pub page: RelatedPage, pub covers: Vec<CoverJob> }
pub struct RelatedCache(/* Mutex<Vec<(Key, Entry)>> */);     // least recently used goes first
impl RelatedCache {
    pub const fn new() -> Self;
    pub fn look(&self, id: &TrackId, lang: Lang) -> Look;    // one lock: no gap between «is it there» and «take it»
    pub fn keep(&self, id: &TrackId, lang: Lang, entry: Entry); // only pages can be kept, never an error
}
pub enum Look { NotYoutube, Cached(Entry), Ask }
pub fn web_url(url: &str) -> Option<&str>;
```

`track_related`: take `lang()` once → `look` → on `Ask` `st.yt.related(&id)` (error through `catalog::yt_error`) → `to_page` →
`keep` → on a page, new or cached, `spawn_covers` with a ticket of its own `SearchGate` (a search must not abort it).

## Interface

- `ui/src/lib/ui/related.ts` — pure, ported from the phone's `related.ts` with its tests: `sections`, `playlistLine`,
  `artistLine`, `albumLine`, `rowLine`, `badgeText`, `detailsLines`, `stateFor`. `columns` is not needed (CSS grid).
- `ui/src/lib/stores/related.svelte.ts` — `class RelatedView { state; page; error; load(id, lang); retry() }`, one per shown
  view, newest request wins. `state`: `loading | ready | offline | error | empty | local`.
- `ui/src/lib/ui/relatedActions.ts` — `withTrack`, `playRow`, `queueRow`, `relatedMenu`. `playRow` numbers its clicks: a
  slower earlier `link_track` never starts its song over a later one.
- `ui/src/lib/ui/AboutTrack.svelte` — `{ id, variant: "panel" | "page" }`: the sections and all states, used by both places.
- `ui/src/lib/ui/RelatedRows.svelte` — Home's row carousel: `grid-rows-4 grid-flow-col`, columns `min(320px, 100% - 40px)`.
- `ui/src/screens/About.svelte` — `CollectionHeader` over `AboutTrack variant="page"`.
  Owner, 2026-12-26: a common page left half the window empty, so it looks as the full-screen player with the panel open: the
  cover's backdrop, the song on the left standing still, the lists on the right. Under 760 px the song is a header on top.
- The equalizer beside the player (owner, 2026-12-26): a third tab of the side panel instead of the floating window; its button
  is a setting, `Prefs.fullscreen_eq`, off by default; «E» opens it anyway. `ui/src/lib/ui/playerSide.ts` holds the rule.
- The player bar's buttons are the listener's choice (owner, 2026-12-26): the last item of «⋯» opens a list with a switch per
  action; `Prefs.bar` keeps only the differences from the defaults (`barActions.ts`). The equalizer is in «⋯» by default. What
  does not fit a narrow window goes to «⋯» by itself. The volume always stays; the island keeps its fixed set.
- Route `{ name: "about"; id: string; title: string; artist: string; coverKey?: string }`.

Cards: the existing `Card` with `dragScroll`, 144 px wide in the panel, 176 px on the page.

### Motion

| Change | Motion |
| --- | --- |
| Panel opens or closes, either content | today's lyrics motion: `pop` x 48, `springs.smooth`; column and vignette 650 ms |
| Text ↔ About | contents are stacked in one box and cross-fade (`fadeSpring`); the pill moves by `transform` |
| Track changes, loading → ready, error → loading | the same cross-fade; each state is its own layer keyed by track and state |
| Skeleton | appears after 150 ms, same row and card sizes as the content |
| «Ещё» / «Свернуть» | the text's height on `springs.smooth`; it is the last section, only the source line moves |
| Page opens, back | the app's `enter` |

In the panel each layer has its own scroller: the old one fades where it stood, the new one starts at the top. On the page
the layers share a grid cell and `<main>` scrolls. The playing mark lies over the cover, so it changes no size.

### Narrow

Right half: 470 px at 940, 450 px in the island's 900 px frame; about 370 px of content after today's paddings (`pl-4 pr-16`).
The switch ends left of the caption buttons (940 − 136) and of the island's close button. Content starts at 62 px and fades
under the switch by a mask, no backdrop blur (WebView2 blinks). The page uses `narrow:` as the other pages do.

### Texts (`related.ts` in en, uk, ru)

The phone's file, with these changes: drop `back`, `loading`, `retry`, `queue`, `queued` (use `common.retry`,
`track.addToQueue`, `trackMenu.queued`); add

| Key | en | uk | ru |
| --- | --- | --- | --- |
| `title` (menu, page, `aria-label`) | About the track | Про трек | О треке |
| `tabs.lyrics` | Lyrics | Текст | Текст |
| `tabs.about` | About | Про трек | О треке |
| `tabs.label` (the switch) | Beside the player | Поруч із плеєром | Рядом с плеером |
| `local` | YouTube Music has no information about this file | YouTube Music не має інформації про цей файл | У YouTube Music нет информации об этом файле |

### Mock

`scene=about` (full-screen player, panel on «О треке») and `scene=aboutpage`; with either, `about=few|empty|offline|error|slow|local|long`
(default: all seven sections). `offline` answers after «Повторить». Data in `mockRelated.ts`, invented names only.

## Constitution

I: no work until opened; one request pair per page; lists are at most about 20 items. II: all states, keyboard, hidden behind
a click. III: reading stores nothing; offline has its own state. IV: YouTube stays in `yt`; `sync` sees only its types.
V: no new dependency or crate. VI: nothing from Liner. No deviation.

## Risks

- The island shows «not allowed» if its capability file is not updated in the same release (M04).
- `ANDROID_MUSIC` may stop answering: the parser's web fallback gives the lists without badges and details.
- `mixSeeds` shows its «connect the account» toast on each row click of a signed-out user; accepted, it is today's wording.
- The graph index does not cover this worktree; file references here were read from the source.
