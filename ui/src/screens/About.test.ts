import { describe, expect, it, vi } from "vitest";
import { render } from "svelte/server";
import { invoke } from "$lib/ipc";
import { t } from "$lib/i18n";
import About from "./About.svelte";

vi.mock("$lib/ipc", async (original) => ({
  ...(await original<typeof import("$lib/ipc")>()),
  invoke: vi.fn(),
}));

const html = (props: { artist?: string; coverKey?: string }) =>
  render(About, { props: { id: "aaaaaaaaaaa", title: "A song", artist: "", ...props } }).body;

describe("the «About the track» page", () => {
  it("has its header at once, without asking the core", () => {
    const out = html({ artist: "A band", coverKey: "a-cover" });
    expect(out).toContain(t.related.title);
    expect(out).toMatch(/<h1[^>]*>A song<\/h1>/);
    expect(out).toContain("A band");
    expect(out).toContain("cover.localhost/a-cover/");
    expect(out).toContain(`aria-label="${t.player.play}"`);
    expect(out).toContain(t.track.mix);
    expect(out).toContain('data-about="page"');
    expect(invoke).not.toHaveBeenCalled();
  });

  it("renders without a cover or an artist", () => {
    const out = html({});
    expect(out).toMatch(/<h1[^>]*>A song<\/h1>/);
    // The song's own id stands for the missing cover, and no empty byline is drawn.
    expect(out).toContain("cover.localhost/aaaaaaaaaaa/");
    expect(out).not.toContain('class="font-semibold text-ink"></span>');
  });
});
