import { describe, expect, it } from "vitest";
import { columnStops, nextStop, releaseStop } from "$lib/columnStep";

const stops = [0, 300, 600, 840];

describe("columnStops", () => {
  it("has each column once, in order, and ends where the shelf does", () => {
    // Four rows share a column; the last columns cannot reach the left edge.
    expect(columnStops([0, 0, 300, 300, 600, 900, 1200], 840)).toEqual(stops);
    expect(columnStops([-8, 292.4], 840)).toEqual([0, 292]);
    expect(columnStops([0, 300], 0)).toEqual([0]);
    expect(columnStops([], 100)).toEqual([]);
  });
});

describe("nextStop", () => {
  it("goes one column on and stays at the ends", () => {
    expect(nextStop(stops, 0, 1)).toBe(300);
    expect(nextStop(stops, 300.5, 1)).toBe(600);
    expect(nextStop(stops, 299, 1)).toBe(600);
    expect(nextStop(stops, 600, -1)).toBe(300);
    expect(nextStop(stops, 840, 1)).toBe(840);
    expect(nextStop(stops, 0, -1)).toBe(0);
    expect(nextStop([], 5, 1)).toBe(0);
  });
});

describe("releaseStop", () => {
  it("moves one column for a flick, however fast", () => {
    for (const v of [0.2, 1, 9]) expect(releaseStop(stops, 0, 20, v)).toBe(300);
    expect(releaseStop(stops, 600, 580, -5)).toBe(300);
  });
  it("moves on after a quarter of the way and goes back before it", () => {
    expect(releaseStop(stops, 0, 75, 0)).toBe(300);
    expect(releaseStop(stops, 0, 74, 0)).toBe(0);
    expect(releaseStop(stops, 300, 225, 0)).toBe(0);
    expect(releaseStop(stops, 300, 226, 0)).toBe(300);
  });
  it("stays by the nearest column when pulled past several by hand", () => {
    expect(releaseStop(stops, 0, 580, 0)).toBe(600);
    expect(releaseStop(stops, 0, 580, 2)).toBe(600);
    expect(releaseStop(stops, 840, 40, -0.1)).toBe(0);
  });
  it("takes the pull back when flicked the other way", () => {
    expect(releaseStop(stops, 0, 200, -1)).toBe(0);
    expect(releaseStop(stops, 600, 500, 1)).toBe(600);
  });
  it("stays at the ends", () => {
    expect(releaseStop(stops, 840, 840, 3)).toBe(840);
    expect(releaseStop(stops, 0, 0, -3)).toBe(0);
    expect(releaseStop(stops, 0, 0, 0)).toBe(0);
  });
});
