import { describe, expect, it } from "vitest";
import { NARROW_MAX, isNarrow } from "./narrow";

describe("isNarrow", () => {
  it("is narrow below the threshold", () => {
    expect(isNarrow(460)).toBe(true);
    expect(isNarrow(NARROW_MAX - 1)).toBe(true);
    expect(isNarrow(1)).toBe(true);
  });
  it("is wide at and above the threshold", () => {
    expect(isNarrow(NARROW_MAX)).toBe(false);
    expect(isNarrow(820)).toBe(false);
  });
  it("keeps the wide layout before the first measure", () => {
    expect(isNarrow(0)).toBe(false);
  });
});
