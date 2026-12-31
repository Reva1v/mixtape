// Where a shelf that moves column by column comes to rest (user 2026-12-31): one flick, one column.

/** Scroll positions at which a column's left edge meets the shelf's, in order, within what can be scrolled. */
export function columnStops(lefts: number[], max: number): number[] {
  const stops = lefts.map((l) => Math.round(Math.min(Math.max(l, 0), max)));
  return [...new Set(stops)].sort((a, b) => a - b);
}

/** The stop after `at` in the direction `dir`; the last one there is when there is no further. */
export function nextStop(stops: number[], at: number, dir: 1 | -1): number {
  // Half-pixel positions of a scaled screen are the same place.
  const further = stops.filter((s) => (s - at) * dir > 2);
  const end = dir > 0 ? stops[stops.length - 1] : stops[0];
  return (dir > 0 ? further[0] : further[further.length - 1]) ?? end ?? 0;
}

/**
 * The stop for a shelf let go at `now` after a drag from `start`, with `velocity` in px per ms (positive: onwards).
 * A flick, or a pull of a quarter of the way, goes one column on; less goes back. Pulled past more columns by hand,
 * it stays by the nearest.
 */
export function releaseStop(stops: number[], start: number, now: number, velocity: number): number {
  const moved = now - start;
  const dir = Math.abs(velocity) > 0.15 ? Math.sign(velocity) : Math.sign(moved);
  const nearest = stops.reduce((a, b) => (Math.abs(b - now) < Math.abs(a - now) ? b : a), stops[0] ?? 0);
  if (!dir) return nearest;
  const next = nextStop(stops, start, dir as 1 | -1);
  // Pulled one way and flicked back: that takes the pull back, not a column more.
  if (moved * dir < 0) return nextStop(stops, now, dir as 1 | -1);
  if ((now - next) * dir > 0) return nearest;
  const flick = Math.abs(velocity) > 0.15;
  return flick || Math.abs(moved) >= Math.abs(next - start) / 4 ? next : nearest;
}
