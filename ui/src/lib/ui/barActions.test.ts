import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { render } from "svelte/server";
import { t } from "$lib/i18n";
import { carry } from "$lib/stores/carry.svelte";
import { layout } from "$lib/stores/layout.svelte";
import { player } from "$lib/stores/player.svelte";
import { prefs } from "$lib/stores/prefs.svelte";
import { BAR_IDS, barActions, barOrder, barRoom, isDefaultBar, isQuick, moveInBar, resetBar, setQuick, splitBar, type BarItem } from "./barActions";
import { barEditor, dragTo, stepAside } from "./barEdit.svelte";
import { playerMoreMenu } from "./playerMore";
import BarEditor from "./BarEditor.svelte";
import MiniPlayer from "./MiniPlayer.svelte";
import fullscreen from "../../screens/FullscreenPlayer.svelte?raw";

const ids = (list: { id: string }[]) => list.map((a) => a.id);
const inBar = (compact = false) =>
  [...render(MiniPlayer, { props: { compact } }).body.matchAll(/data-bar-action="(\w+)"/g)].map((m) => m[1]).filter((id) => id !== "volume");
const labels = (width = 0) => playerMoreMenu(width).map((i) => (i === "separator" ? "-" : i.label));

const shown = (): BarItem[] => barOrder().filter((id) => id === "volume" || ids(barActions()).includes(id));
const wholeBar = () => [...render(MiniPlayer, { props: { compact: false } }).body.matchAll(/data-bar-action="(\w+)"/g)].map((m) => m[1]);

beforeEach(() => {
  prefs.value.barOrder = [];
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

  it("stand in the listener's order, the volume among them, also in the menu", () => {
    expect(wholeBar()).toEqual(["shuffle", "repeat", "volume", "lyrics", "queue"]);
    moveInBar("queue", 0, shown());
    moveInBar("volume", shown().length - 1, shown());
    expect(wholeBar()).toEqual(["queue", "shuffle", "repeat", "lyrics", "volume"]);
    expect(isDefaultBar()).toBe(false);
    moveInBar("mini", 0, shown());
    expect(labels()[0]).toBe(t.tray.miniPlayer);
    resetBar();
    expect([barOrder()[0], isDefaultBar()]).toEqual(["shuffle", true]);
  });

  it("go exactly where they are dropped, whatever is not shown now", () => {
    const start = shown();
    expect(start).not.toContain("phone");
    for (const from of start.keys())
      for (const to of start.keys()) {
        resetBar();
        const want = [...start];
        want.splice(to, 0, ...want.splice(from, 1));
        moveInBar(start[from], to, start);
        expect(shown(), `${from} to ${to}`).toEqual(want);
        expect([...barOrder()].sort()).toEqual([...BAR_IDS, "volume"].sort());
      }
    resetBar();
    moveInBar("shuffle", 99, shown());
    expect(shown().at(-1)).toBe("shuffle");
    moveInBar("shuffle", -5, shown());
    expect(prefs.value.barOrder, "the default order again is not stored").toEqual([]);
  });

  it("read an order of another version: no strangers, no doubles, new ones beside their neighbour", () => {
    prefs.value.barOrder = ["queue", "gone", "shuffle", "queue", "volume"];
    expect(barOrder()).toEqual(["queue", "room", "sleep", "fullscreen", "mini", "shuffle", "repeat", "volume", "eq", "lyrics", "phone"]);
    delete (prefs.value as { barOrder?: unknown }).barOrder;
    expect(barOrder()[0]).toBe("shuffle");
  });

  it("make room for the dragged row", () => {
    expect([dragTo(2, 0, 5, 40), dragTo(2, 19, 5, 40), dragTo(2, 21, 5, 40), dragTo(2, -500, 5, 40), dragTo(2, 500, 5, 40)]).toEqual([2, 2, 3, 0, 4]);
    expect([0, 1, 2, 3, 4].map((i) => stepAside(i, 1, 3, 40))).toEqual([0, 0, -40, -40, 0]);
    expect([0, 1, 2, 3, 4].map((i) => stepAside(i, 3, 1, 40))).toEqual([0, 40, 40, 0, 0]);
  });

  it("keep the space between buttons inside each, so that one leaves without a jerk", () => {
    const out = render(MiniPlayer, { props: { compact: false } }).body;
    for (const m of out.matchAll(/class="([^"]*)" data-bar-action/g)) expect(m[1]).toContain("pr-1");
    expect(out).not.toMatch(/data-no-seek[^>]*gap-/);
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

  it("are the phone's only place: the full-screen player has no button for it", () => {
    expect(fullscreen).not.toContain("ContinueButton");
    expect(fullscreen).toContain("beforeAbout: [{ label: sleepItemLabel()");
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

  it("are the same in Droplet Island: the listener's set, order and «⋯»", () => {
    expect(inBar(true)).toEqual(inBar());
    setQuick("queue", false);
    setQuick("eq", true);
    moveInBar("lyrics", 0, shown());
    expect(inBar(true)).toEqual(["lyrics", "shuffle", "repeat", "eq"]);
    const out = render(MiniPlayer, { props: { compact: true } }).body;
    expect(out).toContain("data-player-more");
    expect(out).not.toContain(`aria-label="${t.player.queue}"`);
  });

  it("have a switch each in the list that chooses, in the state of the choice", () => {
    setQuick("eq", true);
    const out = render(BarEditor).body;
    const rows = [...out.matchAll(/data-bar-row="(\w+)"/g)].map((m) => m[1]);
    expect(rows).toEqual(shown());
    const on = [...out.matchAll(/aria-checked="(\w+)"/g)].map((m) => m[1] === "true");
    expect(rows.filter((r) => r !== "volume").filter((_, i) => on[i])).toEqual(["shuffle", "repeat", "eq", "lyrics", "queue"]);
  });
});
