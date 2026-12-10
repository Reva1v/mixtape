// What to tell the owner after «Микс из выбранных» (spec 011): the core answers with a
// `MixStartReport`, this turns it into at most one toast. Pure, so every outcome is tested
// without a window or the core.

import type { MixStartReport } from "$lib/ipc/bindings/MixStartReport";
import type { SeedsOnlyReason } from "$lib/ipc/bindings/SeedsOnlyReason";
import { t } from "$lib/i18n";

export interface MixNotice {
  text: string;
  level: "info" | "error";
  /** The toast offers «Подключить»: the mix needs an account. */
  connect?: boolean;
}

/**
 * `null` when everything went as asked (a blend of every selected track): the queue changing is
 * the answer, and a toast on top of it would only be noise.
 */
export function mixNotice(r: MixStartReport): MixNotice | null {
  const w = t.selection.mixToast;
  if (r.outcome === "seedsOnly") {
    // An older core may leave the reason out; `localOnly` still says why.
    const reason: SeedsOnlyReason = r.reason ?? (r.localOnly ? "localOnly" : "noRadio");
    switch (reason) {
      case "offline":
        return { text: w.offline, level: "error" };
      case "noAccount":
        return { text: w.noAccount, level: "error", connect: true };
      case "localOnly":
        return { text: w.localOnly, level: "info" };
      case "noRadio":
        return { text: w.noRadio, level: "error" };
    }
  }
  // A blend. `selected` counts duplicates and rows the spread dropped, `seeds` what really seeded.
  const parts: string[] = [];
  if (r.seeds < r.selected) parts.push(w.spread(r.seeds, r.selected));
  if (r.failed > 0) parts.push(w.failed(r.failed));
  return parts.length ? { text: parts.join(". "), level: "info" } : null;
}

/** The queue panel's title: a blend of several selected tracks says so; one seed (or none) is just «Queue». */
export const queueTitle = (seeds: number | undefined): string =>
  seeds !== undefined && seeds >= 2 ? t.selection.queueHeader(seeds) : t.queue.title;
