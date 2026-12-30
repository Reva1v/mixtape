import { describe, expect, it } from "vitest";
import { en } from "$lib/i18n/en";
import { ru } from "$lib/i18n/ru";
import { uk } from "$lib/i18n/uk";
import { updateWords } from "./updateWords";

describe("updateWords", () => {
  it("speaks of Mixtape standalone", () => {
    const w = updateWords(false, ru.updates);
    expect(w.available("0.4.6")).toBe("Доступна версия Mixtape 0.4.6");
    expect(w.install).toBe("Обновить");
  });

  it("speaks of Mixtape inside Droplet Island too, whose extension it is", () => {
    const w = updateWords(true, ru.updates);
    expect(w.available("0.17.2")).toBe("Доступна версия Mixtape 0.17.2");
    expect(w.install).toBe("Обновить");
  });

  it("says in every language that the island keeps running", () => {
    for (const lang of [en, uk, ru]) {
      const own = updateWords(false, lang.updates);
      const island = updateWords(true, lang.updates);
      expect(island.available("1.2.3")).toContain("Mixtape 1.2.3");
      expect(island.restartHint).not.toBe(own.restartHint);
    }
  });
});
