---
name: show-whats-new
description: Show the owner new or changed Mixtape UI (PC and phone) as a site in the browser, on demo data, without building the app. Use for «покажи нововведения», «покажи что нового», «дай посмотреть UI», «открой на телефоне через тейлскейл», and before a release so the owner can list fixes.
---

# Show what's new in the browser

Both UIs run alone in a browser with `?mock`: made-up library, no Rust, no build, Vite hot-reloads
every edit. The owner looks, sends screenshots with fixes, you edit, they reload. Done when the
owner has one link per new thing (PC and phone), opened in their browser, plus the Tailscale link
for the phone.

## Steps

1. **List the new things.** Commits since the last release tag in each repo
   (`git log $(git describe --tags --abbrev=0)..HEAD --oneline` in `mixtape` and in
   `../mixtape-android`, or the stage branch against `main`). Each user-visible change becomes
   one line: what it is and which screen shows it.
2. **Map each to a scene.** The switches are documented where they are read:
   PC — the comment at the top of `ui/src/main.ts` and `ui/src/lib/ipc/mock.ts`
   (`scene=…`, `lang=`, state switches such as `discover=offline`, `mix=…`);
   phone — the top of `../mixtape-android/src/lib/mock/index.ts` and `scenes.ts`.
   A change no scene can show gets a scene or a switch in the mock first (demo data in
   `mock.ts` / `src/lib/mock/data.ts`), committed with the feature.
3. **Start the dev servers** if their ports are not listening yet
   (`Get-NetTCPConnection -LocalPort 5173,1420 -State Listen`), each as a background task:
   - PC: in `ui/`, `pnpm dev --port 5173 --strictPort --host <tailscale ip>`;
   - phone: in `../mixtape-android`, `pnpm dev --port 1420 --strictPort --host <tailscale ip>`.
   The address comes from `tailscale ip -4`. They are long-lived on purpose: when the hang-guard hook
   reports them as silent, answer in one line and leave them running.
4. **Open the links** in the owner's browser with `Start-Process <url>`, one per new thing:
   `http://<tailscale ip>:5173/?mock&scene=…&lang=ru` for the PC,
   `http://<tailscale ip>:1420/?mock&scene=…&lang=ru` for the phone (its fake phone frame).
   Give the phone link for the real phone with `&frame=off`, which fills the screen.
5. **Report** in Russian: a short list «что нового → ссылка», and that edits show after a reload.
   Then take the owner's fixes as they come.
6. **When the owner is done**, stop both servers by their task ids (TaskStop), never by image name.

## Gotchas

- Vite listens on `::1` only unless given `--host`; with the Tailscale address it serves that
  address only, so `localhost:5173` stops working and every link uses the Tailscale address.
  Never use `tailscale funnel` here: it puts the dev server on the public internet.
- A page that does not open from the phone while it opens on the PC: Windows Firewall is blocking
  node on the Tailscale interface; ask the owner before adding a firewall rule.
- Screenshots through Claude in Chrome freeze CSS animations mid-way in a background tab: colours
  and positions look half-done. Check layout there; motion is judged by the owner.
- The mock never plays sound and its player does not follow the game's card track; anything that
  needs real playback, the network or the device (vibration, notifications) is checked in a build.
- In `../mixtape-android`, `pnpm install` needs `--ignore-workspace`.
