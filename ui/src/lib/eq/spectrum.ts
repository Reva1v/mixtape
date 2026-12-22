// The spectrum behind the curve (spec 018, plan «Spectrum»): frames arrive a few at a time,
// at most ten messages a second, and are played back a moment late so there is always a next
// one to move towards. Pure: the canvas and the subscription live in `EqSpectrum.svelte`.

import type { SpectrumFrames } from "$lib/ipc/bindings/SpectrumFrames";
import { HZ_HIGH, HZ_LOW } from "./curve";

/** What the core sends: 96 log-spaced bands 20 Hz–20 kHz, 30 frames a second. */
export const SPECTRUM_BANDS = 96;
export const FRAME_MS = 1000 / 30;
/** Playback runs this far behind the arrival, the pace of the messages. */
export const DELAY_MS = 100;
/** How long the last frame stands when the next message is late. */
export const HOLD_MS = 100;
/** The time constant of the fall; the rise is immediate. */
export const RELEASE_MS = 250;
/** A byte of level: 0 is this many dB or less … */
export const FLOOR_DB = -84;
/** … and 255 is this much or more. */
export const CEIL_DB = -12;
/** How far the arrival may be from the expected time before the clock is set anew. */
const SLIP_MS = 50;

/** The centre of band `i`. */
export const bandHz = (i: number) => HZ_LOW * (HZ_HIGH / HZ_LOW) ** ((i + 0.5) / SPECTRUM_BANDS);

interface Frame {
  at: number;
  levels: Float32Array;
}

export class FramePlayer {
  #queue: Frame[] = [];
  #levels = new Float32Array(SPECTRUM_BANDS);
  /** The time of the newest frame taken in. */
  #newest = -Infinity;
  #drawnAt: number | null = null;

  /** One message: its frames, oldest first, bytes of level. */
  push(frames: readonly (readonly number[])[], now: number) {
    const count = frames.length;
    if (!count) return;
    // Frames are 1/30 s apart; keep that pace while messages arrive about when expected.
    const expected = this.#newest + count * FRAME_MS;
    const newest = Math.abs(expected - now) <= SLIP_MS ? expected : now;
    frames.forEach((frame, k) => {
      const at = Math.max(newest - (count - 1 - k) * FRAME_MS, this.#newest + 1);
      const levels = new Float32Array(SPECTRUM_BANDS);
      for (let i = 0; i < SPECTRUM_BANDS; i++) {
        levels[i] = Math.min(1, Math.max(0, (frame[i] ?? 0) / 255));
      }
      this.#queue.push({ at, levels });
      this.#newest = at;
    });
    // Nothing draws while the page is hidden: keep what a catch-up could still show.
    if (this.#queue.length > 16) this.#queue.splice(0, this.#queue.length - 16);
  }

  /** The levels to draw at `now`, 0…1. The same array every time. */
  at(now: number): Float32Array {
    const time = now - DELAY_MS;
    const queue = this.#queue;
    while (queue.length > 1 && queue[1].at <= time) queue.shift();
    const prev = queue[0]?.at <= time ? queue[0] : undefined;
    const next = prev ? queue[1] : undefined;
    // After a gap the old frame is over; it must not fade slowly into the new one.
    const stale = !!prev && time - prev.at > HOLD_MS;
    const k = prev && next && !stale ? (time - prev.at) / (next.at - prev.at) : 0;

    const dt = this.#drawnAt === null ? Infinity : Math.max(0, now - this.#drawnAt);
    this.#drawnAt = now;
    const fall = Math.exp(-dt / RELEASE_MS);
    const levels = this.#levels;
    for (let i = 0; i < SPECTRUM_BANDS; i++) {
      let target = 0;
      if (prev && !stale) {
        target = next ? prev.levels[i] + (next.levels[i] - prev.levels[i]) * k : prev.levels[i];
      }
      let level = Math.max(target, levels[i] * fall);
      if (level < 1 / 255) level = 0;
      levels[i] = level;
    }
    return levels;
  }

  /** Nothing left to show at `now`: drawing can stop. */
  idle(now: number): boolean {
    const last = this.#queue.at(-1);
    if (last && now - DELAY_MS - last.at <= HOLD_MS) return false;
    return this.#levels.every((v) => v === 0);
  }

  reset() {
    this.#queue = [];
    this.#levels.fill(0);
    this.#newest = -Infinity;
    this.#drawnAt = null;
  }
}

/** How long the waves take to rise from the floor and to sink back when he switches them. */
export const RISE_MS = 650;
export const SINK_MS = 480;

/** How much of the waves shows, 0…1: they grow out of the floor when switched on and sink into
 * it when switched off, turning back from wherever they are. The clock starts with the first
 * `at` after a change, so a rise waits for the first sound. */
export class Reveal {
  #value = 0;
  #from = 0;
  #to = 0;
  #start: number | null = null;

  get target() {
    return this.#to;
  }
  get settled() {
    return this.#value === this.#to;
  }

  /** `instant` for «reduce motion». */
  turn(on: boolean, instant = false) {
    this.#to = on ? 1 : 0;
    this.#from = instant ? this.#to : this.#value;
    this.#value = this.#from;
    this.#start = null;
  }

  at(now: number): number {
    if (this.settled) return this.#value;
    this.#start ??= now;
    // Turned back halfway, it takes half the time.
    const ms = (this.#to ? RISE_MS : SINK_MS) * Math.abs(this.#to - this.#from);
    const t = Math.min(1, Math.max(0, now - this.#start) / ms);
    // Up it slows down on arrival; down it starts and lands softly.
    const eased = this.#to ? 1 - (1 - t) ** 3 : t * t * (3 - 2 * t);
    this.#value = t === 1 ? this.#to : this.#from + (this.#to - this.#from) * eased;
    return this.#value;
  }
}

/** «After» the equalizer: the levels with the response added. A band with (almost) no sound
 * gets (almost) none of it, so a boost does not lift silence off the floor. */
export function afterEq(levels: Float32Array, responseDb: ArrayLike<number>, out: Float32Array) {
  for (let i = 0; i < levels.length; i++) {
    const v = levels[i];
    const add = ((responseDb[i] ?? 0) / (CEIL_DB - FLOOR_DB)) * Math.min(1, v * 10);
    out[i] = Math.min(1, Math.max(0, v + add));
  }
  return out;
}

export interface SpectrumWanted {
  /** The panel is open. */
  open: boolean;
  playing: boolean;
  /** The page is on screen. */
  visible: boolean;
  /** His switch; `null` = not set. */
  setting: boolean | null;
  reducedMotion: boolean;
}

export const shouldSubscribe = (s: SpectrumWanted) =>
  s.open && s.playing && s.visible && (s.setting ?? !s.reducedMotion);

export interface SpectrumApi {
  start: (onFrames: (f: SpectrumFrames) => void) => Promise<unknown>;
  stop: () => Promise<unknown>;
}

/** Subscribes; the returned function stops, once, and nothing arrives after it. */
export function subscribeSpectrum(api: SpectrumApi, onFrames: (f: SpectrumFrames) => void) {
  let live = true;
  void api.start((f) => live && onFrames(f)).catch(() => {});
  return () => {
    if (!live) return;
    live = false;
    void api.stop().catch(() => {});
  };
}
