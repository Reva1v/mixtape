import { describe, expect, it } from "vitest";
import { render } from "svelte/server";
import type { Track } from "$lib/ipc/bindings/Track";
import TrackRow from "./TrackRow.svelte";

const track = {
  id: "aaaaaaaaaaa",
  title: "Song",
  artists: [],
  durationMs: 200_000,
  state: "remote",
  liked: false,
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
