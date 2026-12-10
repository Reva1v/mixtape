// The queue panel's rows (spec 013). After an album or playlist ends, autoplay appends a mix
// to it; the panel marks where the album stops and the mix starts with one divider row. The
// divider is not a queue item, so every index the core knows (drag target, current track,
// scroll position) has to be translated around it. Pure, so the placement and the mapping are
// tested without a window.

import type { QueueContext } from "$lib/ipc/bindings/QueueContext";
import type { QueueEntry } from "$lib/ipc/bindings/QueueEntry";

export type QueueRow =
  | { kind: "entry"; entry: QueueEntry; index: number }
  /** `title`: the track the mix grew from; `null` when it is not in the list (the label drops it). */
  | { kind: "divider"; title: string | null };

/**
 * The queue index the divider stands before (so also its row number), or -1 for none.
 *
 * None in a mix (every item there is a mix item, the whole queue is the mix) and none without
 * mix items. Otherwise it stands right before the first mix item, whatever the user added
 * before it.
 */
export function dividerAt(items: readonly QueueEntry[], context: QueueContext): number {
  if (context.kind === "mix") return -1;
  return items.findIndex((e) => e.origin === "mix");
}

/** The rows to render: the entries, with the divider inserted at `dividerAt`. */
export function queueRows(
  items: readonly QueueEntry[],
  context: QueueContext,
  autoplaySeed: string | undefined,
): QueueRow[] {
  const at = dividerAt(items, context);
  const rows: QueueRow[] = items.map((entry, index) => ({ kind: "entry", entry, index }));
  if (at < 0) return rows;
  const title =
    autoplaySeed === undefined
      ? null
      : (items.find((e) => e.track.id === autoplaySeed)?.track.title ?? null);
  rows.splice(at, 0, { kind: "divider", title });
  return rows;
}

/** Row number to queue index; `null` for the divider itself (it is nothing to drag, drop on or play). */
export function toQueueIndex(row: number, at: number): number | null {
  if (at < 0 || row < at) return row;
  return row === at ? null : row - 1;
}

/** Queue index to row number. */
export function toRow(index: number, at: number): number {
  return at >= 0 && index >= at ? index + 1 : index;
}
