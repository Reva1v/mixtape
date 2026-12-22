import { describe, expect, it } from "vitest";
import {
  cursorFor,
  dotKey,
  dotPoint,
  dragTo,
  historyKey,
  hitDot,
  neighbour,
  plotRect,
  startDrag,
  type KeyLike,
} from "./gestures";
import { band } from "./fixtures";

// A plot 600 px wide (200 px a decade) and 240 px tall (10 px a dB).
const plot = plotRect(642, 272, 12);

describe("where the dots are", () => {
  it("is inside the insets", () => {
    expect(plot).toEqual({ x: 30, y: 12, width: 600, height: 240, range: 12 });
    expect(dotPoint(band(20, 12), plot)).toEqual({ x: 30, y: 12 });
    expect(dotPoint(band(2000, 0), plot).x).toBeCloseTo(430, 9);
    expect(dotPoint(band(200, -12), plot).y).toBe(252);
  });

  it("keeps a dot off the graph at its edge", () => {
    expect(dotPoint(band(5, 24), plot)).toEqual({ x: 30, y: 12 });
    expect(dotPoint(band(22000, -24), plot)).toEqual({ x: 630, y: 252 });
    expect(dotPoint(band(1000, 18), { ...plot, range: 24 }).y).toBe(42);
  });
});

describe("which dot the pointer means", () => {
  const dots = [
    { x: 100, y: 100 },
    { x: 112, y: 100 },
  ];

  it("is the nearest within reach of its 32 px area", () => {
    expect(hitDot(dots, { x: 104, y: 100 }, null)).toBe(0);
    expect(hitDot(dots, { x: 108, y: 100 }, null)).toBe(1);
    expect(hitDot(dots, { x: 100, y: 116 }, null)).toBe(0);
    expect(hitDot(dots, { x: 100, y: 117 }, null)).toBeNull();
    expect(hitDot([], { x: 0, y: 0 }, null)).toBeNull();
  });

  it("gives a tie to the selected dot", () => {
    expect(hitDot(dots, { x: 106, y: 100 }, 1)).toBe(1);
    expect(hitDot(dots, { x: 106, y: 100 }, 0)).toBe(0);
    expect(hitDot(dots, { x: 106, y: 100 }, null)).toBe(0);
    const same = [dots[0], dots[0]];
    expect(hitDot(same, dots[0], 1)).toBe(1);
  });
});

describe("dragging a dot", () => {
  const start = { x: 400, y: 132 };
  const drag = (gain = 0, hz = 1000) => startDrag(2, band(hz, gain), start);
  const to = (x: number, y: number) => ({ x: start.x + x, y: start.y + y });
  const simple = { shift: false, expert: false, plot };
  const expert = { ...simple, expert: true };

  it("is nothing until the pointer leaves the press", () => {
    const d = drag();
    expect(dragTo(d, to(1, 2), simple)).toBeNull();
    expect(dragTo(d, to(0, 0), simple)).toBeNull();
    // Once it moved, coming back to the start is a value again.
    dragTo(d, to(0, -20), simple);
    expect(dragTo(d, to(0, 0), simple)).toEqual({ hz: 1000, gainDb: 0 });
  });

  it("follows the pointer's travel: up is louder", () => {
    expect(dragTo(drag(), to(0, -35), simple)).toEqual({ hz: 1000, gainDb: 3.5 });
    expect(dragTo(drag(2), to(0, 50), simple)).toEqual({ hz: 1000, gainDb: -3 });
  });

  it("goes no further than ±12", () => {
    const d = drag();
    expect(dragTo(d, to(0, -500), simple)!.gainDb).toBe(12);
    expect(dragTo(d, to(0, 500), simple)!.gainDb).toBe(-12);
    // Back towards the scale it takes up again where the pointer is.
    expect(dragTo(d, to(0, -10), simple)!.gainDb).toBe(1);
  });

  it("does not snap a dot set beyond 12 back to it", () => {
    const wide = { ...simple, plot: { ...plot, range: 24 } };
    expect(dragTo(drag(18), to(0, -100), wide)!.gainDb).toBe(18);
    expect(dragTo(drag(18), to(0, 5), wide)!.gainDb).toBe(17);
    expect(dragTo(drag(-18), to(0, 100), wide)!.gainDb).toBe(-18);
    expect(dragTo(drag(), to(0, -200), wide)!.gainDb).toBe(12);
  });

  it("ignores sideways in the simple view", () => {
    expect(dragTo(drag(), to(200, -20), simple)).toEqual({ hz: 1000, gainDb: 2 });
    expect(dragTo(drag(0, 1234.5), to(200, 0), simple)).toEqual({ hz: 1234.5, gainDb: 0 });
  });

  it("moves the frequency on the log scale in the expert view", () => {
    expect(dragTo(drag(), to(200, 0), expert)).toEqual({ hz: 10000, gainDb: 0 });
    expect(dragTo(drag(), to(-200, 0), expert)).toEqual({ hz: 100, gainDb: 0 });
    expect(dragTo(drag(), to(900, 0), expert)!.hz).toBe(20000);
    expect(dragTo(drag(), to(-900, 0), expert)!.hz).toBe(20);
    // Only what moved changes: a vertical drag keeps the exact frequency, and the other way.
    expect(dragTo(drag(3.25, 1234.5), to(0, -10), expert)!.hz).toBe(1234.5);
    expect(dragTo(drag(3.25, 1000), to(50, 0), expert)!.gainDb).toBe(3.25);
  });

  it("takes a dot from off the graph back onto it", () => {
    expect(dragTo(drag(0, 8.5), to(0, -10), expert)!.hz).toBe(8.5);
    expect(dragTo(drag(0, 8.5), to(200, 0), expert)!.hz).toBe(200);
  });

  it("is ten times finer with Shift, without a jump when it is pressed or let go", () => {
    const d = drag();
    expect(dragTo(d, to(0, -100), { ...simple, shift: true })!.gainDb).toBe(1);
    expect(dragTo(d, to(0, -110), simple)!.gainDb).toBe(2);
    expect(dragTo(d, to(0, -120), { ...simple, shift: true })!.gainDb).toBe(2.1);
  });
});

describe("the cursor", () => {
  it("never suggests sideways movement in the simple view", () => {
    for (const over of [false, true]) {
      for (const dragging of [false, true]) {
        const c = cursorFor({ over, dragging, expert: false });
        expect(c).toBe(over || dragging ? "ns-resize" : "default");
      }
    }
  });

  it("is a hand in the expert view", () => {
    expect(cursorFor({ over: true, dragging: false, expert: true })).toBe("grab");
    expect(cursorFor({ over: false, dragging: true, expert: true })).toBe("grabbing");
    expect(cursorFor({ over: false, dragging: false, expert: true })).toBe("default");
  });
});

describe("the keys on a dot", () => {
  const key = (k: string, code = k, mods: Partial<KeyLike> = {}): KeyLike => ({
    key: k,
    code,
    shiftKey: false,
    ctrlKey: false,
    metaKey: false,
    altKey: false,
    ...mods,
  });
  const shift = { shiftKey: true };

  it("steps the level with ↑ ↓, finely with Shift, by 3 with Page", () => {
    for (const expert of [false, true]) {
      expect(dotKey(key("ArrowUp"), expert)).toEqual({ type: "gain", delta: 0.5 });
      expect(dotKey(key("ArrowDown"), expert)).toEqual({ type: "gain", delta: -0.5 });
      expect(dotKey(key("ArrowUp", "ArrowUp", shift), expert)).toEqual({
        type: "gain",
        delta: 0.1,
      });
      expect(dotKey(key("ArrowDown", "ArrowDown", shift), expert)).toEqual({
        type: "gain",
        delta: -0.1,
      });
      expect(dotKey(key("PageUp"), expert)).toEqual({ type: "gain", delta: 3 });
      expect(dotKey(key("PageDown"), expert)).toEqual({ type: "gain", delta: -3 });
    }
  });

  it("goes to 0 with 0 and to ±12 with End and Home", () => {
    expect(dotKey(key("0", "Digit0"), false)).toEqual({ type: "gainTo", value: 0 });
    expect(dotKey(key("0", "Numpad0"), false)).toEqual({ type: "gainTo", value: 0 });
    expect(dotKey(key("Home"), false)).toEqual({ type: "gainTo", value: -12 });
    expect(dotKey(key("End"), false)).toEqual({ type: "gainTo", value: 12 });
    expect(dotKey(key(")", "Digit0", shift), false)).toBeNull();
  });

  it("walks the dots with ← → in the simple view", () => {
    expect(dotKey(key("ArrowLeft"), false)).toEqual({ type: "focus", step: -1 });
    expect(dotKey(key("ArrowRight"), false)).toEqual({ type: "focus", step: 1 });
    expect(dotKey(key("ArrowRight", "ArrowRight", shift), false)).toEqual({
      type: "focus",
      step: 1,
    });
  });

  it("moves the frequency with ← → in the expert view", () => {
    expect(dotKey(key("ArrowLeft"), true)).toEqual({ type: "freq", octaves: -1 / 12 });
    expect(dotKey(key("ArrowRight"), true)).toEqual({ type: "freq", octaves: 1 / 12 });
    expect(dotKey(key("ArrowLeft", "ArrowLeft", shift), true)).toEqual({
      type: "freq",
      octaves: -1 / 48,
    });
    expect(dotKey(key("ArrowRight", "ArrowRight", shift), true)).toEqual({
      type: "freq",
      octaves: 1 / 48,
    });
  });

  it("changes Q with [ ] and deletes with Delete, in the expert view only", () => {
    // By position, so a Russian layout has them too.
    expect(dotKey(key("х", "BracketLeft"), true)).toEqual({ type: "q", factor: 0.9 });
    expect(dotKey(key("]", "BracketRight"), true)).toEqual({ type: "q", factor: 1.1 });
    expect(dotKey(key("Delete"), true)).toEqual({ type: "delete" });
    expect(dotKey(key("[", "BracketLeft"), false)).toBeNull();
    expect(dotKey(key("Delete"), false)).toBeNull();
  });

  it("leaves every other key and every Ctrl, Alt or Meta chord to others", () => {
    for (const k of [
      key(" ", "Space"),
      key("k", "KeyK"),
      key("Tab"),
      key("Escape"),
      key("e", "KeyE"),
    ]) {
      expect(dotKey(k, true)).toBeNull();
    }
    for (const mods of [{ ctrlKey: true }, { altKey: true }, { metaKey: true }]) {
      expect(dotKey(key("ArrowUp", "ArrowUp", mods), true)).toBeNull();
      expect(dotKey(key("ArrowRight", "ArrowRight", mods), false)).toBeNull();
      expect(dotKey(key("0", "Digit0", mods), true)).toBeNull();
    }
  });

  it("knows undo and redo", () => {
    const ctrl = { ctrlKey: true };
    expect(historyKey(key("z", "KeyZ", ctrl))).toBe("undo");
    expect(historyKey(key("я", "KeyZ", { metaKey: true }))).toBe("undo");
    expect(historyKey(key("Z", "KeyZ", { ...ctrl, shiftKey: true }))).toBe("redo");
    expect(historyKey(key("y", "KeyY", ctrl))).toBe("redo");
    expect(historyKey(key("z", "KeyZ"))).toBeNull();
    expect(historyKey(key("z", "KeyZ", { ...ctrl, altKey: true }))).toBeNull();
    expect(historyKey(key("x", "KeyX", ctrl))).toBeNull();
  });

  it("walks by frequency, not by the order of adding, and stops at the ends", () => {
    const curve = [band(1000, 0), band(80, 0), band(4000, 0), band(250, 0)];
    expect(neighbour(curve, 1, 1)).toBe(3);
    expect(neighbour(curve, 3, 1)).toBe(0);
    expect(neighbour(curve, 0, -1)).toBe(3);
    expect(neighbour(curve, 1, -1)).toBe(1);
    expect(neighbour(curve, 2, 1)).toBe(2);
  });
});
