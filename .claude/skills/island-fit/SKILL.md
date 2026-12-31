---
name: island-fit
description: Fit Mixtape's interface to Droplet Island («примерка под остров»). Use for every change of the PC interface (`ui/`) or a new command of the session, before calling it done, and when the owner asks how something looks in the island.
---

# Island fit

Droplet Island shows this same interface in a frame of 900×600, without a title bar, with a compact player bar and its
own close button. The owner looks at Mixtape there every day, so a change is done only when it is as beautiful in the
island as in the window (owner, 2026-12-26).

## Steps

1. **List the scenes** the change touches, each with its hard states: long names, empty, no network, loading, scrolled.
   The switches are at the top of `ui/src/lib/ipc/mock.ts`. A state no scene shows gets a switch in the mock first.
2. **Shoot** them in both homes (about a minute, headless, no sound, starts and stops its own server):
   ```bash
   node .claude/skills/island-fit/scripts/fit.mjs --out <scratchpad>/fit scene=about 'scene=aboutpage&about=long' 'scene=aboutpage@scroll=700'
   ```
   Options, steps (`@scroll=`, `@click=<selector>`) and further views (`small`) are in the script's first lines.
   Every `!` line is fixed or explained in the report.
3. **Look at every picture** (a contact sheet is enough to find what to open in full). The script sees text under a
   button, things past the edge and errors; only eyes see a poor picture: empty halves, crowding, cut covers, controls
   that lost their label, two close buttons side by side.
4. **Fix in Mixtape**, never in the island: `embedded` from `$lib/ipc/embed` in components, `.in-island*` rules in
   `ui/src/app.css`. A size problem is solved by the available width (container query), so the small window gains too.
   `ui/src/lib/ipc/embedLayout.test.ts` holds the island's measures: add yours there.
5. **Motion** in the island is judged with the owner's rules: everything animated, nothing jumps, same place = same height.

Done when both homes are shot, looked at and clean, in ru and in the longest of uk/en.

## Droplet Island verification (before every release for the PC)

Mixtape is the island's downloadable extension: what is released here reaches the owner's island by itself within a day (its daily check; at once by Settings, «Extensions»). So the very
build is tried there first (owner, 2026-12-30). On the clean version commit, from the repo root, no Mixtape running:

**Only the look changed?** Then the web check is enough, about a minute, and the owner's island stays open (owner,
2026-12-31): on the clean version commit shoot the changed scenes with `fit.mjs --out <dir>` (step 2 of «Steps»), look at every
picture, then `pwsh scripts/island-check.ps1 -Web <dir>`. It refuses when anything but the look differs from the last version
that passed a trial (engine, dependencies, `ui/src/lib/ipc`), or when `fit.mjs` found something. Then the full trial:

1. **Build the package**: `pwsh scripts/ext-package.ps1 -Out <scratchpad>/pkg` (about 7 minutes; the folder must not exist).
2. **Try it**, about 3 minutes, silent, on copies of the data. The owner's island is away for that time: ask first when
   the owner is at the PC.
   ```powershell
   pwsh D:\Projects\Droplet-projects\droplet-island\tools\mixtape-try\try.ps1 -Package <scratchpad>/pkg [-Previous <the last version's package>] -Island "$env:LOCALAPPDATA\droplet-measure\mixtape-try\island\droplet-island.exe"
   ```
   `-Island` is a ready debug island kept for these trials (owner, 2026-12-31: a release does not wait for an island build or
   for another session's checks). Renew it only when the trial fails because it is too old: copy `droplet-island.exe` and the
   `*.dll` beside it from the island's `target\debug`.
   It checks the install, the buttons' speed, memory, CPU, size, that nothing is left running, and with `-Previous` the
   update while a track plays. Keep each version's package for the next `-Previous`. A `FAIL` line is fixed here and the
   trial repeated on the new commit.
3. **Look** at the pictures it names (and at the scenes of «Steps» if the interface changed), then
   `try.ps1 -Looked <commit>`. `scripts/release.ps1` refuses a version without this mark.

## Commands in the island

Every command of the session's plugin works in the island by itself: the engine carries them, the island keeps no list.
A command of the app (`src-tauri`) does not exist there: hide its row with `ipc.hostHas`. Rooms are off in the island (no
`rooms` feature).

## What the pictures do not show

- Fields take the island's keyboard mode, the frame has no Tauri events of its own (`embed.ts`): a new text field, drag
  or file picker is tried in the real island.
- The frame goes away without running clean-up: whatever a screen leaves running in the engine must also be stopped by
  the island's `ui/src/island/tabs/home/MixtapeFrame.svelte`.
- The island's own music cards and menus are its code: a new player action belongs in its list of tasks, with
  «Включить микс» first in menus.
