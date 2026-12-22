import { describe, expect, it } from "vitest";
import type { EqSettings } from "$lib/ipc/bindings/EqSettings";
import {
  addBand,
  applyPreset,
  changeCorrection,
  deletePreset,
  dotName,
  formatDb,
  formatHz,
  formatQ,
  freeSpot,
  History,
  moveBand,
  nudge,
  parseNumber,
  removeBand,
  removeCorrection,
  renamePreset,
  savePreset,
  setCorrection,
  setCurve,
  setField,
  snapshot,
  soundKey,
  toggleBand,
  valueText,
  wheelQ,
} from "./edit";
import { band, builtin, five, settings, texts } from "./fixtures";

const at = (s: EqSettings, i = 0) => s.curve[i];

describe("moving a band", () => {
  it("makes the curve custom and leaves the preset alone", () => {
    const s = settings();
    const moved = moveBand(s, 1, { gainDb: 3 });
    expect(at(moved, 1).gainDb).toBe(3);
    expect(moved.preset).toBeNull();
    expect(s.preset).toBe("flat");
    expect(s.curve[1].gainDb).toBe(0);
  });

  it("is the same object when nothing changes, so the preset stays", () => {
    const s = settings();
    expect(moveBand(s, 1, { gainDb: 0 })).toBe(s);
    expect(moveBand(s, 1, {})).toBe(s);
    expect(moveBand(s, 9, { gainDb: 1 })).toBe(s);
    expect(toggleBand(s, 9)).toBe(s);
  });

  it("keeps every number inside the core's limits", () => {
    const s = settings();
    expect(at(moveBand(s, 0, { gainDb: 99 })).gainDb).toBe(24);
    expect(at(moveBand(s, 0, { gainDb: -99 })).gainDb).toBe(-24);
    expect(at(moveBand(s, 0, { hz: 1 })).hz).toBe(5);
    expect(at(moveBand(s, 0, { hz: 1e6 })).hz).toBe(22000);
    expect(at(moveBand(s, 0, { q: 0 })).q).toBe(0.1);
    expect(at(moveBand(s, 0, { q: 100 })).q).toBe(20);
  });

  it("ignores numbers that are not finite and unknown kinds", () => {
    const s = settings();
    for (const v of [NaN, Infinity, -Infinity]) {
      expect(moveBand(s, 0, { gainDb: v, hz: v, q: v })).toBe(s);
    }
    expect(moveBand(s, 0, { kind: "notch" as never })).toBe(s);
  });

  it("switches a band off and on", () => {
    const off = toggleBand(settings(), 2);
    expect(at(off, 2).on).toBe(false);
    expect(at(toggleBand(off, 2), 2).on).toBe(true);
  });
});

describe("a number typed in a field", () => {
  it("reads commas, minus signs and spaces", () => {
    expect(parseNumber(" 3,5 ")).toBe(3.5);
    expect(parseNumber("−2")).toBe(-2);
    expect(parseNumber(7)).toBe(7);
  });

  it("keeps the old value for rubbish", () => {
    const s = settings();
    for (const raw of ["", "  ", "abc", "1.2.3", "NaN", "Infinity", null, undefined, NaN]) {
      expect(setField(s, 0, "gainDb", raw)).toBe(s);
      expect(setField(s, 0, "hz", raw)).toBe(s);
      expect(setField(s, 0, "q", raw)).toBe(s);
    }
    expect(setField(s, 0, "on", "yes")).toBe(s);
    expect(setField(s, 0, "kind", "")).toBe(s);
  });

  it("goes to ±24 dB and sets type and on", () => {
    const s = settings();
    expect(at(setField(s, 0, "gainDb", "30")).gainDb).toBe(24);
    expect(at(setField(s, 0, "gainDb", "-18,5")).gainDb).toBe(-18.5);
    expect(at(setField(s, 0, "hz", "95")).hz).toBe(95);
    expect(at(setField(s, 0, "q", "2,5")).q).toBe(2.5);
    expect(at(setField(s, 0, "kind", "peak")).kind).toBe("peak");
    expect(at(setField(s, 0, "on", false)).on).toBe(false);
  });
});

describe("adding and removing bands", () => {
  it("adds a peak with Q 1 and returns its place", () => {
    const added = addBand(settings(), 500, 2)!;
    expect(added.index).toBe(5);
    expect(added.settings.curve[5]).toEqual(band(500, 2));
    expect(added.settings.preset).toBeNull();
  });

  it("refuses a 13th band", () => {
    let s = settings();
    for (let i = s.curve.length; i < 12; i++) s = addBand(s, 100 * i, 0)!.settings;
    expect(s.curve).toHaveLength(12);
    expect(addBand(s, 100, 0)).toBeNull();
  });

  it("selects the dot that takes the removed one's place", () => {
    const s = settings();
    expect(removeBand(s, 1).selected).toBe(1);
    expect(removeBand(s, 1).settings.curve.map((b) => b.hz)).toEqual([80, 1000, 4000, 10000]);
    expect(removeBand(s, 4).selected).toBe(3);
    expect(removeBand(s, 0).settings.preset).toBeNull();
    expect(removeBand(s, 7).settings).toBe(s);
  });

  it("can remove the last band there is", () => {
    const one = settings({ curve: [band(100, 3)] });
    const gone = removeBand(one, 0);
    expect(gone.settings.curve).toEqual([]);
    expect(gone.selected).toBeNull();
  });

  it("finds room in the widest gap", () => {
    expect(freeSpot([])).toBe(632);
    expect(freeSpot(five())).toBeGreaterThan(20);
    expect(freeSpot(five())).toBeLessThan(80);
    expect(freeSpot([band(20, 0), band(40, 0), band(20000, 0)])).toBeCloseTo(894, 0);
    // Off the graph counts as its edge.
    expect(freeSpot([band(5, 0), band(22000, 0)])).toBe(632);
  });

  it("takes at most 12 bands of a pasted curve", () => {
    const many = Array.from({ length: 20 }, (_, i) => band(100 + i, 1));
    const s = setCurve(settings(), many);
    expect(s.curve).toHaveLength(12);
    expect(s.preset).toBeNull();
    expect(setCurve(s, many)).toBe(s);
  });
});

describe("a step from the keyboard", () => {
  const gain = (start: number, delta: number) =>
    at(nudge(settings({ curve: [band(1000, start)] }), 0, { type: "gain", delta })).gainDb;

  it("steps the gain without float dust", () => {
    expect(gain(0, 0.5)).toBe(0.5);
    expect(gain(0, -0.1)).toBe(-0.1);
    expect(gain(0.2, 0.1)).toBe(0.3);
    expect(gain(1, -3)).toBe(-2);
  });

  it("stops at ±12", () => {
    expect(gain(11.8, 0.5)).toBe(12);
    expect(gain(-11, -3)).toBe(-12);
    expect(gain(12, 0.5)).toBe(12);
  });

  it("does not pull a dot set beyond 12 by a field back to it", () => {
    expect(gain(18, 0.5)).toBe(18);
    expect(gain(18, -0.5)).toBe(17.5);
    expect(gain(-20, -0.5)).toBe(-20);
    expect(gain(-20, 3)).toBe(-17);
  });

  it("goes to 0 and ±12", () => {
    const s = settings({ curve: [band(1000, 5)] });
    expect(at(nudge(s, 0, { type: "gainTo", value: 0 })).gainDb).toBe(0);
    expect(at(nudge(s, 0, { type: "gainTo", value: -12 })).gainDb).toBe(-12);
    expect(at(nudge(s, 0, { type: "gainTo", value: 12 })).gainDb).toBe(12);
  });

  it("moves the frequency by parts of an octave, inside the graph", () => {
    const freq = (hz: number, octaves: number) =>
      at(nudge(settings({ curve: [band(hz, 0)] }), 0, { type: "freq", octaves })).hz;
    expect(freq(1000, 1 / 12)).toBe(1059);
    expect(freq(1000, -1 / 12)).toBe(944);
    expect(freq(1000, 1 / 48)).toBe(1015);
    expect(freq(20, -1 / 12)).toBe(20);
    expect(freq(20000, 1 / 12)).toBe(20000);
    // Off the graph already (a pasted profile): it is not dragged back, nor further out.
    expect(freq(8.5, -1 / 12)).toBe(8.5);
    expect(freq(21000, 1 / 12)).toBe(21000);
    // The finest step still moves a low band.
    expect(freq(20, 1 / 48)).toBeGreaterThan(20);
  });

  it("changes the width by a tenth, inside 0.1…20", () => {
    const q = (start: number, factor: number) =>
      at(nudge(settings({ curve: [band(1000, 0, start)] }), 0, { type: "q", factor })).q;
    expect(q(1, 1.1)).toBe(1.1);
    expect(q(1, 0.9)).toBe(0.9);
    expect(q(20, 1.1)).toBe(20);
    expect(q(0.1, 0.9)).toBe(0.1);
    expect(q(0.1, 1.1)).toBe(0.11);
  });
});

describe("the wheel over a dot", () => {
  const q = (deltaY: number, mode = 0, start = 1) =>
    at(wheelQ(settings({ curve: [band(1000, 0, start)] }), 0, deltaY, mode)).q;

  it("narrows going up and widens going down, 10 % a notch", () => {
    expect(q(-100)).toBe(1.1);
    expect(q(100)).toBe(0.909);
  });

  it("follows a touchpad in proportion and a line-mode wheel as a third", () => {
    expect(q(-4)).toBe(1.004);
    expect(q(-3, 1)).toBeCloseTo(1.099, 2);
  });

  it("limits a flick and stays inside 0.1…20", () => {
    expect(q(-100000)).toBe(1.331);
    expect(q(-100, 0, 20)).toBe(20);
    expect(q(100, 0, 0.1)).toBe(0.1);
  });

  it("does nothing without movement", () => {
    const s = settings();
    expect(wheelQ(s, 0, 0)).toBe(s);
    expect(wheelQ(s, 9, -100)).toBe(s);
  });
});

describe("presets", () => {
  it("copies the preset's bands, names it and turns the equalizer on", () => {
    const s = applyPreset(settings({ on: false, preset: null }), builtin[1]);
    expect(s.on).toBe(true);
    expect(s.preset).toBe("bassUp");
    expect(s.curve).toEqual(builtin[1].bands);
    expect(s.curve[0]).not.toBe(builtin[1].bands[0]);
    expect(applyPreset(s, builtin[1])).toBe(s);
  });

  it("saves the curve under a new id", () => {
    const s = savePreset(settings({ curve: five([1, 2, 3, 4, 5]) }), "  Evening  ")!;
    expect(s.ownPresets).toEqual([{ id: "own:1", name: "Evening", bands: five([1, 2, 3, 4, 5]) }]);
    expect(s.preset).toBe("own:1");
    const two = savePreset(deletePreset(savePreset(s, "B")!, "own:1"), "C")!;
    expect(two.ownPresets.map((p) => p.id)).toEqual(["own:2", "own:3"]);
  });

  it("refuses an empty or too long name and a 51st preset", () => {
    const s = settings();
    expect(savePreset(s, "")).toBeNull();
    expect(savePreset(s, "   ")).toBeNull();
    expect(savePreset(s, "a".repeat(41))).toBeNull();
    expect(savePreset(s, "a".repeat(40))).not.toBeNull();
    // Counted in characters, not in UTF-16 halves.
    expect(savePreset(s, "🎧".repeat(40))).not.toBeNull();
    const full = settings({
      ownPresets: Array.from({ length: 50 }, (_, i) => ({
        id: `own:${i + 1}`,
        name: "x",
        bands: [],
      })),
    });
    expect(savePreset(full, "one more")).toBeNull();
    expect(savePreset({ ...full, ownPresets: full.ownPresets.slice(1) }, "fits")).not.toBeNull();
  });

  it("renames and deletes own presets only", () => {
    const s = savePreset(settings(), "A")!;
    expect(renamePreset(s, "own:1", "B")!.ownPresets[0].name).toBe("B");
    expect(renamePreset(s, "own:1", "  ")).toBeNull();
    expect(renamePreset(s, "flat", "B")).toBeNull();
    const gone = deletePreset(s, "own:1");
    expect(gone.ownPresets).toEqual([]);
    expect(gone.preset).toBeNull();
    expect(gone.curve).toEqual(s.curve);
    expect(deletePreset(s, "flat")).toBe(s);
    expect(deletePreset({ ...s, preset: "flat" }, "own:1").preset).toBe("flat");
  });
});

describe("the correction of an output", () => {
  const correction = {
    device: "DAC",
    on: true,
    strength: 1,
    profile: { modelId: "m", model: "HD 600", author: "a", details: "d" },
    bands: [band(100, 3)],
  };

  it("is one per output, at most 20 bands", () => {
    let s = setCorrection(settings(), correction);
    s = setCorrection(s, { ...correction, device: "Speakers" });
    s = setCorrection(s, { ...correction, bands: Array.from({ length: 30 }, () => band(1, 1)) });
    expect(s.outputs.map((o) => o.device)).toEqual(["Speakers", "DAC"]);
    expect(s.outputs[1].bands).toHaveLength(20);
    expect(s.preset).toBe("flat");
  });

  it("changes strength inside 0…1 and the switch", () => {
    const s = setCorrection(settings(), correction);
    expect(changeCorrection(s, "DAC", { strength: 0.5 }).outputs[0].strength).toBe(0.5);
    expect(changeCorrection(s, "DAC", { strength: 7 })).toBe(s);
    expect(changeCorrection(s, "DAC", { strength: -1 }).outputs[0].strength).toBe(0);
    expect(changeCorrection(s, "DAC", { strength: NaN })).toBe(s);
    expect(changeCorrection(s, "DAC", { on: false }).outputs[0].on).toBe(false);
    expect(changeCorrection(s, "nothing", { on: false })).toBe(s);
  });

  it("can be removed", () => {
    const s = setCorrection(settings(), correction);
    expect(removeCorrection(s, "DAC").outputs).toEqual([]);
    expect(removeCorrection(s, "nothing")).toBe(s);
  });
});

describe("the undo history", () => {
  it("undoes and redoes in order", () => {
    const h = new History<number>();
    h.record(1);
    h.record(2);
    expect(h.undo(3)).toBe(2);
    expect(h.undo(2)).toBe(1);
    expect(h.undo(1)).toBeUndefined();
    expect(h.redo(1)).toBe(2);
    expect(h.redo(2)).toBe(3);
    expect(h.redo(3)).toBeUndefined();
  });

  it("drops the oldest at the 51st step", () => {
    const h = new History<number>();
    for (let i = 0; i < 51; i++) h.record(i);
    let current = 51;
    let steps = 0;
    for (;;) {
      const previous = h.undo(current);
      if (previous === undefined) break;
      current = previous;
      steps++;
    }
    expect(steps).toBe(50);
    expect(current).toBe(1);
  });

  it("loses what was undone when a new step is made", () => {
    const h = new History<number>();
    h.record(1);
    h.undo(2);
    expect(h.canRedo).toBe(true);
    h.record(1);
    expect(h.canRedo).toBe(false);
    h.clear();
    expect(h.canUndo).toBe(false);
  });

  it("keeps what is heard and the preset's name, not the panel's switches", () => {
    const s = settings({ expert: true, spectrum: false });
    expect(Object.keys(snapshot(s))).toEqual(["on", "preset", "curve", "outputs"]);
    expect(soundKey(s)).toBe(soundKey(settings({ preset: null })));
    expect(soundKey(s)).not.toBe(soundKey(settings({ on: false })));
  });
});

describe("the words of a dot", () => {
  it("names the five preset dots and numbers the rest", () => {
    expect(five().map((b, i) => dotName(b, i, texts.en))).toEqual(texts.en.names);
    // Turned up it is the same dot; moved or retyped it is a band like any other.
    expect(dotName(band(250, 6, 3), 1, texts.en)).toBe("Low mids");
    expect(dotName(band(260, 0), 1, texts.en)).toBe("Band 2");
    expect(dotName(band(80, 0, 0.7, "peak"), 0, texts.en)).toBe("Band 1");
  });

  it("says plus, minus and zero in three languages", () => {
    const say = (lang: keyof typeof texts, gain: number) =>
      valueText(band(80, gain, 0.71, "lowShelf"), 0, texts[lang]);
    expect(say("en", 0.5)).toBe("Bass, 80 hertz, plus 0.5 decibels");
    expect(say("en", -3)).toBe("Bass, 80 hertz, minus 3 decibels");
    expect(say("en", 0)).toBe("Bass, 80 hertz, 0 decibels");
    expect(say("en", -0.04)).toBe("Bass, 80 hertz, 0 decibels");
    expect(say("uk", 0.5)).toBe("Баси, 80 герц, плюс 0,5 децибела");
    expect(say("uk", -3)).toBe("Баси, 80 герц, мінус 3 децибели");
    expect(say("uk", 0)).toBe("Баси, 80 герц, 0 децибел");
    expect(say("ru", 0.5)).toBe("Басы, 80 герц, плюс 0,5 децибела");
    expect(say("ru", -3)).toBe("Басы, 80 герц, минус 3 децибела");
    expect(say("ru", 0)).toBe("Басы, 80 герц, 0 децибел");
    expect(say("en", 1)).toBe("Bass, 80 hertz, plus 1 decibel");
    expect(say("ru", 1)).toBe("Басы, 80 герц, плюс 1 децибел");
    expect(say("ru", 11)).toBe("Басы, 80 герц, плюс 11 децибел");
  });

  it("writes the label's numbers for the language", () => {
    expect(formatHz(80, texts.en)).toBe("80 Hz");
    expect(formatHz(31.5, texts.ru)).toBe("31,5 Гц");
    expect(formatHz(999.6, texts.en)).toBe("1 kHz");
    expect(formatHz(12500, texts.uk)).toBe("12,5 кГц");
    expect(formatDb(3.5, texts.en)).toBe("+3.5 dB");
    expect(formatDb(-12, texts.ru)).toBe("−12 дБ");
    expect(formatDb(0.01, texts.en)).toBe("0 dB");
    expect(formatQ(0.707, texts.uk)).toBe("Q 0,71");
  });
});
