import { afterEach, describe, expect, it, vi } from "vitest";
import { curveHeight, escape, eqUi, isShort, panelKey, signedDb } from "./panel.svelte";
import { presetMenu } from "./presetMenu";
import { t } from "$lib/i18n";
import { prompt, toasts } from "$lib/stores/overlay.svelte";

afterEach(() => (eqUi.page = "main"));

describe("the panel's rules", () => {
  it("closes the page on top with the first Esc, the panel with the next", () => {
    const store = { open: true };
    eqUi.page = "picker";
    escape(store);
    expect([eqUi.page, store.open]).toEqual(["main", true]);
    escape(store);
    expect(store.open).toBe(false);
  });

  it("gives up graph height in a short window", () => {
    expect(curveHeight(undefined)).toBe(232);
    expect(curveHeight(900)).toBe(232);
    expect(curveHeight(600)).toBe(188);
    expect(curveHeight(480)).toBe(152);
    expect(curveHeight(600, true)).toBe(144);
    expect(curveHeight(900, true)).toBe(232);
    expect([isShort(undefined), isShort(600), isShort(640)]).toEqual([false, true, false]);
  });

  it("writes the headroom with a sign and the reader's decimal mark", () => {
    expect(signedDb(-4.5, "ru-RU")).toBe("−4,5");
    expect(signedDb(-4.5, "en-US")).toBe("−4.5");
    expect(signedDb(-0.01, "en-US")).toBe("0");
  });

  const press = (code: string, extra: Record<string, unknown> = {}) => ({
    code,
    key: code.slice(3).toLowerCase(),
    ctrlKey: true,
    metaKey: false,
    shiftKey: false,
    altKey: false,
    target: null,
    preventDefault: vi.fn(),
    stopPropagation: vi.fn(),
    ...extra,
  });

  it("undoes and redoes anywhere in the panel, and keeps those keys", () => {
    const store = { undo: vi.fn(), redo: vi.fn() };
    const z = press("KeyZ");
    panelKey(z, store);
    panelKey(press("KeyY"), store);
    panelKey(press("KeyZ", { shiftKey: true }), store);
    expect([store.undo.mock.calls.length, store.redo.mock.calls.length]).toEqual([1, 2]);
    expect(z.preventDefault).toHaveBeenCalled();
    expect(z.stopPropagation).toHaveBeenCalled();
  });

  it("leaves a text field its own undo and every other key to the player", () => {
    const store = { undo: vi.fn(), redo: vi.fn() };
    const inField = press("KeyZ", { target: { closest: () => ({}) } });
    const space = press("Space", { ctrlKey: false });
    panelKey(inField, store);
    panelKey(space, store);
    expect(store.undo).not.toHaveBeenCalled();
    expect(inField.preventDefault).not.toHaveBeenCalled();
    expect(space.stopPropagation).not.toHaveBeenCalled();
  });
});

describe("the menu of a preset", () => {
  const preset = (id: string) => ({ id, name: "Evening", bands: [] });

  it("exists for own presets only", () => {
    const store = { renamePreset: vi.fn(), deletePreset: vi.fn() };
    expect(presetMenu(store, preset("flat"))).toBeNull();
    expect(presetMenu(store, preset("own:1"))?.map((i) => i !== "separator" && i.label)).toEqual([t.eq.rename, t.eq.delete]);
  });

  it("renames through the prompt, says when the name is refused, and deletes", async () => {
    const store = { renamePreset: vi.fn(() => false), deletePreset: vi.fn() };
    const items = presetMenu(store, preset("own:2"))!.filter((i) => i !== "separator");
    items[0].action();
    expect(prompt.value).toBe("Evening");
    prompt.value = "Night";
    prompt.finish(true);
    await Promise.resolve();
    expect(store.renamePreset).toHaveBeenCalledWith("own:2", "Night");
    expect(toasts.list.map((x) => x.text)).toContain(t.eq.badName);
    items[1].action();
    expect(store.deletePreset).toHaveBeenCalledWith("own:2");
    toasts.list.forEach((x) => toasts.dismiss(x.id));
  });
});
