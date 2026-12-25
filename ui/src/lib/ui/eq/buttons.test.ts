import { afterEach, describe, expect, it, vi } from "vitest";
import { render } from "svelte/server";
import { t } from "$lib/i18n";
import { view } from "$lib/eq/fixtures";
import { eq } from "$lib/stores/eq.svelte";
import { player } from "$lib/stores/player.svelte";
import { prefs } from "$lib/stores/prefs.svelte";
import type { Track } from "$lib/ipc/bindings/Track";

// Settings asks the app a few things as it opens; there is no app here.
vi.mock("$lib/ipc", async (original) => ({ ...(await original<object>()), invoke: () => new Promise(() => {}) }));
vi.stubGlobal("window", {
  innerHeight: 600,
  addEventListener() {},
  removeEventListener() {},
});
const { default: MiniPlayer } = await import("../MiniPlayer.svelte");
const { default: FullscreenPlayer } = await import("../../../screens/FullscreenPlayer.svelte");
const { default: Settings } = await import("../../../screens/Settings.svelte");

const button = (html: string) => {
  const at = html.indexOf(`aria-label="${t.eq.title}"`);
  expect(at).toBeGreaterThan(-1);
  return html.slice(html.lastIndexOf("<button", at), html.indexOf(">", at) + 1);
};
const bar = (compact: boolean) => button(render(MiniPlayer, { props: { compact } }).body);
const full = () => button(render(FullscreenPlayer, { props: { island: false } }).body);
const bright = (tag: string) => /class="[^"]*(?<![-:])text-ink(?![-\w])/.test(tag);
const turn = (on: boolean) => (eq.view = view({ on }));

// The full-screen player draws its controls only with a track.
player.track = { id: "aaaaaaaaaaa", title: "Song", artists: [], durationMs: 1000, state: "remote", liked: false, myPlays: 0 } as Track;
afterEach(() => (eq.view = null));
// Its button there is a choice, off by default.
prefs.value.fullscreenEq = true;
prefs.value.bar = { eq: true };

describe("the equalizer's buttons", () => {
  it("are in the bar and the full-screen player, bright while it is on", () => {
    turn(false);
    expect(bright(bar(false))).toBe(false);
    expect(bright(full())).toBe(false);
    turn(true);
    expect(bright(bar(false))).toBe(true);
    expect(bright(full())).toBe(true);
  });

  it("hides in the island's narrowest bar like its neighbours", () => {
    expect(bar(true)).toContain("@max-[460px]:hidden");
    expect(bar(false)).not.toContain("@max-[460px]:hidden");
  });

  it("is a row in Settings with a switch and «Open»", () => {
    turn(true);
    const out = render(Settings, { props: {} }).body;
    expect(out).toContain(t.eq.hint);
    const row = out.slice(out.indexOf("data-eq-settings"), out.indexOf("data-eq-settings") + 1200);
    expect(row).toContain(t.eq.open);
    expect(row).toContain(`aria-label="${t.eq.turnOn}"`);
    expect(row).toContain('aria-checked="true"');
  });
});
