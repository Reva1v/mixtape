/** The list that chooses the bar's buttons is open (BarEditor.svelte). */
export const barEditor = $state({ open: false });

/** Where the row `from` of `count`, each `row` px high, stands when dragged `dy` px down. */
export const dragTo = (from: number, dy: number, count: number, row: number) =>
  Math.min(count - 1, Math.max(0, from + Math.round(dy / row)));

/** How far row `i` steps aside while the row `from` hangs over the place `to`. */
export function stepAside(i: number, from: number, to: number, row: number): number {
  if (i > from && i <= to) return -row;
  if (i < from && i >= to) return row;
  return 0;
}
