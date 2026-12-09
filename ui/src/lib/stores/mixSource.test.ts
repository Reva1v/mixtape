import { describe, expect, it } from "vitest";
import type { ShelfItem } from "$lib/ipc/bindings/ShelfItem";
import { isCurrentMix } from "./mixSource";

const mix = (playlistId: string): ShelfItem => ({ kind: "mix", playlistId, title: playlistId });
const track = { kind: "track", track: { id: "t" } } as unknown as ShelfItem;

describe("isCurrentMix", () => {
  it("marks only the card of the running mix", () => {
    expect(isCurrentMix(mix("RDA"), "RDA")).toBe(true);
    expect(isCurrentMix(mix("RDB"), "RDA")).toBe(false);
  });
  it("marks nothing without a mix source", () => {
    expect(isCurrentMix(mix("RDA"), null)).toBe(false);
    expect(isCurrentMix(mix("RDA"), undefined)).toBe(false);
    expect(isCurrentMix(mix(""), "")).toBe(false);
  });
  it("leaves other cards alone", () => {
    expect(isCurrentMix(track, "RDA")).toBe(false);
  });
});
