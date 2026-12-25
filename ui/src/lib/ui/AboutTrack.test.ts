import { describe, expect, it } from "vitest";
import { render } from "svelte/server";
import { locale, t } from "$lib/i18n";
import type { RelatedPage } from "$lib/ipc/bindings/RelatedPage";
import { RelatedView } from "$lib/stores/related.svelte";
import type { RelatedState } from "./related";
import AboutTrack from "./AboutTrack.svelte";

locale.lang = "en";

const full = (): RelatedPage => ({
  similar: [{ id: "bbbbbbbbbbb", title: "Similar song", artist: "Band", plays: 12_000, explicit: true, video: false }],
  playlists: [{ id: "VLx", title: "A playlist", subtitle: "Playlist" }],
  versions: [{ id: "ccccccccccc", title: "Live song", artist: "Band", badge: { kind: "live", text: "x" }, explicit: false, video: true }],
  artists: [{ id: "UCa", name: "Another band", subscribers: 2, subtitle: "" }],
  moreFrom: { artistId: "UCk", name: "The band", albums: [{ id: "MPREx", title: "An album", explicit: false, subtitle: "", year: 2023, albumType: "album" }] },
  details: { albumId: "MPREd", albumTitle: "Debut", line: "Band – Song", subtitle: "", footer: "", plays: 5 },
  about: {
    text: "A band from nowhere.",
    source: [{ text: "Source: " }, { text: "Wikipedia", url: "https://example.org/a" }],
  },
});

function html(state: RelatedState, page: RelatedPage | null = null, variant: "panel" | "page" = "panel", error = "") {
  const view = new RelatedView();
  view.id = "aaaaaaaaaaa";
  view.state = state;
  view.page = page;
  view.error = error;
  return render(AboutTrack, { props: { id: "aaaaaaaaaaa", variant, view } }).body;
}

const sectionsOf = (out: string) => [...out.matchAll(/data-section="(\w+)"/g)].map((m) => m[1]);
/** The opening tag that carries `mark`. */
const tagWith = (out: string, mark: string) => {
  const at = out.indexOf(mark);
  return at < 0 ? null : out.slice(out.lastIndexOf("<", at), out.indexOf(">", at) + 1);
};
const retryButton = () => new RegExp(`<button[^>]*>(<!--[^>]*-->|\\s)*${t.common.retry}`);

describe("the sections of «About the track»", () => {
  it("come in YouTube Music's order, each with its heading", () => {
    for (const variant of ["panel", "page"] as const) {
      const out = html("ready", full(), variant);
      expect(sectionsOf(out)).toEqual(["similar", "playlists", "versions", "artists", "moreFrom", "details", "about"]);
      const tr = t.related;
      for (const heading of [tr.similar, tr.playlists, tr.versions, tr.artists, tr.moreFrom, tr.details, tr.about])
        expect(out).toContain(heading);
      expect(out).toContain("Similar song");
      expect(out).toContain(tr.badge.live);
      expect(out).toContain("2 subscribers");
    }
  });

  it("are only the ones present", () => {
    const page = { similar: [], playlists: [], versions: full().versions, artists: [], details: full().details };
    const out = html("ready", page);
    expect(sectionsOf(out)).toEqual(["versions", "details"]);
    expect(out).not.toContain(t.related.similar);
    expect(out).not.toContain(t.related.about);
  });

  it("label the queue button of a row", () => {
    const out = html("ready", full());
    expect(out.match(new RegExp(`aria-label="${t.track.addToQueue}"`, "g"))).toHaveLength(2);
  });

  it("make the details' cover a button only with an album", () => {
    expect(tagWith(html("ready", full()), "data-details-cover")).toMatch(/^<button/);
    const page = full();
    delete page.details!.albumId;
    expect(html("ready", page)).not.toContain("data-details-cover");
  });

  it("make links of the source buttons and leave plain runs as text", () => {
    const out = html("ready", full());
    const source = out.slice(out.indexOf("data-source"), out.indexOf("</p>", out.indexOf("data-source")));
    expect(source).toMatch(/<button type="button"[^>]*>Wikipedia<\/button>/);
    expect(source).toContain("Source: ");
    expect(source.match(/<button/g)).toHaveLength(1);
  });
});

describe("the page's columns", () => {
  const asideOf = (out: string) => (out.includes("data-aside") ? sectionsOf(out.slice(out.indexOf("data-aside"))) : null);

  it("put the song and its artist beside the lists, only on the page", () => {
    expect(asideOf(html("ready", full(), "page"))).toEqual(["details", "about"]);
    expect(asideOf(html("ready", full(), "panel"))).toBeNull();
  });

  it("are one when a side would be empty", () => {
    const lists = { ...full(), details: undefined, about: undefined };
    expect(asideOf(html("ready", lists, "page"))).toBeNull();
    const only = { similar: [], playlists: [], versions: [], artists: [], details: full().details };
    expect(asideOf(html("ready", only, "page"))).toBeNull();
    expect(sectionsOf(html("ready", only, "page"))).toEqual(["details"]);
  });

  it("fill the width row by row, so a short list is not one tall column", () => {
    const six = { ...full(), versions: Array.from({ length: 6 }, (_, i) => ({ ...full().versions[0], id: `cccccccccc${i}` })) };
    expect(html("ready", six, "page")).toContain("repeat(2, 56px)");
    expect(html("ready", six, "panel")).toContain("repeat(4, 56px)");
  });
});

describe("the states of «About the track»", () => {
  it("say each in its own words", () => {
    expect(html("loading")).toContain(`aria-label="${t.catalog.loading}"`);
    expect(html("offline")).toContain(t.related.offline);
    expect(html("error", null, "panel", "YouTube said no")).toContain("YouTube said no");
    expect(html("error")).toContain(t.related.empty);
    expect(html("empty")).toContain(t.related.empty);
    expect(html("local")).toContain(t.related.local);
  });

  it("offer «Retry» only when offline or after an error", () => {
    for (const state of ["offline", "error"] as const) expect(html(state)).toMatch(retryButton());
    for (const state of ["loading", "empty", "local"] as const) expect(html(state)).not.toMatch(retryButton());
    expect(html("ready", full())).not.toMatch(retryButton());
  });

  it("show the skeleton before anything was asked", () => {
    expect(html("idle")).toContain(`data-about-layer="loading"`);
  });
});
