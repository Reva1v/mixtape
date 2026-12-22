import { describe, expect, it } from "vitest";
import goldenText from "../../../../crates/audio/tests/fixtures/eq_golden.json?raw";
import type { EqBand } from "$lib/ipc/bindings/EqBand";
import {
  audible,
  bandGain,
  blend,
  curvePaths,
  headroom,
  path,
  response,
  sampleHz,
  scaled,
  scaleRange,
  xScale,
  yScale,
} from "./curve";

interface Golden {
  rates: number[];
  frequencies: Record<string, number[]>;
  sets: {
    name: string;
    bands: EqBand[];
    expected: { rate: number; headroomDb: number; responseDb: number[] }[];
  }[];
}
const golden = JSON.parse(goldenText) as Golden;

const band = (hz: number, gainDb: number, q = 1, extra: Partial<EqBand> = {}): EqBand => ({
  kind: "peak",
  hz,
  gainDb,
  q,
  on: true,
  ...extra,
});

describe("the golden file (shared with the Rust core)", () => {
  it("has every set at every rate", () => {
    expect(golden.sets).toHaveLength(12);
    expect(golden.rates).toEqual([16000, 44100, 48000, 96000, 192000]);
    for (const set of golden.sets) expect(set.expected.map((e) => e.rate)).toEqual(golden.rates);
  });

  for (const set of golden.sets) {
    it(`matches «${set.name}» within 1e-3 dB`, () => {
      for (const { rate, headroomDb, responseDb } of set.expected) {
        const hz = golden.frequencies[String(rate)];
        expect(hz).toHaveLength(64);
        for (let i = 0; i < hz.length; i++) {
          expect(Math.abs(response(set.bands, rate, hz[i]) - responseDb[i])).toBeLessThan(1e-3);
        }
        expect(Math.abs(headroom(set.bands, rate) - headroomDb)).toBeLessThan(1e-3);
      }
    });
  }
});

describe("which bands sound", () => {
  it("leaves out a band that is off or at 0.45 of the rate and above", () => {
    expect(audible(band(1000, 3), 48000)).toBe(true);
    expect(audible(band(1000, 3, 1, { on: false }), 48000)).toBe(false);
    expect(audible(band(7199, 3), 16000)).toBe(true);
    expect(audible(band(7200, 3), 16000)).toBe(false);
    expect(response([band(8000, 12, 1)], 16000, 4000)).toBe(0);
    expect(headroom([band(8000, 12, 1)], 16000)).toBe(0);
    expect(response([band(1000, 6, 1, { on: false })], 48000, 1000)).toBe(0);
  });

  it("still knows the own response of a band that is off", () => {
    expect(bandGain(band(1000, 6, 1, { on: false }), 48000, 1000)).toBeCloseTo(6, 6);
  });
});

describe("headroom", () => {
  it("is never positive and ignores cuts", () => {
    expect(headroom([], 48000)).toBe(0);
    expect(headroom([band(1000, -12)], 48000)).toBe(0);
    expect(Object.is(headroom([band(1000, -12)], 48000), 0)).toBe(true);
    expect(headroom([band(1000, 6)], 48000)).toBeCloseTo(-6, 3);
  });

  it("looks at every band's centre, between the sweep's points", () => {
    // Q 20 is narrower than the step of the 512 points: only the centre finds its full height.
    expect(headroom([band(997.3, 24, 20)], 48000)).toBeCloseTo(-24, 6);
  });

  it("stays finite for twelve bands at +24 dB", () => {
    const many = Array.from({ length: 12 }, (_, i) => band(30 * 1.6 ** i, 24, 0.1));
    expect(Number.isFinite(headroom(many, 48000))).toBe(true);
    expect(headroom(many, 48000)).toBeLessThan(-24);
  });
});

describe("the strength of a correction", () => {
  const bands = [band(100, 6), band(1000, -4)];
  it("scales the gains only", () => {
    expect(scaled(bands, 0.5).map((b) => [b.hz, b.gainDb])).toEqual([
      [100, 3],
      [1000, -2],
    ]);
    expect(scaled(bands, 0).every((b) => b.gainDb === 0)).toBe(true);
    expect(scaled(bands, 1)).toEqual(bands);
    expect(bands[0].gainDb).toBe(6);
  });

  it("is kept inside 0…1, rubbish counting as none", () => {
    expect(scaled(bands, 3)).toEqual(bands);
    expect(scaled(bands, -1)[0].gainDb).toBe(0);
    expect(scaled(bands, NaN)[0].gainDb).toBe(0);
  });
});

describe("the graph's scales", () => {
  it("put 20 Hz and 20 kHz at the ends and invert", () => {
    const x = xScale(600);
    expect(x.toPx(20)).toBeCloseTo(0, 9);
    expect(x.toPx(20000)).toBeCloseTo(600, 9);
    expect(x.toPx(200)).toBeCloseTo(200, 9);
    for (const hz of [20, 63, 1000, 4321, 20000]) expect(x.toHz(x.toPx(hz))).toBeCloseTo(hz, 6);
  });

  it("put 0 dB in the middle and invert", () => {
    const y = yScale(200, 12);
    expect(y.toPx(12)).toBe(0);
    expect(y.toPx(0)).toBe(100);
    expect(y.toPx(-12)).toBe(200);
    expect(yScale(200, 24).toPx(12)).toBe(50);
    for (const db of [-12, -3.5, 0, 7.25]) expect(y.toDb(y.toPx(db))).toBeCloseTo(db, 9);
  });

  it("is ±12 until a dot or a line passes 12", () => {
    expect(scaleRange([band(1000, 12)], [], 48000)).toBe(12);
    expect(scaleRange([band(1000, 12.1)], [], 48000)).toBe(24);
    expect(scaleRange([band(1000, -12.1)], [], 48000)).toBe(24);
    // A dot that is off is still drawn, so it needs room too.
    expect(scaleRange([band(1000, 18, 1, { on: false })], [], 48000)).toBe(24);
    // Two dots inside the scale, their sum outside it.
    expect(scaleRange([band(1000, 8, 0.7), band(1100, 8, 0.7)], [], 48000)).toBe(24);
    expect(scaleRange([band(1000, -8, 0.7), band(1100, -8, 0.7)], [], 48000)).toBe(24);
    // The correction's line alone.
    expect(scaleRange([], [band(1000, 14)], 48000)).toBe(24);
    expect(scaleRange([], [], 48000)).toBe(12);
  });
});

describe("the drawn line", () => {
  it("is a straight line along 0 dB for an empty curve", () => {
    const { line, area } = curvePaths([], 48000, 100, 80, 12);
    const points = line.slice(1).split("L");
    expect(line.startsWith("M0 40L")).toBe(true);
    expect(points.every((p) => p.endsWith(" 40"))).toBe(true);
    expect(points.at(-1)).toBe("100 40");
    expect(area.endsWith("L100 40L0 40Z")).toBe(true);
  });

  it("goes through every band's centre, so a narrow peak is whole", () => {
    const narrow = band(997.3, 12, 20);
    expect(sampleHz(10, [narrow], 48000)).toContain(997.3);
    const y = (p: string) => Number(p.split(" ")[1]);
    const top = Math.min(
      ...curvePaths([narrow], 48000, 40, 100, 12).line.slice(1).split("L").map(y),
    );
    expect(top).toBeCloseTo(0, 1);
  });

  it("is sampled in order, and not outside the graph", () => {
    const hz = sampleHz(50, [band(8, 3), band(21000, 3), band(500, 3)], 48000);
    expect(hz[0]).toBe(20);
    expect(hz.at(-1)).toBeCloseTo(20000, 6);
    expect([...hz].sort((a, b) => a - b)).toEqual(hz);
    expect(hz).toContain(500);
    expect(hz).not.toContain(8);
    expect(hz).not.toContain(21000);
  });

  it("ends at half the rate, above which nothing plays", () => {
    const bands = [band(1000, 6), band(10000, 6)];
    const hz = sampleHz(600, bands, 16000);
    expect(hz.at(-1)).toBeCloseTo(8000, 6);
    expect(hz).not.toContain(10000);
    const { line, area } = curvePaths(bands, 16000, 600, 100, 12);
    const end = Math.round(xScale(600).toPx(8000) * 100) / 100;
    expect(line.slice(line.lastIndexOf("L") + 1).split(" ")[0]).toBe(String(end));
    expect(area.endsWith(`L${end} 50L0 50Z`)).toBe(true);
  });

  it("is written as an SVG path with short numbers", () => {
    expect(
      path([
        [0, 1],
        [2.123456, 3],
      ]),
    ).toBe("M0 1L2.12 3");
    expect(path([])).toBe("");
  });
});

describe("blending one graph into the next", () => {
  const frame = (curve: EqBand[], correction: EqBand[] = [], range = 12) => ({
    dots: curve,
    curve,
    correction,
    range,
  });
  const from = frame([band(100, 0, 1)]);
  const to = frame([band(400, 8, 4)], [], 24);

  it("moves gain evenly and frequency and width on the log scale", () => {
    const half = blend(from, to, 0.5);
    expect(half.curve[0].gainDb).toBe(4);
    expect(half.curve[0].hz).toBeCloseTo(200, 9);
    expect(half.curve[0].q).toBeCloseTo(2, 9);
    expect(half.dots).toEqual(half.curve);
    expect(half.range).toBe(18);
  });

  it("ends exactly on the target", () => {
    expect(blend(from, to, 1)).toBe(to);
    expect(blend(from, to, 1.2)).toBe(to);
  });

  it("never lets the line jump: new, gone, switched and retyped bands grow and shrink", () => {
    const two = [band(100, 6), band(1000, -8, 2)];
    const cases: [EqBand[], EqBand[]][] = [
      [two, [...two, band(5000, 9)]],
      [two, [two[1]]],
      [two, []],
      [[], two],
      [two, [two[0], { ...two[1], on: false }]],
      [two, [two[0], { ...two[1], kind: "highShelf" }]],
    ];
    for (const [a, b] of cases) {
      for (const [x, y] of [
        [frame(a), frame(b)],
        [frame([], a), frame([], b)],
      ]) {
        const pick = x.curve.length || y.curve.length ? "curve" : "correction";
        const at = (k: number, hz: number) => response(blend(x, y, k)[pick], 48000, hz);
        for (const hz of [60, 100, 1000, 5000, 12000]) {
          expect(at(0, hz)).toBeCloseTo(response(a, 48000, hz), 9);
          expect(at(0.999999, hz)).toBeCloseTo(response(b, 48000, hz), 3);
          for (let k = 0; k < 1; k += 0.05)
            expect(Math.abs(at(k + 0.05, hz) - at(k, hz))).toBeLessThan(2);
        }
      }
    }
  });

  it("keeps one dot per band, a new one in its own place", () => {
    const more = frame([band(400, 8, 4, { kind: "lowShelf" }), band(1000, 2)]);
    const half = blend(from, more, 0.5);
    expect(half.dots).toHaveLength(2);
    expect(half.dots[0]).toMatchObject({ kind: "lowShelf", gainDb: 4 });
    expect(half.dots[1]).toEqual(more.dots[1]);
    expect(blend(more, from, 0.5).dots).toHaveLength(1);
  });
});
