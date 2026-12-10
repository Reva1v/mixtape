// Multi-selection in a track list, as pure data (spec 011, plan D10). A selection is keyed by
// ROW INDEX of the list, not by track or by rendered element: the same track twice in a playlist
// stays two rows, and a virtualized or paged list can select rows that are not loaded (or not
// even rendered) right now. Ctrl+A on a 20 000-row library is one range, not 20 000 entries.
//
// Everything here is immutable and free of Svelte, so the model is tested on its own;
// `selection.svelte.ts` keeps the one live selection.

/** Inclusive `[from, to]` row indices. */
export type Span = readonly [from: number, to: number];

export interface Selection {
  /** Single rows picked with Ctrl-click; never inside a range. */
  readonly indices: ReadonlySet<number>;
  /** Rows picked with Shift-click / Ctrl+A: sorted, disjoint, never touching each other. */
  readonly ranges: readonly Span[];
  /** Where the next Shift-click starts: the last row clicked with Ctrl, or the first of Shift. */
  readonly anchor: number | null;
}

/** How many tracks a play / queue action resolves at most (spec: 5 000). */
export const RESOLVE_LIMIT = 5000;

export const empty: Selection = { indices: new Set(), ranges: [], anchor: null };

/** A selection bigger than the limit an action accepts; the bar shows «too many». */
export class SelectionTooLarge extends Error {
  constructor(
    readonly count: number,
    readonly limit: number,
  ) {
    super(`selection of ${count} rows is over the limit of ${limit}`);
    this.name = "SelectionTooLarge";
  }
}

/** A row that is still not there after loading, e.g. the list got shorter under the selection. */
export class RowMissing extends Error {
  constructor(readonly index: number) {
    super(`row ${index} is not available`);
    this.name = "RowMissing";
  }
}

const inRange = (ranges: readonly Span[], i: number) => ranges.some(([a, b]) => i >= a && i <= b);

export function has(sel: Selection, i: number): boolean {
  return sel.indices.has(i) || inRange(sel.ranges, i);
}

export function count(sel: Selection): number {
  let n = sel.indices.size;
  for (const [a, b] of sel.ranges) n += b - a + 1;
  return n;
}

export const isEmpty = (sel: Selection) => sel.indices.size === 0 && sel.ranges.length === 0;

/** Sorts spans and joins the ones that overlap or touch, so `has` and `count` never double count. */
function merge(spans: readonly Span[]): Span[] {
  const sorted = [...spans].sort((x, y) => x[0] - y[0]);
  const out: [number, number][] = [];
  for (const [a, b] of sorted) {
    const last = out[out.length - 1];
    if (last && a <= last[1] + 1) last[1] = Math.max(last[1], b);
    else out.push([a, b]);
  }
  return out;
}

/** Ctrl-click: flips one row and makes it the anchor. A row inside a range splits the range. */
export function toggle(sel: Selection, i: number): Selection {
  if (i < 0) return sel;
  if (sel.indices.has(i)) {
    const indices = new Set(sel.indices);
    indices.delete(i);
    return { ...sel, indices, anchor: i };
  }
  const hit = sel.ranges.find(([a, b]) => i >= a && i <= b);
  if (hit) {
    const [a, b] = hit;
    const ranges = sel.ranges.filter((r) => r !== hit);
    if (i > a) ranges.push([a, i - 1]);
    if (i < b) ranges.push([i + 1, b]);
    return { ...sel, ranges: merge(ranges), anchor: i };
  }
  return { ...sel, indices: new Set(sel.indices).add(i), anchor: i };
}

/**
 * Shift-click: selects every row between the anchor and `to`, inclusive, above or below. Without
 * an anchor only the clicked row is selected, and it becomes the anchor. The anchor stays put, so
 * the next Shift-click measures from the same row. Earlier picks are kept.
 */
export function extend(sel: Selection, to: number): Selection {
  if (to < 0) return sel;
  const from = sel.anchor ?? to;
  const lo = Math.min(from, to);
  const hi = Math.max(from, to);
  const ranges = merge([...sel.ranges, [lo, hi]]);
  const indices = new Set([...sel.indices].filter((i) => !inRange(ranges, i)));
  return { indices, ranges, anchor: from };
}

/** Ctrl+A: the whole list as one range, however long. */
export function all(rowCount: number): Selection {
  if (rowCount <= 0) return empty;
  return { indices: new Set(), ranges: [[0, rowCount - 1]], anchor: 0 };
}

export const clear = (): Selection => empty;

/**
 * Selected row indices in list order, every row once. Rows past `rowCount` are dropped: the list
 * may have become shorter than the selection remembers.
 */
export function ordered(sel: Selection, rowCount: number): number[] {
  const spans: Span[] = [...sel.ranges, ...[...sel.indices].map((i): Span => [i, i])];
  const out: number[] = [];
  for (const [a, b] of merge(spans)) {
    for (let i = a; i <= Math.min(b, rowCount - 1); i++) out.push(i);
  }
  return out;
}

/** What a click on a row means, so the rule lives in one place and is tested. */
export type ClickIntent = "toggle" | "extend" | "plain";

export function clickIntent(e: {
  ctrlKey: boolean;
  metaKey: boolean;
  shiftKey: boolean;
}): ClickIntent {
  // Ctrl wins over Shift: Ctrl+Shift-click toggles one row.
  if (e.ctrlKey || e.metaKey) return "toggle";
  if (e.shiftKey) return "extend";
  return "plain";
}

/**
 * What a click on a track row does. `pause` is a plain click on the playing row (it toggles
 * playback instead of restarting); a modified click there still selects, so a row that happens
 * to be playing can be part of a selection. A list without selection (`selectable` false)
 * only plays.
 */
export function rowClick(
  e: { ctrlKey: boolean; metaKey: boolean; shiftKey: boolean },
  selectable: boolean,
  current: boolean,
): "toggle" | "extend" | "pause" | "play" {
  const intent = selectable ? clickIntent(e) : "plain";
  if (intent !== "plain") return intent;
  return current ? "pause" : "play";
}

/** The part of a row source `resolveIds` needs; `Paged` and `Fixed` both fit. */
export interface Resolvable<T> {
  readonly count: number;
  get(index: number): T | undefined;
  /** Rows `from..to` (exclusive), loading the missing pages. */
  range?(from: number, to: number): Promise<T[]> | T[];
}

/**
 * Ids of the selected rows in list order, duplicates kept (the same track on two rows is two
 * ids). Rows that were never loaded come in through `rows.range`, one call per run of
 * neighbouring rows so a selection of the first and last row does not load the middle of a long
 * list. Throws `SelectionTooLarge` before loading anything; a failing page rejects and the caller
 * keeps the selection.
 */
export async function resolveIds<T extends { id: string }>(
  rows: Resolvable<T>,
  sel: Selection,
  limit: number = RESOLVE_LIMIT,
): Promise<string[]> {
  const idx = ordered(sel, rows.count);
  if (idx.length > limit) throw new SelectionTooLarge(idx.length, limit);

  const ids: string[] = [];
  for (let k = 0; k < idx.length;) {
    let end = k;
    while (end + 1 < idx.length && idx[end + 1] === idx[end] + 1) end++;
    const from = idx[k];
    const to = idx[end] + 1;
    const run = rows.range
      ? await rows.range(from, to)
      : Array.from({ length: to - from }, (_, j) => rows.get(from + j));
    for (let j = 0; j < to - from; j++) {
      const row = run[j];
      if (!row) throw new RowMissing(from + j);
      ids.push(row.id);
    }
    k = end + 1;
  }
  return ids;
}
