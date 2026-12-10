import { describe, expect, it } from "vitest";
import { startFailure } from "./discover";

describe("startFailure", () => {
  it("reads the core's DiscoverError kinds", () => {
    const base = { message: "m", report: [], emptyHistory: false };
    expect(startFailure({ ...base, kind: "offline" })).toEqual({ kind: "offline", message: "m" });
    expect(startFailure({ ...base, kind: "empty" }).kind).toBe("empty");
    expect(startFailure({ ...base, kind: "failed" }).kind).toBe("failed");
  });

  it("counts anything else as a failure and keeps its text", () => {
    expect(startFailure(new Error("boom"))).toEqual({ kind: "failed", message: "boom" });
    expect(startFailure("plain")).toEqual({ kind: "failed", message: "plain" });
    // An AppError of another kind (say `network`) is not the game's offline state.
    expect(startFailure({ kind: "network", message: "x" }).kind).toBe("failed");
  });
});
