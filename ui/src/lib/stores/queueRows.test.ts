import { describe, expect, it } from "vitest";
import type { Origin } from "$lib/ipc/bindings/Origin";
import type { QueueContext } from "$lib/ipc/bindings/QueueContext";
import type { QueueEntry } from "$lib/ipc/bindings/QueueEntry";
import { dividerAt, queueRows, toQueueIndex, toRow } from "./queueRows";

const entry = (n: number, origin: Origin): QueueEntry => ({
  uid: n,
  origin,
  track: {
    id: `t${n}`,
    title: `Track ${n}`,
    artists: [],
    durationMs: 1000,
    state: "remote",
    liked: false,
    myPlays: 0,
  },
});
/** "c" context, "u" user, "m" mix, one letter per item; uids are the positions. */
const list = (marks: string): QueueEntry[] =>
  [...marks].map((m, i) => entry(i, m === "c" ? "context" : m === "u" ? "user" : "mix"));

const album: QueueContext = { kind: "album", id: "a1" };
const mixCtx: QueueContext = { kind: "mix", id: "t0" };

describe("queueRows", () => {
  it("has no divider in a mix context, even though every later item is a mix item", () => {
    const items = list("cmmm");
    expect(dividerAt(items, mixCtx)).toBe(-1);
    expect(queueRows(items, mixCtx, "t0").every((r) => r.kind === "entry")).toBe(true);
  });

  it("has no divider while there are no mix items", () => {
    const items = list("cccu");
    expect(dividerAt(items, album)).toBe(-1);
    const rows = queueRows(items, album, undefined);
    expect(rows).toHaveLength(4);
    expect(rows.every((r) => r.kind === "entry")).toBe(true);
    expect(queueRows([], album, undefined)).toEqual([]);
  });

  it("puts the divider right before the first mix item, titled after the seed", () => {
    const rows = queueRows(list("cccmm"), album, "t2");
    expect(rows.map((r) => r.kind)).toEqual([
      "entry",
      "entry",
      "entry",
      "divider",
      "entry",
      "entry",
    ]);
    expect(rows[3]).toEqual({ kind: "divider", title: "Track 2" });
    // The entries keep their queue index and order around it.
    expect(rows.flatMap((r) => (r.kind === "entry" ? [r.index] : []))).toEqual([0, 1, 2, 3, 4]);
  });

  it("keeps items the user added before the mix above the divider", () => {
    const rows = queueRows(list("ccuumm"), album, "t3");
    expect(rows.findIndex((r) => r.kind === "divider")).toBe(4);
    expect(rows[3]).toMatchObject({ kind: "entry", index: 3 });
    expect(rows[5]).toMatchObject({ kind: "entry", index: 4 });
  });

  it("puts a single divider before the first mix item when user items follow the mix", () => {
    const rows = queueRows(list("ccmum"), album, "t1");
    expect(rows.filter((r) => r.kind === "divider")).toHaveLength(1);
    expect(rows[2].kind).toBe("divider");
  });

  it("has a null title when the seed is not in the queue, or not known", () => {
    expect(queueRows(list("ccm"), album, "gone")[2]).toEqual({ kind: "divider", title: null });
    expect(queueRows(list("ccm"), album, undefined)[2]).toEqual({ kind: "divider", title: null });
  });

  it("handles a queue that is the current album track and then only mix items", () => {
    const rows = queueRows(list("cmmm"), album, "t0");
    expect(rows.map((r) => r.kind)).toEqual(["entry", "divider", "entry", "entry", "entry"]);
    expect(rows[1]).toEqual({ kind: "divider", title: "Track 0" });
  });

  it("keeps the divider once the mix is playing (the played album stays above it)", () => {
    expect(dividerAt(list("cccmm"), album)).toBe(3);
  });
});

describe("row and queue index mapping", () => {
  const items = list("cccmmm");
  const at = dividerAt(items, album);

  it("round-trips every queue index and never lands on the divider", () => {
    for (let i = 0; i < items.length; i++) {
      const row = toRow(i, at);
      expect(row).not.toBe(at);
      expect(toQueueIndex(row, at)).toBe(i);
    }
  });

  it("maps every row of the rendered list back to the entry shown there", () => {
    const rows = queueRows(items, album, "t2");
    rows.forEach((r, row) => {
      const index = toQueueIndex(row, at);
      if (r.kind === "divider") expect(index).toBeNull();
      else expect(index).toBe(r.index);
    });
  });

  it("is the identity when there is no divider", () => {
    for (let i = 0; i < 5; i++) {
      expect(toRow(i, -1)).toBe(i);
      expect(toQueueIndex(i, -1)).toBe(i);
    }
  });

  it("moves indexes at and after the divider down one row, not those before it", () => {
    expect(toRow(2, at)).toBe(2);
    expect(toRow(3, at)).toBe(4);
    expect(toQueueIndex(2, at)).toBe(2);
    expect(toQueueIndex(3, at)).toBeNull();
    expect(toQueueIndex(4, at)).toBe(3);
  });

  it("puts the current row past the divider when a mix track is playing", () => {
    // current = queue index 4 -> the 6th row (0-based 5)
    expect(toRow(4, at)).toBe(5);
  });
});
