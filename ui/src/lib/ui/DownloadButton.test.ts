import { describe, expect, it } from "vitest";
import { render } from "svelte/server";
import type { Track } from "$lib/ipc/bindings/Track";
import { t } from "$lib/i18n";
import DownloadButton from "./DownloadButton.svelte";

const track = { id: "aaaaaaaaaaa", title: "S", artists: [], durationMs: 1, state: "remote", liked: false, myPlays: 0 } as Track;
const html = (tr?: Track) => render(DownloadButton, { props: { kind: "album", id: "x", label: "Get", track: tr } }).body;

describe("the download button for a track YouTube will not play (spec 017)", () => {
  it("is enabled for a collection and for a playable track", () => {
    expect(html()).not.toContain('disabled=""');
    expect(html(track)).not.toContain('disabled=""');
  });

  it("is disabled with the label as its tooltip for a marked track", () => {
    const out = html({ ...track, unplayable: { kind: "premium", reason: "x" } });
    expect(out).toContain('disabled=""');
    expect(out).toContain(`title="${t.unplayable.premium}"`);
  });

  it("stays enabled when the marked track has a file", () => {
    expect(html({ ...track, state: "downloaded", unplayable: { kind: "premium", reason: "x" } })).not.toContain('disabled=""');
  });
});
