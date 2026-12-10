# Bug Assessment: an older Mixtape will not start after a newer one moved the shared library

- **Slug**: newer-library-blocks-start
- **Created**: 2026-12-10
- **Source**: pasted text (owner's screenshot of the error box)
- **Verdict**: valid
- **Severity**: high

## Report (verbatim or summarized)

Owner, 2026-12-10, with a screenshot of a Windows box titled «Mixtape»: «Вашу библиотеку обновила более
новая версия Mixtape. Установите последнюю версию с github.com/Reva1v/mixtape/releases.» — «что это?
такого не должно быть, у меня должна открыться старая версия и я смогу внутри обновится».

## Symptom

Mixtape and Droplet Island share one library database. Once the newer of the two (Island 1.24.18 with
Mixtape 0.10.0) applies migration 012, the older Mixtape shows the box and exits, so it never reaches
its own updater. Expected: the old version opens and offers the update from inside.

## Reproduction

1. Run Mixtape 0.9.4 (schema 11) and Droplet Island 1.24.18 (Mixtape 0.10.0, schema 12) on one profile.
2. Let the newer one open the library: `user_version` becomes 12.
3. Start Mixtape 0.9.4: the box appears and the process exits with code 1.

## Suspected Code Paths

- `crates/library/src/db.rs:refuse_newer()` — any `user_version` above the build's last migration is
  `Error::TooNew`, also when the newer migrations only added tables (012 only adds `discover_verdicts`).
- `src-tauri/src/lib.rs:startup_failed()` — `TooNew` turns into an error box and `process::exit(1)`
  before the updater plugin is used; the updater is reachable only from the UI after a session opened.

## Root Cause Hypothesis

The schema guard is all-or-nothing: it cannot tell an additive migration, which an older build can live
with, from a breaking one, and the start-up path has no way out but quitting. Confidence: high.

## Proposed Remediation

**Preferred**: two layers.

1. *Compatible schemas open.* Each migration declares the oldest schema an app must know to work on a
   database that has it (`ADD`-only migrations keep the previous floor). After migrating, the writer
   stores that floor in the database (`schema_compat(min_known)`). A build that finds a newer schema
   reads the floor: when it knows at least that schema, it opens the library without running
   migrations; otherwise it is `TooNew` as now. Migration 012 is additive, so its floor stays 11.
2. *Incompatible schemas offer the update.* On `TooNew` at start-up the box asks «Обновить сейчас?»
   (Yes/No) and Yes runs the app's own updater (`tauri_plugin_updater` check → download and install →
   the installer closes and restarts the app); No, no update found, or a failed download fall back to
   today's message and exit.

Builds already shipped (0.9.4 and older) keep the old guard: this time the owner installs 0.10.0 once
by hand; every build from the fix on handles both cases.

**Alternatives**:
- Ignore the version and open anyway — rejected: a breaking migration would let an old build corrupt
  data.
- Separate databases per app — rejected: the island and the app share the library on purpose.

**Files likely to change**:
- `crates/library/src/db.rs` (floors, `schema_compat`, open without migrating)
- `crates/library/migrations/013_schema_compat.sql` (the floor table)
- `crates/win/src/lib.rs` (a Yes/No box)
- `src-tauri/src/lib.rs`, `src-tauri/src/updates.rs` (update from the start-up box)

**Tests to add or update**:
- A newer schema whose floor this build knows opens, runs no migration and leaves `user_version` alone.
- A newer schema whose floor is above this build is still `TooNew` and untouched.
- A database without `schema_compat` but a newer `user_version` is `TooNew` (no floor = unknown).
- After `open_writer` the stored floor equals the floor of the newest migration.
- Floors never exceed their own migration number and never decrease.

## Risks & Considerations

- An older build writing to a database with newer additive tables leaves them out of its writes; a
  later migration must not assume every row written since has the newer data.
- The floor list is a promise: marking a breaking migration as compatible would let old builds corrupt
  data. The test of floors and a comment on the list guard it.
- The start-up updater runs before any window; the NSIS installer in passive mode shows its own
  progress.
- The phone has its own database (no sharing), so only the PC and the island are affected.

## Open Questions

- None.
