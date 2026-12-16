import { describe, expect, it } from "vitest";
import { createPlayCounts } from "./playCounts.svelte";

const track = (id: string, myPlays: number) => ({ id, myPlays });

describe("playCounts", () => {
  it("shows the list's own number until an event comes", () => {
    const p = createPlayCounts();
    expect(p.myPlays(track("a", 4))).toBe(4);
    expect(p.myPlays(track("a", 0))).toBe(0);
  });

  it("raises the shown number on an event for that track", () => {
    const p = createPlayCounts();
    p.apply({ trackId: "a", myPlays: 5 });
    expect(p.myPlays(track("a", 4))).toBe(5);
    expect(p.myPlays(track("a", 0))).toBe(5);
  });

  it("changes nothing for another track", () => {
    const p = createPlayCounts();
    p.apply({ trackId: "b", myPlays: 9 });
    expect(p.myPlays(track("a", 4))).toBe(4);
  });

  it("never lowers the number with a smaller, stale event", () => {
    const p = createPlayCounts();
    p.apply({ trackId: "a", myPlays: 7 });
    p.apply({ trackId: "a", myPlays: 6 });
    expect(p.myPlays(track("a", 3))).toBe(7);
  });

  it("lets a reloaded list with a higher number win", () => {
    const p = createPlayCounts();
    p.apply({ trackId: "a", myPlays: 5 });
    expect(p.myPlays(track("a", 8))).toBe(8);
  });

  it("shows a first play counted after a list loaded with none", () => {
    const p = createPlayCounts();
    p.apply({ trackId: "a", myPlays: 1 });
    expect(p.myPlays(track("a", 0))).toBe(1);
  });
});
