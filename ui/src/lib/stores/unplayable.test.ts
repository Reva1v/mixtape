import { describe, expect, it } from "vitest";
import type { Track } from "$lib/ipc/bindings/Track";
import type { Unplayable } from "$lib/ipc/bindings/Unplayable";
import { createUnplayable } from "./unplayable.svelte";

const copyright: Unplayable = { kind: "copyright", reason: "taken down" };
const region: Unplayable = { kind: "region", reason: "not in your country" };
const track = (extra: Partial<Track> = {}) => ({ id: "aaaaaaaaaaa", state: "remote", ...extra }) as Track;

describe("the live unplayable marks", () => {
  it("shows the list's own mark when no event came", () => {
    const u = createUnplayable();
    expect(u.of(track({ unplayable: copyright }))).toEqual(copyright);
  });

  it("shows nothing for a track with no mark", () => {
    expect(createUnplayable().of(track())).toBeUndefined();
  });

  it("lets a live mark beat the list's value", () => {
    const u = createUnplayable();
    u.apply({ trackId: "aaaaaaaaaaa", unplayable: region });
    expect(u.of(track({ unplayable: copyright }))).toEqual(region);
    expect(u.of(track())).toEqual(region);
  });

  it("clears the mark when the event carries none, even if the list still has it", () => {
    const u = createUnplayable();
    u.apply({ trackId: "aaaaaaaaaaa" });
    expect(u.of(track({ unplayable: copyright }))).toBeUndefined();
  });

  it("can mark again after a clear", () => {
    const u = createUnplayable();
    u.apply({ trackId: "aaaaaaaaaaa" });
    u.apply({ trackId: "aaaaaaaaaaa", unplayable: region });
    expect(u.of(track())).toEqual(region);
  });

  it("leaves other ids alone", () => {
    const u = createUnplayable();
    u.apply({ trackId: "bbbbbbbbbbb", unplayable: region });
    u.apply({ trackId: "ccccccccccc" });
    expect(u.of(track({ unplayable: copyright }))).toEqual(copyright);
    expect(u.of(track())).toBeUndefined();
  });

  it("never marks a track with a media file, mark or no mark", () => {
    const u = createUnplayable();
    u.apply({ trackId: "aaaaaaaaaaa", unplayable: region });
    expect(u.of(track({ state: "downloaded", unplayable: copyright }))).toBeUndefined();
    expect(u.of(track({ state: "cached", unplayable: copyright }))).toBeUndefined();
    expect(u.of(track({ state: "broken", unplayable: copyright }))).toEqual(region);
  });
});
