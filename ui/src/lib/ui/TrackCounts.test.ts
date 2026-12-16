import { afterEach, describe, expect, it } from "vitest";
import { render } from "svelte/server";
import type { Track } from "$lib/ipc/bindings/Track";
import { locale } from "$lib/i18n";
import { playCounts } from "$lib/stores/playCounts.svelte";
import TrackCounts from "./TrackCounts.svelte";

const track = (extra: Partial<Track> = {}) =>
  ({ id: "countstrk01", title: "Song", artists: [], durationMs: 1000, state: "remote", liked: false, myPlays: 0, ...extra }) as Track;

const html = (t: Track, lead = true) => render(TrackCounts, { props: { track: t, lead } }).body.replace(/<!--[\s\S]*?-->/g, "");
const flat = (s: string) => s.replace(/[\u00a0\u202f]/g, " ");
const seps = (s: string) => (s.match(/·/g) ?? []).length;

afterEach(() => {
  locale.lang = "en";
});

describe("TrackCounts", () => {
  it("renders nothing without counts", () => {
    expect(html(track())).toBe("");
    expect(html(track({ ytPlays: undefined, myPlays: 0 }), false)).toBe("");
  });

  it("hides zero counts", () => {
    expect(html(track({ ytPlays: 0, myPlays: 0 }))).toBe("");
  });

  it("shows only YouTube's number, after a separator when something precedes it", () => {
    const out = html(track({ ytPlays: 1_200_000 }));
    expect(flat(out)).toContain("1.2M");
    expect(out).not.toContain("<svg");
    expect(seps(out)).toBe(1);
    expect(out.indexOf("·")).toBeLessThan(out.indexOf("1.2M"));
  });

  it("shows only the owner's number with the headphones icon", () => {
    const out = html(track({ myPlays: 15 }));
    expect(out).toContain("<svg");
    expect(out).toContain("15");
    expect(out).not.toContain("M<");
    expect(seps(out)).toBe(1);
  });

  it("shows both in the order YouTube, then mine, with one separator between", () => {
    const out = html(track({ ytPlays: 45_000, myPlays: 7 }));
    expect(seps(out)).toBe(2);
    expect(out.indexOf("45K")).toBeLessThan(out.indexOf("<svg"));
    expect(out.indexOf("<svg")).toBeLessThan(out.lastIndexOf("7"));
  });

  it("has no leading separator when nothing precedes it", () => {
    expect(seps(html(track({ ytPlays: 45_000, myPlays: 7 }), false))).toBe(1);
    expect(seps(html(track({ ytPlays: 45_000 }), false))).toBe(0);
    expect(seps(html(track({ myPlays: 7 }), false))).toBe(0);
  });

  it("uses tabular numbers", () => {
    expect(html(track({ ytPlays: 5, myPlays: 2 })).match(/class="tnum"/g)).toHaveLength(2);
  });

  it("carries the whole number and the plural form in the tooltips (en)", () => {
    expect(flat(html(track({ ytPlays: 1_234_567 })))).toContain('title="1,234,567 plays on YouTube"');
    expect(html(track({ ytPlays: 1 }))).toContain('title="1 play on YouTube"');
    expect(html(track({ myPlays: 1 }))).toContain('title="You played it once"');
    expect(html(track({ myPlays: 2 }))).toContain('title="You played it 2 times"');
  });

  it("writes the Russian tooltips with the right plural", () => {
    locale.lang = "ru";
    const yt = (n: number) => flat(html(track({ ytPlays: n })));
    expect(yt(1)).toContain("1 прослушивание на YouTube");
    expect(yt(2)).toContain("2 прослушивания на YouTube");
    expect(yt(5)).toContain("5 прослушиваний на YouTube");
    expect(yt(11)).toContain("11 прослушиваний на YouTube");
    expect(yt(21)).toContain("21 прослушивание на YouTube");
    expect(yt(1_234_567)).toContain("1 234 567 прослушиваний на YouTube");
    expect(flat(html(track({ ytPlays: 1_200_000 })))).toContain("1,2 млн");
    const mine = (n: number) => html(track({ myPlays: n }));
    expect(mine(1)).toContain("Вы слушали 1 раз");
    expect(mine(2)).toContain("Вы слушали 2 раза");
    expect(mine(5)).toContain("Вы слушали 5 раз");
    expect(mine(11)).toContain("Вы слушали 11 раз");
    expect(mine(21)).toContain("Вы слушали 21 раз");
  });

  it("writes the Ukrainian tooltips with the right plural", () => {
    locale.lang = "uk";
    const yt = (n: number) => flat(html(track({ ytPlays: n })));
    expect(yt(1)).toContain("1 прослуховування на YouTube");
    expect(yt(2)).toContain("2 прослуховування на YouTube");
    expect(yt(5)).toContain("5 прослуховувань на YouTube");
    const mine = (n: number) => html(track({ myPlays: n }));
    expect(mine(1)).toContain("Ви слухали 1 раз");
    expect(mine(2)).toContain("Ви слухали 2 рази");
    expect(mine(5)).toContain("Ви слухали 5 разів");
  });

  it("shows the live count over a lower one on the track", () => {
    const t = track({ id: "livetrack01", myPlays: 3 });
    playCounts.apply({ trackId: "livetrack01", myPlays: 9 });
    const out = html(t);
    expect(out).toContain("9");
    expect(out).toContain("You played it 9 times");
    expect(out).not.toContain(">3<");
  });

  it("keeps the track's own count when a stale event is lower", () => {
    const t = track({ id: "staletrack1", myPlays: 12 });
    playCounts.apply({ trackId: "staletrack1", myPlays: 4 });
    expect(html(t)).toContain("You played it 12 times");
  });
});
