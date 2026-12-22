import { describe, expect, it, vi } from "vitest";
import {
  afterEq,
  bandHz,
  DELAY_MS,
  FRAME_MS,
  FramePlayer,
  RELEASE_MS,
  Reveal,
  RISE_MS,
  shouldSubscribe,
  SINK_MS,
  SPECTRUM_BANDS,
  subscribeSpectrum,
  type SpectrumWanted,
} from "./spectrum";

/** A frame with every band at this byte. */
const flat = (v: number) => new Array<number>(SPECTRUM_BANDS).fill(v);
const first = (p: FramePlayer, now: number) => p.at(now)[0];

describe("the frame player", () => {
  it("plays 100 ms behind", () => {
    const p = new FramePlayer();
    p.push([flat(255)], 1000);
    expect(first(p, 1000)).toBe(0);
    expect(first(p, 1000 + DELAY_MS - 1)).toBe(0);
    expect(first(p, 1000 + DELAY_MS)).toBe(1);
  });

  it("moves between two frames", () => {
    const p = new FramePlayer();
    p.push([flat(51), flat(255)], 1000);
    expect(first(p, 1100 - FRAME_MS)).toBeCloseTo(0.2, 6);
    expect(first(p, 1100 - FRAME_MS / 2)).toBeCloseTo(0.6, 6);
    expect(first(p, 1100)).toBeCloseTo(1, 6);
  });

  it("takes 1 to 4 frames a message, each a thirtieth of a second apart", () => {
    for (const n of [1, 2, 3, 4]) {
      const p = new FramePlayer();
      p.push(
        Array.from({ length: n }, (_, i) => flat((i + 1) * 60)),
        1000,
      );
      for (let i = 0; i < n; i++) {
        const t = 1100 - (n - 1 - i) * FRAME_MS;
        expect(first(p, t + 0.001)).toBeCloseTo(((i + 1) * 60) / 255, 3);
      }
    }
  });

  it("ignores an empty message", () => {
    const p = new FramePlayer();
    p.push([], 1000);
    expect(p.idle(1000)).toBe(true);
  });

  it("keeps an even pace when messages arrive a little early or late", () => {
    const p = new FramePlayer();
    const three = () => [flat(30), flat(30), flat(30)];
    p.push(three(), 1000);
    p.push(three(), 1100 + 30);
    p.push(three(), 1200 - 25);
    let previous = first(p, 1100);
    for (let t = 1116; t < 1300; t += 16) {
      const v = first(p, t);
      expect(v).toBeCloseTo(30 / 255, 6);
      previous = v;
    }
    expect(previous).toBeGreaterThan(0);
  });

  it("rises at once and falls slowly", () => {
    const p = new FramePlayer();
    p.push([flat(255)], 1000);
    p.push([flat(0)], 1000 + FRAME_MS);
    expect(first(p, 1100)).toBe(1);
    const after = first(p, 1100 + FRAME_MS);
    expect(after).toBeCloseTo(Math.exp(-FRAME_MS / RELEASE_MS), 3);
    expect(first(p, 1100 + FRAME_MS + RELEASE_MS)).toBeCloseTo(after / Math.E, 3);
  });

  it("holds the last frame a moment when the next message is late, then falls to 0 without a jump", () => {
    const p = new FramePlayer();
    p.push([flat(255)], 1000);
    let previous = first(p, 1100);
    expect(first(p, 1190)).toBe(1);
    for (let t = 1190; t < 4000; t += 16) {
      const v = first(p, t);
      expect(v).toBeLessThanOrEqual(previous);
      expect(previous - v).toBeLessThan(0.07);
      previous = v;
    }
    expect(previous).toBe(0);
    expect(p.idle(4000)).toBe(true);
  });

  it("comes back after a gap without crawling up from the old frame", () => {
    const p = new FramePlayer();
    p.push([flat(100)], 1000);
    for (let t = 1100; t < 6000; t += 16) p.at(t);
    p.push([flat(200)], 6000);
    expect(first(p, 6050)).toBe(0);
    expect(first(p, 6100)).toBeCloseTo(200 / 255, 6);
  });

  it("is busy while a frame waits or still shows", () => {
    const p = new FramePlayer();
    expect(p.idle(0)).toBe(true);
    p.push([flat(255)], 1000);
    expect(p.idle(1000)).toBe(false);
    p.at(1100);
    expect(p.idle(1100)).toBe(false);
    p.reset();
    expect(p.idle(1100)).toBe(true);
    expect(first(p, 1100)).toBe(0);
  });

  it("survives a short frame and values out of range", () => {
    const p = new FramePlayer();
    p.push([[999, -5]], 1000);
    const levels = p.at(1100);
    expect(levels).toHaveLength(SPECTRUM_BANDS);
    expect([levels[0], levels[1], levels[2]]).toEqual([1, 0, 0]);
  });

  it("does not pile up frames while nothing draws", () => {
    const p = new FramePlayer();
    for (let i = 0; i < 200; i++) p.push([flat(255), flat(255), flat(255)], 1000 + i * 100);
    expect(first(p, 1000 + 199 * 100 + DELAY_MS)).toBe(1);
  });
});

describe("the waves switched on and off", () => {
  it("rise from the floor to full height, counted from the first look", () => {
    const r = new Reveal();
    r.turn(true);
    expect(r.at(5000)).toBe(0);
    const way = [100, 300, 500].map((ms) => r.at(5000 + ms));
    expect(way[0]).toBeGreaterThan(0);
    expect(way[1]).toBeGreaterThan(way[0]);
    expect(way[2]).toBeGreaterThan(way[1]);
    expect(way[2]).toBeLessThan(1);
    expect(r.settled).toBe(false);
    expect(r.at(5000 + RISE_MS)).toBe(1);
    expect(r.settled).toBe(true);
    expect(r.at(99_999)).toBe(1);
  });

  it("sink all the way and stay down", () => {
    const r = new Reveal();
    r.turn(true, true);
    r.turn(false);
    expect(r.at(0)).toBe(1);
    expect(r.at(SINK_MS / 2)).toBeCloseTo(0.5);
    expect(r.at(SINK_MS)).toBe(0);
    expect(r.settled).toBe(true);
  });

  it("turn back from where they are, without a jump and in less time", () => {
    const r = new Reveal();
    r.turn(true, true);
    r.turn(false);
    r.at(0);
    const half = r.at(SINK_MS / 2);
    r.turn(true);
    expect(r.at(1000)).toBeCloseTo(half);
    expect(r.at(1000 + RISE_MS / 2 - 1)).toBeLessThan(1);
    expect(r.at(1000 + RISE_MS / 2 + 1)).toBe(1);
  });

  it("change at once with reduced motion", () => {
    const r = new Reveal();
    r.turn(true, true);
    expect(r.at(0)).toBe(1);
    r.turn(false, true);
    expect(r.settled).toBe(true);
    expect(r.at(1)).toBe(0);
  });
});

describe("the picture after the equalizer", () => {
  const out = new Float32Array(3);
  const levels = Float32Array.from([0.5, 0, 0.05]);

  it("adds the response on the 72 dB scale of the levels", () => {
    afterEq(Float32Array.from([0.5]), [7.2], out);
    expect(out[0]).toBeCloseTo(0.6, 6);
    afterEq(Float32Array.from([0.5]), [-7.2], out);
    expect(out[0]).toBeCloseTo(0.4, 6);
  });

  it("does not lift silence, and stays inside the plot", () => {
    afterEq(levels, [72, 72, 7.2], out);
    expect(out[0]).toBe(1);
    expect(out[1]).toBe(0);
    expect(out[2]).toBeCloseTo(0.05 + 0.05, 6);
    afterEq(levels, [-72, -72, -72], out);
    expect(Array.from(out)).toEqual([0, 0, 0]);
  });

  it("has a response for each of the 96 bands", () => {
    expect(bandHz(0)).toBeCloseTo(20.7, 1);
    expect(bandHz(95)).toBeCloseTo(19293, 0);
    expect(bandHz(48)).toBeGreaterThan(bandHz(47));
  });
});

describe("when the spectrum is asked for", () => {
  const yes: SpectrumWanted = {
    open: true,
    playing: true,
    visible: true,
    setting: null,
    reducedMotion: false,
  };

  it("needs the panel open, music playing and the page on screen", () => {
    expect(shouldSubscribe(yes)).toBe(true);
    expect(shouldSubscribe({ ...yes, open: false })).toBe(false);
    expect(shouldSubscribe({ ...yes, playing: false })).toBe(false);
    expect(shouldSubscribe({ ...yes, visible: false })).toBe(false);
  });

  it("follows his switch, and without it stays off with reduced motion", () => {
    expect(shouldSubscribe({ ...yes, setting: false })).toBe(false);
    expect(shouldSubscribe({ ...yes, reducedMotion: true })).toBe(false);
    expect(shouldSubscribe({ ...yes, reducedMotion: true, setting: true })).toBe(true);
  });
});

describe("the subscription", () => {
  const api = () => {
    let send: (f: { frames: number[][] }) => void = () => {};
    return {
      start: vi.fn(async (h: typeof send) => void (send = h)),
      stop: vi.fn(async () => {}),
      emit: () => send({ frames: [] }),
    };
  };

  it("stops once, and nothing arrives after it", () => {
    const a = api();
    const got = vi.fn();
    const stop = subscribeSpectrum(a, got);
    expect(a.start).toHaveBeenCalledTimes(1);
    a.emit();
    expect(got).toHaveBeenCalledTimes(1);
    stop();
    stop();
    expect(a.stop).toHaveBeenCalledTimes(1);
    a.emit();
    expect(got).toHaveBeenCalledTimes(1);
  });

  it("survives a core that cannot start it", async () => {
    const a = api();
    a.start.mockRejectedValue(new Error("no core"));
    a.stop.mockRejectedValue(new Error("no core"));
    expect(() => subscribeSpectrum(a, () => {})()).not.toThrow();
    await Promise.resolve();
  });
});
