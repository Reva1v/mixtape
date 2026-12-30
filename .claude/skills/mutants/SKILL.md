---
name: mutants
description: Mutation checks in Mixtape, PC and phone, Rust and TypeScript. Use for a feature's «Mutation check» task after the merge, or to prove an agent's tests would notice broken code.
---

# Mutants

How to read survivors: skill `mutation-check`. Here is how to run them in these two repositories without losing hours.

## TypeScript: seconds

```bash
node .claude/skills/mutants/scripts/ts-mutants.mjs pc src/lib/ui/related.ts src/lib/ui/related.test.ts
node .claude/skills/mutants/scripts/ts-mutants.mjs phone src/lib/queueRows.ts src/lib/queueRows.test.mjs
```
It works on copies. A `$state` field turned into nothing survives in vitest (effects do not run there): ignore it.

## Rust: a night job

Measured 2026-12-26: a mutant costs 20–100 s, the first build of each run 5–15 min. So:

1. **Scope** = the functions the task names: `-f <file> -F '<function>|<function>'`; count first with `--list`. `-F` and `-E`
   do not filter «delete field» mutants, they come along.
2. **One run per crate.** Every `cargo mutants` starts with a whole build: put all files of a crate into one run.
3. **Only the unit tests**: `-C=--lib` (otherwise each mutant links the integration tests too), then the test filter after
   `--`: one name, or `-- -- a b` for several.
4. **Its own clone** with short temp paths, the working checkout stays free:
   ```powershell
   $env:TEMP='D:\tmp-mut\t'; $env:TMP=$env:TEMP; $env:CARGO_PROFILE_DEV_DEBUG='0'
   cargo mutants --timeout 240 -j 3 -v --iterate -C=--lib --no-shuffle --colors never -o D:\tmp-mut\r-sync -f … -F '…' -- -- related peer::
   ```
   `--iterate` with the same `-o` goes on where a stopped run was. The phone's crate is run from `src-tauri`.
5. **Alone.** Nothing else builds meanwhile: overnight, or on the laptop (skill `laptop`) when it is on. Through the watchdog,
   `-StallMin 40`: the first build says nothing for long.

Done when every mutant in scope is caught, has a new test, or stands in the task's line as equivalent with the reason; the task is
ticked, the clone and `D:\tmp-mut` removed when no run is left.
