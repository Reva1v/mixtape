import { describe, expect, it, vi } from "vitest";
import { Fixed, PAGE, Paged, RangeStale } from "./paged.svelte";

type R = { id: string };
const row = (i: number): R => ({ id: `t${i}` });
const ids = (rows: R[]) => rows.map((r) => r.id);

/** A fetch that can be held back, to reset or overlap while it is in flight. */
function gate() {
  let open!: () => void;
  const opened = new Promise<void>((r) => (open = r));
  return { open, opened };
}

function source(
  count: number,
  fetch = vi.fn(async (offset: number, limit: number) =>
    Array.from({ length: Math.max(0, Math.min(limit, count - offset)) }, (_, i) => row(offset + i)),
  ),
) {
  return { fetch, rows: new Paged<R>(count, fetch) };
}

describe("Paged.range", () => {
  it("loads the pages it covers, in order, and returns exactly the asked rows", async () => {
    const { fetch, rows } = source(1000);
    const got = await rows.range(150, 420);
    expect(got).toHaveLength(270);
    expect(got[0].id).toBe("t150");
    expect(got[269].id).toBe("t419");
    expect(fetch.mock.calls.map(([o]) => o)).toEqual([100, 200, 300, 400]);
  });

  it("fetches only the pages that are missing and keeps the order", async () => {
    const { fetch, rows } = source(1000);
    await rows.range(100, 200); // page 1 is now loaded
    fetch.mockClear();
    const got = await rows.range(50, 350);
    expect(ids(got)).toEqual(Array.from({ length: 300 }, (_, i) => `t${50 + i}`));
    expect(fetch.mock.calls.map(([o]) => o)).toEqual([0, 200, 300]);
    // Everything is cached now.
    fetch.mockClear();
    await rows.range(0, 400);
    expect(fetch).not.toHaveBeenCalled();
  });

  it("shares a page that the viewport is already loading", async () => {
    const g = gate();
    const fetch = vi.fn(async (offset: number, limit: number) => {
      await g.opened;
      return Array.from({ length: limit }, (_, i) => row(offset + i));
    });
    const rows = new Paged<R>(300, fetch);
    rows.get(5); // rendering asks for page 0
    const pending = rows.range(0, 10);
    g.open();
    expect(ids(await pending)).toEqual(Array.from({ length: 10 }, (_, i) => `t${i}`));
    expect(fetch).toHaveBeenCalledTimes(1);
  });

  it("shares a page between two overlapping ranges", async () => {
    const { fetch, rows } = source(500);
    const [a, b] = await Promise.all([rows.range(0, 150), rows.range(100, 250)]);
    expect(a).toHaveLength(150);
    expect(b).toHaveLength(150);
    expect(fetch.mock.calls.map(([o]) => o).sort()).toEqual([0, 100, 200]);
  });

  it("clamps to the list and returns nothing for an empty span", async () => {
    const { fetch, rows } = source(120);
    expect(await rows.range(100, 5000)).toHaveLength(20);
    expect(await rows.range(-30, 3)).toHaveLength(3);
    fetch.mockClear();
    expect(await rows.range(7, 7)).toEqual([]);
    expect(await rows.range(500, 600)).toEqual([]);
    expect(fetch).not.toHaveBeenCalled();
  });

  it("rejects when a page fails, and a later call retries that page", async () => {
    let fail = true;
    const fetch = vi.fn(async (offset: number, limit: number) => {
      if (offset === PAGE && fail) throw new Error("db is busy");
      return Array.from({ length: limit }, (_, i) => row(offset + i));
    });
    const rows = new Paged<R>(300, fetch);
    await expect(rows.range(0, 250)).rejects.toThrow("db is busy");
    fail = false;
    expect(await rows.range(0, 250)).toHaveLength(250);
  });

  it("drops the result when the list is reset while it loads", async () => {
    const g = gate();
    const fetch = vi.fn(async (offset: number, limit: number) => {
      await g.opened;
      return Array.from({ length: limit }, (_, i) => row(offset + i));
    });
    const rows = new Paged<R>(300, fetch);
    const pending = rows.range(0, 250);
    await Promise.resolve();
    rows.reset(10);
    g.open();
    await expect(pending).rejects.toBeInstanceOf(RangeStale);
    // The stale page did not leak into the new list.
    expect(rows.count).toBe(10);
  });

  it("drops the result when the list is reset between two pages", async () => {
    const { rows } = source(300);
    const pending = rows.range(0, 250);
    // Page 0 resolves, then the library changes before page 1 is asked for.
    await Promise.resolve();
    await Promise.resolve();
    rows.reset(300);
    await expect(pending).rejects.toBeInstanceOf(RangeStale);
  });

  it("loads fresh rows after a reset", async () => {
    const { rows } = source(300);
    await rows.range(0, 100);
    const fresh = vi.fn(async (offset: number, limit: number) =>
      Array.from({ length: limit }, (_, i) => ({ id: `new${offset + i}` })),
    );
    rows.reset(300, fresh);
    expect((await rows.range(0, 2)).map((r) => r.id)).toEqual(["new0", "new1"]);
  });
});

describe("Paged", () => {
  it("get still loads a page once and returns its rows afterwards", async () => {
    const { fetch, rows } = source(300);
    expect(rows.get(150)).toBeUndefined();
    expect(rows.get(151)).toBeUndefined();
    await rows.range(100, 101);
    expect(rows.get(150)?.id).toBe("t150");
    expect(fetch).toHaveBeenCalledTimes(1);
  });

  it("reset bumps the epoch", () => {
    const { rows } = source(10);
    const before = rows.epoch;
    rows.reset(10);
    expect(rows.epoch).not.toBe(before);
  });

  // A reload must not blank the list on screen (the liked list blinked on every `library:changed`).
  describe("after a reset, until the fresh page arrives", () => {
    function reloading(count: number) {
      const { rows } = source(count);
      const g = gate();
      const fresh = vi.fn(async (offset: number, limit: number) => {
        await g.opened;
        return Array.from({ length: Math.max(0, Math.min(limit, count - offset)) }, (_, i) => ({
          id: `new${offset + i}`,
        }));
      });
      return { rows, g, fresh };
    }

    it("get keeps showing the old row, then the fresh one", async () => {
      const { rows, g, fresh } = reloading(150);
      await rows.range(0, 150);
      rows.reset(150, fresh);
      expect(rows.get(5)?.id).toBe("t5");
      expect(rows.get(120)?.id).toBe("t120");
      g.open();
      await rows.range(0, 150);
      expect(rows.get(5)?.id).toBe("new5");
      expect(rows.get(120)?.id).toBe("new120");
    });

    it("shows nothing past the new count", async () => {
      const { rows, fresh } = reloading(50);
      await rows.range(0, 50);
      rows.reset(10, fresh);
      expect(rows.get(9)?.id).toBe("t9");
      expect(rows.get(10)).toBeUndefined();
      expect(rows.get(49)).toBeUndefined();
    });

    it("a page never loaded before stays empty", () => {
      const { rows, fresh } = reloading(300);
      rows.reset(300, fresh);
      expect(rows.get(250)).toBeUndefined();
    });

    it("range never returns the old rows", async () => {
      const { rows, g, fresh } = reloading(100);
      await rows.range(0, 100);
      rows.reset(100, fresh);
      const pending = rows.range(0, 3);
      g.open();
      expect(ids(await pending)).toEqual(["new0", "new1", "new2"]);
    });

    it("the old rows survive two resets in a row", async () => {
      const { rows, g, fresh } = reloading(100);
      await rows.range(0, 100);
      rows.reset(100, fresh);
      rows.get(0); // starts the load that the second reset makes stale
      rows.reset(100, fresh);
      expect(rows.get(7)?.id).toBe("t7");
      g.open();
      await rows.range(0, 100);
      expect(rows.get(7)?.id).toBe("new7");
    });
  });
});

describe("Fixed", () => {
  it("range is synchronous and half-open", () => {
    const fixed = new Fixed<R>([0, 1, 2, 3, 4].map(row));
    expect(ids(fixed.range(1, 4))).toEqual(["t1", "t2", "t3"]);
    expect(fixed.range(3, 99)).toHaveLength(2);
    expect(fixed.range(9, 12)).toEqual([]);
  });

  it("the epoch changes when the items are replaced", () => {
    const fixed = new Fixed<R>([row(0)]);
    const before = fixed.epoch;
    fixed.items = [row(1)];
    expect(fixed.epoch).not.toBe(before);
  });
});
