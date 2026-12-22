// Changes to the equalizer's settings (spec 018): pure functions from one `EqSettings` to the
// next, the undo history and the words a screen reader says for a dot. A change that changes
// nothing returns the very same object.

import type { BandKind } from "$lib/ipc/bindings/BandKind";
import type { EqBand } from "$lib/ipc/bindings/EqBand";
import type { EqPreset } from "$lib/ipc/bindings/EqPreset";
import type { EqSettings } from "$lib/ipc/bindings/EqSettings";
import type { OutputCorrection } from "$lib/ipc/bindings/OutputCorrection";

/** The limits of `EqBand::sane` in the core. */
export const HZ_MIN = 5;
export const HZ_MAX = 22_000;
export const GAIN_MAX = 24;
export const Q_MIN = 0.1;
export const Q_MAX = 20;
/** How far dragging and keys take a dot; exact numbers go to `GAIN_MAX`. */
export const DRAG_DB = 12;
export const MAX_CURVE_BANDS = 12;
export const MAX_CORRECTION_BANDS = 20;
/** The session's limits on own presets. */
export const MAX_OWN_PRESETS = 50;
export const MAX_NAME = 40;

const KINDS: readonly BandKind[] = ["peak", "lowShelf", "highShelf"];

export const clamp = (v: number, min: number, max: number) => Math.min(max, Math.max(min, v));
/** Steps of a tenth of a dB, without float dust. */
export const roundDb = (db: number) => Math.round(db * 10) / 10 + 0;
export const roundHz = (hz: number) => (hz < 100 ? Math.round(hz * 10) / 10 : Math.round(hz));
export const roundQ = (q: number) => Math.round(q * 100) / 100;

const sameBand = (a: EqBand, b: EqBand) =>
  a.kind === b.kind && a.hz === b.hz && a.gainDb === b.gainDb && a.q === b.q && a.on === b.on;

export const sameBands = (a: readonly EqBand[], b: readonly EqBand[]) =>
  a.length === b.length && a.every((x, i) => sameBand(x, b[i]));

/** A changed curve is nobody's preset any more. */
const custom = (s: EqSettings, curve: EqBand[]): EqSettings => ({ ...s, curve, preset: null });

/** Band `i` with these values brought inside the limits; numbers that are not finite are
 * ignored. */
export function moveBand(s: EqSettings, i: number, change: Partial<EqBand>): EqSettings {
  const old = s.curve[i];
  if (!old) return s;
  const num = (v: number | undefined, keep: number, min: number, max: number) =>
    v !== undefined && Number.isFinite(v) ? clamp(v, min, max) : keep;
  const band: EqBand = {
    kind: change.kind && KINDS.includes(change.kind) ? change.kind : old.kind,
    hz: num(change.hz, old.hz, HZ_MIN, HZ_MAX),
    gainDb: num(change.gainDb, old.gainDb, -GAIN_MAX, GAIN_MAX),
    q: num(change.q, old.q, Q_MIN, Q_MAX),
    on: change.on ?? old.on,
  };
  if (sameBand(old, band)) return s;
  return custom(
    s,
    s.curve.map((b, k) => (k === i ? band : b)),
  );
}

export const toggleBand = (s: EqSettings, i: number): EqSettings =>
  s.curve[i] ? moveBand(s, i, { on: !s.curve[i].on }) : s;

/** A number as a person types it (`3,5`, ` -2 `); `null` for anything else. */
export function parseNumber(raw: unknown): number | null {
  if (typeof raw === "number") return Number.isFinite(raw) ? raw : null;
  if (typeof raw !== "string") return null;
  const text = raw.trim().replace(",", ".").replace("−", "-");
  if (!text) return null;
  const v = Number(text);
  return Number.isFinite(v) ? v : null;
}

/** One form field of a band; rubbish keeps the old value. */
export function setField(s: EqSettings, i: number, field: keyof EqBand, raw: unknown): EqSettings {
  if (field === "kind") return moveBand(s, i, { kind: raw as BandKind });
  if (field === "on") return typeof raw === "boolean" ? moveBand(s, i, { on: raw }) : s;
  const v = parseNumber(raw);
  return v === null ? s : moveBand(s, i, { [field]: v });
}

/** A new peak; `null` when the curve is full. */
export function addBand(
  s: EqSettings,
  hz: number,
  gainDb: number,
  q = 1,
): { settings: EqSettings; index: number } | null {
  if (s.curve.length >= MAX_CURVE_BANDS) return null;
  const band: EqBand = {
    kind: "peak",
    hz: clamp(hz, HZ_MIN, HZ_MAX),
    gainDb: clamp(gainDb, -GAIN_MAX, GAIN_MAX),
    q: clamp(q, Q_MIN, Q_MAX),
    on: true,
  };
  return { settings: custom(s, [...s.curve, band]), index: s.curve.length };
}

/** Where a band added by a button goes: the middle of the widest empty stretch of the graph. */
export function freeSpot(curve: readonly EqBand[]): number {
  const marks = [20, ...curve.map((b) => clamp(b.hz, 20, 20_000)), 20_000].sort((a, b) => a - b);
  let at = 0;
  for (let i = 1; i < marks.length - 1; i++) {
    if (marks[i + 1] / marks[i] > marks[at + 1] / marks[at]) at = i;
  }
  return roundHz(Math.sqrt(marks[at] * marks[at + 1]));
}

/** Without band `i`; `selected` is the dot that takes its place. */
export function removeBand(
  s: EqSettings,
  i: number,
): { settings: EqSettings; selected: number | null } {
  if (!s.curve[i]) return { settings: s, selected: null };
  const curve = s.curve.filter((_, k) => k !== i);
  return {
    settings: custom(s, curve),
    selected: curve.length ? Math.min(i, curve.length - 1) : null,
  };
}

/** Where the arrows and dragging may take a value: the usual limits, or as far as it already is. */
export const dragLimits = (gainDb: number): [number, number] => [
  Math.min(-DRAG_DB, gainDb),
  Math.max(DRAG_DB, gainDb),
];

/** A step from the keyboard. `octaves` moves the frequency, `factor` multiplies the width. */
export type Nudge =
  | { type: "gain"; delta: number }
  | { type: "gainTo"; value: number }
  | { type: "freq"; octaves: number }
  | { type: "q"; factor: number };

export function nudge(s: EqSettings, i: number, step: Nudge): EqSettings {
  const b = s.curve[i];
  if (!b) return s;
  switch (step.type) {
    case "gain": {
      const [min, max] = dragLimits(b.gainDb);
      return moveBand(s, i, { gainDb: clamp(roundDb(b.gainDb + step.delta), min, max) });
    }
    case "gainTo":
      return moveBand(s, i, { gainDb: step.value });
    case "freq": {
      const min = Math.min(20, b.hz);
      const max = Math.max(20_000, b.hz);
      return moveBand(s, i, { hz: clamp(roundHz(b.hz * 2 ** step.octaves), min, max) });
    }
    case "q":
      return moveBand(s, i, { q: clamp(roundQ(b.q * step.factor), Q_MIN, Q_MAX) });
  }
}

/** The wheel over a dot: up narrows, 10 % a notch; a touchpad moves in proportion. */
export function wheelQ(s: EqSettings, i: number, deltaY: number, deltaMode = 0): EqSettings {
  const b = s.curve[i];
  if (!b || !deltaY) return s;
  const px = deltaY * (deltaMode === 1 ? 33 : deltaMode === 2 ? 100 : 1);
  const notches = clamp(px / 100, -3, 3);
  const q = clamp(b.q * 1.1 ** -notches, Q_MIN, Q_MAX);
  // Fine enough that a small touchpad step is not rounded away.
  return moveBand(s, i, { q: Math.round(q * 1000) / 1000 });
}

/** The preset's bands become the curve, and the equalizer turns on. */
export function applyPreset(s: EqSettings, preset: EqPreset): EqSettings {
  if (s.on && s.preset === preset.id && sameBands(s.curve, preset.bands)) return s;
  return { ...s, on: true, preset: preset.id, curve: preset.bands.map((b) => ({ ...b })) };
}

/** A whole curve from elsewhere (a pasted profile): the first 12 bands. */
export function setCurve(s: EqSettings, bands: readonly EqBand[]): EqSettings {
  const curve = bands.slice(0, MAX_CURVE_BANDS).map((b) => ({ ...b }));
  return sameBands(curve, s.curve) ? s : custom(s, curve);
}

// ---- Own presets ----

/** 1–40 characters after trimming; `null` otherwise. */
export function presetName(name: string): string | null {
  const text = name.trim();
  const length = [...text].length;
  return length >= 1 && length <= MAX_NAME ? text : null;
}

/** The curve saved under a new id; `null` for a bad name or a 51st preset. */
export function savePreset(s: EqSettings, name: string): EqSettings | null {
  const text = presetName(name);
  if (!text || s.ownPresets.length >= MAX_OWN_PRESETS) return null;
  const next = Math.max(0, ...s.ownPresets.map((p) => Number(p.id.slice(4)) || 0)) + 1;
  const preset: EqPreset = { id: `own:${next}`, name: text, bands: s.curve.map((b) => ({ ...b })) };
  return { ...s, preset: preset.id, ownPresets: [...s.ownPresets, preset] };
}

export function renamePreset(s: EqSettings, id: string, name: string): EqSettings | null {
  const text = presetName(name);
  if (!text || !s.ownPresets.some((p) => p.id === id)) return null;
  return { ...s, ownPresets: s.ownPresets.map((p) => (p.id === id ? { ...p, name: text } : p)) };
}

/** The curve stays; only its name goes when it was this preset. */
export function deletePreset(s: EqSettings, id: string): EqSettings {
  if (!s.ownPresets.some((p) => p.id === id)) return s;
  return {
    ...s,
    preset: s.preset === id ? null : s.preset,
    ownPresets: s.ownPresets.filter((p) => p.id !== id),
  };
}

// ---- Headphone correction (one per output) ----

/** Sets or replaces the correction of `correction.device`. */
export function setCorrection(s: EqSettings, correction: OutputCorrection): EqSettings {
  const rest = s.outputs.filter((o) => o.device !== correction.device);
  const bands = correction.bands.slice(0, MAX_CORRECTION_BANDS);
  return { ...s, outputs: [...rest, { ...correction, bands }] };
}

export function changeCorrection(
  s: EqSettings,
  device: string,
  change: Partial<Pick<OutputCorrection, "on" | "strength">>,
): EqSettings {
  const old = s.outputs.find((o) => o.device === device);
  if (!old) return s;
  const on = change.on ?? old.on;
  const strength =
    change.strength !== undefined && Number.isFinite(change.strength)
      ? clamp(change.strength, 0, 1)
      : old.strength;
  if (on === old.on && strength === old.strength) return s;
  return { ...s, outputs: s.outputs.map((o) => (o === old ? { ...old, on, strength } : o)) };
}

export function removeCorrection(s: EqSettings, device: string): EqSettings {
  if (!s.outputs.some((o) => o.device === device)) return s;
  return { ...s, outputs: s.outputs.filter((o) => o.device !== device) };
}

// ---- History ----

/** What one undo step brings back: everything that changes the sound, and the preset's name. */
export type Snapshot = Pick<EqSettings, "on" | "preset" | "curve" | "outputs">;

export const snapshot = ({ on, preset, curve, outputs }: EqSettings): Snapshot => ({
  on,
  preset,
  curve,
  outputs,
});

/** The part of the settings the engine hears, to tell whether it has to be told. */
export const soundKey = ({ on, curve, outputs }: EqSettings) =>
  JSON.stringify([on, curve, outputs]);

export const sameSnapshot = (a: Snapshot, b: Snapshot) =>
  JSON.stringify(snapshot(a as EqSettings)) === JSON.stringify(snapshot(b as EqSettings));

export class History<T> {
  #past: T[] = [];
  #future: T[] = [];

  constructor(readonly limit = 50) {}

  get canUndo() {
    return this.#past.length > 0;
  }
  get canRedo() {
    return this.#future.length > 0;
  }

  /** `before` is the state a new step started from; what was undone is gone. */
  record(before: T) {
    this.#past.push(before);
    if (this.#past.length > this.limit) this.#past.shift();
    this.#future = [];
  }

  undo(current: T): T | undefined {
    const previous = this.#past.pop();
    if (previous !== undefined) this.#future.push(current);
    return previous;
  }

  redo(current: T): T | undefined {
    const next = this.#future.pop();
    if (next !== undefined) this.#past.push(current);
    return next;
  }

  clear() {
    this.#past = [];
    this.#future = [];
  }
}

// ---- Words ----

/** The texts of the graph; the panel passes them in (from the `eq.ts` dictionaries). */
export interface CurveTexts {
  /** BCP 47 tag, for the numbers. */
  tag: string;
  /** What the graph is called. */
  title: string;
  /** The five dots of the simple view, low to high. */
  names: readonly string[];
  band: (n: number) => string;
  /** «Bass, 80 hertz, plus 0.5 decibels»; `db` comes worded, sign included. The numbers
   * themselves choose the form of the words. */
  dot: (name: string, hz: string, db: string, hzValue: number, dbValue: number) => string;
  plus: string;
  minus: string;
  /** Short units of the label at a dot. */
  units: { hz: string; khz: string; db: string };
  /** A band that is switched off. */
  off: string;
  inaudible: string;
  /** The menu of a dot in the expert view. */
  kinds: Record<BandKind, string>;
  enabled: string;
  reset: string;
  delete: string;
  /** A 13th band was asked for. */
  full: string;
}

/** The five bands of every built-in preset, by which the simple view names its dots. */
const SLOTS: readonly (readonly [BandKind, number])[] = [
  ["lowShelf", 80],
  ["peak", 250],
  ["peak", 1000],
  ["peak", 4000],
  ["highShelf", 10000],
];

export function dotName(band: EqBand, i: number, texts: CurveTexts): string {
  const slot = SLOTS.findIndex(([kind, hz]) => kind === band.kind && Math.abs(band.hz - hz) < 0.5);
  return texts.names[slot] ?? texts.band(i + 1);
}

const number = (v: number, tag: string, digits: number, grouping = false) =>
  v.toLocaleString(tag, { maximumFractionDigits: digits, useGrouping: grouping });

/** «80 Hz», «1.25 kHz». */
export function formatHz(hz: number, texts: CurveTexts): string {
  if (roundHz(hz) < 1000) return `${number(roundHz(hz), texts.tag, 1)} ${texts.units.hz}`;
  return `${number(hz / 1000, texts.tag, 2)} ${texts.units.khz}`;
}

/** «+3.5 dB», «−12 dB», «0 dB». */
export function formatDb(db: number, texts: CurveTexts): string {
  const v = roundDb(db);
  const sign = v > 0 ? "+" : v < 0 ? "−" : "";
  return `${sign}${number(Math.abs(v), texts.tag, 1)} ${texts.units.db}`;
}

export const formatQ = (q: number, texts: CurveTexts) => `Q ${number(roundQ(q), texts.tag, 2)}`;

/** What a screen reader says for dot `i` (`aria-valuetext`). */
export function valueText(band: EqBand, i: number, texts: CurveTexts): string {
  const db = roundDb(band.gainDb);
  const word = db > 0 ? `${texts.plus} ` : db < 0 ? `${texts.minus} ` : "";
  return texts.dot(
    dotName(band, i, texts),
    number(roundHz(band.hz), texts.tag, 1),
    `${word}${number(Math.abs(db), texts.tag, 1)}`,
    roundHz(band.hz),
    db,
  );
}
