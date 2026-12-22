import { describe, expect, it } from "vitest";
import { band, loadedStore, view } from "$lib/eq/fixtures";
import type { EqBand } from "$lib/ipc/bindings/EqBand";
import { copyCurve, importProfile } from "./importing";

const many = (n: number): EqBand[] => Array.from({ length: n }, (_, i) => band(100 + i, 1));
const parse = (bands: EqBand[], skipped: number[] = []) => async () => ({ bands, skipped });

describe("a pasted profile", () => {
  it("becomes the correction of the output, under its given name", async () => {
    const { store } = await loadedStore();
    const out = await importProfile("x", "correction", { parse: parse(many(14), [3]), store, name: "Pasted" });
    expect(out).toEqual({ kind: "done", skipped: [3], cut: false });
    expect(store.correction?.profile).toEqual({ modelId: null, model: "Pasted", author: "", details: "" });
    expect(store.correction?.bands).toHaveLength(14);
  });

  it("becomes his curve, which takes only 12 and says so", async () => {
    const { store } = await loadedStore();
    const out = await importProfile("x", "curve", { parse: parse(many(13)), store, name: "p" });
    expect(out).toEqual({ kind: "done", skipped: [], cut: true });
    expect(store.settings.curve).toHaveLength(12);
    expect(store.settings.preset).toBeNull();
    expect(store.correction).toBeNull();
    expect((await importProfile("x", "curve", { parse: parse(many(12)), store, name: "p" }))).toMatchObject({ cut: false });
  });

  it("is refused when it holds no filters or cannot be read, and changes nothing", async () => {
    const { store } = await loadedStore();
    const before = store.settings;
    expect(await importProfile("junk", "curve", { parse: parse([], [1]), store, name: "p" })).toEqual({ kind: "bad" });
    const failing = async () => {
      throw new Error("x");
    };
    expect(await importProfile("junk", "correction", { parse: failing, store, name: "p" })).toEqual({ kind: "error", message: "x" });
    expect(store.settings).toBe(before);
  });

  it("cannot be a correction without a known output", async () => {
    const { store } = await loadedStore(view({}, null));
    expect(await importProfile("x", "correction", { parse: parse(many(2)), store, name: "p" })).toEqual({ kind: "noOutput" });
  });
});

describe("copying the curve as text", () => {
  it("writes what the core formats", async () => {
    let written = "";
    const done = await copyCurve(many(2), { format: async (b) => `${b.length} filters`, write: async (s) => void (written = s) });
    expect([done, written]).toEqual([true, "2 filters"]);
  });

  it("says when the text did not get there", async () => {
    const fail = async () => {
      throw new Error("denied");
    };
    expect(await copyCurve([], { format: async () => "x", write: fail })).toBe(false);
    expect(await copyCurve([], { format: fail, write: async () => {} })).toBe(false);
  });
});
