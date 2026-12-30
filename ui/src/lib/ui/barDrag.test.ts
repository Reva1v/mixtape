import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { prefs } from "$lib/stores/prefs.svelte";
import { barOrder } from "./barActions";
import { barDrag, dropAt, keepIn, SETTLE_MS, shiftOf, type Span } from "./barDrag.svelte";

const layers = vi.hoisted((): (() => void)[] => []);
vi.mock("$lib/stores/escape", () => ({
  escapeLayer: (close: () => void) => {
    layers.push(close);
    return () => void layers.splice(layers.indexOf(close), 1);
  },
}));

/** Four buttons of 36 px, the second one the opened volume. */
const WIDTHS = [36, 132, 36, 36];
const spans: Span[] = WIDTHS.map((width, i) => ({
  left: 6 + WIDTHS.slice(0, i).reduce((a, b) => a + b, 0),
  width,
}));

describe("where a button dragged in the bar lands", () => {
  it("takes a neighbour's place once it covers half of it, whatever the widths", () => {
    expect([0, 65, 67, 149, 151, 999].map((dx) => dropAt(spans, 0, dx))).toEqual([
      0, 0, 1, 1, 2, 3,
    ]);
    expect([0, -17, -19, -102, -104, -999].map((dx) => dropAt(spans, 3, dx))).toEqual([
      3, 3, 2, 2, 1, 0,
    ]);
  });

  it("stays inside the row of buttons", () => {
    expect([keepIn(spans, 0, -50), keepIn(spans, 0, 50), keepIn(spans, 0, 999)]).toEqual([
      0, 50, 204,
    ]);
    expect(keepIn(spans, 3, 10)).toBe(0);
  });

  it("shows during the drag exactly the row that will be there after it", () => {
    for (const from of spans.keys())
      for (const to of spans.keys()) {
        const order = [...spans.keys()];
        order.splice(to, 0, ...order.splice(from, 1));
        let left = 6;
        for (const i of order) {
          expect(spans[i].left + shiftOf(spans, i, from, to), `${from} to ${to}, item ${i}`).toBe(
            left,
          );
          left += spans[i].width;
        }
      }
  });
});

describe("a drag in the bar", () => {
  const IDS = ["shuffle", "repeat", "volume", "lyrics", "queue"];
  type Fake = {
    dataset: { barPlace: string };
    offsetLeft: number;
    offsetWidth: number;
    offsetParent: unknown;
    closest: () => Fake;
    setPointerCapture: () => void;
  };
  let places: Fake[];
  const at = (x: number, more = {}) =>
    ({
      button: 0,
      buttons: 1,
      pointerId: 1,
      clientX: x,
      clientY: 5,
      ...more,
    }) as unknown as PointerEvent;
  const click = () => ({ preventDefault: vi.fn(), stopPropagation: vi.fn() });

  beforeEach(() => {
    vi.useFakeTimers();
    vi.stubGlobal("window", globalThis);
    const capsule = {
      querySelectorAll: () => places,
      getBoundingClientRect: () => ({ left: 100 }),
    };
    // A hidden button keeps an empty place in the row.
    places = [...IDS.slice(0, 3), "eq", ...IDS.slice(3)].map((id) => {
      const el: Fake = {
        dataset: { barPlace: id },
        offsetLeft: IDS.indexOf(id) * 36,
        offsetWidth: id === "eq" ? 0 : 36,
        offsetParent: capsule,
        closest: () => el,
        setPointerCapture: () => {},
      };
      return el;
    });
    vi.stubGlobal("document", {
      elementsFromPoint: (x: number) =>
        places.filter((p) => x >= 100 + p.offsetLeft && x < 100 + p.offsetLeft + p.offsetWidth),
    });
    prefs.value.barOrder = [];
    prefs.value.bar = {};
    vi.spyOn(prefs, "update").mockImplementation(
      async (patch) => void (prefs.value = { ...prefs.value, ...patch }),
    );
  });
  afterEach(() => {
    vi.runAllTimers();
    vi.unstubAllGlobals();
    vi.restoreAllMocks();
    vi.useRealTimers();
    prefs.value.barOrder = [];
  });
  const shown = () => barOrder().filter((id) => IDS.includes(id));

  it("moves the button, and the release presses nothing", () => {
    expect(barDrag.press(at(110))).toBe(true);
    barDrag.move(at(190));
    expect([
      barDrag.shift("shuffle"),
      barDrag.shift("repeat"),
      barDrag.shift("volume"),
      barDrag.shift("lyrics"),
      barDrag.shift("eq"),
    ]).toEqual([80, -36, -36, 0, undefined]);
    barDrag.up(at(190));
    const c = click();
    barDrag.click(c as unknown as MouseEvent);
    expect(c.stopPropagation).toHaveBeenCalled();
    expect(barDrag.shift("shuffle"), "glides to its place first").toBe(72);
    vi.advanceTimersByTime(SETTLE_MS);
    expect(shown()).toEqual(["repeat", "volume", "shuffle", "lyrics", "queue"]);
    expect(barDrag.now).toBeNull();
  });

  it("is not a drag while the hand only trembles: the click goes through", () => {
    barDrag.press(at(110));
    barDrag.move(at(113));
    expect(barDrag.now).toBeNull();
    barDrag.up(at(113));
    const c = click();
    barDrag.click(c as unknown as MouseEvent);
    expect(c.stopPropagation).not.toHaveBeenCalled();
    expect(prefs.update).not.toHaveBeenCalled();
  });

  it("does not eat a later click when the release brought none", () => {
    barDrag.press(at(110));
    barDrag.move(at(190));
    barDrag.up(at(190));
    vi.runAllTimers();
    const c = click();
    barDrag.click(c as unknown as MouseEvent);
    expect(c.stopPropagation).not.toHaveBeenCalled();
  });

  it("goes back on Escape, a lost pointer or a release nobody heard", () => {
    const listClosed = vi.fn();
    layers.push(listClosed);
    for (const stop of [
      () => (layers.at(-1)!(), expect(listClosed).not.toHaveBeenCalled()),
      () => barDrag.cancel(),
      () => barDrag.move(at(190, { buttons: 0 })),
    ]) {
      barDrag.press(at(110));
      barDrag.move(at(190));
      stop();
      expect(barDrag.shift("shuffle")).toBe(0);
      vi.runAllTimers();
      expect([barDrag.now, barDrag.pressed]).toEqual([null, false]);
      expect(shown()).toEqual(IDS);
      expect(layers, "Escape is the list's again").toEqual([listClosed]);
    }
    layers.length = 0;
  });

  it("lands the previous button at once when the next is taken", () => {
    barDrag.press(at(110));
    barDrag.move(at(150));
    barDrag.up(at(150));
    barDrag.press(at(250));
    expect(shown()).toEqual(["repeat", "shuffle", "volume", "lyrics", "queue"]);
    barDrag.cancel();
  });

  it("leaves other buttons of the mouse and the space around alone", () => {
    expect(barDrag.press(at(110, { button: 2 }))).toBe(false);
    expect(barDrag.press(at(20))).toBe(false);
    expect(barDrag.pressed).toBe(false);
  });
});
