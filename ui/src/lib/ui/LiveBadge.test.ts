import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { render } from "svelte/server";
import LiveBadge from "./LiveBadge.svelte";
import Card from "./Card.svelte";
import MiniWindow from "./MiniWindow.svelte";
import ContextMenu from "./ContextMenu.svelte";
import queue from "./QueuePanel.svelte?raw";
import home from "../../screens/Home.svelte?raw";
import { player } from "$lib/stores/player.svelte";
import { menu } from "$lib/stores/overlay.svelte";
import { t } from "$lib/i18n";
import type { Track } from "$lib/ipc/bindings/Track";

const badge = (props: { pill?: boolean } = {}) => render(LiveBadge, { props }).body;
const track = { id: "live0000001", title: "SYNE Radio – 24/7", artists: [], durationMs: 0, state: "remote", liked: false, myPlays: 0 } as unknown as Track;

// The position is extrapolated from the last update; a still clock keeps it exact.
beforeEach(() => {
  vi.spyOn(performance, "now").mockReturnValue(0);
});

afterEach(() => {
  vi.restoreAllMocks();
  Object.assign(player.state, { status: "idle", positionMs: 0, trackId: undefined, live: false });
  player.track = null;
  menu.close();
});

describe("the LIVE badge", () => {
  it("says LIVE, announces only the word and counts the listened time while playing", () => {
    Object.assign(player.state, { status: "playing", positionMs: 74_000, live: true });
    const out = badge();
    expect(out).toContain(t.player.live);
    expect(out).toContain('role="status"');
    expect(out).toContain("1:14");
    const status = out.slice(out.indexOf('role="status"'), out.indexOf("data-live-time"));
    expect(status).not.toContain("1:14");
  });

  it("starts from 0:00 on a join that is playing", () => {
    Object.assign(player.state, { status: "playing", positionMs: 0, live: true });
    expect(badge()).toContain("0:00");
  });

  it("shows no 0:00 while paused, loading or buffering at the join", () => {
    for (const status of ["paused", "loading", "buffering"] as const) {
      Object.assign(player.state, { status, positionMs: 0, live: true });
      const out = badge();
      expect(out, status).toContain(t.player.live);
      expect(out, status).not.toContain("data-live-time");
    }
  });

  it("keeps the listened time through a rebuffer", () => {
    Object.assign(player.state, { status: "buffering", positionMs: 61_000, live: true });
    expect(badge()).toContain("1:01");
  });

  it("is only the word as a pill", () => {
    Object.assign(player.state, { status: "playing", positionMs: 74_000 });
    const out = badge({ pill: true });
    expect(out).toContain("data-live-pill");
    expect(out).toContain(t.player.live);
    expect(out).not.toContain("1:14");
    expect(out).not.toContain('role="status"');
  });
});

describe("the pill on cards and queue rows", () => {
  it("is on a live card only", () => {
    const card = (live?: boolean) => render(Card, { props: { title: "x", live } }).body;
    expect(card(true)).toContain("data-live-pill");
    expect(card(false)).not.toContain("data-live-pill");
    expect(card()).not.toContain("data-live-pill");
  });

  // Home and the queue load their rows from the core, so their markup is checked in the source.
  it("is drawn by Home cards and rows from the shared rule", () => {
    expect(home).toContain('i.kind === "track" && player.isLive(i.track.id, i.live)');
    expect(home).toContain("live={liveOf(i)}");
    expect(home).toMatch(/\{#if liveOf\(i\)\}<LiveBadge pill/);
    expect(home).toContain("trackMenu(i.track, { live: liveOf(i) })");
  });

  it("replaces the duration of a queue row, current or not", () => {
    expect(queue).toContain("player.isLive(e.track.id, e.live)");
    expect(queue.match(/\{#if live\}<LiveBadge pill[^}]*\{:else\}<span[^>]*>\{formatTime\(e\.track\.durationMs\)\}/g)).toHaveLength(2);
    expect(queue).toContain("trackMenu(e.track, { live })");
  });
});

describe("the mini window", () => {
  it("has the badge instead of the progress line while live", () => {
    player.track = track;
    player.state.live = true;
    const live = render(MiniWindow).body;
    expect(live).toContain("data-live");
    expect(live).not.toContain("data-progress");
    player.state.live = false;
    const file = render(MiniWindow).body;
    expect(file).not.toContain("data-live");
    expect(file).toContain("data-progress");
  });
});

describe("a disabled menu item's hint", () => {
  it("is written under its label", () => {
    menu.show([{ label: "A", hint: "because", disabled: true, action: () => {} }], 0, 0);
    expect(render(ContextMenu).body).toContain("because");
  });
});
