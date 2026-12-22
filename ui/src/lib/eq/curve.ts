// The drawn curve (spec 018, FR-013): the same RBJ biquads as `crates/audio/src/eq.rs`, so
// dragging needs no round trip, plus the graph's scales. Pure; both sides are checked against
// `crates/audio/tests/fixtures/eq_golden.json`.

import type { EqBand } from "$lib/ipc/bindings/EqBand";

/** Bands at or above this share of the rate are left out of the sound. */
export const TOP_OF_RATE = 0.45;
/** The graph's frequency range. */
export const HZ_LOW = 20;
export const HZ_HIGH = 20_000;
/** Until an output is known. */
export const DEFAULT_RATE = 48_000;
/** The graph's two dB scales: ±12, growing to ±24. */
export const RANGE_SMALL = 12;
export const RANGE_LARGE = 24;
/** Points of the headroom search (20 Hz–20 kHz, log spaced), as in the core. */
const HEADROOM_POINTS = 512;

/** `b0 b1 b2 a1 a2`, divided by `a0`. */
type Biquad = [number, number, number, number, number];

/** Whether the band is part of the sound at this rate. */
export function audible(b: EqBand, rate: number): boolean {
  return b.on && b.hz < TOP_OF_RATE * rate;
}

/** RBJ «Audio EQ Cookbook»; shelves are parametrised by Q. */
function biquad(b: EqBand, rate: number): Biquad {
  const a = 10 ** (b.gainDb / 40);
  const w0 = (2 * Math.PI * b.hz) / rate;
  const cos = Math.cos(w0);
  const alpha = Math.sin(w0) / (2 * b.q);
  if (b.kind === "peak") {
    const a0 = 1 + alpha / a;
    return [
      (1 + alpha * a) / a0,
      (-2 * cos) / a0,
      (1 - alpha * a) / a0,
      (-2 * cos) / a0,
      (1 - alpha / a) / a0,
    ];
  }
  const k = 2 * Math.sqrt(a) * alpha;
  // A high shelf is the low shelf with the sign of the cosine and of the odd terms flipped.
  const s = b.kind === "lowShelf" ? 1 : -1;
  const a0 = a + 1 + s * (a - 1) * cos + k;
  return [
    (a * (a + 1 - s * (a - 1) * cos + k)) / a0,
    (s * 2 * a * (a - 1 - s * (a + 1) * cos)) / a0,
    (a * (a + 1 - s * (a - 1) * cos - k)) / a0,
    (-s * 2 * (a - 1 + s * (a + 1) * cos)) / a0,
    (a + 1 + s * (a - 1) * cos - k) / a0,
  ];
}

/** |H| of one biquad in dB at the angle whose cosines and sines are given. */
function biquadDb(
  [b0, b1, b2, a1, a2]: Biquad,
  c1: number,
  s1: number,
  c2: number,
  s2: number,
): number {
  const nr = b0 + b1 * c1 + b2 * c2;
  const ni = b1 * s1 + b2 * s2;
  const dr = 1 + a1 * c1 + a2 * c2;
  const di = a1 * s1 + a2 * s2;
  return 10 * Math.log10((nr * nr + ni * ni) / (dr * dr + di * di));
}

function sum(filters: readonly Biquad[], rate: number, hz: number): number {
  const w = (2 * Math.PI * hz) / rate;
  const c1 = Math.cos(w);
  const s1 = Math.sin(w);
  const c2 = Math.cos(2 * w);
  const s2 = Math.sin(2 * w);
  let db = 0;
  for (const f of filters) db += biquadDb(f, c1, s1, c2, s2);
  return db;
}

/** The summed response of the bands in the sound, with the coefficients computed once. */
export function responder(bands: readonly EqBand[], rate: number): (hz: number) => number {
  const filters = bands.filter((b) => audible(b, rate)).map((b) => biquad(b, rate));
  return (hz) => (filters.length ? sum(filters, rate, hz) : 0);
}

/** One band's own response at `hz`, dB, whether or not it is in the sound. */
export function bandGain(b: EqBand, rate: number, hz: number): number {
  return sum([biquad(b, rate)], rate, hz);
}

export function response(bands: readonly EqBand[], rate: number, hz: number): number {
  return responder(bands, rate)(hz);
}

/** How much the whole sound is lowered so that boosted parts don't clip, dB (≤ 0). */
export function headroom(bands: readonly EqBand[], rate: number): number {
  const at = responder(bands, rate);
  let peak = 0;
  for (let i = 0; i < HEADROOM_POINTS; i++) {
    const db = at(HZ_LOW * (HZ_HIGH / HZ_LOW) ** (i / (HEADROOM_POINTS - 1)));
    if (db > peak) peak = db;
  }
  for (const b of bands) {
    if (!audible(b, rate)) continue;
    const db = at(b.hz);
    if (db > peak) peak = db;
  }
  return peak > 0 ? -peak : 0;
}

/** A correction's bands at its strength (0…1 scales the gains). */
export function scaled(bands: readonly EqBand[], strength: number): EqBand[] {
  const k = Number.isFinite(strength) ? Math.min(1, Math.max(0, strength)) : 0;
  return bands.map((b) => ({ ...b, gainDb: b.gainDb * k }));
}

/** Frequency ↔ x over a plot `width` pixels wide, logarithmic. */
export function xScale(width: number) {
  const span = Math.log(HZ_HIGH / HZ_LOW);
  return {
    toPx: (hz: number) => (width * Math.log(hz / HZ_LOW)) / span,
    toHz: (px: number) => HZ_LOW * Math.exp((px / width) * span),
  };
}

/** dB ↔ y over a plot `height` pixels tall showing ±`range` dB; 0 dB in the middle. */
export function yScale(height: number, range: number) {
  return {
    toPx: (db: number) => (height * (range - db)) / (2 * range),
    toDb: (px: number) => range - (px * 2 * range) / height,
  };
}

/** `count` + 1 log-spaced frequencies from 20 Hz to `top`, both ends included. */
function sweep(count: number, top: number): number[] {
  return Array.from({ length: count + 1 }, (_, i) => HZ_LOW * (top / HZ_LOW) ** (i / count));
}

/** Where a line is sampled: about once per pixel, plus every centre so no narrow peak is cut.
 * It ends at half the rate: above that nothing plays, and the formulas only mirror themselves. */
export function sampleHz(width: number, bands: readonly EqBand[], rate: number): number[] {
  const top = Math.min(HZ_HIGH, rate / 2);
  const pixels = xScale(Math.max(2, width)).toPx(top);
  const points = sweep(Math.max(2, Math.round(pixels)), top);
  for (const b of bands) if (b.hz > HZ_LOW && b.hz < top) points.push(b.hz);
  return points.sort((a, b) => a - b);
}

/** ±12 dB, or ±24 as soon as a dot of his curve or a drawn line goes past 12. */
export function scaleRange(
  curve: readonly EqBand[],
  correction: readonly EqBand[],
  rate: number,
): typeof RANGE_SMALL | typeof RANGE_LARGE {
  const past = (db: number) => Math.abs(db) > RANGE_SMALL + 0.05;
  if (curve.some((b) => past(b.gainDb))) return RANGE_LARGE;
  for (const bands of [curve, correction]) {
    const at = responder(bands, rate);
    if (sampleHz(192, bands, rate).some((hz) => past(at(hz)))) return RANGE_LARGE;
  }
  return RANGE_SMALL;
}

const n = (v: number) => Math.round(v * 100) / 100;

/** An SVG path through the points. */
export function path(points: readonly (readonly [number, number])[]): string {
  return points.map(([x, y], i) => `${i ? "L" : "M"}${n(x)} ${n(y)}`).join("");
}

/** The response line of `bands` over the plot, and the same line closed along 0 dB (its fill). */
export function curvePaths(
  bands: readonly EqBand[],
  rate: number,
  width: number,
  height: number,
  range: number,
): { line: string; area: string } {
  const x = xScale(width);
  const y = yScale(height, range);
  const at = responder(bands, rate);
  // Far outside the scale the line leaves the plot (it is clipped there); the bound only keeps
  // the numbers sane.
  const samples = sampleHz(width, bands, rate);
  const points = samples.map(
    (hz) => [x.toPx(hz), y.toPx(Math.max(-2 * range, Math.min(2 * range, at(hz))))] as const,
  );
  const line = path(points);
  const zero = n(y.toPx(0));
  const end = n(x.toPx(samples[samples.length - 1]));
  return { line, area: `${line}L${end} ${zero}L0 ${zero}Z` };
}

/** What the graph shows: the lines and their scale. */
export interface Frame {
  /** Where the dots stand, one per band. */
  dots: EqBand[];
  /** What the line is drawn from; on the way it may hold bands that are coming or going. */
  curve: EqBand[];
  correction: EqBand[];
  range: number;
}

const mix = (a: number, b: number, k: number) => a + (b - a) * k;
/** Frequencies and widths move evenly on the log scale they are heard on. */
const mixLog = (a: number, b: number, k: number) => a * (b / a) ** k;

const mixBand = (a: EqBand, b: EqBand, k: number): EqBand => ({
  ...b,
  hz: mixLog(a.hz, b.hz, k),
  gainDb: mix(a.gainDb, b.gainDb, k),
  q: mixLog(a.q, b.q, k),
});

/** The bands of a line partway to another. A band that is new, gone, switched or of another
 * type grows from nothing or shrinks to it, so the line never jumps. */
function blendBands(from: EqBand[], to: EqBand[], k: number): EqBand[] {
  const going: EqBand[] = [];
  const out = to.map((b, i) => {
    const a = from[i];
    if (a && a.kind === b.kind && a.on === b.on) return mixBand(a, b, k);
    if (a) going.push(a);
    return { ...b, gainDb: b.gainDb * k };
  });
  going.push(...from.slice(to.length));
  return [...out, ...going.map((a) => ({ ...a, gainDb: a.gainDb * (1 - k) }))];
}

/** The graph partway from one state to the next (preset, undo, keys); `k` from 0 to 1. */
export function blend(from: Frame, to: Frame, k: number): Frame {
  if (k >= 1) return to;
  return {
    dots: to.dots.map((b, i) => (from.dots[i] ? mixBand(from.dots[i], b, k) : b)),
    curve: blendBands(from.curve, to.curve, k),
    correction: blendBands(from.correction, to.correction, k),
    range: mix(from.range, to.range, k),
  };
}
