import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { APPLY_EVERY_MS, createEqStore } from "./eq.svelte";
import { toasts } from "./overlay.svelte";
import { moveBand } from "$lib/eq/edit";
import { band, fakeCore, five, loadedStore, output, settings, view } from "$lib/eq/fixtures";
import type { EqSettings } from "$lib/ipc/bindings/EqSettings";

const gain = (db: number) => (s: EqSettings) => moveBand(s, 0, { gainDb: db });
const drag = { commit: false };
const first = (s: EqSettings) => s.curve[0].gainDb;
const correction = {
  device: "DAC",
  on: true,
  strength: 1,
  profile: { modelId: "m", model: "HD 600", author: "a", details: "d" },
  bands: [band(100, 6)],
};

beforeEach(() => vi.useFakeTimers());
afterEach(() => vi.useRealTimers());

describe("sending while dragging", () => {
  it("applies at most every 33 ms and always sends the last value", async () => {
    const { store, core } = await loadedStore();
    const times: number[] = [];
    let seen = 0;
    const note = () => {
      if (core.applied.length > seen) times.push(Date.now());
      expect(core.applied.length - seen).toBeLessThanOrEqual(1);
      seen = core.applied.length;
    };
    for (let i = 1; i <= 40; i++) {
      store.edit(gain(i / 10), drag);
      note();
      vi.advanceTimersByTime(5);
      note();
    }
    vi.advanceTimersByTime(100);
    note();
    for (let i = 1; i < times.length; i++) {
      expect(times[i] - times[i - 1]).toBeGreaterThanOrEqual(APPLY_EVERY_MS - 5);
    }
    expect(core.applied.length).toBeLessThan(10);
    expect(first(core.applied.at(-1)!)).toBe(4);
    expect(core.saved).toHaveLength(0);
  });

  it("sends the first move at once", async () => {
    const { store, core } = await loadedStore();
    store.edit(gain(1), drag);
    expect(core.applied.map(first)).toEqual([1]);
    store.edit(gain(2), drag);
    store.edit(gain(3), drag);
    expect(core.applied).toHaveLength(1);
    vi.advanceTimersByTime(APPLY_EVERY_MS);
    expect(core.applied.map(first)).toEqual([1, 3]);
  });

  it("sends what is left on release without waiting, and never twice", async () => {
    const { store, core } = await loadedStore();
    store.edit(gain(1), drag);
    store.edit(gain(2), drag);
    store.commit();
    expect(core.applied.map(first)).toEqual([1, 2]);
    vi.advanceTimersByTime(200);
    expect(core.applied).toHaveLength(2);
    store.commit();
    expect(core.applied).toHaveLength(2);
  });

  it("does not tell the engine about the panel's own switches", async () => {
    const { store, core } = await loadedStore();
    store.setExpert(true);
    store.setSpectrum(false);
    await store.idle();
    expect(core.applied).toHaveLength(0);
    expect(core.saved.at(-1)).toMatchObject({ expert: true, spectrum: false });
    expect(store.canUndo).toBe(false);
  });
});

describe("saving", () => {
  it("happens on commit only, one at a time, keeping only the newest waiting", async () => {
    const { store, core } = await loadedStore();
    core.hold = true;
    store.edit(gain(1), drag);
    expect(core.saved).toHaveLength(0);
    store.commit();
    store.edit(gain(2));
    store.edit(gain(3));
    expect(core.saved.map(first)).toEqual([1]);
    core.release();
    await vi.waitFor(() => expect(core.saved.map(first)).toEqual([1, 3]));
    core.release();
    await store.idle();
    expect(core.saved).toHaveLength(2);
    expect(first(store.settings)).toBe(3);
  });

  it("shows what was stored, unless he has moved on", async () => {
    const { core, deps } = fakeCore();
    deps.save = async (s) => ({ ...s, ownPresets: [] });
    const store = createEqStore(deps);
    await store.load();
    store.savePreset("A");
    await store.idle();
    expect(store.settings.ownPresets).toEqual([]);
    expect(core.saved).toEqual([]);
  });

  it("does not let a late answer undo what he did meanwhile", async () => {
    const { store, core } = await loadedStore();
    core.hold = true;
    store.edit(gain(3));
    store.edit(gain(6), drag);
    core.hold = false;
    core.release();
    await store.idle();
    expect(first(core.stored.settings)).toBe(3);
    expect(first(store.settings)).toBe(6);
  });

  it("tells him once a save fails, and keeps the sound", async () => {
    const { store, core } = await loadedStore();
    core.broken = true;
    store.edit(gain(5));
    await store.idle();
    expect(core.failed).toBe(1);
    expect(first(store.settings)).toBe(5);
    expect(first(core.applied.at(-1)!)).toBe(5);
    // Reopening keeps it, rather than the older one on disk, and tries to write it again.
    core.broken = false;
    await store.load();
    await store.idle();
    expect(first(store.settings)).toBe(5);
    expect(first(core.stored.settings)).toBe(5);
  });

  it("raises an error toast by default", async () => {
    const { deps } = fakeCore();
    delete deps.failed;
    deps.save = async () => {
      throw new Error("disk full");
    };
    const store = createEqStore(deps);
    await store.load();
    store.edit(gain(5));
    await store.idle();
    expect(toasts.list.at(-1)).toMatchObject({ level: "error" });
    expect(toasts.list.at(-1)!.text).not.toBe("");
  });
});

describe("turning on by itself", () => {
  const off = () => loadedStore(view({ on: false }));

  it("happens when a dot moves or a preset is picked", async () => {
    const moved = await off();
    moved.store.edit(gain(3), drag);
    expect(moved.store.settings.on).toBe(true);
    expect(moved.core.applied[0].on).toBe(true);

    const picked = await off();
    picked.store.pickPreset("flat");
    expect(picked.store.settings.on).toBe(true);
  });

  it("happens when a correction is linked or its strength changed", async () => {
    const linked = await off();
    expect(linked.store.setCorrection(correction.profile, correction.bands)).toBe(true);
    expect(linked.store.settings.on).toBe(true);

    const turned = await loadedStore(view({ on: false, outputs: [correction] }));
    turned.store.setStrength(0.5);
    expect(turned.store.settings.on).toBe(true);
  });

  it("does not happen for switching off, removing, or the panel's switches", async () => {
    const { store } = await loadedStore(view({ on: false, outputs: [correction] }));
    store.setExpert(true);
    store.setSpectrum(false);
    store.savePreset("Mine");
    store.renamePreset("own:1", "Other");
    store.deletePreset("own:1");
    store.setCorrectionOn(false);
    store.unlink();
    expect(store.settings.on).toBe(false);
    expect(store.settings.outputs).toEqual([]);
  });

  it("leaves the switch off when he turns it off", async () => {
    const { store } = await loadedStore();
    store.setOn(false);
    expect(store.settings.on).toBe(false);
    store.undo();
    expect(store.settings.on).toBe(true);
    store.redo();
    expect(store.settings.on).toBe(false);
  });
});

describe("undo and redo", () => {
  it("steps back one gesture at a time, and saves each step", async () => {
    const { store, core } = await loadedStore();
    for (const db of [1, 2, 3]) store.edit(gain(db), drag);
    store.commit();
    store.edit(gain(-4));
    store.undo();
    expect(first(store.settings)).toBe(3);
    store.undo();
    expect(first(store.settings)).toBe(0);
    expect(store.settings.preset).toBe("flat");
    expect(store.canUndo).toBe(false);
    expect(store.canRedo).toBe(true);
    store.redo();
    store.redo();
    expect(first(store.settings)).toBe(-4);
    expect(store.canRedo).toBe(false);
    await store.idle();
    expect(first(core.stored.settings)).toBe(-4);
    expect(first(core.applied.at(-1)!)).toBe(-4);
  });

  it("lets the engine hear every step at once", async () => {
    const { store, core } = await loadedStore();
    store.edit(gain(3));
    core.applied.length = 0;
    store.undo();
    expect(core.applied.map(first)).toEqual([0]);
    store.redo();
    expect(core.applied.map(first)).toEqual([0, 3]);
  });

  it("finishes a gesture still going before it undoes", async () => {
    const { store } = await loadedStore();
    store.edit(gain(2));
    store.edit(gain(6), drag);
    store.undo();
    expect(first(store.settings)).toBe(2);
  });

  it("forgets what was undone when he changes something", async () => {
    const { store } = await loadedStore();
    store.edit(gain(2));
    store.undo();
    store.edit(gain(7));
    expect(store.canRedo).toBe(false);
  });

  it("keeps 50 steps", async () => {
    const { store } = await loadedStore();
    for (let i = 1; i <= 51; i++) store.edit(gain(i / 10));
    for (let i = 0; i < 60; i++) store.undo();
    expect(first(store.settings)).toBe(0.1);
  });

  it("makes no step of a gesture that ends where it began", async () => {
    const { store } = await loadedStore(view({ preset: null }));
    store.edit(gain(3), drag);
    store.edit(gain(0), drag);
    store.commit();
    expect(store.canUndo).toBe(false);
  });

  it("keeps the name of a preset that was deleted since from coming back", async () => {
    const { store } = await loadedStore();
    store.savePreset("A");
    store.edit(gain(3));
    store.deletePreset("own:1");
    // Deleting is not a step of the sound: one undo is the dot.
    store.undo();
    expect(first(store.settings)).toBe(0);
    expect(store.settings.preset).toBeNull();
    expect(store.settings.ownPresets).toEqual([]);
  });
});

describe("own presets", () => {
  it("are saved, picked, renamed and deleted", async () => {
    const { store } = await loadedStore(view({ curve: five([3, 0, 0, 0, 0]) }));
    expect(store.savePreset("Evening")).toBe(true);
    expect(store.settings.preset).toBe("own:1");
    store.pickPreset("bassUp");
    store.pickPreset("own:1");
    expect(first(store.settings)).toBe(3);
    expect(store.renamePreset("own:1", "Night")).toBe(true);
    expect(store.settings.ownPresets[0].name).toBe("Night");
    store.deletePreset("own:1");
    expect(store.settings.ownPresets).toEqual([]);
  });

  it("refuses an empty name and a 51st", async () => {
    const { store, core } = await loadedStore();
    expect(store.savePreset("  ")).toBe(false);
    await store.idle();
    expect(core.saved).toHaveLength(0);
    for (let i = 0; i < 50; i++) expect(store.savePreset(`p${i}`)).toBe(true);
    expect(store.savePreset("one more")).toBe(false);
    expect(store.settings.ownPresets).toHaveLength(50);
  });

  it("ignores an unknown id and resets to flat", async () => {
    const { store } = await loadedStore(view({ curve: five([3, 3, 3, 3, 3]), preset: null }));
    store.pickPreset("nothing");
    expect(first(store.settings)).toBe(3);
    store.reset();
    expect(store.settings.curve).toEqual(five());
    expect(store.settings.preset).toBe("flat");
    store.undo();
    expect(first(store.settings)).toBe(3);
  });
});

describe("bands", () => {
  it("adds, selects and removes", async () => {
    const { store } = await loadedStore();
    expect(store.addBand()).toBe(true);
    expect(store.selected).toBe(5);
    expect(store.settings.curve[5].gainDb).toBe(0);
    const epoch = store.epoch;
    store.removeBand(5);
    expect(store.selected).toBe(4);
    expect(store.epoch).toBeGreaterThan(epoch);
    for (let i = 5; i < 12; i++) store.addBand(100 * i);
    expect(store.addBand()).toBe(false);
    expect(store.settings.curve).toHaveLength(12);
  });

  it("drops a selection that undo leaves without a dot", async () => {
    const { store } = await loadedStore();
    store.addBand(500);
    store.undo();
    expect(store.selected).toBeNull();
  });
});

describe("the output", () => {
  it("brings its own rate and correction when it changes", async () => {
    const other = { ...correction, device: "Headset", strength: 0.5 };
    const { store, core } = await loadedStore(view({ outputs: [correction, other] }));
    expect(store.rate).toBe(48000);
    expect(store.correctionBands[0].gainDb).toBe(6);
    expect(store.headroom).toBeCloseTo(-6, 2);
    core.emit({ key: "Headset", name: "Headset", rate: 16000 });
    expect(store.rate).toBe(16000);
    expect(store.correctionBands[0].gainDb).toBe(3);
    core.emit({ key: "Speakers", name: "Speakers", rate: 44100 });
    expect(store.correction).toBeNull();
    expect(store.correctionBands).toEqual([]);
    expect(store.headroom).toBe(0);
  });

  it("is not needed to edit; a correction needs one", async () => {
    const { store } = await loadedStore(view({}, null));
    expect(store.rate).toBe(48000);
    expect(store.setCorrection(correction.profile, correction.bands)).toBe(false);
    store.setStrength(0.5);
    store.unlink();
    expect(store.settings.outputs).toEqual([]);
  });

  it("keeps the chosen strength when another profile is linked", async () => {
    const { store } = await loadedStore(view({ outputs: [{ ...correction, strength: 0.4 }] }));
    store.link(
      { id: "m2", name: "Zero Red" },
      {
        id: "p",
        author: "b",
        details: "e",
        link: null,
        bands: [band(200, 2)],
      },
    );
    expect(store.correction).toMatchObject({
      device: "DAC",
      on: true,
      strength: 0.4,
      profile: { modelId: "m2", model: "Zero Red", author: "b", details: "e" },
    });
  });

  it("makes one undo step of a moving strength slider", async () => {
    const { store } = await loadedStore(view({ outputs: [correction] }));
    store.setStrength(0.8, { commit: false });
    store.setStrength(0.6, { commit: false });
    store.setStrength(0.6);
    expect(store.canUndo).toBe(true);
    store.undo();
    expect(store.correction!.strength).toBe(1);
    expect(store.canUndo).toBe(false);
  });
});

describe("«Compare»", () => {
  it("is sent once per change", async () => {
    const { store, core } = await loadedStore();
    store.compare(true);
    store.compare(true);
    store.compare(false);
    store.compare(false);
    expect(core.compared).toEqual([true, false]);
  });

  it("is off after a page starts anew, and so is the spectrum of the page before", async () => {
    const { core, deps } = fakeCore();
    const store = createEqStore(deps);
    await store.start();
    expect(core.compared).toEqual([false]);
    expect(core.spectrumStops).toBe(1);
    expect(store.ready).toBe(true);
  });

  it("is released when the panel closes or the window loses focus", async () => {
    const { store, core } = await loadedStore();
    store.open = true;
    await store.idle();
    store.compare(true);
    store.open = false;
    expect(store.comparing).toBe(false);

    store.compare(true);
    core.window.dispatchEvent(new Event("blur"));
    expect(store.comparing).toBe(false);
    expect(core.compared).toEqual([true, false, true, false]);
    core.window.dispatchEvent(new Event("blur"));
    expect(core.compared).toHaveLength(4);
  });
});

describe("opening and reading", () => {
  it("edits nothing before the settings are read", () => {
    const { core, deps } = fakeCore();
    const store = createEqStore(deps);
    expect(store.ready).toBe(false);
    expect(store.settings.curve).toEqual([]);
    store.edit(gain(3));
    store.setOn(true);
    expect(store.addBand()).toBe(false);
    expect(store.savePreset("x")).toBe(false);
    store.undo();
    expect(core.applied).toHaveLength(0);
    expect(core.saved).toHaveLength(0);
  });

  it("re-reads on every opening, and forgets the history of other settings", async () => {
    const { core, deps } = fakeCore();
    const store = createEqStore(deps);
    store.open = true;
    await vi.waitFor(() => expect(store.ready).toBe(true));
    store.edit(gain(2));
    store.open = false;
    await store.idle();

    // Nothing else saved: the history survives.
    store.open = true;
    await vi.advanceTimersByTimeAsync(0);
    expect(store.canUndo).toBe(true);
    store.open = false;

    core.stored = { ...core.stored, settings: settings({ curve: five([9, 0, 0, 0, 0]) }) };
    const epoch = store.epoch;
    store.open = true;
    await vi.waitFor(() => expect(first(store.settings)).toBe(9));
    expect(store.canUndo).toBe(false);
    expect(store.epoch).toBeGreaterThan(epoch);
  });

  it("commits a gesture when the panel closes", async () => {
    const { store, core } = await loadedStore();
    store.open = true;
    await vi.advanceTimersByTimeAsync(0);
    store.edit(gain(4), drag);
    store.open = false;
    await store.idle();
    expect(core.saved.map(first)).toEqual([4]);
  });

  it("waits for a save before reading, so the old state does not come back", async () => {
    const { store, core } = await loadedStore();
    core.hold = true;
    store.edit(gain(4));
    const loading = store.load();
    await vi.advanceTimersByTimeAsync(0);
    core.release();
    await loading;
    expect(first(store.settings)).toBe(4);
  });

  it("does not overwrite a change made while it was reading", async () => {
    const { core, deps } = fakeCore();
    const get = deps.get!;
    let gate: Promise<void> = Promise.resolve();
    let open = () => {};
    deps.get = async () => {
      const v = await get();
      await gate;
      return v;
    };
    const store = createEqStore(deps);
    await store.load();
    gate = new Promise<void>((r) => (open = r));
    const loading = store.load();
    await vi.advanceTimersByTimeAsync(0);
    store.edit(gain(5));
    open();
    await loading;
    expect(first(store.settings)).toBe(5);
    expect(core.stored.settings.curve[0].gainDb).toBe(5);
  });

  it("shows the answer of the last of two readings, whichever comes first", async () => {
    const { core, deps } = fakeCore();
    const answers: (() => void)[] = [];
    deps.get = () => {
      const v = structuredClone(core.stored);
      return new Promise((r) => answers.push(() => r(v)));
    };
    const store = createEqStore(deps);
    const old = store.load();
    await vi.advanceTimersByTimeAsync(0);
    core.stored = view({ on: true, curve: [band(100, 7)] });
    const latest = store.load();
    await vi.advanceTimersByTimeAsync(0);
    answers[1]();
    await latest;
    answers[0]();
    await old;
    expect(first(store.settings)).toBe(7);
  });

  it("takes a device without a readable name for no output, but keeps its rate", async () => {
    const { store, core } = await loadedStore();
    core.emit({ key: "", name: "", rate: 96000 });
    expect(store.output).toBeNull();
    expect(store.correction).toBeNull();
    expect(store.rate).toBe(96000);
  });

  it("keeps an output announced while it was reading", async () => {
    const { core, deps } = fakeCore();
    const get = deps.get!;
    deps.get = async () => {
      const v = await get();
      core.emit(output(96000));
      return v;
    };
    const store = createEqStore(deps);
    await store.load();
    expect(store.rate).toBe(96000);
  });

  it("says when the settings cannot be read", async () => {
    const { deps } = fakeCore();
    let fail = true;
    const get = deps.get!;
    deps.get = async () => {
      if (fail) throw new Error("no core");
      return get();
    };
    const store = createEqStore(deps);
    await store.load();
    expect(store.loadFailed).toBe(true);
    expect(store.ready).toBe(false);
    fail = false;
    await store.load();
    expect(store.loadFailed).toBe(false);
    expect(store.ready).toBe(true);
  });

  it("shows the spectrum by default, unless Windows asks for less motion", async () => {
    let listener = () => {};
    const motion = {
      matches: false,
      addEventListener: (_: string, h: () => void) => void (listener = h),
    };
    const { deps } = fakeCore();
    const store = createEqStore({ ...deps, motion: motion as never });
    await store.load();
    expect(store.spectrumOn).toBe(true);
    motion.matches = true;
    listener();
    expect(store.reducedMotion).toBe(true);
    expect(store.spectrumOn).toBe(false);
    store.setSpectrum(true);
    expect(store.spectrumOn).toBe(true);
  });
});

describe("deleting the chosen own preset", () => {
  const own = [{ id: "own:1", name: "Evening", bands: five([3, 0, 0, 0, 0]) }];
  it("makes no undo step: the curve stays, only its name goes", async () => {
    const { store, core } = await loadedStore(view({ preset: "own:1", curve: five([3, 0, 0, 0, 0]), ownPresets: own }));
    store.deletePreset("own:1");
    await store.idle();
    expect(store.settings.preset).toBe(null);
    expect(store.settings.ownPresets.length).toBe(0);
    expect(core.saved.at(-1)!.ownPresets.length).toBe(0);
    expect(core.saved.at(-1)!.preset).toBe(null);
    expect(store.canUndo).toBe(false);
  });

  it("leaves the step before it the next to undo", async () => {
    const { store } = await loadedStore(view({ preset: "flat", ownPresets: own }));
    store.pickPreset("own:1");
    store.deletePreset("own:1");
    store.undo();
    expect(store.settings.curve[0].gainDb).toBe(0);
    expect(store.settings.preset).toBe("flat");
  });

  it("does nothing for a preset that is not there", async () => {
    const { store, core } = await loadedStore(view({ ownPresets: own }));
    store.deletePreset("own:9");
    await store.idle();
    expect(core.saved.length).toBe(0);
  });
});
