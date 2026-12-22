import { describe, expect, it } from "vitest";
import { render } from "svelte/server";
import MiniPlayer from "./MiniPlayer.svelte";
import { t } from "$lib/i18n";
import { carry } from "$lib/stores/carry.svelte";
import { player } from "$lib/stores/player.svelte";
import type { Track } from "$lib/ipc/bindings/Track";

const html = (compact: boolean) => render(MiniPlayer, { props: { compact } }).body;
const label = (s: string) => `aria-label="${s}"`;

describe("the bottom player bar", () => {
  it("renders inside Droplet Island (compact), without the window-sized extras", () => {
    const out = html(true);
    expect(out).toContain("data-bar");
    expect(out).toContain("data-compact");
    expect(out).toContain(label(t.player.queue));
    expect(out).not.toContain("data-player-more");
    expect(out).toContain(label(t.sleep.title));
    expect(out).not.toContain(label(t.player.fullscreen));
    // Shuffle and repeat go on the narrowest frames, by container width.
    expect(out).toContain("@max-[460px]:hidden");
  });

  it("lays the compact bar out in three columns: title left, transport centred, capsule right", () => {
    const out = html(true);
    expect(out).toContain("compact-grid");
    expect(out).toContain("data-transport");
    expect(out).toContain("justify-self-end");
    // Without a track the left column is still there, so the transport stays in the middle one.
    const grid = out.slice(out.indexOf("compact-grid"));
    expect(grid.indexOf("<div></div>")).toBeGreaterThan(-1);
    expect(grid.indexOf("<div></div>")).toBeLessThan(grid.indexOf("data-transport"));
  });

  it("renders outside the island too, with every control", () => {
    const out = html(false);
    expect(out).toContain("data-bar");
    expect(out).not.toContain("data-compact");
    expect(out).toContain("data-player-more");
    // «⋯» is the last button, where people look for it.
    expect(out.lastIndexOf("<button")).toBe(out.lastIndexOf("<button", out.indexOf("data-player-more")));
    // What the «⋯» menu holds has no button of its own.
    for (const name of [t.sleep.title, t.player.fullscreen, t.tray.miniPlayer])
      expect(out).not.toContain(label(name));
    expect(out).not.toContain("@max-[460px]:hidden");
    expect(out).not.toContain("compact-grid");
  });

  it("shows «Continue on phone» only while a phone is paired", () => {
    carry.status = null;
    expect(html(false)).not.toContain("data-continue");
    carry.status = { paired: false, peerName: null, reachable: false, peerOutdated: false, sending: false };
    expect(html(false)).not.toContain("data-continue");
    carry.status = { paired: true, peerName: "Pixel 8", reachable: true, peerOutdated: false, sending: false };
    const out = html(false);
    expect(out).toContain("data-continue");
    expect(out).toContain(label(t.carry.continueOn("Pixel 8")));
    // No queue yet: it is there but says why it can't be used.
    expect(out).toContain('aria-disabled="true"');
    expect(out).toContain(t.carry.emptyQueue);
    carry.status = null;
  });
});

describe("the bar's label for a track YouTube will not play (spec 017)", () => {
  const cur = { id: "aaaaaaaaaaa", title: "Song", artists: [], durationMs: 1000, state: "remote", liked: false, myPlays: 0 } as Track;

  it("shows the reason label under the title only while the current track is marked", () => {
    player.track = { ...cur, unplayable: { kind: "removed", reason: "gone" } } as Track;
    const out = html(false);
    expect(out).toContain('data-unplayable="removed"');
    expect(out).toContain(t.unplayable.removed);
    player.track = cur;
    expect(html(false)).not.toContain("data-unplayable");
    player.track = { ...cur, state: "downloaded", unplayable: { kind: "removed", reason: "gone" } } as Track;
    expect(html(false)).not.toContain("data-unplayable");
    player.track = null;
  });
});

describe("the bar while a live broadcast plays", () => {
  const cur = { id: "live0000001", title: "Radio", artists: [], durationMs: 0, state: "remote", liked: false, myPlays: 0 } as unknown as Track;

  it("shows the badge instead of the progress, and is not a seek slider", () => {
    player.track = cur;
    for (const compact of [false, true]) {
      player.state.live = true;
      const live = html(compact);
      expect(live).toContain("data-live");
      expect(live).not.toContain("glow-fill");
      expect(live).not.toContain(label(t.miniPlayer.position));
      // The bar's own tag (the volume slider inside keeps its values).
      const tag = live.slice(live.indexOf("<div data-bar"), live.indexOf(">", live.indexOf("<div data-bar")));
      expect(tag).not.toContain("aria-value");
      expect(tag).not.toContain('role="slider"');
      expect(tag).not.toContain("cursor-pointer");
      player.state.live = false;
      const file = html(compact);
      expect(file).not.toContain("data-live");
      expect(file).toContain("glow-fill");
      expect(file).toContain(label(t.miniPlayer.position));
      expect(file).toContain("shrink-0 cursor-pointer items-center");
    }
    player.track = null;
  });
});
