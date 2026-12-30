import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { invoke, IpcError } from "$lib/ipc";
import { t } from "$lib/i18n";
import { downloads } from "$lib/stores/downloads.svelte";
import { toasts, type MenuItem } from "$lib/stores/overlay.svelte";
import { player } from "$lib/stores/player.svelte";
import { playlistPicker } from "$lib/stores/playlistPicker.svelte";
import { room } from "$lib/stores/room.svelte";
import { router } from "$lib/stores/router.svelte";
import { mixRow, playRow, queueRow, relatedMenu } from "./relatedActions";

vi.mock("$lib/ipc", async (original) => ({
  ...(await original<typeof import("$lib/ipc")>()),
  invoke: vi.fn(),
}));

const A = "aaaaaaaaaaa";
const B = "bbbbbbbbbbb";
const song = { id: A, title: "Song", artist: "Band", coverKey: "k" };

/** What the core was asked, in order. */
const asked = () => vi.mocked(invoke).mock.calls.map(([cmd]) => cmd);
const argsOf = (cmd: string) => vi.mocked(invoke).mock.calls.filter(([c]) => c === cmd).map(([, a]) => a);
const texts = () => toasts.list.map((x) => x.text);
const settle = () => new Promise((r) => setTimeout(r));

type Report = { outcome: string; reason?: string; seeds: number; selected: number; failed: number; localOnly: boolean };
const blend: Report = { outcome: "blend", seeds: 1, selected: 1, failed: 0, localOnly: false };

function core(report: Report = blend) {
  vi.mocked(invoke).mockImplementation(async (cmd, args) => {
    if (cmd === "link_track") return { id: (args as { id: string }).id };
    if (cmd === "mix_start_seeds") return report;
    return null;
  });
}

beforeEach(() => {
  vi.mocked(invoke).mockReset();
  core();
  toasts.list = [];
  downloads.account = { connected: true };
  player.state.trackId = undefined;
  player.state.status = "idle";
});
afterEach(() => vi.restoreAllMocks());

describe("a click on a song", () => {
  it("reads the song before any player call, then starts it with its mix", async () => {
    await playRow(A);
    expect(asked()).toEqual(["link_track", "mix_start_seeds"]);
    expect(argsOf("mix_start_seeds")).toEqual([{ trackIds: [A] }]);
  });

  it("says why in a toast and calls no player when the song cannot be read", async () => {
    vi.mocked(invoke).mockRejectedValueOnce(new IpcError("network", "no network"));
    await playRow(A);
    expect(asked()).toEqual(["link_track"]);
    expect(texts()).toEqual(["no network"]);
  });

  it("has words of its own when the failure brings none, or is no error at all", async () => {
    vi.mocked(invoke).mockRejectedValueOnce(new Error(""));
    await playRow(A);
    expect(texts()).toEqual([t.trackMenu.failed]);
    toasts.list = [];
    vi.mocked(invoke).mockRejectedValueOnce({ message: "raw" });
    await playRow(B);
    expect(texts()).toEqual([t.trackMenu.failed]);
  });

  it("is done with the playing song only when the player has answered", async () => {
    let answer!: (v: unknown) => void;
    vi.mocked(invoke).mockImplementationOnce(() => new Promise((r) => (answer = r)));
    player.state.trackId = A;
    let done = false;
    const click = playRow(A).then(() => (done = true));
    await settle();
    expect(done).toBe(false);
    answer(null);
    await click;
  });

  it("plays only the last of two quick clicks, also when the first answers later", async () => {
    let first!: (v: unknown) => void;
    vi.mocked(invoke).mockImplementationOnce(() => new Promise((r) => (first = r)));
    const slow = playRow(A);
    await playRow(B);
    first({ id: A });
    await slow;
    expect(argsOf("mix_start_seeds")).toEqual([{ trackIds: [B] }]);
  });

  it("pauses and resumes the playing song, and cancels a pick still on its way", async () => {
    let first!: (v: unknown) => void;
    vi.mocked(invoke).mockImplementationOnce(() => new Promise((r) => (first = r)));
    const slow = playRow(B);
    player.state.trackId = A;
    await playRow(A);
    first({ id: B });
    await slow;
    expect(asked()).toEqual(["link_track", "player_toggle"]);
  });

  it("is a plain play request from a guest in a room, never a mix", async () => {
    vi.spyOn(room, "guest", "get").mockReturnValue(true);
    await playRow(A);
    expect(asked()).toEqual(["link_track", "play"]);
    expect(argsOf("play")).toEqual([{ source: { kind: "tracks", trackIds: [A] }, startIndex: 0 }]);
  });

  it("is silent without an account: the song just plays", async () => {
    downloads.account = { connected: false };
    core({ ...blend, outcome: "seedsOnly", reason: "noAccount" });
    await playRow(A);
    await playRow(B);
    expect(asked()).toEqual(["link_track", "mix_start_seeds", "link_track", "mix_start_seeds"]);
    expect(toasts.list).toEqual([]);
  });

  it("without an account still says it when there is no network", async () => {
    downloads.account = { connected: false };
    core({ ...blend, outcome: "seedsOnly", reason: "offline" });
    await playRow(A);
    expect(texts()).toEqual([t.selection.mixToast.offline]);
  });

  it("with an account says why there is no mix", async () => {
    core({ ...blend, outcome: "seedsOnly", reason: "noRadio" });
    await playRow(A);
    expect(texts()).toContain(t.selection.mixToast.noRadio);
  });
});

describe("the queue button", () => {
  it("reads the song, adds it to the end and says so", async () => {
    await queueRow(A);
    expect(asked()).toEqual(["link_track", "queue_add"]);
    expect(argsOf("queue_add")).toEqual([{ trackIds: [A], position: "end" }]);
    expect(texts()).toEqual([t.trackMenu.queued]);
  });

  it("says it failed when the queue refuses", async () => {
    vi.mocked(invoke).mockImplementation(async (cmd) => {
      if (cmd === "queue_add") throw new IpcError("invalid", "not now");
      return { id: A };
    });
    await queueRow(A);
    expect(texts()).toEqual(["not now"]);
  });
});

type Item = Exclude<MenuItem, "separator">;
const items = (menu: MenuItem[]) => menu.filter((i): i is Item => i !== "separator");
const run = async (label: string) => {
  items(relatedMenu(song)).find((i) => i.label === label)!.action();
  await settle();
};

describe("a song's menu on the page", () => {
  it("has «Start mix» first, then the queue, playlist, «About the track» and share", () => {
    expect(items(relatedMenu(song)).map((i) => i.label)).toEqual([
      t.track.mix,
      t.track.playNext,
      t.track.addToQueue,
      t.track.addToPlaylist,
      t.related.title,
      t.share.track,
    ]);
    expect(relatedMenu(song)[1]).toBe("separator");
  });

  it("reads the song before the mix, «play next» and the playlist", async () => {
    await run(t.track.mix);
    expect(asked()).toEqual(["link_track", "mix_start"]);
    vi.mocked(invoke).mockClear();
    await run(t.track.playNext);
    expect(argsOf("queue_add")).toEqual([{ trackIds: [A], position: "next" }]);
    expect(asked()[0]).toBe("link_track");
    const open = vi.spyOn(playlistPicker, "open").mockImplementation(() => {});
    await run(t.track.addToPlaylist);
    expect(open).toHaveBeenCalledWith([A]);
  });

  it("goes to the song's own page with its header", async () => {
    await run(t.related.title);
    expect(router.current).toEqual({ name: "about", id: A, title: "Song", artist: "Band", coverKey: "k" });
    router.current = { name: "home" };
  });

  it("starts no mix over a later click", async () => {
    let first!: (v: unknown) => void;
    vi.mocked(invoke).mockImplementationOnce(() => new Promise((r) => (first = r)));
    const slow = mixRow(A);
    await playRow(B);
    first({ id: A });
    await slow;
    expect(asked()).not.toContain("mix_start");
  });
});
