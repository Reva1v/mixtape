import { describe, expect, it } from "vitest";
import { render } from "svelte/server";
import type { Track } from "$lib/ipc/bindings/Track";
import { locale } from "$lib/i18n";
import TrackRow from "./TrackRow.svelte";

const track = {
  id: "aaaaaaaaaaa",
  title: "Song",
  artists: [],
  durationMs: 200_000,
  state: "remote",
  liked: false,
  myPlays: 0,
} as Track;

const html = (selected?: boolean) =>
  render(TrackRow, { props: { track, index: 0, selected, onplay: () => {} } }).body;

describe("a track row in a selection", () => {
  it("marks itself selected for assistive tech and highlights", () => {
    const out = html(true);
    expect(out).toContain('aria-selected="true"');
    expect(out).toMatch(/role="row"[^>]*class="[^"]*\bsel\b/);
  });

  it("is not selected by default", () => {
    const out = html();
    expect(out).toContain('aria-selected="false"');
    expect(out).not.toMatch(/role="row"[^>]*class="[^"]*\bsel\b/);
  });
});

describe("play counts on a track row's second line", () => {
  const withArtists = { ...track, artists: [{ name: "Дайте танк (!)" }] } as Track;
  const row = (t: Track, counts?: boolean) =>
    render(TrackRow, { props: { track: t, index: 0, counts, onplay: () => {} } }).body;
  /** The inner HTML of line 2, the one truncating element under the title. */
  const line2 = (out: string) =>
    out
      .match(/<div class="truncate text-\[12\.5px\] text-ink-3">([\s\S]*?)<\/div>/)![1]
      .replace(/<!--[\s\S]*?-->/g, "")
      .replace(/[\u00a0\u202f]/g, " ");

  it("renders line 2 as before when there are no counts", () => {
    const l = line2(row(withArtists));
    expect(l).toContain("Дайте танк (!)");
    expect(l).not.toContain("·");
    expect(l).not.toContain("<svg");
  });

  it("puts both counts after the artists inside the one truncating line", () => {
    locale.lang = "ru";
    const l = line2(row({ ...withArtists, ytPlays: 1_200_000, myPlays: 15 }));
    expect(l.indexOf("Дайте танк (!)")).toBeLessThan(l.indexOf("1,2 млн"));
    expect(l.indexOf("1,2 млн")).toBeLessThan(l.indexOf("<svg"));
    expect(l).toContain("15");
    locale.lang = "en";
  });

  it("starts with no separator when the track has no artists", () => {
    locale.lang = "en";
    const l = line2(row({ ...track, ytPlays: 45_000, myPlays: 3 } as Track));
    expect(l.trimStart().startsWith("<span")).toBe(true);
    expect(l.match(/·/g)).toHaveLength(1);
  });

  it("hides both counts with counts={false}", () => {
    const l = line2(row({ ...withArtists, ytPlays: 1_200_000, myPlays: 15 }, false));
    expect(l).not.toContain("·");
    expect(l).not.toContain("<svg");
    expect(l).not.toContain("15");
  });
});

describe("a track YouTube will not play (spec 017)", () => {
  const base = { ...track, artists: [{ name: "Artist" }], ytPlays: 1_200_000, myPlays: 15 } as Track;
  const row = (t: Track) => render(TrackRow, { props: { track: t, index: 0, onplay: () => {} } }).body;
  const marked = { ...base, unplayable: { kind: "copyright", reason: "Taken down by a claim" } } as Track;

  it("dims the row, shows the label instead of the counts and the reason as a tooltip", () => {
    locale.lang = "en";
    const out = row(marked);
    expect(out).toContain("opacity-50");
    expect(out).toContain('data-unplayable="copyright"');
    expect(out).toContain("Removed by the copyright holder");
    expect(out).toContain('title="Taken down by a claim"');
    expect(out).not.toContain("on YouTube");
    expect(out).not.toContain("You played");
  });

  it("labels in every language", () => {
    locale.lang = "ru";
    expect(row(marked)).toContain("Удалено правообладателем");
    locale.lang = "uk";
    expect(row(marked)).toContain("Видалено правовласником");
    locale.lang = "en";
  });

  it("falls back to the label for the tooltip when there is no reason text", () => {
    const out = row({ ...marked, unplayable: { kind: "region", reason: "" } } as Track);
    expect(out).toContain('title="Not available in your region"');
  });

  it("leaves an unmarked row as it was", () => {
    const out = row(base);
    expect(out).not.toContain("opacity-50");
    expect(out).not.toContain("data-unplayable");
  });

  it("never dims a track that has a file, whatever its mark", () => {
    for (const state of ["downloaded", "cached"] as const) {
      const out = row({ ...marked, state } as Track);
      expect(out).not.toContain("opacity-50");
      expect(out).not.toContain("data-unplayable");
    }
  });

  it("stays clickable and playable like any row", () => {
    const out = row(marked);
    expect(out).toContain('role="row"');
    expect(out).not.toContain('disabled=""');
  });

  it("starts the label with no separator when the track has no artists", () => {
    const out = row({ ...marked, artists: [] } as Track);
    expect(out).toContain("data-unplayable-label");
    expect(out).not.toContain("·");
  });
});
