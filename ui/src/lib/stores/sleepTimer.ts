// Pure helpers of the sleep timer (the core owns the timer; the page only shows it and
// counts the time left itself, since the state arrives only when the timer changes).

import type { SleepView } from "$lib/ipc/bindings/SleepView";
import type { SleepRequest } from "$lib/ipc/bindings/SleepRequest";
import type { MenuItem } from "./overlay.svelte";
import { t } from "$lib/i18n";

/** The presets of the menu, minutes. */
export const SLEEP_PRESETS = [15, 30, 45, 60] as const;
export const SLEEP_MIN = 1;
export const SLEEP_MAX = 720;

/**
 * Milliseconds until the timer fires, never below 0; `null` without a timer. «After N
 * minutes» counts to its deadline; «until end of track» to the end of the playing track
 * (`positionMs` is the live position).
 */
export function sleepRemaining(
  sleep: SleepView | undefined | null,
  now: number,
  durationMs: number,
  positionMs: number,
): number | null {
  if (!sleep) return null;
  if (sleep.kind === "endOfTrack") return Math.max(0, durationMs - positionMs);
  return Math.max(0, (sleep.deadlineMs ?? now) - now);
}

/** `mm:ss`, or `h:mm:ss` from an hour on; a started second counts, so a fresh 15-minute timer reads 15:00. */
export function formatCountdown(ms: number): string {
  const total = Math.max(0, Math.ceil(ms / 1000));
  const h = Math.floor(total / 3600);
  const m = Math.floor((total % 3600) / 60);
  const s = String(total % 60).padStart(2, "0");
  return h > 0 ? `${h}:${String(m).padStart(2, "0")}:${s}` : `${m}:${s}`;
}

/** The minutes typed in the custom dialog: digits only, a whole number from 1 to 720; else `null`. */
export function parseMinutes(text: string): number | null {
  const s = text.trim();
  if (!/^\d{1,6}$/.test(s)) return null;
  const n = Number(s);
  return n >= SLEEP_MIN && n <= SLEEP_MAX ? n : null;
}

/** Whether two views are the same timer state, so an unchanged one does not wake the page. */
export function sameSleep(
  a: SleepView | undefined | null,
  b: SleepView | undefined | null,
): boolean {
  if (!a || !b) return !a && !b;
  return (
    a.kind === b.kind &&
    a.minutes === b.minutes &&
    a.deadlineMs === b.deadlineMs &&
    a.fadeStartMs === b.fadeStartMs &&
    a.fading === b.fading
  );
}

export type SleepActions = {
  set: (req: SleepRequest) => void;
  custom: () => void;
  off: () => void;
};

/**
 * The menu: presets, custom, until end of track and, only while a timer runs, «Turn off
 * timer». The running choice has a check mark (a custom length marks «Custom…»); «until end
 * of track» needs a track with an end, so not a live broadcast (`live`).
 */
export function sleepMenuItems(
  sleep: SleepView | undefined | null,
  hasTrack: boolean,
  a: SleepActions,
  live = false,
): MenuItem[] {
  const after = sleep?.kind === "after" ? sleep.minutes : undefined;
  const preset = (SLEEP_PRESETS as readonly number[]).includes(after ?? -1);
  const items: MenuItem[] = SLEEP_PRESETS.map((minutes) => ({
    label: t.sleep.minutes(minutes),
    checked: after === minutes,
    action: () => a.set({ kind: "after", minutes }),
  }));
  items.push(
    { label: t.sleep.custom, checked: after !== undefined && !preset, action: a.custom },
    {
      label: t.sleep.endOfTrack,
      checked: sleep?.kind === "endOfTrack",
      disabled: !hasTrack || live,
      ...(live ? { hint: t.sleep.liveNoEnd } : {}),
      action: () => a.set({ kind: "endOfTrack" }),
    },
  );
  if (sleep) items.push("separator", { label: t.sleep.off, danger: true, action: a.off });
  return items;
}
