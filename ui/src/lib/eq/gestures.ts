// The graph's pointer and keyboard rules without a DOM (spec 018, plan «Interface»): where the
// dots are, which one the pointer means, how a drag moves it and what a key does.

import type { EqBand } from "$lib/ipc/bindings/EqBand";
import { HZ_HIGH, HZ_LOW, xScale, yScale } from "./curve";
import { clamp, dragLimits, roundDb, roundHz, type Nudge } from "./edit";

/** The plot's rectangle inside the graph, and the dB it shows. */
export interface Plot {
  x: number;
  y: number;
  width: number;
  height: number;
  range: number;
}

/** Room around the plot for the labels. */
export const INSET = { left: 30, right: 12, top: 12, bottom: 20 };

export function plotRect(width: number, height: number, range: number): Plot {
  return {
    x: INSET.left,
    y: INSET.top,
    width: Math.max(1, width - INSET.left - INSET.right),
    height: Math.max(1, height - INSET.top - INSET.bottom),
    range,
  };
}

export interface Point {
  x: number;
  y: number;
}

/** A dot's centre in the graph; a frequency outside the graph stays at its edge. */
export function dotPoint(band: EqBand, plot: Plot): Point {
  const hz = clamp(band.hz, HZ_LOW, HZ_HIGH);
  const db = clamp(band.gainDb, -plot.range, plot.range);
  return {
    x: plot.x + xScale(plot.width).toPx(hz),
    y: plot.y + yScale(plot.height, plot.range).toPx(db),
  };
}

/** Half of the 32 px hit area of a 14 px dot. */
export const HIT_RADIUS = 16;

/** The nearest dot within reach, so close dots are each easy to take; `prefer` (the selected
 * one) wins a tie. */
export function hitDot(dots: readonly Point[], at: Point, prefer: number | null): number | null {
  let best: number | null = null;
  let bestD = HIT_RADIUS * HIT_RADIUS;
  dots.forEach((d, i) => {
    const dist = (d.x - at.x) ** 2 + (d.y - at.y) ** 2;
    if (dist < bestD || (dist === bestD && (best === null || i === prefer))) {
      best = i;
      bestD = dist;
    }
  });
  return best;
}

/** A press becomes a drag after this far, so a click never changes a value. */
export const DRAG_SLOP = 3;
/** Shift: ten times finer. */
export const FINE = 0.1;

export interface Drag {
  index: number;
  hz: number;
  gainDb: number;
  origin: Point;
  last: Point;
  /** The travel that counts, Shift already applied. */
  dx: number;
  dy: number;
  moved: boolean;
}

export function startDrag(index: number, band: EqBand, at: Point): Drag {
  return {
    index,
    hz: band.hz,
    gainDb: band.gainDb,
    origin: at,
    last: at,
    dx: 0,
    dy: 0,
    moved: false,
  };
}

/** The dot's values with the pointer at `at`, `null` while it has not left the press. The dot
 * follows the pointer's travel, not its position, so a press beside the centre does not jump.
 * Sideways counts only in the expert view. Updates `drag`. */
export function dragTo(
  drag: Drag,
  at: Point,
  o: { shift: boolean; expert: boolean; plot: Plot },
): { hz: number; gainDb: number } | null {
  const k = o.shift ? FINE : 1;
  drag.dx += (at.x - drag.last.x) * k;
  drag.dy += (at.y - drag.last.y) * k;
  drag.last = at;
  if (!drag.moved) {
    if (Math.hypot(at.x - drag.origin.x, at.y - drag.origin.y) < DRAG_SLOP) return null;
    drag.moved = true;
  }
  const { width, height, range } = o.plot;
  let gainDb = drag.gainDb;
  if (drag.dy) {
    const [min, max] = dragLimits(drag.gainDb);
    gainDb = clamp(roundDb(drag.gainDb - (drag.dy * 2 * range) / height), min, max);
  }
  let hz = drag.hz;
  if (o.expert && drag.dx) {
    const x = xScale(width);
    const from = x.toPx(clamp(drag.hz, HZ_LOW, HZ_HIGH));
    hz = clamp(
      roundHz(x.toHz(from + drag.dx)),
      Math.min(HZ_LOW, drag.hz),
      Math.max(HZ_HIGH, drag.hz),
    );
  }
  return { hz, gainDb };
}

/** No sideways cursor in the simple view: its dots only go up and down. */
export function cursorFor(o: { over: boolean; dragging: boolean; expert: boolean }): string {
  if (!o.over && !o.dragging) return "default";
  if (!o.expert) return "ns-resize";
  return o.dragging ? "grabbing" : "grab";
}

export interface KeyLike {
  key: string;
  code: string;
  shiftKey: boolean;
  ctrlKey: boolean;
  metaKey: boolean;
  altKey: boolean;
}

export type DotKey = Nudge | { type: "focus"; step: -1 | 1 } | { type: "delete" };

/** What a key does on a focused dot (the plan's table); `null` for every other key, which
 * then reaches the panel and the player as usual. */
export function dotKey(e: KeyLike, expert: boolean): DotKey | null {
  if (e.ctrlKey || e.metaKey || e.altKey) return null;
  const fine = e.shiftKey;
  switch (e.key) {
    case "ArrowUp":
      return { type: "gain", delta: fine ? 0.1 : 0.5 };
    case "ArrowDown":
      return { type: "gain", delta: fine ? -0.1 : -0.5 };
    case "PageUp":
      return { type: "gain", delta: 3 };
    case "PageDown":
      return { type: "gain", delta: -3 };
    case "Home":
      return { type: "gainTo", value: -12 };
    case "End":
      return { type: "gainTo", value: 12 };
    case "ArrowLeft":
    case "ArrowRight": {
      const step = e.key === "ArrowLeft" ? -1 : 1;
      return expert ? { type: "freq", octaves: step / (fine ? 48 : 12) } : { type: "focus", step };
    }
    case "Delete":
      return expert ? { type: "delete" } : null;
  }
  if (e.shiftKey) return null;
  // By key position, like the player's hotkeys, so every keyboard layout has them.
  if (e.code === "Digit0" || e.code === "Numpad0") return { type: "gainTo", value: 0 };
  if (expert && e.code === "BracketLeft") return { type: "q", factor: 0.9 };
  if (expert && e.code === "BracketRight") return { type: "q", factor: 1.1 };
  return null;
}

/** Ctrl+Z, Ctrl+Shift+Z and Ctrl+Y, anywhere in the panel. */
export function historyKey(e: KeyLike): "undo" | "redo" | null {
  if (!(e.ctrlKey || e.metaKey) || e.altKey) return null;
  if (e.code === "KeyZ") return e.shiftKey ? "redo" : "undo";
  if (e.code === "KeyY" && !e.shiftKey) return "redo";
  return null;
}

/** The dot before or after `i` in the order seen, by frequency; stops at the ends. */
export function neighbour(curve: readonly EqBand[], i: number, step: -1 | 1): number {
  const order = curve.map((_, k) => k).sort((a, b) => curve[a].hz - curve[b].hz || a - b);
  return order[clamp(order.indexOf(i) + step, 0, order.length - 1)];
}
