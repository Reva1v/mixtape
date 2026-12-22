import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { HeadphoneModel } from "$lib/ipc/bindings/HeadphoneModel";
import type { HeadphoneProfile } from "$lib/ipc/bindings/HeadphoneProfile";
import { linkHost, modelTitle, Picker, SEARCH_AFTER_MS } from "./picker.svelte";

const model = (id: string): HeadphoneModel => ({ id, vendor: "V", name: id, form: "in_ear", profiles: 1 });

/** A search whose answers are given by hand, in any order. */
function fake() {
  const asked: { query: string; answer: (m: HeadphoneModel[]) => void; fail: () => void }[] = [];
  const opened: { id: string; answer: (p: HeadphoneProfile[]) => void; fail: () => void }[] = [];
  const picker = new Picker({
    search: (query) => new Promise((answer, reject) => asked.push({ query, answer, fail: () => reject(new Error("x")) })),
    profiles: (id) => new Promise((answer, reject) => opened.push({ id, answer, fail: () => reject(new Error("x")) })),
  });
  return { picker, asked, opened };
}
const flush = () => vi.advanceTimersByTimeAsync(0);

beforeEach(() => vi.useFakeTimers());
afterEach(() => vi.useRealTimers());

describe("the headphone search", () => {
  it("asks once, 150 ms after the typing stops, with the text trimmed", async () => {
    const { picker, asked } = fake();
    picker.type("z");
    await vi.advanceTimersByTimeAsync(SEARCH_AFTER_MS - 1);
    picker.type("ze ");
    await vi.advanceTimersByTimeAsync(SEARCH_AFTER_MS - 1);
    expect(asked).toHaveLength(0);
    await vi.advanceTimersByTimeAsync(1);
    expect(asked.map((a) => a.query)).toEqual(["ze"]);
    expect(picker.phase).toBe("loading");
    expect(SEARCH_AFTER_MS).toBe(150);
  });

  it("asks at once on Enter or a prefilled query", () => {
    const { picker, asked } = fake();
    picker.type("hd 600", true);
    expect(asked).toHaveLength(1);
  });

  it("drops an answer to an older question", async () => {
    const { picker, asked } = fake();
    picker.type("a", true);
    picker.type("ab", true);
    asked[1].answer([model("new")]);
    await flush();
    asked[0].answer([model("old")]);
    await flush();
    expect(picker.models.map((m) => m.id)).toEqual(["new"]);
    expect(picker.phase).toBe("results");
  });

  it("drops an answer that comes after the field was emptied", async () => {
    const { picker, asked } = fake();
    picker.type("a", true);
    picker.type("   ");
    asked[0].answer([model("old")]);
    await flush();
    expect([picker.phase, picker.models]).toEqual(["idle", []]);
  });

  it("tells nothing found from a failure", async () => {
    const { picker, asked } = fake();
    picker.type("q", true);
    asked[0].answer([]);
    await flush();
    expect(picker.phase).toBe("none");
    picker.type("r", true);
    asked[1].fail();
    await flush();
    expect(picker.phase).toBe("error");
  });

  it("asks nothing after it is destroyed", async () => {
    const { picker, asked } = fake();
    picker.type("q");
    picker.destroy();
    await vi.advanceTimersByTimeAsync(SEARCH_AFTER_MS);
    expect(asked).toHaveLength(0);
  });

  it("shows the profiles of the model opened last, and none after going back", async () => {
    const { picker, opened } = fake();
    void picker.open(model("one"));
    void picker.open(model("two"));
    expect(picker.profiles).toBeNull();
    const p: HeadphoneProfile = { id: "p", author: "A", details: "", link: null, bands: [] };
    opened[1].answer([p]);
    opened[0].answer([]);
    await flush();
    expect(picker.profiles).toEqual([p]);
    void picker.open(model("three"));
    picker.back();
    opened[2].answer([p]);
    await flush();
    expect([picker.model, picker.profiles]).toEqual([null, null]);
  });

  it("says when the profiles could not be read", async () => {
    const { picker, opened } = fake();
    void picker.open(model("one"));
    opened[0].fail();
    await flush();
    expect([picker.profiles, picker.profilesFailed]).toEqual([[], true]);
  });
});

describe("names and links", () => {
  it("never gives the maker twice", () => {
    expect(modelTitle({ vendor: "Truthear", name: "Zero Red" })).toBe("Truthear Zero Red");
    expect(modelTitle({ vendor: "Truthear", name: "TRUTHEAR Zero" })).toBe("TRUTHEAR Zero");
  });

  it("shows only the site of a web link", () => {
    expect(linkHost("https://www.rtings.com/a/b")).toBe("rtings.com");
    expect(linkHost(null)).toBeNull();
    expect(linkHost("not a link")).toBeNull();
    expect(linkHost("javascript:alert(1)")).toBeNull();
  });
});
