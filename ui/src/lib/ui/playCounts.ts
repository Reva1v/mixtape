// How a play count is written: short on the row («1,2 млн»), whole in the tooltip
// («1 234 567»). `Intl` formatters are costly to build, so one per language is kept.

const compact = new Map<string, Intl.NumberFormat>();
const full = new Map<string, Intl.NumberFormat>();

function formatter(cache: Map<string, Intl.NumberFormat>, tag: string, options?: Intl.NumberFormatOptions) {
  let f = cache.get(tag);
  if (!f) {
    f = new Intl.NumberFormat(tag, options);
    cache.set(tag, f);
  }
  return f;
}

/** «999», «1.2M», «1,2 млн», «45 тыс.»: below a thousand the plain number. */
export function compactCount(n: number, tag: string): string {
  return n < 1000
    ? formatter(full, tag).format(n)
    : formatter(compact, tag, { notation: "compact", maximumFractionDigits: 1 }).format(n);
}

/** The whole number, grouped the way the language groups it: «1 234 567», «1,234,567». */
export function fullCount(n: number, tag: string): string {
  return formatter(full, tag).format(n);
}
