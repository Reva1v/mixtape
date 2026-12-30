import { describe, expect, it } from "vitest";
import { render } from "svelte/server";
import SleepTimer from "./SleepTimer.svelte";
import MiniPlayer from "./MiniPlayer.svelte";
import { player } from "$lib/stores/player.svelte";
import { t } from "$lib/i18n";
import { menu } from "$lib/stores/overlay.svelte";
import { shortcuts } from "$lib/stores/hotkeys";
import { layout } from "$lib/stores/layout.svelte";
import { playerMoreMenu } from "./playerMore";
import { openSleepMenu } from "./sleepActions";

const html = () => render(SleepTimer, { props: {} }).body;

describe("the sleep timer button", () => {
  it("is a moon without a countdown while no timer runs", () => {
    player.state.sleep = undefined;
    const out = html();
    expect(out).toContain(`aria-label="${t.sleep.title}"`);
    expect(out).not.toContain("data-sleep-left");
  });

  it("shows the time left of an «after» timer", () => {
    player.state.sleep = {
      kind: "after",
      minutes: 15,
      deadlineMs: Date.now() + 15 * 60_000,
      fadeStartMs: 0,
      fading: false,
    };
    const out = html();
    expect(out).toContain("data-sleep-left");
    expect(out).toContain("15:00");
    expect(out).not.toContain("animate-pulse");
  });

  it("pulses while the sound fades out", () => {
    player.state.sleep = {
      kind: "after",
      minutes: 15,
      deadlineMs: Date.now() + 20_000,
      fadeStartMs: 0,
      fading: true,
    };
    expect(html()).toContain("animate-pulse");
  });

  it("counts an end-of-track timer to the end of the track", () => {
    player.state.durationMs = 200_000;
    player.state.positionMs = 50_000;
    player.state.sleep = { kind: "endOfTrack", fading: false };
    expect(html()).toContain("2:30");
  });

  it("is in the player bar only while a timer runs; otherwise it is in «⋯»", () => {
    const bar = () => render(MiniPlayer, { props: { compact: false } }).body;
    player.state.sleep = { kind: "endOfTrack", fading: false };
    expect(bar()).toContain("data-sleep-left");
    player.state.sleep = undefined;
    expect(bar()).not.toContain(`aria-label="${t.sleep.title}"`);
  });
});

describe("the «⋯» menu of the player bar", () => {
  const items = () => playerMoreMenu().filter((i) => i !== "separator");
  const item = (label: string) => items().find((i) => i.label === label)!;

  it("holds the equalizer, the sleep timer, the two other players and its own setup", () => {
    expect(items().map((i) => i.label)).toEqual([
      t.eq.title,
      t.sleep.title,
      t.player.fullscreen,
      t.tray.miniPlayer,
      t.bar.edit,
    ]);
  });

  it("names the hotkeys the app really has", () => {
    const known = shortcuts().flatMap((g) => g.items.map(([keys]) => keys));
    for (const i of items().slice(0, -1)) expect(known).toContain(i.keys);
  });

  it("opens the timer's menu and the full-screen player", () => {
    item(t.sleep.title).action();
    expect(menu).toMatchObject({ open: true, docked: true });
    menu.close();
    item(t.player.fullscreen).action();
    expect(layout.fullscreen).toBe(true);
    layout.fullscreen = false;
  });

  it("stands above the bar, and so does the timer's menu; at a point it does not", () => {
    menu.dock(items());
    expect(menu).toMatchObject({ open: true, docked: true });
    menu.close();
    openSleepMenu();
    expect(menu).toMatchObject({ open: true, docked: true });
    openSleepMenu(10, 20);
    expect(menu).toMatchObject({ open: true, docked: false, x: 10, y: 20 });
    menu.close();
  });

  it("greys the full-screen player with no track", () => {
    player.track = null;
    expect(item(t.player.fullscreen).disabled).toBe(true);
    player.track = { id: "aaaaaaaaaaa" } as never;
    expect(item(t.player.fullscreen).disabled).toBe(false);
    player.track = null;
  });
});

describe("the sleep menu opened while a live broadcast plays", () => {
  it("has «Until end of track» disabled", () => {
    const endOfTrack = () => menu.items.find((i) => i !== "separator" && i.label === t.sleep.endOfTrack);
    player.track = { id: "live0000001" } as never;
    player.state.live = true;
    openSleepMenu(0, 0);
    expect(endOfTrack()).toMatchObject({ disabled: true });
    player.state.live = false;
    openSleepMenu(0, 0);
    expect(endOfTrack()).toMatchObject({ disabled: false });
    menu.close();
    player.track = null;
  });
});
