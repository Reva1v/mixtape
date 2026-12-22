import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { MenuItem } from "$lib/stores/overlay.svelte";
import type { EqSettings } from "$lib/ipc/bindings/EqSettings";
import {
  createCurveControls,
  WHEEL_IDLE_MS,
  type CurveState,
  type DotKeyEvent,
  type PointerLike,
} from "./controls";
import { dotPoint, plotRect } from "./gestures";
import { band, five, loadedStore, texts, view } from "./fixtures";

const plot = plotRect(642, 272, 12);

async function rig(extra: Partial<EqSettings> = {}) {
  const { store, core } = await loadedStore(view(extra));
  const state: CurveState = { drag: null, hover: null, range: null };
  const host = {
    focused: [] as number[],
    /** Focus taken by the mouse shows no keyboard ring. */
    quiet: [] as boolean[],
    captured: [] as number[],
    menus: [] as MenuItem[][],
    toasts: [] as string[],
  };
  const controls = createCurveControls(
    {
      store: () => store,
      texts: () => texts.en,
      plot: () => plot,
      point: (e) => ({ x: e.clientX, y: e.clientY }),
      focusDot: (i, pointer = false) => {
        host.focused.push(i);
        host.quiet.push(pointer);
      },
      capture: (id) => host.captured.push(id),
      menu: (items) => host.menus.push(items),
      toast: (text) => host.toasts.push(text),
    },
    state,
  );
  /** The pointer on dot `i`, moved by `dx`, `dy`. */
  const on = (i: number, dx = 0, dy = 0, extra: Partial<PointerLike> = {}): PointerLike => {
    const p = dotPoint(store.settings.curve[i], plot);
    return pointer(p.x + dx, p.y + dy, extra);
  };
  return { store, core, state, host, controls, on };
}

const pointer = (x: number, y: number, extra: Partial<PointerLike> = {}): PointerLike => ({
  button: 0,
  buttons: 1,
  pointerId: 7,
  clientX: x,
  clientY: y,
  altKey: false,
  shiftKey: false,
  preventDefault: vi.fn(),
  ...extra,
});

const keyEvent = (key: string, code = key, extra: Partial<DotKeyEvent> = {}): DotKeyEvent => ({
  key,
  code,
  repeat: false,
  shiftKey: false,
  ctrlKey: false,
  metaKey: false,
  altKey: false,
  preventDefault: vi.fn(),
  stopPropagation: vi.fn(),
  ...extra,
});

const wheel = (x: number, y: number, deltaY: number) => ({
  clientX: x,
  clientY: y,
  deltaY,
  deltaMode: 0,
  preventDefault: vi.fn(),
  stopPropagation: vi.fn(),
});

const gains = (s: EqSettings) => s.curve.map((b) => b.gainDb);
const action = (items: MenuItem[], label: string) => {
  const item = items.find((i) => i !== "separator" && i.label === label);
  if (!item || item === "separator") throw new Error(`no «${label}» in the menu`);
  return item;
};

beforeEach(() => vi.useFakeTimers());
afterEach(() => vi.useRealTimers());

describe("dragging on the graph", () => {
  it("is one undo step and one save, heard while it goes", async () => {
    const r = await rig();
    const down = r.on(1);
    const start = { x: down.clientX, y: down.clientY };
    r.controls.pointerDown(down);
    expect(down.preventDefault).toHaveBeenCalled();
    expect(r.host.captured).toEqual([7]);
    expect(r.host.focused).toEqual([1]);
    expect(r.store.selected).toBe(1);
    expect(r.state).toMatchObject({ drag: 1, range: 12 });

    for (let dy = 10; dy <= 40; dy += 10) {
      r.controls.pointerMove(pointer(start.x, start.y - dy));
      vi.advanceTimersByTime(50);
    }
    expect(gains(r.store.settings)).toEqual([0, 4, 0, 0, 0]);
    expect(r.core.applied.length).toBeGreaterThan(1);
    expect(r.core.saved).toHaveLength(0);
    expect(r.store.canUndo).toBe(false);

    r.controls.pointerUp();
    expect(r.state).toMatchObject({ drag: null, range: null });
    await r.store.idle();
    expect(r.core.saved).toHaveLength(1);
    r.store.undo();
    expect(gains(r.store.settings)).toEqual([0, 0, 0, 0, 0]);
    expect(r.store.settings.preset).toBe("flat");
    expect(r.store.canUndo).toBe(false);
  });

  it("changes nothing for a click", async () => {
    const r = await rig();
    r.controls.pointerDown(r.on(1, 4, 4));
    r.controls.pointerMove(r.on(1, 5, 5));
    r.controls.pointerUp();
    await r.store.idle();
    expect(r.store.settings.preset).toBe("flat");
    expect(r.core.saved).toHaveLength(0);
    expect(r.core.applied).toHaveLength(0);
  });

  it("ignores sideways in the simple view and moves the frequency in the expert one", async () => {
    for (const expert of [false, true]) {
      const r = await rig({ expert });
      const down = r.on(2);
      r.controls.pointerDown(down);
      r.controls.pointerMove(pointer(down.clientX + 100, down.clientY));
      r.controls.pointerUp();
      expect(r.store.settings.curve[2].hz).toBe(expert ? 3162 : 1000);
    }
  });

  it("starts nothing beside the dots, with another button or before the settings are read", async () => {
    const r = await rig();
    r.controls.pointerDown(pointer(300, 30));
    r.controls.pointerDown(r.on(1, 0, 0, { button: 2 }));
    expect(r.state.drag).toBeNull();
    r.store.view = null;
    r.controls.pointerDown(pointer(300, 132));
    expect(r.state.drag).toBeNull();
  });

  it("ends when the release was not heard", async () => {
    const r = await rig();
    const down = r.on(1);
    r.controls.pointerDown(down);
    r.controls.pointerMove(pointer(down.clientX, down.clientY - 30));
    r.controls.pointerMove(pointer(down.clientX, down.clientY - 60, { buttons: 0 }));
    expect(r.state.drag).toBeNull();
    expect(gains(r.store.settings)[1]).toBe(3);
    await r.store.idle();
    expect(r.core.saved).toHaveLength(1);
  });

  it("is over once undo replaces the curve under it", async () => {
    const r = await rig();
    const down = r.on(1);
    r.controls.pointerDown(down);
    r.controls.pointerMove(pointer(down.clientX, down.clientY - 30));
    r.store.undo();
    r.controls.pointerMove(pointer(down.clientX, down.clientY - 60));
    expect(r.state.drag).toBeNull();
    expect(gains(r.store.settings)[1]).toBe(0);
  });

  it("marks the dot under the pointer", async () => {
    const r = await rig();
    r.controls.pointerMove(r.on(3, 3, 3));
    expect(r.state.hover).toBe(3);
    r.controls.pointerMove(pointer(5, 5));
    expect(r.state.hover).toBeNull();
    r.controls.pointerMove(r.on(3));
    r.controls.pointerLeave();
    expect(r.state.hover).toBeNull();
  });

  it("switches a dot off with Alt+click in the expert view only", async () => {
    const r = await rig({ expert: true });
    r.controls.pointerDown(r.on(1, 0, 0, { altKey: true }));
    expect(r.store.settings.curve[1].on).toBe(false);
    expect(r.state.drag).toBeNull();
    await r.store.idle();
    expect(r.core.saved).toHaveLength(1);

    const simple = await rig();
    simple.controls.pointerDown(simple.on(1, 0, 0, { altKey: true }));
    expect(simple.store.settings.curve[1].on).toBe(true);
  });
});

describe("double-click on the graph", () => {
  it("adds a peak where it is, in the expert view", async () => {
    const r = await rig({ expert: true });
    r.controls.doubleClick(pointer(330, 72));
    expect(r.store.settings.curve[5]).toEqual(band(632, 6));
    expect(r.store.selected).toBe(5);
    expect(r.host.focused).toEqual([5]);
    expect(r.store.canUndo).toBe(true);
  });

  it("does nothing in the simple view, on a dot or outside the plot", async () => {
    const simple = await rig();
    simple.controls.doubleClick(pointer(330, 72));
    expect(simple.store.settings.curve).toHaveLength(5);

    const r = await rig({ expert: true });
    r.controls.doubleClick(r.on(2, 4, 0));
    r.controls.doubleClick(pointer(10, 72));
    r.controls.doubleClick(pointer(330, 265));
    expect(r.store.settings.curve).toHaveLength(5);
  });

  it("says why a 13th band is refused", async () => {
    const curve = Array.from({ length: 12 }, (_, i) => band(30 * 1.6 ** i, 0));
    const r = await rig({ expert: true, curve });
    r.controls.doubleClick(pointer(330, 40));
    expect(r.store.settings.curve).toHaveLength(12);
    expect(r.host.toasts).toEqual([texts.en.full]);
  });
});

describe("the menu of a dot", () => {
  const open = async (expert = true) => {
    const r = await rig({ expert, curve: five([0, 3, 0, 0, 0]) });
    const e = r.on(1);
    r.controls.contextMenu(e, null);
    return { ...r, e };
  };

  it("is for the expert view; the browser's menu never shows", async () => {
    const r = await open(false);
    expect(r.e.preventDefault).toHaveBeenCalled();
    expect(r.host.menus).toHaveLength(0);
  });

  it("offers the three types, on/off, reset and delete", async () => {
    const r = await open();
    const labels = r.host.menus[0].map((i) => (i === "separator" ? "-" : i.label));
    expect(labels).toEqual(["Peak", "Low shelf", "High shelf", "-", "On", "Reset", "Delete"]);
    expect(action(r.host.menus[0], "Peak").checked).toBe(true);
    expect(action(r.host.menus[0], "On").checked).toBe(true);
    expect(r.store.selected).toBe(1);
  });

  it("does what it says, each an undo step", async () => {
    const r = await open();
    const menu = r.host.menus[0];
    action(menu, "Low shelf").action();
    expect(r.store.settings.curve[1].kind).toBe("lowShelf");
    action(menu, "Reset").action();
    expect(r.store.settings.curve[1].gainDb).toBe(0);
    action(menu, "On").action();
    expect(r.store.settings.curve[1].on).toBe(false);
    action(menu, "Delete").action();
    expect(r.store.settings.curve).toHaveLength(4);
    for (let i = 0; i < 4; i++) r.store.undo();
    expect(r.store.settings.curve).toEqual(five([0, 3, 0, 0, 0]));
  });

  it("takes the focused dot when it came from the keyboard", async () => {
    const r = await rig({ expert: true });
    r.controls.contextMenu(pointer(0, 0), 3);
    expect(r.store.selected).toBe(3);
    expect(r.host.menus).toHaveLength(1);
    r.controls.contextMenu(pointer(5, 5), null);
    expect(r.host.menus).toHaveLength(1);
  });
});

describe("the wheel", () => {
  it("narrows the dot under it, one undo step for a spin", async () => {
    const r = await rig({ expert: true });
    const p = r.on(1);
    const e = wheel(p.clientX, p.clientY, -100);
    r.controls.wheel(e);
    r.controls.wheel(wheel(p.clientX, p.clientY, -100));
    expect(e.preventDefault).toHaveBeenCalled();
    expect(e.stopPropagation).toHaveBeenCalled();
    expect(r.store.settings.curve[1].q).toBeCloseTo(1.21, 2);
    expect(r.core.saved).toHaveLength(0);
    vi.advanceTimersByTime(WHEEL_IDLE_MS);
    await r.store.idle();
    expect(r.core.saved).toHaveLength(1);
    r.store.undo();
    expect(r.store.settings.curve[1].q).toBe(1);
  });

  it("leaves the page to scroll in the simple view and beside the dots", async () => {
    for (const [expert, x, y] of [
      [false, null, null],
      [true, 300, 30],
    ] as const) {
      const r = await rig({ expert });
      const p = r.on(1);
      const e = wheel(x ?? p.clientX, y ?? p.clientY, -100);
      r.controls.wheel(e);
      expect(e.preventDefault).not.toHaveBeenCalled();
      expect(r.store.settings.curve[1].q).toBe(1);
    }
  });

  it("ends the step of one dot before turning another", async () => {
    const r = await rig({ expert: true });
    for (const i of [1, 2]) {
      const p = r.on(i);
      r.controls.wheel(wheel(p.clientX, p.clientY, -100));
    }
    vi.advanceTimersByTime(WHEEL_IDLE_MS);
    r.store.undo();
    expect([r.store.settings.curve[1].q, r.store.settings.curve[2].q]).toEqual([1.1, 1]);
  });
});

describe("focus taken from the graph", () => {
  it("shows the ring for the keyboard and not for the mouse", async () => {
    const r = await rig({ expert: true });
    r.controls.pointerDown(r.on(1));
    r.controls.pointerUp();
    r.controls.doubleClick(pointer(330, 72));
    r.controls.keyDown(keyEvent("Delete"), 5);
    expect(r.host.quiet).toEqual([true, true, false]);

    r.controls.contextMenu(r.on(1, 0, 0, { button: 2 }), 1);
    action(r.host.menus[0], "Reset").action();
    r.controls.contextMenu({ ...pointer(0, 0), button: 0 }, 1);
    action(r.host.menus[1], "Reset").action();
    expect(r.host.quiet.slice(3)).toEqual([true, false]);
  });
});

describe("keys on a focused dot", () => {
  it("are stopped there when handled, and pass otherwise", async () => {
    const r = await rig();
    for (const e of [
      keyEvent("ArrowUp"),
      keyEvent("0", "Digit0"),
      keyEvent("End"),
      keyEvent("PageDown"),
    ]) {
      expect(r.controls.keyDown(e, 0)).toBe(true);
      expect(e.preventDefault).toHaveBeenCalled();
      expect(e.stopPropagation).toHaveBeenCalled();
    }
    for (const e of [
      keyEvent(" ", "Space"),
      keyEvent("k", "KeyK"),
      keyEvent("z", "KeyZ", { ctrlKey: true }),
      keyEvent("ArrowUp", "ArrowUp", { ctrlKey: true }),
      keyEvent("Delete"),
    ]) {
      expect(r.controls.keyDown(e, 0)).toBe(false);
      expect(e.preventDefault).not.toHaveBeenCalled();
      expect(e.stopPropagation).not.toHaveBeenCalled();
    }
  });

  it("make one undo step of a held key", async () => {
    const r = await rig();
    for (let i = 0; i < 5; i++)
      r.controls.keyDown(keyEvent("ArrowUp", "ArrowUp", { repeat: i > 0 }), 0);
    expect(r.store.settings.curve[0].gainDb).toBe(2.5);
    expect(r.core.saved).toHaveLength(0);
    r.controls.keyUp({ code: "ShiftLeft" });
    expect(r.core.saved).toHaveLength(0);
    r.controls.keyUp({ code: "ArrowUp" });
    await r.store.idle();
    expect(r.core.saved).toHaveLength(1);
    r.store.undo();
    expect(r.store.settings.curve[0].gainDb).toBe(0);
  });

  it("end the step on another key and on leaving the dot", async () => {
    const r = await rig();
    r.controls.keyDown(keyEvent("ArrowUp"), 0);
    r.controls.keyDown(keyEvent("PageUp"), 0);
    r.controls.blur();
    r.store.undo();
    expect(r.store.settings.curve[0].gainDb).toBe(0.5);
  });

  it("move to the neighbour in the simple view", async () => {
    const r = await rig();
    r.controls.keyDown(keyEvent("ArrowRight"), 1);
    expect(r.store.selected).toBe(2);
    expect(r.host.focused).toEqual([2]);
  });

  it("delete one dot for one press of Delete, however long", async () => {
    const r = await rig({ expert: true });
    r.controls.keyDown(keyEvent("Delete"), 1);
    r.controls.keyDown(keyEvent("Delete", "Delete", { repeat: true }), 1);
    expect(r.store.settings.curve).toHaveLength(4);
    expect(r.store.selected).toBe(1);
    expect(r.host.focused).toEqual([1]);
  });

  it("commit what is going on when the graph goes away", async () => {
    const r = await rig();
    r.controls.keyDown(keyEvent("ArrowUp"), 0);
    r.controls.destroy();
    await r.store.idle();
    expect(r.core.saved).toHaveLength(1);
  });
});
