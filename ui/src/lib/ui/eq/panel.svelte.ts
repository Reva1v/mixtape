// What the equalizer panel shows besides the settings (spec 018): which of its pages, and the
// few rules about its size and numbers.

import type { EqStore } from "$lib/stores/eq.svelte";
import { roundDb } from "$lib/eq/edit";
import { historyKey, type KeyLike } from "$lib/eq/gestures";

export type EqPage = "main" | "picker" | "import";

/** Outside the component so that Esc and the mock can turn pages; `query` pre-fills the search. */
export const eqUi = $state<{ page: EqPage; query: string }>({ page: "main", query: "" });

/** Esc closes one thing: the page on top, then the panel. */
export function escape(store: Pick<EqStore, "open">) {
  if (eqUi.page !== "main") eqUi.page = "main";
  else store.open = false;
}

/** A window too low for everything at full size: the panel draws itself tighter. */
export const isShort = (windowHeight: number | undefined) => !!windowHeight && windowHeight < 640;

/** The graph gives up height before the panel has to scroll, more of it under the band fields. */
export function curveHeight(windowHeight: number | undefined, expert = false): number {
  if (!windowHeight || windowHeight >= 700) return 232;
  if (expert) return 144;
  return windowHeight >= 600 ? 188 : 152;
}

/** «−4.5», «0»: the headroom in the reader's numbers, with a real minus. */
export function signedDb(db: number, tag: string): string {
  const v = roundDb(db);
  const n = Math.abs(v).toLocaleString(tag, { maximumFractionDigits: 1 });
  return v < 0 ? `−${n}` : v > 0 ? `+${n}` : n;
}

export interface PanelKey extends KeyLike {
  target: unknown;
  preventDefault: () => void;
  stopPropagation: () => void;
}

/** Ctrl+Z and Ctrl+Y anywhere in the panel; a text field keeps its own undo. Every other key
 * goes on to the player. */
export function panelKey(e: PanelKey, store: Pick<EqStore, "undo" | "redo">) {
  const way = historyKey(e);
  const target = e.target as { closest?: (selector: string) => unknown } | null;
  if (!way || target?.closest?.("input, textarea")) return;
  e.preventDefault();
  e.stopPropagation();
  if (way === "undo") store.undo();
  else store.redo();
}
