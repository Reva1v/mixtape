import { describe, expect, it } from "vitest";
import { compactCount, fullCount } from "./playCounts";

/** Intl groups with NBSP / narrow NBSP; compare with plain spaces. */
const flat = (s: string) => s.replace(/[\u00a0\u202f]/g, " ");

describe("compactCount", () => {
  const cases: [number, string, string, string][] = [
    // n, en-US, ru-RU, uk-UA
    [0, "0", "0", "0"],
    [999, "999", "999", "999"],
    [1000, "1K", "1 тыс.", "1 тис."],
    [1234, "1.2K", "1,2 тыс.", "1,2 тис."],
    [45_000, "45K", "45 тыс.", "45 тис."],
    [1_200_000, "1.2M", "1,2 млн", "1,2 млн"],
    [1_234_567, "1.2M", "1,2 млн", "1,2 млн"],
    [1_900_000_000, "1.9B", "1,9 млрд", "1,9 млрд"],
  ];
  for (const [n, en, ru, uk] of cases) {
    it(`writes ${n} in en, ru and uk`, () => {
      expect(flat(compactCount(n, "en-US"))).toBe(en);
      expect(flat(compactCount(n, "ru-RU"))).toBe(ru);
      expect(flat(compactCount(n, "uk-UA"))).toBe(uk);
    });
  }

  it("gives the same answer from the cached formatter the second time", () => {
    expect(compactCount(45_000, "en-US")).toBe(compactCount(45_000, "en-US"));
    expect(compactCount(5, "ru-RU")).toBe("5");
  });
});

describe("fullCount", () => {
  it("groups the whole number per language", () => {
    expect(flat(fullCount(1_234_567, "en-US"))).toBe("1,234,567");
    expect(flat(fullCount(1_234_567, "ru-RU"))).toBe("1 234 567");
    expect(flat(fullCount(1_234_567, "uk-UA"))).toBe("1 234 567");
  });

  it("leaves small numbers alone", () => {
    expect(fullCount(0, "en-US")).toBe("0");
    expect(fullCount(15, "ru-RU")).toBe("15");
  });
});
