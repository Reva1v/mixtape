import { afterEach, describe, expect, it, vi } from "vitest";
import { handleHotkey, shortcuts } from "./hotkeys";
import { eq } from "./eq.svelte";
import { layout } from "./layout.svelte";
import { t } from "$lib/i18n";

const press = (extra: Partial<KeyboardEvent> = {}) =>
  handleHotkey({ code: "KeyE", key: "e", target: null, ctrlKey: false, metaKey: false, shiftKey: false, altKey: false, ...extra } as KeyboardEvent);

vi.spyOn(eq, "load").mockResolvedValue();

afterEach(() => {
  eq.open = false;
  layout.mini = false;
});

describe("E", () => {
  it("opens the equalizer and closes it", () => {
    expect(press()).toBe(true);
    expect(eq.open).toBe(true);
    expect(press()).toBe(true);
    expect(eq.open).toBe(false);
  });

  it.each(["INPUT", "TEXTAREA", "SELECT"])("is a letter while typing in %s", (tagName) => {
    expect(press({ target: { tagName } as unknown as EventTarget })).toBe(false);
    expect(eq.open).toBe(false);
  });

  it.each([{ ctrlKey: true }, { altKey: true }, { metaKey: true }])("does nothing with %o", (mod) => {
    expect(press(mod)).toBe(false);
    expect(eq.open).toBe(false);
  });

  it("does nothing in the mini window", () => {
    layout.mini = true;
    expect(press()).toBe(false);
    expect(eq.open).toBe(false);
  });

  it("is listed in the shortcuts", () => {
    expect(shortcuts().flatMap((g) => g.items)).toContainEqual(["E", t.eq.title]);
  });
});
