import { describe, expect, it, vi } from "vitest";
import playerSource from "./FullscreenPlayer.svelte?raw";
import { render } from "svelte/server";
import { t } from "$lib/i18n";

// The player reads the window's height when it opens.
vi.stubGlobal("window", { innerHeight: 600, addEventListener() {}, removeEventListener() {} });
const { default: FullscreenPlayer } = await import("./FullscreenPlayer.svelte");

const html = (soft: boolean) => render(FullscreenPlayer, { props: { island: soft } }).body;
/** The opening tag of the player's root element. */
const root = (out: string) => out.slice(out.indexOf("<div"), out.indexOf(">", out.indexOf("<div")));

describe("the full-screen player", () => {
  it("fades its backdrop into the island's black inside Droplet Island", () => {
    const out = html(true);
    expect(out).toContain("soft-edges");
    expect(out).toContain("data-soft");
    // Under the fade: the island's black, not the grey, and nothing of the app below.
    expect(root(out)).not.toContain("bg-[#070709]");
    expect(root(out)).toContain("bg-black");
  });

  it("keeps its hard-edged backdrop as a window of its own", () => {
    const out = html(false);
    expect(out).not.toContain("soft-edges");
    expect(out).not.toContain("data-soft");
    expect(root(out)).toContain("bg-[#070709]");
  });

  it("has a close button back to the island's Home inside Droplet Island only", () => {
    const inIsland = html(true);
    expect(inIsland).toContain("data-island-close");
    expect(inIsland).toContain(`aria-label="${t.island.back}"`);
    // The collapse button's twin: same capsule, mirrored to the right.
    const tag = inIsland.slice(inIsland.lastIndexOf("<button", inIsland.indexOf("data-island-close")), inIsland.indexOf(">", inIsland.indexOf("data-island-close")));
    expect(tag).toContain("top-4 right-4");
    // 32 px: whole device pixels at the island's 0.875 scale, like the collapse button there.
    expect(tag).toContain("size-8");
    expect(inIsland.match(/top-4 left-4 z-10 grid size-8/)).not.toBeNull();
    expect(tag).toContain("rounded-full bg-white/10");
    expect(html(false)).not.toContain("data-island-close");
    // As a window of its own the collapse button keeps its size.
    expect(html(false)).toContain("top-4 left-4 z-10 grid size-9");
  });

  it("starts the queue right at the top inside the island, under the title bar's room otherwise", () => {
    const sheet = (island: boolean) => {
      const out = render(FullscreenPlayer, { props: { island, queue: true } }).body;
      const at = out.indexOf("data-queue-sheet");
      expect(at).toBeGreaterThan(-1);
      return out.slice(out.lastIndexOf("<div", at), out.indexOf("transition", out.indexOf("max-w-[720px]", at)));
    };
    const inIsland = sheet(true);
    expect(inIsland).toContain("pt-1");
    expect(inIsland).not.toContain("pt-[88px]");
    // Clear of the collapse and close buttons on both sides.
    expect(inIsland).toContain("px-14");
    const alone = sheet(false);
    expect(alone).toContain("pt-[88px]");
    expect(alone).not.toContain("px-14");
  });

  it("breathes its edges slowly, out of step, and holds them still with reduced motion", () => {
    const src = playerSource;
    const css = src.slice(src.indexOf("<style>"));
    // Narrow fades: 24–32 px at the sides, 36–44 px at the bottom.
    expect(css).toMatch(/@keyframes breathe-side\s*\{\s*from\s*\{\s*--side: 24px;\s*\}\s*to\s*\{\s*--side: 32px;/);
    expect(css).toMatch(/@keyframes breathe-foot\s*\{\s*from\s*\{\s*--foot: 36px;\s*\}\s*to\s*\{\s*--foot: 44px;/);
    // Long, different periods, so the sides and the bottom never pulse together.
    expect(css).toContain("breathe-side 10s ease-in-out infinite alternate");
    expect(css).toContain("breathe-foot 13s ease-in-out -4s infinite alternate");
    expect(css).toMatch(/\.soft-edges\.still\s*\{\s*animation-play-state: paused;/);
    expect(css).toMatch(/@media \(prefers-reduced-motion: reduce\)\s*\{\s*\.soft-edges\s*\{\s*animation: none;/);
  });
});

describe("the full-screen player's label for a track YouTube will not play (spec 017)", () => {
  it("shows the label under the artists only for a marked track without a file", async () => {
    const { player } = await import("$lib/stores/player.svelte");
    const cur = { id: "aaaaaaaaaaa", title: "Song", artists: [], durationMs: 1000, state: "remote", liked: false, myPlays: 0 } as never as NonNullable<typeof player.track>;
    player.track = { ...cur, unplayable: { kind: "region", reason: "no" } };
    const out = html(false);
    expect(out).toContain('data-unplayable="region"');
    expect(out).toContain(t.unplayable.region);
    player.track = cur;
    expect(html(false)).not.toContain("data-unplayable");
    player.track = { ...cur, state: "downloaded", unplayable: { kind: "region", reason: "no" } };
    expect(html(false)).not.toContain("data-unplayable");
    player.track = null;
  });
});

describe("the full-screen player while a live broadcast plays", () => {
  it("has the badge in place of the timeline", async () => {
    const { player } = await import("$lib/stores/player.svelte");
    player.track = { id: "live0000001", title: "Radio", artists: [], durationMs: 0, state: "remote", liked: false, myPlays: 0 } as never;
    player.state.live = true;
    const live = html(false);
    expect(live).toContain("data-live");
    expect(live).not.toContain(`aria-label="${t.player.position}"`);
    player.state.live = false;
    const file = html(false);
    expect(file).not.toContain("data-live");
    expect(file).toContain(`aria-label="${t.player.position}"`);
    player.track = null;
  });
});

describe("the panel beside the full-screen player (specs/016)", () => {
  /** The opening tag that carries `mark`. */
  const tagWith = (out: string, mark: string) => {
    const at = out.indexOf(mark);
    return at < 0 ? null : out.slice(out.lastIndexOf("<", at), out.indexOf(">", at) + 1);
  };
  const count = (out: string, mark: string) => out.split(mark).length - 1;
  const rendered = async (side: "lyrics" | "about" | null) => {
    const { player } = await import("$lib/stores/player.svelte");
    const { layout } = await import("$lib/stores/layout.svelte");
    player.track = { id: "aaaaaaaaaaa", title: "Song", artists: [], durationMs: 1000, state: "remote", liked: false, myPlays: 0 } as never;
    layout.side = side;
    const out = html(false);
    layout.side = null;
    player.track = null;
    return out;
  };

  it("has the title as a button with a label", async () => {
    const tag = tagWith(await rendered(null), "data-title")!;
    expect(tag).toMatch(/^<button type="button"/);
    expect(tag).toContain(`aria-label="${t.related.open}"`);
    expect(tag).toContain('aria-expanded="false"');
    expect(tagWith(await rendered("about"), "data-title")).toContain('aria-expanded="true"');
  });

  it("is not there without a side", async () => {
    const out = await rendered(null);
    expect(out).not.toContain("data-side-panel");
    expect(out).not.toContain('role="tablist"');
  });

  it("selects one tab per side", async () => {
    for (const side of ["lyrics", "about"] as const) {
      const out = await rendered(side);
      expect(count(out, 'role="tab"')).toBe(2);
      expect(count(out, 'aria-selected="true"')).toBe(1);
      expect(tagWith(out, `data-tab="${side}"`)).toContain('aria-selected="true"');
      expect(tagWith(out, `data-tab="${side}"`)).toContain('tabindex="0"');
      expect(out).toContain(t.related.tabs.about);
    }
  });

  it("has the equalizer's button only when asked for in the settings", async () => {
    const { prefs } = await import("$lib/stores/prefs.svelte");
    expect(await rendered(null)).not.toContain("data-eq-button");
    prefs.value.fullscreenEq = true;
    expect(await rendered(null)).toContain("data-eq-button");
    expect(count(await rendered("lyrics"), 'role="tab"')).toBe(3);
    prefs.value.fullscreenEq = false;
  });

  it("holds the equalizer too, with a tab of its own, even without the button", async () => {
    const { eq } = await import("$lib/stores/eq.svelte");
    vi.spyOn(eq, "load").mockResolvedValue(undefined as never);
    eq.open = true;
    const out = await rendered("about");
    eq.open = false;
    expect(tagWith(out, "data-eq-panel")).toContain("data-side");
    expect(tagWith(out, 'data-tab="eq"')).toContain('aria-selected="true"');
    expect(out).not.toContain('data-about="panel"');
    expect(out).not.toContain("data-eq-button");
    expect(tagWith(out, "data-title")).toContain('aria-expanded="false"');
  });

  it("is one element in one place for both contents, moving as the lyrics did", async () => {
    const lyrics = await rendered("lyrics");
    const about = await rendered("about");
    for (const out of [lyrics, about]) {
      expect(count(out, "data-side-panel")).toBe(1);
      expect(out.indexOf("data-side-panel")).toBeLessThan(out.indexOf('role="tablist"'));
    }
    expect(tagWith(about, "data-side-panel")).toBe(tagWith(lyrics, "data-side-panel"));
    expect(tagWith(about, 'role="tablist"')).toBe(tagWith(lyrics, 'role="tablist"'));
    expect(about).toContain('data-about="panel"');
    expect(lyrics).not.toContain('data-about="panel"');
    expect(playerSource).toMatch(/data-side-panel[\s\S]{0,200}transition:pop=\{\{ x: 48, scale: 1, spring: springs\.smooth \}\}/);
  });
});
