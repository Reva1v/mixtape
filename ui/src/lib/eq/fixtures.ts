// Test data for the equalizer's tests: settings, a view, the graph's words in three languages
// (the plan's table) and a core that only remembers what it was asked.

import { eq as en } from "$lib/i18n/en/eq";
import { eq as ru } from "$lib/i18n/ru/eq";
import { eq as uk } from "$lib/i18n/uk/eq";
import type { BandKind } from "$lib/ipc/bindings/BandKind";
import type { EqBand } from "$lib/ipc/bindings/EqBand";
import type { EqOutput } from "$lib/ipc/bindings/EqOutput";
import type { EqPreset } from "$lib/ipc/bindings/EqPreset";
import type { EqSettings } from "$lib/ipc/bindings/EqSettings";
import type { EqView } from "$lib/ipc/bindings/EqView";
import { createEqStore, type EqDeps } from "$lib/stores/eq.svelte";
import type { CurveTexts } from "./edit";

export const band = (
  hz: number,
  gainDb: number,
  q = 1,
  kind: BandKind = "peak",
  on = true,
): EqBand => ({ kind, hz, gainDb, q, on });

/** The five bands of the built-in presets with these gains. */
export const five = (gains: number[] = [0, 0, 0, 0, 0]): EqBand[] => [
  band(80, gains[0], 0.71, "lowShelf"),
  band(250, gains[1]),
  band(1000, gains[2]),
  band(4000, gains[3]),
  band(10000, gains[4], 0.71, "highShelf"),
];

export const builtin: EqPreset[] = [
  { id: "flat", name: "flat", bands: five() },
  { id: "bassUp", name: "bassUp", bands: five([4.5, 0, 0, 0, 0]) },
];

export const settings = (extra: Partial<EqSettings> = {}): EqSettings => ({
  version: 1,
  on: true,
  preset: "flat",
  curve: five(),
  ownPresets: [],
  outputs: [],
  expert: false,
  spectrum: null,
  ...extra,
});

export const output = (rate = 48000): EqOutput => ({ key: "DAC", name: "DAC", rate });

export const view = (extra: Partial<EqSettings> = {}, out: EqOutput | null = output()): EqView => ({
  settings: settings(extra),
  builtin,
  output: out,
});

const words = {
  en: {
    tag: "en-US",
    title: "Equalizer",
    names: ["Bass", "Low mids", "Mids", "Presence", "Treble"],
    band: (n: number) => `Band ${n}`,
    dot: en.eq.dot,
    plus: "plus",
    minus: "minus",
    units: { hz: "Hz", khz: "kHz", db: "dB" },
    off: "Off",
    inaudible: "Not audible on this output",
    kinds: { peak: "Peak", lowShelf: "Low shelf", highShelf: "High shelf" },
    enabled: "On",
    reset: "Reset",
    delete: "Delete",
    full: "No more than 12 bands",
  },
  uk: {
    tag: "uk-UA",
    title: "Еквалайзер",
    names: ["Баси", "Нижня середина", "Середина", "Присутність", "Верхи"],
    band: (n: number) => `Смуга ${n}`,
    dot: uk.eq.dot,
    plus: "плюс",
    minus: "мінус",
    units: { hz: "Гц", khz: "кГц", db: "дБ" },
    off: "Вимкнено",
    inaudible: "Не чутно на цьому пристрої",
    kinds: { peak: "Пік", lowShelf: "Нижня полиця", highShelf: "Верхня полиця" },
    enabled: "Увімкнено",
    reset: "Скинути",
    delete: "Видалити",
    full: "Не більше 12 смуг",
  },
  ru: {
    tag: "ru-RU",
    title: "Эквалайзер",
    names: ["Басы", "Нижняя середина", "Середина", "Присутствие", "Верхи"],
    band: (n: number) => `Полоса ${n}`,
    dot: ru.eq.dot,
    plus: "плюс",
    minus: "минус",
    units: { hz: "Гц", khz: "кГц", db: "дБ" },
    off: "Выключено",
    inaudible: "Не слышно на этом устройстве",
    kinds: { peak: "Пик", lowShelf: "Нижняя полка", highShelf: "Верхняя полка" },
    enabled: "Включено",
    reset: "Сбросить",
    delete: "Удалить",
    full: "Не больше 12 полос",
  },
} satisfies Record<string, CurveTexts>;

export const texts: Record<keyof typeof words, CurveTexts> = words;

/** A core that records every call; `stored` is what the next `eq_get` answers. */
export function fakeCore(initial: EqView = view()) {
  const core = {
    stored: initial,
    applied: [] as EqSettings[],
    saved: [] as EqSettings[],
    compared: [] as boolean[],
    failed: 0,
    spectrumStops: 0,
    /** Set to make saves fail. */
    broken: false,
    /** Set to hold saves until `release`. */
    hold: false,
    waiting: [] as (() => void)[],
    release() {
      core.waiting.splice(0).forEach((r) => r());
    },
    emit: ((o: EqOutput) => void o) as (o: EqOutput) => void,
    window: new EventTarget(),
  };
  const deps: Partial<EqDeps> = {
    get: async () => structuredClone(core.stored),
    apply: async (s) => void core.applied.push(s),
    save: async (s) => {
      core.saved.push(s);
      if (core.hold) await new Promise<void>((r) => core.waiting.push(r));
      if (core.broken) throw new Error("disk full");
      core.stored = { ...core.stored, settings: s };
      return structuredClone(s);
    },
    compare: async (on) => void core.compared.push(on),
    stopSpectrum: async () => void core.spectrumStops++,
    onOutput: async (h) => {
      core.emit = h;
    },
    failed: () => void core.failed++,
    window: core.window,
    motion: undefined,
  };
  return { core, deps };
}

/** A store with the settings already read. */
export async function loadedStore(initial: EqView = view()) {
  const { core, deps } = fakeCore(initial);
  const store = createEqStore(deps);
  await store.load();
  return { store, core };
}
