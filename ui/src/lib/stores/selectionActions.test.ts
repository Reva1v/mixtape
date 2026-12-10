import { beforeEach, describe, expect, it, vi } from "vitest";
import { invoke } from "$lib/ipc";
import { t } from "$lib/i18n";
import type { MixStartReport } from "$lib/ipc/bindings/MixStartReport";
import { toasts } from "./overlay.svelte";
import { downloads } from "./downloads.svelte";
import { playlistPicker } from "./playlistPicker.svelte";
import { Fixed, RangeStale } from "./paged.svelte";
import { selection } from "./selection.svelte";
import { RESOLVE_LIMIT } from "./selection";
import { mixBlocked, selectionActions } from "./selectionActions.svelte";

vi.mock("$lib/ipc", async (original) => ({
  ...(await original<typeof import("$lib/ipc")>()),
  invoke: vi.fn(),
}));

const blend = (over: Partial<MixStartReport> = {}): MixStartReport => ({
  seeds: 3,
  selected: 3,
  failed: 0,
  localOnly: false,
  outcome: "blend",
  ...over,
});

/** Answers the commands the actions use; `mix` is what `mix_start_seeds` says. */
function core(mix: MixStartReport | Error = blend()) {
  vi.mocked(invoke).mockImplementation(async (cmd: string) => {
    if (cmd === "mix_start_seeds") {
      if (mix instanceof Error) throw mix;
      return mix;
    }
    return null;
  });
}
const calls = (cmd: string) => vi.mocked(invoke).mock.calls.filter((c) => c[0] === cmd);

const owner = {};
const rows = (n: number) =>
  new Fixed<{ id: string }>(Array.from({ length: n }, (_, i) => ({ id: `t${i}` })));
const select = (r: Fixed<{ id: string }>, ...picked: number[]) =>
  picked.forEach((i) => selection.toggle(owner, r, i));

beforeEach(() => {
  vi.mocked(invoke).mockReset();
  toasts.list = [];
  selection.clear();
  playlistPicker.close();
  downloads.ready = false;
  downloads.account = { connected: false };
  core();
});

describe("the ids of an action", () => {
  it("come from the live selection in list order, whatever order they were picked in", async () => {
    const r = rows(10);
    select(r, 7, 2, 5);
    await selectionActions.run("queue");
    expect(calls("queue_add")).toEqual([
      ["queue_add", { trackIds: ["t2", "t5", "t7"], position: "end" }],
    ]);
  });

  it("are used as given when the caller has them, duplicates kept", async () => {
    await selectionActions.run("queue", ["a", "b", "a"]);
    expect(calls("queue_add")[0][1]).toEqual({ trackIds: ["a", "b", "a"], position: "end" });
  });

  it("two rows of the same track in a playlist stay two ids", async () => {
    const r = new Fixed<{ id: string }>([{ id: "x" }, { id: "y" }, { id: "x" }]);
    select(r, 0, 2);
    await selectionActions.run("next");
    expect(calls("queue_add")[0][1]).toEqual({ trackIds: ["x", "x"], position: "next" });
  });
});

describe("the actions", () => {
  it("play replaces the queue with the tracks, from the first", async () => {
    const r = rows(5);
    select(r, 1, 3);
    expect(await selectionActions.run("play")).toBe(true);
    expect(calls("play")).toEqual([
      ["play", { source: { kind: "tracks", trackIds: ["t1", "t3"] }, startIndex: 0 }],
    ]);
  });

  it("play next and add to queue say how many", async () => {
    await selectionActions.run("next", ["a", "b"]);
    await selectionActions.run("queue", ["a", "b", "c"]);
    expect(toasts.list.map((x) => x.text)).toEqual([
      t.selection.playsNext(2),
      t.selection.queued(3),
    ]);
    expect(calls("queue_add").map((c) => (c[1] as { position: string }).position)).toEqual([
      "next",
      "end",
    ]);
  });

  it("add to playlist opens the picker with the ids", async () => {
    await selectionActions.run("playlist", ["a", "b"]);
    expect(playlistPicker.trackIds).toEqual(["a", "b"]);
  });

  it("a mix of one track is a mix with one seed", async () => {
    core(blend({ seeds: 1, selected: 1 }));
    await selectionActions.run("mix", ["only"]);
    expect(calls("mix_start_seeds")).toEqual([["mix_start_seeds", { trackIds: ["only"] }]]);
  });

  it("a mix sends every selected id: the core spreads them, not the UI", async () => {
    const ids = Array.from({ length: 7 }, (_, i) => `t${i}`);
    core(blend({ seeds: 5, selected: 7 }));
    await selectionActions.run("mix", ids);
    expect(calls("mix_start_seeds")[0][1]).toEqual({ trackIds: ids });
    expect(toasts.list.map((x) => x.text)).toContain(t.selection.mixToast.spread(5, 7));
  });
});

describe("the selection afterwards", () => {
  it("is cleared once the action is done", async () => {
    const r = rows(4);
    select(r, 0, 1);
    await selectionActions.run("play");
    expect(selection.size).toBe(0);
  });

  it("is kept for the playlist picker, which can still be cancelled", async () => {
    const r = rows(4);
    select(r, 0, 1);
    await selectionActions.run("playlist");
    expect(selection.size).toBe(2);
  });

  it("is kept when the action fails, so it can be tried again", async () => {
    const r = rows(4);
    select(r, 0, 1);
    vi.mocked(invoke).mockRejectedValue(new Error("boom"));
    expect(await selectionActions.run("queue")).toBe(false);
    expect(selection.size).toBe(2);
    expect(toasts.list.map((x) => x.text)).toEqual(["boom"]);
  });

  it("is kept when the mix fails to start", async () => {
    const r = rows(4);
    select(r, 0, 1);
    core(new Error("no network"));
    expect(await selectionActions.run("mix")).toBe(false);
    expect(selection.size).toBe(2);
    expect(toasts.list.map((x) => x.text)).toContain("no network");
  });

  it("is cleared after a mix that only plays the seeds: that is an answer, not an error", async () => {
    const r = rows(4);
    select(r, 0, 1);
    core({
      seeds: 2,
      selected: 2,
      failed: 0,
      localOnly: false,
      outcome: "seedsOnly",
      reason: "offline",
    });
    expect(await selectionActions.run("mix")).toBe(true);
    expect(selection.size).toBe(0);
    expect(toasts.list.map((x) => x.text)).toContain(t.selection.mixToast.offline);
  });
});

describe("a selection that cannot be resolved", () => {
  it("over the limit: says so and keeps the selection", async () => {
    const r = rows(RESOLVE_LIMIT + 1);
    selection.selectAll(owner, r);
    expect(await selectionActions.run("play")).toBe(false);
    expect(toasts.list.map((x) => x.text)).toEqual([t.selection.tooMany(RESOLVE_LIMIT)]);
    expect(selection.size).toBe(RESOLVE_LIMIT + 1);
    expect(calls("play")).toEqual([]);
  });

  it("a row that is gone: says so and drops the selection, nothing to retry", async () => {
    const r = {
      count: 3,
      epoch: 0,
      get: (i: number) => (i === 1 ? undefined : { id: `t${i}` }),
    };
    selection.toggle(owner, r, 1);
    selection.toggle(owner, r, 2);
    expect(await selectionActions.run("queue")).toBe(false);
    expect(toasts.list.map((x) => x.text)).toEqual([t.selection.rowMissing]);
    expect(selection.size).toBe(0);
  });

  it("a list reset while its rows load: nothing happens, no toast", async () => {
    const r = {
      count: 3,
      epoch: 0,
      get: () => undefined,
      range: () => Promise.reject(new RangeStale()),
    };
    selection.toggle(owner, r, 0);
    expect(await selectionActions.run("play")).toBe(false);
    expect(toasts.list).toEqual([]);
    expect(calls("play")).toEqual([]);
  });

  it("an empty answer does nothing", async () => {
    expect(await selectionActions.run("play")).toBe(false);
    expect(invoke).not.toHaveBeenCalled();
  });
});

describe("one action at a time", () => {
  it("is busy while the ids load, and a second click is ignored", async () => {
    let release!: (ids: string[]) => void;
    const slow = new Promise<string[]>((r) => (release = r));
    const first = selectionActions.run("queue", () => slow);
    expect(selectionActions.busy).toBe("queue");
    expect(await selectionActions.run("play", ["a"])).toBe(false);
    release(["a", "b"]);
    expect(await first).toBe(true);
    expect(selectionActions.busy).toBeNull();
    expect(calls("queue_add")).toHaveLength(1);
    expect(calls("play")).toEqual([]);
  });

  it("is free again after a failure", async () => {
    await selectionActions.run("queue", () => Promise.reject(new Error("x")));
    expect(selectionActions.busy).toBeNull();
  });
});

describe("mixBlocked", () => {
  it("blocks only a core that answered «no account»", () => {
    expect(mixBlocked()).toBe(false); // not answered yet
    downloads.ready = true;
    expect(mixBlocked()).toBe(true);
    downloads.account = { connected: true };
    expect(mixBlocked()).toBe(false);
  });
});
