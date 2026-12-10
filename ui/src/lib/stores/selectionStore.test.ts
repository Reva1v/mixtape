import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

// `escape.ts` listens on `window` when it loads, so the store is imported after a stand-in
// window exists. Fresh modules per test also give every test its own empty selection.
type Mods = {
  selection: typeof import("./selection.svelte").selection;
  Paged: typeof import("./paged.svelte").Paged;
  Fixed: typeof import("./paged.svelte").Fixed;
  router: typeof import("./router.svelte").router;
  layout: typeof import("./layout.svelte").layout;
  handleHotkey: typeof import("./hotkeys").handleHotkey;
};
let m: Mods;
let win: EventTarget;

const row = (i: number) => ({ id: `t${i}` });

beforeEach(async () => {
  vi.resetModules();
  win = new EventTarget();
  vi.stubGlobal("window", win);
  vi.doMock("$lib/ipc", async (original) => ({
    ...(await original<typeof import("$lib/ipc")>()),
    invoke: vi.fn(),
  }));
  const [{ selection }, { Paged, Fixed }, { router }, { layout }, { handleHotkey }] =
    await Promise.all([
      import("./selection.svelte"),
      import("./paged.svelte"),
      import("./router.svelte"),
      import("./layout.svelte"),
      import("./hotkeys"),
    ]);
  m = { selection, Paged, Fixed, router, layout, handleHotkey };

});

afterEach(() => vi.unstubAllGlobals());

const fixed = (n: number) =>
  new m.Fixed<{ id: string }>(Array.from({ length: n }, (_, i) => row(i)));
const paged = (n: number) =>
  new m.Paged<{ id: string }>(n, async (offset, limit) =>
    Array.from({ length: Math.max(0, Math.min(limit, n - offset)) }, (_, i) => row(offset + i)),
  );

function esc() {
  const e = Object.assign(new Event("keydown", { cancelable: true }), {
    key: "Escape",
    isComposing: false,
  });
  win.dispatchEvent(e);
  return e;
}

function key(
  code: string,
  over: Record<string, unknown> = {},
  target: unknown = { tagName: "DIV" },
) {
  return {
    code,
    key: code,
    ctrlKey: true,
    metaKey: false,
    shiftKey: false,
    altKey: false,
    target,
    ...over,
  } as unknown as KeyboardEvent;
}

/** A list element as far as Ctrl+A cares: is the pointer over it. */
const listEl = (hover: boolean) =>
  ({
    matches: (q: string) => q === ":hover" && hover,
    contains: () => false,
  }) as unknown as HTMLElement;

describe("one active selection", () => {
  it("toggles and extends rows of one list", () => {
    const owner = {};
    const rows = fixed(20);
    m.selection.toggle(owner, rows, 3);
    m.selection.extend(owner, rows, 6);
    expect(m.selection.size).toBe(4);
    expect(m.selection.has(owner, 5)).toBe(true);
    expect(m.selection.has(owner, 7)).toBe(false);
    m.selection.toggle(owner, rows, 3);
    expect(m.selection.size).toBe(3);
  });

  it("emptying the selection by hand leaves nothing active", () => {
    const owner = {};
    const rows = fixed(5);
    m.selection.toggle(owner, rows, 1);
    m.selection.toggle(owner, rows, 1);
    expect(m.selection.size).toBe(0);
    expect(m.selection.owner).toBeNull();
  });

  it("a selection in another list replaces the first", () => {
    const a = {};
    const b = {};
    const rowsA = fixed(10);
    const rowsB = fixed(10);
    m.selection.toggle(a, rowsA, 1);
    m.selection.toggle(a, rowsA, 2);
    m.selection.toggle(b, rowsB, 7);
    expect(m.selection.owner).toBe(b);
    expect(m.selection.size).toBe(1);
    expect(m.selection.has(a, 1)).toBe(false);
    expect(m.selection.has(b, 7)).toBe(true);
  });

  it("Shift in another list has no anchor there: it selects the clicked row only", () => {
    const a = {};
    const b = {};
    m.selection.toggle(a, fixed(10), 1);
    m.selection.extend(b, fixed(10), 8);
    expect(m.selection.size).toBe(1);
    expect(m.selection.has(b, 8)).toBe(true);
  });

  it("survives scrolling a long list: rows that load or unmount do not touch it", async () => {
    const owner = {};
    const rows = paged(20_000);
    m.selection.toggle(owner, rows, 150);
    m.selection.extend(owner, rows, 15_000);
    const size = m.selection.size;
    expect(size).toBe(14_851);
    // «Scrolling»: the viewport asks for pages at the top, the middle and the end.
    for (const i of [0, 7_500, 19_999]) rows.get(i);
    await rows.range(7_500, 7_600);
    expect(m.selection.size).toBe(size);
    expect(m.selection.has(owner, 150)).toBe(true);
    expect(m.selection.has(owner, 7_550)).toBe(true);
    expect(m.selection.has(owner, 19_999)).toBe(false);
    // And the ids still resolve, loading only what is needed.
    m.selection.clear();
    m.selection.toggle(owner, rows, 7_550);
    expect(await m.selection.resolve()).toEqual(["t7550"]);
  });

  it("resolves ids of rows that never loaded", async () => {
    const owner = {};
    const rows = paged(1000);
    m.selection.toggle(owner, rows, 410);
    m.selection.extend(owner, rows, 412);
    expect(m.selection.size).toBe(3);
    expect(await m.selection.resolve()).toEqual(["t410", "t411", "t412"]);
  });
});

describe("what clears it", () => {
  it("a route change", () => {
    const owner = {};
    m.selection.toggle(owner, fixed(5), 2);

    expect(m.selection.size).toBe(1);
    m.router.go({ name: "settings" });

    expect(m.selection.size).toBe(0);
  });

  it("going back also clears it", () => {
    m.router.go({ name: "settings" });

    m.selection.toggle({}, fixed(5), 2);
    m.router.back();

    expect(m.selection.size).toBe(0);
  });

  it("a list reset (Paged.reset), when the list reports it", () => {
    const owner = {};
    const rows = paged(500);
    m.selection.toggle(owner, rows, 2);
    rows.reset(500);
    m.selection.validate(owner, rows);
    expect(m.selection.size).toBe(0);
  });

  it("new items in a Fixed list", () => {
    const owner = {};
    const rows = fixed(5);
    m.selection.toggle(owner, rows, 2);
    m.selection.validate(owner, rows);
    expect(m.selection.size).toBe(1);
    rows.items = [row(9), row(8)];
    m.selection.validate(owner, rows);
    expect(m.selection.size).toBe(0);
  });

  it("another rows object for the same list", () => {
    const owner = {};
    m.selection.toggle(owner, fixed(5), 2);
    m.selection.validate(owner, fixed(5));
    expect(m.selection.size).toBe(0);
  });

  it("validating another list leaves the selection alone", () => {
    const owner = {};
    const rows = fixed(5);
    m.selection.toggle(owner, rows, 2);
    m.selection.validate({}, fixed(3));
    expect(m.selection.size).toBe(1);
  });

  it("a stale selection resolves to nothing after a reset, even before the list notices", async () => {
    const owner = {};
    const rows = paged(500);
    m.selection.toggle(owner, rows, 2);
    rows.reset(500);
    expect(await m.selection.resolve()).toEqual([]);
    expect(m.selection.size).toBe(0);
  });

  it("a list leaving the screen", () => {
    const owner = {};
    const rows = fixed(5);
    const detach = m.selection.attach(
      owner,
      () => rows,
      () => undefined,
    );
    m.selection.toggle(owner, rows, 2);
    detach();
    expect(m.selection.size).toBe(0);
  });

  it("Esc, and the first Esc is swallowed so nothing else reacts to it", () => {
    m.selection.toggle({}, fixed(5), 2);

    const e = esc();
    expect(m.selection.size).toBe(0);
    expect(e.defaultPrevented).toBe(true);
  });

  it("Esc does nothing, and is not swallowed, without a selection", () => {
    expect(esc().defaultPrevented).toBe(false);
  });

  it("Esc closes a layer opened over the selection first, then clears it", async () => {
    const { escapeLayer } = await import("./escape");
    m.selection.toggle({}, fixed(5), 2);

    const menuClosed = vi.fn();
    const off = escapeLayer(menuClosed);
    esc();
    expect(menuClosed).toHaveBeenCalledTimes(1);
    expect(m.selection.size).toBe(1);
    off();
    esc();
    expect(m.selection.size).toBe(0);
  });

  it("changing the selection does not move its Esc layer above a menu opened later", async () => {
    const { escapeLayer } = await import("./escape");
    const rows = fixed(9);
    const owner = {};
    m.selection.toggle(owner, rows, 1);

    const menuClosed = vi.fn();
    escapeLayer(menuClosed);
    m.selection.toggle(owner, rows, 2);

    esc();
    expect(menuClosed).toHaveBeenCalledTimes(1);
    expect(m.selection.size).toBe(2);
  });
});

describe("Ctrl+A", () => {
  it("selects the whole list under the pointer", () => {
    const owner = {};
    const rows = fixed(40);
    m.selection.attach(
      owner,
      () => rows,
      () => listEl(true),
    );
    expect(m.handleHotkey(key("KeyA"))).toBe(true);
    expect(m.selection.size).toBe(40);
    expect(m.selection.owner).toBe(owner);
  });

  it("picks the hovered list among several", () => {
    const a = {};
    const b = {};
    const rowsA = fixed(3);
    const rowsB = fixed(8);
    m.selection.attach(
      a,
      () => rowsA,
      () => listEl(false),
    );
    m.selection.attach(
      b,
      () => rowsB,
      () => listEl(true),
    );
    m.handleHotkey(key("KeyA"));
    expect(m.selection.owner).toBe(b);
    expect(m.selection.size).toBe(8);
  });

  it("is left to the page when no list is hovered or focused", () => {
    const rows = fixed(5);
    m.selection.attach(
      {},
      () => rows,
      () => listEl(false),
    );
    expect(m.handleHotkey(key("KeyA"))).toBe(false);
    expect(m.selection.size).toBe(0);
  });

  it("is not taken from a text field", () => {
    const rows = fixed(5);
    m.selection.attach(
      {},
      () => rows,
      () => listEl(true),
    );
    for (const tagName of ["INPUT", "TEXTAREA"]) {
      expect(m.handleHotkey(key("KeyA", {}, { tagName }))).toBe(false);
    }
    expect(m.handleHotkey(key("KeyA", {}, { tagName: "DIV", isContentEditable: true }))).toBe(
      false,
    );
    expect(m.selection.size).toBe(0);
  });

  it("is not taken in the mini layout", () => {
    const rows = fixed(5);
    m.selection.attach(
      {},
      () => rows,
      () => listEl(true),
    );
    m.layout.mini = true;
    expect(m.handleHotkey(key("KeyA"))).toBe(false);
    expect(m.selection.size).toBe(0);
  });

  it("leaves Ctrl+Shift+A and a bare A alone", () => {
    const rows = fixed(5);
    m.selection.attach(
      {},
      () => rows,
      () => listEl(true),
    );
    expect(m.handleHotkey(key("KeyA", { shiftKey: true }))).toBe(false);
    expect(m.handleHotkey(key("KeyA", { ctrlKey: false }))).toBe(false);
    expect(m.selection.size).toBe(0);
  });

  it("selects nothing in an empty list", () => {
    const rows = fixed(0);
    m.selection.attach(
      {},
      () => rows,
      () => listEl(true),
    );
    m.handleHotkey(key("KeyA"));
    expect(m.selection.size).toBe(0);
  });
});
