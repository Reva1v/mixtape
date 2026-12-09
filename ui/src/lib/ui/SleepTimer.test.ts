import { describe, expect, it } from "vitest";
import { render } from "svelte/server";
import SleepTimer from "./SleepTimer.svelte";
import MiniPlayer from "./MiniPlayer.svelte";
import { player } from "$lib/stores/player.svelte";
import { t } from "$lib/i18n";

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

  it("sits in the player bar", () => {
    player.state.sleep = undefined;
    expect(render(MiniPlayer, { props: { compact: false } }).body).toContain(
      `aria-label="${t.sleep.title}"`,
    );
  });
});
