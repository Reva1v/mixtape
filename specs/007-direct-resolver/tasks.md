# Tasks: Direct stream links first on the PC, yt-dlp as the safety net

**Input**: [spec.md](spec.md), [plan.md](plan.md)

Every task that adds behaviour adds its tests in the same task, edge cases included; tests never go online, open
windows or play audio. Agents check only their own crates (`cargo check -p` / `cargo test -p`); the workspace gates
run once after the merge. Tasks marked **owner** are live checks the owner runs himself.

## Phase 1: Foundation in `mixtape-yt` (blocking)

- [x] T001 [P] `crates/yt/src/visitor.rs` + `pub mod visitor`: `Visitor` ported from mixtape-android with the same
  behaviour, and `VisitedDirect` (ensure visitor → clients → on `RateLimited` one refresh and one more round). Tests:
  10 concurrent `ensure` fetch once; a bot check refreshes once per generation, a second bot check of the same
  generation does not; no refresh within 60 s of the last fetch; a failed fetch leaves `None` and the resolve still
  asks the clients; `VisitedDirect` with the local fake API: bot check then `OK` gives the stream after one refresh (US1, US2)
- [x] T002 [P] `crates/yt/src/resolver.rs`: `YtdlpRun`, per-id record in `run_batch`, `served_by`, dropped with the
  cache entry; no other behaviour change. Tests with the fake `yt-dlp.cmd`: signed success → `Signed`; signed failure
  rescued anonymously → `Anonymous`; anonymous-first window → `Anonymous`; no cookies → `Anonymous`; `invalidate`
  and `clear_cache` forget it; a failed id has none. Existing resolver tests pass unchanged (US2, US3)
- [x] T003 `crates/yt/src/chain.rs` + `pub mod chain`: `Way`, `ChainMode`, `DirectHealth`, `Memo`, `pick_error`,
  constants. Tests: health at 2 strikes no pause, at 3 paused, a success between strikes resets, `allows` false at
  15 min − 1 s and true at 15 min; memo keeps 2,000, the 2,001st drops the oldest, re-adding refreshes position;
  `pick_error` for Tool / Parse / no-data vs direct `Unavailable`, `Auth` always wins, direct `RateLimited` never
  replaces a yt-dlp reason, no direct error → yt-dlp's (US2)

## Phase 2: US1 + US2 — the chain (P1)

- [x] T004 `crates/yt/src/chain.rs`: `DirectTier`, `FallbackTier` (impls for `VisitedDirect` and `StreamResolver`),
  `ChainResolver` with `Resolve` (`resolve_one`, `resolve_batch` over every id, `cached`, `invalidate`), in-flight
  sharing, at most 3 direct resolves at a time, `set_mode`, `last_served`, `way_of`, the info log line. Tests with
  fake tiers: direct ok → fallback not called; each direct error kind (RateLimited, Unavailable, no direct URL,
  Network, Parse) → fallback, its answer returned; fallback success → memo + strike; fallback failure → neither;
  memo id skips direct; 3 strikes → next ids skip direct, after 15 min (injected clock) direct is asked again;
  `YtdlpOnly` → zero direct calls; batch of 7 with 2 direct failures → one fallback call with those 2, results in
  input order; duplicate ids in a batch answered once each; two concurrent `resolve_one` of one id → one direct call;
  empty batch → empty result; `invalidate` reaches both tiers; refused link at 119 s → memo + strike, at 121 s →
  neither; `cached` returns a fresh entry from either tier and nothing stale; `set_mode` while a resolve waits on direct does not change
  that resolve, the next one follows the new mode; `last_served` / `way_of` for direct, signed and anonymous (US1, US2, US3)
- [x] T005 `crates/yt/src/chain.rs` (integration test module): real `VisitedDirect` against the local fake API and
  real `StreamResolver` with the fake `yt-dlp.cmd`: an `OK` player answer → yt-dlp not run and the batch hook not
  fired; `LOGIN_REQUIRED` on every client → yt-dlp run once, hook fired once with no failed ids (US2, US4)
- [x] T006 [P] `crates/yt/examples/chain_probe.rs`: the probe from the plan; it must build
  (`cargo build -p mixtape-yt --example chain_probe`); agents do not run it (FR-011)

## Phase 3: Wiring in the session (P1)

- [x] T007 `crates/session/src/streaming.rs`: `StreamCache` over `Arc<dyn Resolve>`; the prefetch window uses
  `resolve_batch`; `refresh_url` retargets only on the same itag, else fails the active download. Tests: same itag
  retargets; another itag fails with a reason and the next `open` starts a new download; a fake resolver sees the
  whole window in one `resolve_batch` call (US1, edge case «same format»)
- [x] T008 `crates/session/src/state.rs`, `commands/settings.rs`: `Session.streams` built as in the plan (plain HTTP
  client, cookie-less `InnerTube` for the visitor), streaming and `Downloader` use it, `Session.resolver` unchanged
  for updates, cookies and imports; `Prefs.stream_links` with `#[serde(default)]`, applied in `apply_playback`;
  command `stream_links_status`, ts-rs export. Tests: prefs JSON from 0.8.1 (no field) → `Auto`; round trip of both
  values; status maps `Served` of each way and `None` (US3)

## Phase 4: US3 — Settings (P2)

- [x] T009 `src-tauri/src/lib.rs`: register `stream_links_status`. `ui/src/screens/Settings.svelte` (Playback):
  «Stream links» select and the last-way line, refreshed when Settings opens; `ui/src/lib/i18n/{en,ru,uk}`: the
  strings. Vitest: the line for direct with a client name, yt-dlp signed, yt-dlp anonymous, nothing yet; the select
  sends `streamLinks` through `prefs_set` (US3)

## Phase 5: Polish and checks

- [x] T010 Workspace gates after the merge: `cargo clippy --workspace -- -D warnings`, `cargo test --workspace`,
  `svelte-check`, vitest; then skill `clean-cache` (dry run first)
- [X] T011 (closed by the owner 2026-12-25) **owner** `chain_probe` on 10 public tracks, own upload, age-restricted, Premium-only, region-blocked and a
  deleted id, with `--cookies`; SC-003: ≥ 9/10 public served directly, median direct time ≤ ⅓ of yt-dlp's; every
  range GET answers 200/206 (R1)
- [X] T012 (closed by the owner 2026-12-25) **owner** live: with the account connected, those tracks play; the log shows the way per track; with
  «yt-dlp only» they play as in 0.8.x (SC-004); a yt-dlp update check still answers in Settings → Updates (US4)
- [x] T013 Release: PC minor version and Droplet Island (`scripts/release.ps1`, island included: R4); the Android app
  needs nothing
