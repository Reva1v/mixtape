import { describe, expect, it } from "vitest";
import { five, loadedStore, view } from "$lib/eq/fixtures";
import { fieldEdit } from "./fieldEdit";

const make = async () => {
  const { store } = await loadedStore(view({ on: true, curve: five([1, 2, 3, 4, 5]) }));
  store.selected = 0;
  const gains = () => store.settings.curve.map((b) => b.gainDb);
  return { store, gains, fields: fieldEdit(store, () => store.selected ?? 0) };
};

describe("a number typed for a band", () => {
  it("goes to that band even when another dot is pressed before it is finished", async () => {
    const { store, gains, fields } = await make();
    fields.input();
    store.selected = 2;
    fields.input();
    fields.change("gainDb", "9");
    expect(gains()).toEqual([9, 2, 3, 4, 5]);
  });

  it("goes to the band shown when typing began, not when the field got focus", async () => {
    const { store, gains, fields } = await make();
    fields.input();
    fields.change("gainDb", "7");
    store.selected = 3;
    fields.input();
    fields.change("gainDb", "-2");
    expect(gains()).toEqual([7, 2, 3, -2, 5]);
  });

  it("changes nothing when it is rubbish or its band is gone", async () => {
    const { store, gains, fields } = await make();
    fields.input();
    fields.change("gainDb", "abc");
    expect(gains()).toEqual([1, 2, 3, 4, 5]);
    store.selected = 4;
    fields.input();
    store.removeBand(4);
    fields.change("gainDb", "9");
    expect(gains()).toEqual([1, 2, 3, 4]);
  });

  it("does not keep the band of a text put back before leaving", async () => {
    const { store, gains, fields } = await make();
    fields.input();
    // Restored and left: the field never says it changed. Entered again after another dot.
    store.selected = 3;
    fields.focus();
    fields.input();
    fields.change("gainDb", "9");
    expect(gains()).toEqual([1, 2, 3, 9, 5]);
  });
});
