import { describe, expect, it, vi } from "vitest";
import { sections } from "$lib/ui/related";
import type { RelatedPage } from "./bindings/RelatedPage";
import type { Track } from "./bindings/Track";
import { createRelatedMock, fullPage, LOCAL_ID, SLOW_MS, type AboutScene } from "./mockRelated";

const ID = "demo0t0xxxx";
const ask = (mock: ReturnType<typeof createRelatedMock>, id = ID) => mock("track_related", { id })!.value as RelatedPage;
const of = (scene: AboutScene) => createRelatedMock(scene, "en");
const thrown = (run: () => unknown) => {
  try {
    run();
  } catch (e) {
    return e;
  }
};

const ALL = ["similar", "playlists", "versions", "artists", "moreFrom", "details", "about"];

describe("the dev mock of «About the track»", () => {
  it("answers with all seven sections by default, and in the long form, in every language", () => {
    expect(sections(ask(of("full")))).toEqual(ALL);
    expect(sections(ask(of("long")))).toEqual(ALL);
    for (const lang of ["uk", "ru"] as const) expect(sections(fullPage(lang))).toEqual(ALL);
  });

  it("answers with a few things, or with nothing", () => {
    const few = ask(of("few"));
    expect(sections(few)).toEqual(["similar", "artists", "details", "about"]);
    expect(few.details).not.toHaveProperty("albumId");
    expect(sections(ask(of("empty")))).toEqual([]);
  });

  it("is offline once, then answers", () => {
    const mock = of("offline");
    expect(thrown(() => ask(mock))).toMatchObject({ kind: "network" });
    expect(sections(ask(mock))).toEqual(ALL);
  });

  it("keeps failing in the error scene", () => {
    const mock = of("error");
    for (let i = 0; i < 2; i++) expect(thrown(() => ask(mock))).toMatchObject({ kind: "internal" });
  });

  it("answers late when slow", async () => {
    vi.useFakeTimers();
    let page: unknown;
    void (ask(of("slow")) as unknown as Promise<RelatedPage>).then((p) => (page = p));
    await vi.advanceTimersByTimeAsync(SLOW_MS - 1);
    expect(page).toBeUndefined();
    await vi.advanceTimersByTimeAsync(1);
    expect(sections(page as RelatedPage)).toEqual(ALL);
    vi.useRealTimers();
  });

  it("has the empty page for a file", () => {
    expect(sections(ask(of("local"), LOCAL_ID))).toEqual([]);
  });

  it("reads a row's song in under its own title, and leaves other ids to the main mock", () => {
    const mock = of("full");
    const row = ask(mock).versions[1];
    const track = mock("link_track", { id: row.id })!.value as Track;
    expect([track.id, track.title, track.artists[0].name]).toEqual([row.id, row.title, row.artist]);
    expect(mock("link_track", { id: "unknownxxxx" })).toBeUndefined();
  });

  it("takes a link and the queue button, and nothing else", () => {
    const mock = of("full");
    expect(mock("open_url", { url: "https://example.org" })).toEqual({ value: null });
    expect(mock("queue_add", {})).toEqual({ value: null });
    expect(mock("library_view", {})).toBeUndefined();
  });

  it("gives every song of a section its own id", () => {
    const page = fullPage("en");
    for (const list of [page.similar, page.versions]) {
      expect(new Set(list.map((r) => r.id)).size).toBe(list.length);
      for (const r of list) expect(r.id).toMatch(/^[A-Za-z0-9_-]{11}$/);
    }
  });
});
