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

Done when both homes are shot, looked at and clean, in ru and in the longest of uk/en, and `permissions` has no `!`.

## Commands the island must allow

`permissions` lists the session's commands missing in the island's
`src-tauri/capabilities/mixtape-embed.json`: without the line the island answers «not allowed» while Mixtape works. The
file is changed together with the island's release (`scripts/mixtape-sync.ps1` there also asks for it), so until then
write the missing names into the feature's tasks and the release notes. Rooms are off in the island (no `rooms` feature).

## What the pictures do not show

- Fields take the island's keyboard mode, the frame has no Tauri events of its own (`embed.ts`): a new text field, drag
  or file picker is tried in the real island.
- The frame goes away without running clean-up: whatever a screen leaves running in the engine must also be stopped by
  the island's `ui/src/island/tabs/home/MixtapeFrame.svelte`.
- The island's own music cards and menus are its code: a new player action belongs in its list of tasks, with
  «Включить микс» first in menus.
