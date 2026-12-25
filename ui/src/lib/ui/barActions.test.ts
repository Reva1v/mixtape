import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { render } from "svelte/server";
import { t } from "$lib/i18n";
import { carry } from "$lib/stores/carry.svelte";
import { layout } from "$lib/stores/layout.svelte";
import { player } from "$lib/stores/player.svelte";
import { prefs } from "$lib/stores/prefs.svelte";
import { BAR_IDS, barActions, barRoom, isDefaultBar, isQuick, resetBar, setQuick, splitBar } from "./barActions";
import { barEditor } from "./barEdit.svelte";
import { playerMoreMenu } from "./playerMore";
import BarEditor from "./BarEditor.svelte";
import MiniPlayer from "./MiniPlayer.svelte";

const ids = (list: { id: string }[]) => list.map((a) => a.id);
const inBar = (compact = false) =>
  [...render(MiniPlayer, { props: { compact } }).body.matchAll(/data-bar-action="(\w+)"/g)].map((m) => m[1]);
const labels = (width = 0) => playerMoreMenu(width).map((i) => (i === "separator" ? "-" : i.label));

beforeEach(() => {
  vi.spyOn(prefs, "update").mockImplementation(async (patch) => void (prefs.value = { ...prefs.value, ...patch }));
  prefs.value.bar = {};
  carry.status = null;
});
afterEach(() => {
  prefs.value.bar = {};
  carry.status = null;
});

describe("the player bar's buttons and its «⋯»", () => {
  it("keep the usual ones in the bar and the equalizer in the menu", () => {
    expect(inBar()).toEqual(["shuffle", "repeat", "lyrics", "queue"]);
    expect(labels()).toContain(t.eq.title);
  });

  it("hold every action exactly once, whatever is chosen", () => {
    for (const bar of [{}, { eq: true, queue: false }, Object.fromEntries(BAR_IDS.map((id) => [id, true])), Object.fromEntries(BAR_IDS.map((id) => [id, false]))]) {
      prefs.value.bar = bar;
      for (const width of [0, 300, 850, 1800]) {
        const all = barActions();
        const { quick, more } = splitBar(all, width);
        expect([...ids(quick), ...ids(more)].sort()).toEqual(ids(all).sort());
      }
    }
  });

  it("move by the listener's choice, in their fixed order", () => {
    setQuick("mini", true);
    setQuick("eq", true);
    setQuick("shuffle", false);
    expect(inBar()).toEqual(["repeat", "eq", "lyrics", "queue", "mini"]);
    expect(labels()).toContain(t.player.shuffle);
    expect(labels()).not.toContain(t.eq.title);
  });

  it("always end the menu with the way to change it, also when nothing else is left there", () => {
    expect(labels().slice(-2)).toEqual(["-", t.bar.edit]);
    for (const id of BAR_IDS) setQuick(id, true);
    expect(labels()).toEqual([t.bar.edit]);
    const last = playerMoreMenu().at(-1)!;
    if (last !== "separator") last.action();
    expect(barEditor.open).toBe(true);
    barEditor.open = false;
  });

  it("store only what differs from the defaults", () => {
    setQuick("eq", true);
    expect(prefs.value.bar).toEqual({ eq: true });
    setQuick("eq", false);
    expect(prefs.value.bar).toEqual({});
    setQuick("queue", false);
    expect(isDefaultBar()).toBe(false);
    resetBar();
    expect(isDefaultBar()).toBe(true);
    expect(isQuick("queue")).toBe(true);
  });

  it("work with preferences of a core that does not know the choice", () => {
    delete (prefs.value as { bar?: unknown }).bar;
    expect(isQuick("queue")).toBe(true);
    expect(isDefaultBar()).toBe(true);
    setQuick("eq", true);
    expect(prefs.value.bar).toEqual({ eq: true });
  });

  it("give way to the transport in a narrow window: the queue stays the longest", () => {
    for (const id of BAR_IDS) setQuick(id, true);
    expect(barRoom(0)).toBeGreaterThanOrEqual(BAR_IDS.length);
    expect(barRoom(100)).toBe(3);
    const { quick, more } = splitBar(barActions(), 600);
    expect(quick.length).toBe(barRoom(600));
    expect(ids(quick)).toContain("queue");
    expect(ids(more)).toContain("mini");
    expect(barRoom(852)).toBeGreaterThanOrEqual(6);
  });

  it("offer the phone only while one is paired, with the reason it cannot be used", () => {
    expect(ids(barActions())).not.toContain("phone");
    carry.status = { paired: true, peerName: "Pixel 8", reachable: true, peerOutdated: false, sending: false };
    setQuick("phone", false);
    const item = playerMoreMenu().find((i) => i !== "separator" && i.label === t.carry.continueOn("Pixel 8"));
    expect(item).toMatchObject({ disabled: true, hint: t.carry.emptyQueue });
  });

  it("show in the menu what is on", () => {
    setQuick("shuffle", false);
    player.state.shuffle = true;
    expect(playerMoreMenu().find((i) => i !== "separator" && i.label === t.player.shuffle)).toMatchObject({ checked: true });
    player.state.shuffle = false;
    expect(playerMoreMenu().find((i) => i !== "separator" && i.label === t.player.shuffle)).toMatchObject({ checked: false });
  });

  it("run the same from the menu", () => {
    setQuick("queue", false);
    const queue = playerMoreMenu().find((i) => i !== "separator" && i.label === t.player.queue);
    if (queue && queue !== "separator") queue.action();
    expect(layout.drawer).toBe("queue");
    layout.drawer = null;
  });

  it("are a fixed set in the island, which has no «⋯»", () => {
    prefs.value.bar = { queue: false, eq: false };
    const out = render(MiniPlayer, { props: { compact: true } }).body;
    expect(out).toContain(`aria-label="${t.player.queue}"`);
    expect(out).toContain(`aria-label="${t.eq.title}"`);
    expect(inBar(true)).toEqual([]);
  });

  it("have a switch each in the list that chooses, in the state of the choice", () => {
    setQuick("eq", true);
    const out = render(BarEditor).body;
    const rows = [...out.matchAll(/data-bar-row="(\w+)"/g)].map((m) => m[1]);
    expect(rows).toEqual(ids(barActions()));
    const on = [...out.matchAll(/aria-checked="(\w+)"/g)].map((m) => m[1] === "true");
    expect(rows.filter((_, i) => on[i])).toEqual(["shuffle", "repeat", "eq", "lyrics", "queue"]);
  });
});
