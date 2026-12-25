import { beforeEach, describe, expect, it } from "vitest";
import { layout } from "./layout.svelte";
import { player } from "./player.svelte";
import { handleHotkey } from "./hotkeys";

beforeEach(() => {
  layout.fullscreen = false;
  layout.side = null;
});

describe("the panel beside the full-screen player", () => {
  it("opens the player with that side when it was closed", () => {
    for (const side of ["about", "lyrics"] as const) {
      layout.fullscreen = false;
      layout.toggleSide(side);
      expect(layout.fullscreen).toBe(true);
      expect(layout.side).toBe(side);
    }
  });

  it("switches to the other kind and closes on the same one", () => {
    layout.fullscreen = true;
    layout.toggleSide("about");
    expect(layout.side).toBe("about");
    layout.toggleSide("lyrics");
    expect(layout.side).toBe("lyrics");
    layout.toggleSide("lyrics");
    expect(layout.side).toBeNull();
    expect(layout.fullscreen).toBe(true);
  });

  it("is closed whenever the player opens", () => {
    layout.toggleSide("about");
    layout.fullscreen = false;
    layout.fullscreen = true;
    expect(layout.side).toBeNull();
  });

  it("turns to the lyrics on «T» from «About», and closes on «T» from the lyrics", () => {
    player.track = { id: "aaaaaaaaaaa", title: "Song", artists: [], durationMs: 1000 } as never;
    const press = () =>
      handleHotkey({ code: "KeyT", key: "t", ctrlKey: false, metaKey: false, altKey: false, shiftKey: false, target: null } as KeyboardEvent);
    layout.fullscreen = true;
    layout.side = "about";
    expect(press()).toBe(true);
    expect(layout.side).toBe("lyrics");
    press();
    expect(layout.side).toBeNull();
    player.track = null;
  });

  it("toggleLyrics is the lyrics side", () => {
    layout.toggleLyrics();
    expect([layout.fullscreen, layout.side]).toEqual([true, "lyrics"]);
  });
});
