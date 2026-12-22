// Starting and stopping the sleep timer from the page, with the toast that says what happened.

import { player } from "$lib/stores/player.svelte";
import { menu, toasts } from "$lib/stores/overlay.svelte";
import { layout } from "$lib/stores/layout.svelte";
import { formatCountdown, sleepMenuItems } from "$lib/stores/sleepTimer";
import type { SleepRequest } from "$lib/ipc/bindings/SleepRequest";
import { t } from "$lib/i18n";

const message = (e: unknown) => (e instanceof Error && e.message ? e.message : t.sleep.failed);

export async function startSleep(request: SleepRequest) {
  try {
    const v = await player.setSleep(request);
    toasts.push(v.kind === "endOfTrack" ? t.sleep.setEnd : t.sleep.setAfter(v.minutes ?? 0));
  } catch (e) {
    toasts.push(message(e), "error");
  }
}

export async function stopSleep() {
  try {
    await player.cancelSleep();
    toasts.push(t.sleep.cleared);
  } catch (e) {
    toasts.push(message(e), "error");
  }
}

/** Opens the timer's menu (15 / 30 / 45 / 60 min, custom, end of track, off) at the point
 * where the full-screen player's cover was right-clicked, or, without one, above the player bar. */
export function openSleepMenu(x?: number, y?: number) {
  const actions = { set: startSleep, custom: () => (layout.sleepCustom = true), off: stopSleep };
  const items = sleepMenuItems(player.sleep, !!player.track, actions, player.state.live);
  if (x === undefined || y === undefined) menu.dock(items);
  else menu.show(items, x, y);
}

/** «Sleep timer», with the time left while one runs: the label of a menu item that opens it. */
export function sleepItemLabel(now = Date.now()): string {
  const s = player.sleep;
  if (!s) return t.sleep.title;
  return s.fading ? `${t.sleep.title} · ${t.sleep.fading}` : `${t.sleep.title} · ${formatCountdown(player.sleepRemaining(now) ?? 0)}`;
}
