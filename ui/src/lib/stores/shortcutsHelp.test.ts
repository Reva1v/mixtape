import { describe, expect, it } from "vitest";
import { t } from "$lib/i18n";
import { shortcuts } from "./hotkeys";

describe("the shortcuts help", () => {
  const group = () => shortcuts().find((g) => g.group === t.selection.keys.group);

  it("lists how to select tracks, including Ctrl+A and Esc", () => {
    const rows = group()?.items ?? [];
    expect(rows).toContainEqual(["Ctrl + A", t.selection.keys.all]);
    expect(rows).toContainEqual(["Esc", t.selection.keys.clear]);
    expect(rows.map((r) => r[0])).toContain(t.selection.keys.click("Ctrl"));
    expect(rows.map((r) => r[0])).toContain(t.selection.keys.click("Shift"));
  });

  it("has a label for every row", () => {
    for (const [keys, action] of group()?.items ?? []) {
      expect(keys).not.toBe("");
      expect(action).not.toBe("");
    }
  });
});
