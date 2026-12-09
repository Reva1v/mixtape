// Starting and stopping the sleep timer from the page, with the toast that says what happened.

import { player } from "$lib/stores/player.svelte";
import { toasts } from "$lib/stores/overlay.svelte";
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
