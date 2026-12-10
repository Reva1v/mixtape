import { describe, expect, it, vi } from "vitest";
import {
  RESOLVE_LIMIT,
  RowMissing,
  SelectionTooLarge,
  all,
  clear,
  clickIntent,
  count,
  empty,
  extend,
  has,
  isEmpty,
  ordered,
  resolveIds,
  toggle,
  type Resolvable,
  type Selection,
} from "./selection";
import { PAGE, Paged } from "./paged.svelte";

const pick = (sel: Selection, n: number) =>
  Array.from({ length: n }, (_, i) => i).filter((i) => has(sel, i));
const row = (i: number) => ({ id: `t${i}` });

describe("toggle", () => {
  it("selects a row, then unselects it, and either way makes it the anchor", () => {
    const on = toggle(empty, 4);
    expect(has(on, 4)).toBe(true);
    expect(count(on)).toBe(1);
    expect(on.anchor).toBe(4);

    const off = toggle(on, 4);
    expect(has(off, 4)).toBe(false);
    expect(isEmpty(off)).toBe(true);
    expect(off.anchor).toBe(4);
  });

  it("does not change the selection it was given", () => {
    const on = toggle(empty, 1);
    toggle(on, 2);
    expect(count(on)).toBe(1);
    expect(count(empty)).toBe(0);
  });

  it("unselecting a row inside a range splits the range", () => {
    const sel = toggle(extend(toggle(empty, 2), 8), 5);
    expect(pick(sel, 12)).toEqual([2, 3, 4, 6, 7, 8]);
    expect(count(sel)).toBe(6);
  });

  it("unselecting the end of a range just shortens it", () => {
    const sel = toggle(toggle(extend(toggle(empty, 2), 6), 2), 6);
    expect(pick(sel, 12)).toEqual([3, 4, 5]);
  });

  it("ignores a negative index", () => {
    expect(toggle(empty, -1)).toBe(empty);
  });
});

describe("extend (Shift-click)", () => {
  it("selects from the anchor down to the clicked row, inclusive", () => {
    const sel = extend(toggle(empty, 3), 7);
    expect(pick(sel, 12)).toEqual([3, 4, 5, 6, 7]);
  });

  it("selects up as well", () => {
    const sel = extend(toggle(empty, 7), 3);
    expect(pick(sel, 12)).toEqual([3, 4, 5, 6, 7]);
  });

  it("with no anchor selects only the clicked row and anchors there", () => {
    const sel = extend(empty, 5);
    expect(pick(sel, 12)).toEqual([5]);
    expect(sel.anchor).toBe(5);
    // The next Shift-click then measures from that row.
    expect(pick(extend(sel, 7), 12)).toEqual([5, 6, 7]);
  });

  it("keeps the anchor, so a second Shift-click measures from the same row", () => {
    const first = extend(toggle(empty, 3), 8);
    expect(first.anchor).toBe(3);
    expect(pick(extend(first, 1), 12)).toEqual([1, 2, 3, 4, 5, 6, 7, 8]);
  });

  it("keeps earlier Ctrl-picks and absorbs the ones the range covers", () => {
    let sel = toggle(empty, 10);
    sel = toggle(sel, 4);
    sel = extend(sel, 6); // 4..6 from the anchor 4
    expect(pick(sel, 12)).toEqual([4, 5, 6, 10]);
    sel = toggle(sel, 5); // splits
    sel = toggle(sel, 5); // and back; single rows next to ranges stay valid
    sel = extend(sel, 12);
    expect(count(sel)).toBe(9);
    expect(sel.indices.size).toBe(0);
  });

  it("selects a range across rows that were never loaded, counted before anything loads", () => {
    const fetch = vi.fn(async (offset: number, limit: number) =>
      Array.from({ length: limit }, (_, i) => row(offset + i)),
    );
    const rows = new Paged<{ id: string }>(20_000, fetch);
    const sel = extend(toggle(empty, 3), 12_500);
    expect(count(sel)).toBe(12_498);
    expect(fetch).not.toHaveBeenCalled();
    expect(rows.count).toBe(20_000);
  });
});

describe("all (Ctrl+A)", () => {
  it("selects nothing in an empty list", () => {
    expect(isEmpty(all(0))).toBe(true);
  });

  it("selects the only row of a one-row list", () => {
    const sel = all(1);
    expect(ordered(sel, 1)).toEqual([0]);
    expect(count(sel)).toBe(1);
  });

  it("is one range for 20 000 rows, not 20 000 entries", () => {
    const sel = all(20_000);
    expect(count(sel)).toBe(20_000);
    expect(sel.ranges).toHaveLength(1);
    expect(sel.indices.size).toBe(0);
    expect(has(sel, 19_999)).toBe(true);
    expect(has(sel, 20_000)).toBe(false);
    expect(ordered(sel, 20_000)).toHaveLength(20_000);
  });

  it("clear gives an empty selection", () => {
    expect(isEmpty(clear())).toBe(true);
  });
});

describe("ordered", () => {
  it("lists rows in list order, once each, whatever order they were picked in", () => {
    let sel = toggle(empty, 9);
    sel = toggle(sel, 1);
    sel = extend(sel, 4); // 1..4
    sel = toggle(sel, 7);
    expect(ordered(sel, 20)).toEqual([1, 2, 3, 4, 7, 9]);
  });

  it("merges overlapping and touching ranges", () => {
    let sel = extend(toggle(empty, 2), 6); // 2..6
    sel = extend(toggle(sel, 5), 9); // 5..9 overlaps
    sel = extend(toggle(sel, 10), 12); // 10..12 touches
    expect(sel.ranges).toEqual([[2, 12]]);
    expect(ordered(sel, 20)).toEqual([2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12]);
  });

  it("drops rows past a list that became shorter", () => {
    const sel = extend(toggle(empty, 3), 50);
    expect(ordered(sel, 6)).toEqual([3, 4, 5]);
  });
});

describe("clickIntent", () => {
  const e = (over: Partial<Record<"ctrlKey" | "metaKey" | "shiftKey", boolean>> = {}) => ({
    ctrlKey: false,
    metaKey: false,
    shiftKey: false,
    ...over,
  });

  it("maps Ctrl/Cmd to toggle, Shift to extend, nothing to a plain click", () => {
    expect(clickIntent(e({ ctrlKey: true }))).toBe("toggle");
    expect(clickIntent(e({ metaKey: true }))).toBe("toggle");
    expect(clickIntent(e({ shiftKey: true }))).toBe("extend");
    expect(clickIntent(e())).toBe("plain");
  });

  it("lets Ctrl win over Shift", () => {
    expect(clickIntent(e({ ctrlKey: true, shiftKey: true }))).toBe("toggle");
  });
});

describe("resolveIds", () => {
  const pagedRows = () => {
    const fetch = vi.fn(async (offset: number, limit: number) =>
      Array.from({ length: Math.min(limit, 1000 - offset) }, (_, i) => row(offset + i)),
    );
    return { fetch, rows: new Paged<{ id: string }>(1000, fetch) };
  };

  it("resolves rows that never loaded: the count is right first, the ids right after", async () => {
    const { fetch, rows } = pagedRows();
    const sel = extend(toggle(empty, 250), 253);
    expect(count(sel)).toBe(4);
    expect(fetch).not.toHaveBeenCalled();
    expect(await resolveIds(rows, sel)).toEqual(["t250", "t251", "t252", "t253"]);
    expect(fetch).toHaveBeenCalledTimes(1);
    expect(fetch).toHaveBeenCalledWith(200, PAGE);
  });

  it("returns ids in list order, not in the order the rows were picked", async () => {
    const { rows } = pagedRows();
    const sel = toggle(toggle(toggle(empty, 700), 5), 340);
    expect(await resolveIds(rows, sel)).toEqual(["t5", "t340", "t700"]);
  });

  it("does not load the middle of the list for two far-apart rows", async () => {
    const { fetch, rows } = pagedRows();
    await resolveIds(rows, toggle(toggle(empty, 0), 999));
    expect(fetch.mock.calls.map(([offset]) => offset)).toEqual([0, 900]);
  });

  it("keeps duplicates: the same track on two rows gives its id twice", async () => {
    const same = { id: "dup" };
    const rows: Resolvable<{ id: string }> = {
      count: 3,
      get: (i) => [same, row(1), same][i],
    };
    expect(await resolveIds(rows, all(3))).toEqual(["dup", "t1", "dup"]);
  });

  it("works on a source without `range` when the rows are there", async () => {
    const rows: Resolvable<{ id: string }> = { count: 4, get: row };
    expect(await resolveIds(rows, extend(toggle(empty, 1), 2))).toEqual(["t1", "t2"]);
  });

  it("fails on a row that is not there and cannot be loaded", async () => {
    const rows: Resolvable<{ id: string }> = {
      count: 4,
      get: (i) => (i === 2 ? undefined : row(i)),
    };
    await expect(resolveIds(rows, all(4))).rejects.toBeInstanceOf(RowMissing);
  });

  it("refuses more than 5 000 rows, before it loads anything", async () => {
    const range = vi.fn();
    const rows: Resolvable<{ id: string }> = { count: 20_000, get: row, range };
    const err = await resolveIds(rows, all(20_000)).catch((e: unknown) => e);
    expect(err).toBeInstanceOf(SelectionTooLarge);
    expect((err as SelectionTooLarge).count).toBe(20_000);
    expect((err as SelectionTooLarge).limit).toBe(RESOLVE_LIMIT);
    expect(range).not.toHaveBeenCalled();
  });

  it("accepts exactly the limit and a custom limit", async () => {
    const rows: Resolvable<{ id: string }> = { count: 6000, get: row };
    expect(await resolveIds(rows, extend(toggle(empty, 0), 4999))).toHaveLength(5000);
    await expect(resolveIds(rows, extend(toggle(empty, 0), 4), 4)).rejects.toBeInstanceOf(
      SelectionTooLarge,
    );
  });

  it("rejects when a page fails to load and leaves the selection as it was", async () => {
    const rows = new Paged<{ id: string }>(300, async (offset) => {
      if (offset === 100) throw new Error("db is busy");
      return Array.from({ length: PAGE }, (_, i) => row(offset + i));
    });
    const sel = extend(toggle(empty, 50), 150);
    await expect(resolveIds(rows, sel)).rejects.toThrow("db is busy");
    expect(count(sel)).toBe(101);
    expect(sel.anchor).toBe(50);
  });
});
