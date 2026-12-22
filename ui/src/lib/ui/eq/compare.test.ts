import { describe, expect, it } from "vitest";
import { createCompare } from "./compare";

const make = () => {
  const calls: boolean[] = [];
  let on = false;
  const c = createCompare({
    set: (v) => {
      calls.push(v);
      on = v;
    },
    get: () => on,
  });
  return { c, calls, on: () => on };
};
const pointer = (button = 0) => ({ button, pointerId: 1, currentTarget: null });
const key = (k: string, repeat = false) => {
  const e = { key: k, repeat, prevented: false, stopped: false, preventDefault: () => (e.prevented = true), stopPropagation: () => (e.stopped = true) };
  return e;
};

describe("holding «Compare»", () => {
  it.each(["pointerUp", "pointerCancel", "lostCapture", "blur"] as const)("is let go by %s", (end) => {
    const { c, on } = make();
    c.pointerDown(pointer());
    expect(on()).toBe(true);
    c[end]();
    expect(on()).toBe(false);
  });

  it("captures the pointer, so a release outside the button is heard", () => {
    const { c } = make();
    const captured: number[] = [];
    c.pointerDown({ button: 0, pointerId: 7, currentTarget: { setPointerCapture: (id: number) => captured.push(id) } });
    expect(captured).toEqual([7]);
  });

  it("ignores the right button", () => {
    const { c, calls } = make();
    c.pointerDown(pointer(2));
    expect(calls).toEqual([]);
  });

  it.each([" ", "Enter"])("is held by %j until keyup, and keeps the key to itself", (k) => {
    const { c, on, calls } = make();
    const down = key(k);
    c.keyDown(down);
    expect([on(), down.prevented, down.stopped]).toEqual([true, true, true]);
    c.keyDown(key(k, true));
    expect(calls).toEqual([true]);
    const up = key(k);
    c.keyUp(up);
    expect([on(), up.prevented]).toEqual([false, true]);
  });

  it("leaves other keys alone", () => {
    const { c, calls } = make();
    const e = key("a");
    c.keyDown(e);
    c.keyUp(e);
    expect([calls, e.prevented, e.stopped]).toEqual([[], false, false]);
  });

  it("switches on a click without a hold and ignores the click after one", () => {
    const { c, on } = make();
    c.click({ detail: 0 });
    expect(on()).toBe(true);
    c.click({ detail: 0 });
    expect(on()).toBe(false);
    c.pointerDown(pointer());
    c.pointerUp();
    c.click({ detail: 1 });
    expect(on()).toBe(false);
  });
});
