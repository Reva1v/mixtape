# Plan: Direct stream links first on the PC, yt-dlp as the safety net

Spec: [spec.md](spec.md). Builds on mixtape-android 005 (`DirectResolver`, `clients.json`, its `visitor.rs`) and on
the yt-dlp resolver of 001 with the fixes of 0.4.3–0.4.5 (`.specify/bugs/ytdlp-page-reload`), spec 003 and its
`auto-update.md`.

## Interfaces

- `crates/yt/src/visitor.rs` (new, `pub mod visitor`): `Visitor`, ported from `mixtape-android/src-tauri/src/visitor.rs`
  with the same behaviour: `Visitor::new(fetch: Box<dyn Fn(TrackId) -> FetchFuture>)`, `from_innertube(Arc<InnerTube>)`,
  `current()`, `ensure(id)` (fetch once however many resolves wait), `refresh_after_bot_check(seen_generation, id)`
  (at most once per `REFRESH_AFTER = 60 s`). `VisitedDirect { direct: DirectResolver, visitor: Arc<Visitor> }`:
  `resolve(id) -> Result<(ResolvedStream, String)>`: ensures a visitor, asks the clients, on `RateLimited` refreshes
  the visitor once and asks again.
- `crates/yt/src/resolver.rs` (`StreamResolver`, behaviour unchanged):
  - `pub enum YtdlpRun { Signed, Anonymous }`; `run_batch` records, per id that succeeded, which kind of run gave it.
  - `served_by(&self, id) -> Option<YtdlpRun>`; the record is dropped with the cache entry (`invalidate`,
    `clear_cache`, stale entries in `cache_put`).
- `crates/yt/src/chain.rs` (new, `pub mod chain`):
  - `pub enum Way { Direct { client: String }, Ytdlp(YtdlpRun) }`, `Display` for logs (`direct:Android VR 1.61`,
    `ytdlp:signed`, `ytdlp:anonymous`); serde + ts-rs for the status command.
  - `pub enum ChainMode { Auto, YtdlpOnly }` (default `Auto`).
  - Two seams so the chain is tested without HTTP or processes:
    `trait DirectTier { resolve(id) -> Result<(ResolvedStream, String)>; cached(id); invalidate(id) }` for
    `VisitedDirect`, and `trait FallbackTier { resolve(ids) -> Vec<(TrackId, Result<(ResolvedStream, YtdlpRun)>)>;
    cached(id); invalidate(id) }` for `StreamResolver` (uses `resolve` + `served_by`).
  - Pure helpers: `DirectHealth { strikes, paused_until }` with `allows(now)`, `strike(now)`, `success()`;
    `Memo` (track → added at, cap `MEMO_CAP = 2_000`, oldest dropped); `pick_error(direct: Option<YtError>, ytdlp:
    YtError) -> YtError`.
  - `ChainResolver::new(direct: Arc<dyn DirectTier>, fallback: Arc<dyn FallbackTier>)`, `set_mode`, `mode`,
    `last_served() -> Option<Served { track_id, way, at_ms }>`, `way_of(id) -> Option<Way>`.
  - `impl Resolve for ChainResolver`: `resolve_one`, `cached` (either tier, fresh only), `invalidate` (both tiers,
    plus the refused-link rule), and `resolve_batch` resolving **every** id (the default resolves only the first).
  - Constants: `DIRECT_STRIKES = 3`, `DIRECT_PAUSE = 15 min`, `REFUSED_WITHIN = 120 s`, `DIRECT_CONCURRENCY = 3`.
- `crates/yt/examples/chain_probe.rs` (new): `cargo run -p mixtape-yt --example chain_probe -- [--ytdlp <exe>]
  [--deno <exe>] [--cookies <cookies.txt>] <videoId>…` (defaults: `src-tauri/binaries/yt-dlp-x86_64-pc-windows-msvc.exe`
  and the deno next to it). Per id: each direct client alone (time, itag, size, lifetime), yt-dlp anonymous and, with
  `--cookies`, signed (time, itag), the chain's choice, then a 64 KiB range GET of the chosen URL (status, bytes,
  time). Ends with a table: served directly n/N, median time to a link per way. Reads bytes only; plays nothing.
- `crates/session`:
  - `Session.streams: Arc<ChainResolver>` (new field) next to `Session.resolver: Arc<StreamResolver>`, which stays for
    yt-dlp-only users: updates (probe, override, batch hook), cookies (`account.rs`), SoundCloud/Bandcamp imports.
    Built in `Session::init` from `DirectResolver::new(<plain reqwest client, no cookie store>,
    parse_clients(DEFAULT_CLIENTS), "ru", "RU")`, a `Visitor::from_innertube` over a second `InnerTube` that never
    gets cookies, and `resolver.clone()`.
  - `streaming.rs`: `StreamCache` holds `Arc<dyn Resolve>` (the chain); the prefetch window uses `resolve_batch`;
    `refresh_url` retargets the fill only when the fresh stream has the same itag as the active one, otherwise it
    fails the active download so the track starts over (no two formats in one sparse file).
  - `Downloader::start` gets `streams.clone()` instead of `resolver.clone()` (it already takes `Arc<dyn Resolve>`).
  - `Prefs.stream_links: StreamLinks { Auto, YtdlpOnly }` (`#[serde(default)]`, old prefs read as `Auto`), applied in
    `Prefs::apply_playback` (on start and on `prefs_set`) via `st.streams.set_mode`.
  - Command `stream_links_status() -> StreamLinksStatus { mode, last: Option<Served> }` (ts-rs export).
- `src-tauri/src/lib.rs`: registers `stream_links_status`.
- `ui`: Settings → Playback: a `Select` «Stream links» (Automatic / yt-dlp only) and a hint line «Last track: direct
  link (Android VR 1.61)» / «… yt-dlp with the account» / «… yt-dlp without the account» / nothing yet; strings in
  `en`, `ru`, `uk`.

## Rules

- Order per id: chain cache → per-id memo or direct pause or `YtdlpOnly` → straight to yt-dlp; else direct, then
  yt-dlp for whatever direct could not serve. A batch sends all its direct failures to one `FallbackTier::resolve`
  call (yt-dlp then batches by 5 as today). At most `DIRECT_CONCURRENCY` direct resolves at a time.
- Every direct error falls through (FR-002). After a fallback success: the id joins the memo and the health gets a
  strike; a direct success resets the strikes. `DIRECT_STRIKES` strikes in a row pause direct for `DIRECT_PAUSE`.
  A fallback failure adds neither (offline must not pause direct).
- Refused link: `invalidate(id)` on a URL the chain got from direct less than `REFUSED_WITHIN` ago puts the id in the
  memo and adds a strike. Older URLs are ordinary expiry: the next resolve tries direct again.
- Concurrent resolves of one id share one chain run (an in-flight map with `watch` channels, like `StreamResolver`).
- `pick_error`: yt-dlp's error, unless it is `Tool`, `Parse` or «no data» and direct gave `Unavailable` with YouTube's
  reason; `Auth` from yt-dlp always wins (the account UI reacts to it).
- Log: one `info!(id, way, ms, "stream link")` per resolved id; `info!` when the direct pause starts and ends;
  direct failures per client stay at `debug` (as in `DirectResolver`).
- The setting changes `mode` atomically; a resolve already running keeps its decision.
- The batch hook stays inside `StreamResolver::run_batch`, so updates see exactly the yt-dlp runs (FR-008).

## Constitution

I: an uncached track no longer waits for a yt-dlp + deno process start; no new process or thread, the memo is capped
(≈2,000 short entries). II: the choice and the status are one row in Settings, no new screen. III: unchanged.
IV: all YouTube logic stays in `mixtape-yt` (`chain`, `visitor`); session only wires it; a broken client is fixed in
`clients.json`. Direct requests are per track, at most 3 at a time; downloads keep their pacer. V: no new dependency;
`Visitor` moves from the phone repo into the shared crate (one source). VI: client parameters come from ReVanced
(GPL-3.0), already noticed for 005.

## Risks

- R1: direct URLs may be refused by googlevideo from a desktop IP or throttled after a while (tests cannot see it).
  Covered by the refused-link rule, the pause, the «yt-dlp only» setting and the probe's range GET.
- R2: YouTube breaks all direct clients at once: every uncached track pays one failed round (≈4 requests) before
  yt-dlp until 3 strikes pause direct; a `clients.json` change and a release fix it.
- R3: the update rollback (003) sees far fewer yt-dlp runs, and they are the hard tracks; its counter compares with the
  previous exe on the same ids, so the decision stays fair, just slower.
- R4: Droplet Island builds the same `Session`: it switches to direct links with the tag that ships this; release the
  island with it (`scripts/release.ps1` without `-NoIsland`).
- R5: the Android repo keeps its own `visitor.rs` until it moves to the shared one (optional, later tag).

## Tests

- `visitor`: concurrent `ensure` fetches once; a bot check refreshes once per generation; no refresh within 60 s of a
  fetch; a failed fetch leaves `None` and the resolve still runs.
- `resolver`: `served_by` for a signed success, an anonymous rescue, an anonymous-first run, the cookie-less case;
  cleared by `invalidate` and `clear_cache` (fake `yt-dlp.cmd`, existing helper).
- `chain` pure: health at 2 strikes (no pause), 3 (pause), success in between resets, pause over at exactly 15 min;
  memo at 2,000 and 2,001 (oldest dropped), re-adding moves to newest; refused at 119 s vs 121 s; `pick_error` matrix
  (Tool/Parse/no-data vs direct Unavailable, Auth always, Network vs Network, no direct error).
- `chain` with fake tiers: direct ok → fallback never called; each direct error kind (RateLimited, Unavailable,
  no-direct-url, Network, Parse) → fallback; memo skips direct; pause skips direct and ends; `YtdlpOnly` sends no
  direct call; batch of 7 with 2 direct failures → one fallback call with exactly those 2, results in input order,
  duplicates in input answered once; two concurrent resolves of one id → one direct call; `invalidate` reaches both
  tiers; `cached` from either tier; `last_served` and `way_of` per way.
- Integration (real tiers): `DirectResolver` against the local fake API + `StreamResolver` with fake `yt-dlp.cmd`:
  direct `OK` answer → yt-dlp not run, batch hook not fired; `LOGIN_REQUIRED` → yt-dlp run once, hook fired once.
- `session`: old prefs JSON without `streamLinks` reads `Auto`; `refresh_url` with the same itag retargets, with a
  different itag fails the active download.
- `ui`: the status line wording for each way and for «nothing yet» (vitest).
- Live, owner: `chain_probe` on 10 public tracks plus own upload, age-restricted, Premium-only, region-blocked and a
  deleted id; then play those in the app with the account connected, and once with «yt-dlp only».
