import { beforeEach, describe, expect, it, vi } from "vitest";
import { layout } from "$lib/stores/layout.svelte";
import { eq } from "$lib/stores/eq.svelte";
import { playerSide } from "./playerSide";

beforeEach(() => {
  vi.spyOn(eq, "load").mockResolvedValue(undefined as never);
  eq.open = false;
  layout.fullscreen = false;
  layout.side = null;
});

describe("what stands beside the full-screen player", () => {
  it("is the equalizer while it is open, then what was there before", () => {
    layout.fullscreen = true;
    playerSide.toggle("about");
    playerSide.pick("eq");
    expect(playerSide.current).toBe("eq");
    eq.open = false;
    expect(playerSide.current).toBe("about");
  });

  it("closes with the equalizer when nothing was there", () => {
    layout.fullscreen = true;
    eq.open = true;
    eq.open = false;
    expect(playerSide.current).toBeNull();
  });

  it("goes from the equalizer to the asked panel, also to the one under it", () => {
    layout.fullscreen = true;
    for (const under of [null, "about", "lyrics"] as const) {
      layout.side = under;
      eq.open = true;
      playerSide.toggle("about");
      expect(eq.open).toBe(false);
      expect(playerSide.current).toBe("about");
    }
  });

  it("closes the panel by the same button", () => {
    layout.fullscreen = true;
    playerSide.toggle("lyrics");
    playerSide.toggle("lyrics");
    expect(playerSide.current).toBeNull();
  });

  it("opens the player with the lyrics, not with the equalizer that was open outside", () => {
    eq.open = true;
    playerSide.toggle("lyrics");
    expect(layout.fullscreen).toBe(true);
    expect(playerSide.current).toBe("lyrics");
  });
});
