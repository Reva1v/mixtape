// The equalizer's part of the dev mock (`mock.ts`): made-up settings, a few headphones with
// their profiles, and a spectrum that moves. `eq=` picks what the panel shows.

import type { Channel } from "@tauri-apps/api/core";
import type { BandKind } from "./bindings/BandKind";
import type { EqBand } from "./bindings/EqBand";
import type { EqPreset } from "./bindings/EqPreset";
import type { EqSettings } from "./bindings/EqSettings";
import type { EqView } from "./bindings/EqView";
import type { HeadphoneModel } from "./bindings/HeadphoneModel";
import type { HeadphoneProfile } from "./bindings/HeadphoneProfile";
import type { Parsed } from "./bindings/Parsed";
import type { SpectrumFrames } from "./bindings/SpectrumFrames";

export type EqScene =
  | "simple"
  | "expert"
  | "picker"
  | "profiles"
  | "empty"
  | "import"
  | "off"
  | "loading"
  | "nooutput"
  | "failed";

const band = (hz: number, gainDb: number, q = 1, kind: BandKind = "peak"): EqBand => ({ kind, hz, gainDb, q, on: true });
const five = (g: number[]): EqBand[] => [
  band(80, g[0], 0.71, "lowShelf"),
  band(250, g[1]),
  band(1000, g[2]),
  band(4000, g[3]),
  band(10000, g[4], 0.71, "highShelf"),
];

const builtin: EqPreset[] = (
  [
    ["flat", [0, 0, 0, 0, 0]],
    ["bassUp", [4.5, 0, 0, 0, 0]],
    ["bassDown", [-4, 0, 0, 0, 0]],
    ["trebleUp", [0, 0, 0, 0.5, 4]],
    ["trebleDown", [0, 0, 0, -0.5, -4]],
    ["vocal", [-2, -1, 2, 2.5, 0]],
    ["warm", [2.5, 1, 0, -1, -2.5]],
    ["quiet", [5, 1, 0, 0.5, 3]],
  ] as const
).map(([id, g]) => ({ id, name: id, bands: five([...g]) }));

const OUTPUT = { key: "Speakers (FiiO K11)", name: "Speakers (FiiO K11)", rate: 48000 };

const correction = [
  band(105, -2.5, 0.7, "lowShelf"),
  band(210, -2.1, 0.9),
  band(1900, 1.6, 1.4),
  band(3300, -2.4, 2),
  band(6200, 2.2, 3),
  band(10000, -1.8, 0.7, "highShelf"),
];

function initial(scene: EqScene): EqSettings {
  const expert = scene === "expert";
  const curve = five([4, -1, 0, 1.5, 2.5]);
  if (expert) curve.splice(3, 0, band(2200, -3.5, 2.4));
  return {
    version: 1,
    on: scene !== "off",
    preset: null,
    curve,
    ownPresets: [{ id: "own:1", name: "Вечер", bands: five([2, 0, -1, 0, -2]) }],
    outputs: [
      {
        device: OUTPUT.key,
        on: true,
        strength: 0.7,
        profile: { modelId: "truthear-zero-red", model: "Truthear Zero Red", author: "oratory1990", details: "Harman in-ear 2019v2" },
        bands: correction,
      },
    ],
    expert,
    spectrum: null,
  };
}

const model = (id: string, vendor: string, name: string, profiles: number): HeadphoneModel => ({ id, vendor, name, form: "in_ear", profiles });
const MODELS: HeadphoneModel[] = [
  model("truthear-zero-red", "Truthear", "Zero Red", 5),
  model("truthear-zero", "Truthear", "Zero", 4),
  model("truthear-zero-red-2", "Truthear", "x Crinacle Zero:RED", 2),
  model("7hz-zero-2", "7Hz", "x Crinacle Zero:2", 6),
  model("sennheiser-hd-600", "Sennheiser", "HD 600", 11),
  model("sennheiser-hd-650", "Sennheiser", "HD 650", 9),
  model("moondrop-blessing-3", "Moondrop", "Blessing 3", 1),
];

const PROFILES: HeadphoneProfile[] = [
  ["oratory1990", "Harman in-ear 2019v2 target", "https://reddit.com/r/oratory1990"],
  ["AutoEq", "Measured by oratory1990", "https://github.com/jaakkopasanen/AutoEq"],
  ["AutoEq", "Measured by crinacle · IEC 711", "https://crinacle.com"],
  ["AutoEq", "Measured by Rtings", "https://www.rtings.com"],
  ["ToneDeafMonk", "Target: diffuse field with bass shelf", null],
].map(([author, details, link], i) => ({ id: `p${i}`, author: author!, details: details!, link, bands: correction }));

/** The same shape of answer as `eq_text_parse`, for trying the import. */
function parse(text: string): Parsed {
  const bands: EqBand[] = [];
  const skipped: number[] = [];
  text.split(/\r?\n/).forEach((line, i) => {
    const s = line.trim().replaceAll(",", ".");
    if (!s || s.startsWith("#") || /^preamp/i.test(s)) return;
    const m = /^filter\s*\d*:\s*(on|off)\s+(pk|ls|lsc|hs|hsc)\s+fc\s+([\d.]+)\s*hz\s+gain\s+(-?[\d.]+)\s*db(?:\s+q\s+([\d.]+))?/i.exec(s);
    if (!m) return void skipped.push(i + 1);
    const kind: BandKind = /^ls/i.test(m[2]) ? "lowShelf" : /^hs/i.test(m[2]) ? "highShelf" : "peak";
    bands.push({ ...band(Number(m[3]), Number(m[4]), Number(m[5] ?? 0.71), kind), on: m[1].toLowerCase() === "on" });
  });
  return { bands: bands.slice(0, 20), skipped };
}

const format = (bands: EqBand[]) =>
  bands
    .map((b, i) => `Filter ${i + 1}: ${b.on ? "ON" : "OFF"} ${b.kind === "peak" ? "PK" : b.kind === "lowShelf" ? "LSC" : "HSC"} Fc ${b.hz} Hz Gain ${b.gainDb} dB Q ${b.q}`)
    .join("\n");

/** Music-like: more bass than treble, a few moving bumps. */
function frame(t: number): number[] {
  return Array.from({ length: 96 }, (_, i) => {
    const x = i / 95;
    const body = 0.62 - 0.3 * x * x;
    const bumps = 0.16 * Math.sin(x * 23 + t * 2.1) * Math.sin(x * 7 - t * 1.3) + 0.1 * Math.sin(x * 61 + t * 4.7);
    const kick = 0.2 * Math.exp(-(((x - 0.14) / 0.07) ** 2)) * (0.6 + 0.4 * Math.sin(t * 6));
    return Math.round(255 * Math.max(0, Math.min(1, body + bumps + kick - 0.35 * Math.max(0, x - 0.9) * 10)));
  });
}

/** Answers the equalizer's commands; `undefined` for every other command. */
export function createEqMock(scene: EqScene) {
  let settings = initial(scene);
  let timer: ReturnType<typeof setInterval> | null = null;
  let t = 0;
  const stop = () => {
    if (timer) clearInterval(timer);
    timer = null;
  };
  return (cmd: string, a: Record<string, unknown>): { value: unknown } | undefined => {
    const answer = (value: unknown) => ({ value });
    switch (cmd) {
      case "eq_get": {
        if (scene === "loading") return answer(new Promise(() => {}));
        if (scene === "failed") throw { kind: "internal", message: "mock: no settings" };
        const view: EqView = { settings, builtin, output: scene === "nooutput" ? null : OUTPUT };
        return answer(view);
      }
      case "eq_apply":
      case "eq_compare":
      case "eq_credit_open":
        return answer(null);
      case "eq_save":
        settings = a.settings as EqSettings;
        return answer(settings);
      case "eq_spectrum": {
        stop();
        const channel = a.channel as Channel<SpectrumFrames>;
        const send = () => {
          channel.onmessage({ frames: [frame(t), frame(t + 0.033), frame(t + 0.066)] });
          t += 0.1;
        };
        send();
        timer = setInterval(send, 100);
        return answer(null);
      }
      case "eq_spectrum_stop":
        stop();
        return answer(null);
      case "headphones_search": {
        const words = String(a.query).toLowerCase().split(/[^\p{L}\p{N}]+/u).filter(Boolean);
        return answer(words.length ? MODELS.filter((m) => words.every((w) => `${m.vendor} ${m.name}`.toLowerCase().includes(w))) : []);
      }
      case "headphones_profiles":
        return answer(PROFILES);
      case "eq_text_parse":
        return answer(parse(String(a.text)));
      case "eq_text_format":
        return answer(format(a.bands as EqBand[]));
    }
    return undefined;
  };
}

/** What the search field holds when the panel opens on the picker. */
export const eqSceneQuery: Partial<Record<EqScene, string>> = { picker: "zero", profiles: "zero red", empty: "qwzx 9000" };
