import { describe, expect, it } from "vitest";
import { rowClick } from "./selection";

const mods = (over: Partial<Record<"ctrlKey" | "metaKey" | "shiftKey", boolean>> = {}) => ({
  ctrlKey: false,
  metaKey: false,
  shiftKey: false,
  ...over,
});

describe("what a click on a track row does", () => {
  it("plays on a plain click", () => {
    expect(rowClick(mods(), true, false)).toBe("play");
  });

  it("pauses or resumes when the plain click lands on the playing row", () => {
    expect(rowClick(mods(), true, true)).toBe("pause");
  });

  it("Ctrl (or Cmd) toggles the row instead of playing it", () => {
    expect(rowClick(mods({ ctrlKey: true }), true, false)).toBe("toggle");
    expect(rowClick(mods({ metaKey: true }), true, false)).toBe("toggle");
  });

  it("Shift extends the selection instead of playing", () => {
    expect(rowClick(mods({ shiftKey: true }), true, false)).toBe("extend");
  });

  it("a modified click on the playing row selects it and does not pause", () => {
    expect(rowClick(mods({ ctrlKey: true }), true, true)).toBe("toggle");
    expect(rowClick(mods({ shiftKey: true }), true, true)).toBe("extend");
  });

  it("Ctrl+Shift toggles one row", () => {
    expect(rowClick(mods({ ctrlKey: true, shiftKey: true }), true, false)).toBe("toggle");
  });

  it("a list without selection only plays, modifiers or not", () => {
    expect(rowClick(mods({ ctrlKey: true }), false, false)).toBe("play");
    expect(rowClick(mods({ shiftKey: true }), false, true)).toBe("pause");
  });
});
