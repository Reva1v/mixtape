import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { Track } from "$lib/ipc/bindings/Track";
import { invoke } from "$lib/ipc";
import { t } from "$lib/i18n";
import { player } from "$lib/stores/player.svelte";
import { audioVersions } from "$lib/stores/audioVersions.svelte";
import { toasts, type MenuItem } from "$lib/stores/overlay.svelte";
import { unplayable } from "$lib/stores/unplayable.svelte";
import { downloads } from "$lib/stores/downloads.svelte";
import { playlistPicker } from "$lib/stores/playlistPicker.svelte";
import { selection } from "$lib/stores/selection.svelte";
import { selectionActions } from "$lib/stores/selectionActions.svelte";
import { Fixed } from "$lib/stores/paged.svelte";
import { layout } from "$lib/stores/layout.svelte";
import { router } from "$lib/stores/router.svelte";
import { UNDO_MS, canRemove, removeFromLibrary, selectionMenu, trackMenu, versionSwitch } from "./trackMenu";

vi.mock("$lib/ipc", async (original) => ({
  ...(await original<typeof import("$lib/ipc")>()),
  invoke: vi.fn(),
}));

const track = (over: Partial<Track> = {}): Track =>
  ({
    id: "aaaaaaaaaaa",
    title: "Song",
    artists: [],
    durationMs: 200_000,
    state: "remote",
    liked: false,
    ...over,
  }) as Track;

type Item = Exclude<MenuItem, "separator">;
const items = (menu: MenuItem[]): Item[] => menu.filter((i): i is Item => i !== "separator");
const item = (menu: MenuItem[], label: string) => items(menu).find((i) => i.label === label);

beforeEach(() => {
  vi.mocked(invoke).mockReset();
  toasts.list = [];
  audioVersions.set([]);
});

describe("canRemove", () => {
  it("is for downloaded and broken tracks", () => {
    expect(canRemove(track({ state: "downloaded" }))).toBe(true);
    expect(canRemove(track({ state: "broken" }))).toBe(true);
  });
  it("is not for tracks that are not in the library as files", () => {
    expect(canRemove(track({ state: "remote" }))).toBe(false);
    expect(canRemove(track({ state: "cached" }))).toBe(false);
  });
  it("is not for local imports", () => {
    expect(canRemove(track({ id: "local0000000001", state: "downloaded" }))).toBe(false);
    expect(canRemove(track({ id: "local0000000001", state: "broken" }))).toBe(false);
  });
});

describe("what the full-screen player adds", () => {
  it("stands right before «About the track», with no separator of its own", () => {
    const sleep: MenuItem = { label: "Sleep", icon: (() => {}) as never, action: () => {} };
    const plain = trackMenu(track());
    const menu = trackMenu(track(), { beforeAbout: [sleep] });
    const at = menu.indexOf(sleep);
    expect(menu[at + 1]).toMatchObject({ label: t.related.title });
    expect(menu[at - 1]).toMatchObject({ label: t.track.openArtist });
    expect(menu.length).toBe(plain.length + 1);
  });
});

describe("the remove item", () => {
  it("is active for a downloaded track", () => {
    const remove = item(trackMenu(track({ state: "downloaded" })), t.track.remove)!;
    expect(remove.disabled).toBe(false);
    expect(remove.danger).toBe(true);
  });

  it("is active for a broken track", () => {
    expect(item(trackMenu(track({ state: "broken" })), t.track.remove)!.disabled).toBe(false);
  });

  it("is inactive for a local import", () => {
    const menu = trackMenu(track({ id: "local0000000001", state: "downloaded" }));
    expect(item(menu, t.track.remove)!.disabled).toBe(true);
  });

  it("is replaced by Download for a remote track", () => {
    const menu = trackMenu(track({ state: "remote" }));
    expect(item(menu, t.track.remove)).toBeUndefined();
    expect(item(menu, t.track.download)).toBeDefined();
  });

  it("offers Download for a remote track that YouTube plays", () => {
    const menu = trackMenu(track({ state: "remote" }));
    expect(item(menu, t.track.download)!.disabled).toBeFalsy();
  });

  it("disables Download for a track YouTube refuses (the mark from the list)", () => {
    const menu = trackMenu(track({ state: "remote", unplayable: { kind: "copyright", reason: "x" } }));
    expect(item(menu, t.track.download)!.disabled).toBe(true);
    expect(item(menu, t.track.mix)).toBeDefined();
  });

  it("follows a mark that arrives, and clears, after the list loaded", () => {
    const id = "mmmmmmmmmmm";
    expect(item(trackMenu(track({ id })), t.track.download)!.disabled).toBeFalsy();
    unplayable.apply({ trackId: id, unplayable: { kind: "region", reason: "" } });
    expect(item(trackMenu(track({ id })), t.track.download)!.disabled).toBe(true);
    unplayable.apply({ trackId: id });
    expect(item(trackMenu(track({ id, unplayable: { kind: "region", reason: "" } })), t.track.download)!.disabled).toBeFalsy();
  });

  it("does not disable the menu of a track with a file whatever its mark says", () => {
    const menu = trackMenu(track({ state: "downloaded", unplayable: { kind: "removed", reason: "" } }));
    expect(item(menu, t.track.remove)!.disabled).toBe(false);
  });

  it("calls library_remove and offers Undo for the length of the undo window", async () => {
    vi.mocked(invoke).mockResolvedValue(true);
    item(trackMenu(track({ state: "downloaded" })), t.track.remove)!.action();
    await vi.waitFor(() => expect(toasts.list).toHaveLength(1));
    expect(invoke).toHaveBeenCalledWith("library_remove", { id: "aaaaaaaaaaa" });
    expect(toasts.list[0].text).toBe(t.trackMenu.removed);
    expect(toasts.list[0].action?.label).toBe(t.common.undo);
    expect(UNDO_MS).toBe(8000);
  });

  it("offers no Undo when no file could be kept", async () => {
    vi.mocked(invoke).mockResolvedValue(false);
    await removeFromLibrary(track({ state: "broken" }));
    expect(toasts.list[0].text).toBe(t.trackMenu.removed);
    expect(toasts.list[0].action).toBeUndefined();
  });

  it("shows an error and no Undo when the removal fails", async () => {
    vi.mocked(invoke).mockRejectedValue(new Error("disk is busy"));
    await removeFromLibrary(track({ state: "downloaded" }));
    expect(toasts.list).toHaveLength(1);
    expect(toasts.list[0].level).toBe("error");
    expect(toasts.list[0].text).toBe("disk is busy");
    expect(toasts.list[0].action).toBeUndefined();
  });

  it("falls back to its own message for an error with no text", async () => {
    vi.mocked(invoke).mockRejectedValue("nope");
    await removeFromLibrary(track({ state: "downloaded" }));
    expect(toasts.list[0].text).toBe(t.trackMenu.removeFailed);
  });
});

describe("Undo", () => {
  it("calls library_restore for the same track", async () => {
    vi.mocked(invoke).mockResolvedValueOnce(true).mockResolvedValueOnce(true);
    await removeFromLibrary(track({ state: "downloaded" }));
    toasts.list[0].action!.run();
    await vi.waitFor(() => expect(invoke).toHaveBeenCalledTimes(2));
    expect(invoke).toHaveBeenLastCalledWith("library_restore", { id: "aaaaaaaaaaa" });
    expect(toasts.list.filter((x) => x.level === "error")).toHaveLength(0);
  });

  it("says it is too late when the core cannot restore", async () => {
    vi.mocked(invoke).mockResolvedValueOnce(true).mockResolvedValueOnce(false);
    await removeFromLibrary(track({ state: "downloaded" }));
    toasts.list[0].action!.run();
    await vi.waitFor(() =>
      expect(toasts.list.some((x) => x.text === t.trackMenu.restoreExpired)).toBe(true),
    );
    expect(toasts.list.find((x) => x.text === t.trackMenu.restoreExpired)!.level).toBe("error");
  });

  it("shows the error when the restore call itself fails", async () => {
    vi.mocked(invoke).mockResolvedValueOnce(true).mockRejectedValueOnce(new Error("x"));
    await removeFromLibrary(track({ state: "downloaded" }));
    toasts.list[0].action!.run();
    await vi.waitFor(() => expect(toasts.list.some((x) => x.text === "x" && x.level === "error")).toBe(true));
  });
});

describe("the version switch", () => {
  it("offers nothing for a track with no audio version", () => {
    const menu = trackMenu(track());
    expect(item(menu, t.track.useClip)).toBeUndefined();
    expect(item(menu, t.track.useAudio)).toBeUndefined();
    expect(versionSwitch(undefined)).toBeNull();
  });

  it("offers the music video for a track that plays its audio version", () => {
    audioVersions.set([["aaaaaaaaaaa", "audio"]]);
    const menu = trackMenu(track());
    expect(item(menu, t.track.useClip)).toBeDefined();
    expect(item(menu, t.track.useAudio)).toBeUndefined();
    expect(versionSwitch("audio")).toEqual({ to: "clip", label: t.track.useClip });
  });

  it("offers the audio version for a track switched to the clip", () => {
    audioVersions.set([["aaaaaaaaaaa", "clip"]]);
    const menu = trackMenu(track());
    expect(item(menu, t.track.useAudio)).toBeDefined();
    expect(item(menu, t.track.useClip)).toBeUndefined();
    expect(versionSwitch("clip")).toEqual({ to: "audio", label: t.track.useAudio });
  });

  it("is per track", () => {
    audioVersions.set([["bbbbbbbbbbb", "audio"]]);
    expect(item(trackMenu(track()), t.track.useClip)).toBeUndefined();
    expect(item(trackMenu(track({ id: "bbbbbbbbbbb" })), t.track.useClip)).toBeDefined();
  });

  it("calls track_set_audio_version with the other version", async () => {
    vi.mocked(invoke).mockResolvedValue(null);
    audioVersions.set([["aaaaaaaaaaa", "audio"]]);
    item(trackMenu(track()), t.track.useClip)!.action();
    await vi.waitFor(() => expect(toasts.list).toHaveLength(1));
    expect(invoke).toHaveBeenCalledWith("track_set_audio_version", {
      id: "aaaaaaaaaaa",
      version: "clip",
    });
    expect(toasts.list[0].text).toBe(t.trackMenu.usingClip);
  });

  it("shows an error when the switch fails", async () => {
    vi.mocked(invoke).mockRejectedValue(new Error("db is locked"));
    audioVersions.set([["aaaaaaaaaaa", "clip"]]);
    item(trackMenu(track()), t.track.useAudio)!.action();
    await vi.waitFor(() => expect(toasts.list).toHaveLength(1));
    expect(toasts.list[0]).toMatchObject({ text: "db is locked", level: "error" });
  });
});

describe("the audioVersions store", () => {
  it("keeps only what the core last said", () => {
    audioVersions.set([
      ["a", "audio"],
      ["b", "clip"],
    ]);
    expect(audioVersions.of("a")).toBe("audio");
    expect(audioVersions.of("b")).toBe("clip");
    audioVersions.set([["b", "audio"]]);
    expect(audioVersions.of("a")).toBeUndefined();
    expect(audioVersions.of("b")).toBe("audio");
    expect(audioVersions.of("never")).toBeUndefined();
  });

  it("loads from audio_versions and survives a failing core", async () => {
    vi.mocked(invoke).mockResolvedValueOnce([["z", "clip"]]);
    await audioVersions.load();
    expect(audioVersions.of("z")).toBe("clip");
    vi.mocked(invoke).mockRejectedValueOnce(new Error("no core"));
    await audioVersions.load();
    expect(audioVersions.of("z")).toBe("clip");
  });
});

describe("the menu of a selection", () => {
  const names = () => [t.selection.mix, t.selection.play, t.selection.playNext, t.selection.addToQueue, t.selection.addToPlaylist];
  const calls = (cmd: string) => vi.mocked(invoke).mock.calls.filter((c) => c[0] === cmd);
  // One action runs at a time: the next one is only accepted once the previous has finished.
  const idle = () => vi.waitFor(() => expect(selectionActions.busy).toBeNull());

  beforeEach(() => {
    selection.clear();
    playlistPicker.close();
    downloads.ready = false;
    downloads.account = { connected: true };
    vi.mocked(invoke).mockImplementation(async (cmd: string) =>
      cmd === "mix_start_seeds" ? { seeds: 3, selected: 3, failed: 0, localOnly: false, outcome: "blend" } : null,
    );
  });

  it("has the mix and the four plain actions, and none of a single track's", () => {
    const menu = selectionMenu(["a", "b"]);
    expect(items(menu).map((i) => i.label)).toEqual(names());
    expect(item(menu, t.track.like)).toBeUndefined();
    expect(item(menu, t.track.remove)).toBeUndefined();
  });

  it("sends the ids in the order given, for every action", async () => {
    const ids = ["a", "b", "c"];
    item(selectionMenu(ids), t.selection.play)!.action();
    await vi.waitFor(() => expect(calls("play")).toHaveLength(1));
    expect(calls("play")[0][1]).toEqual({ source: { kind: "tracks", trackIds: ids }, startIndex: 0 });
    await idle();

    item(selectionMenu(ids), t.selection.playNext)!.action();
    await vi.waitFor(() => expect(calls("queue_add")).toHaveLength(1));
    expect(calls("queue_add")[0][1]).toEqual({ trackIds: ids, position: "next" });
    await idle();

    item(selectionMenu(ids), t.selection.addToQueue)!.action();
    await vi.waitFor(() => expect(calls("queue_add")).toHaveLength(2));
    expect(calls("queue_add")[1][1]).toEqual({ trackIds: ids, position: "end" });
    await idle();

    item(selectionMenu(ids), t.selection.mix)!.action();
    await vi.waitFor(() => expect(calls("mix_start_seeds")).toHaveLength(1));
    expect(calls("mix_start_seeds")[0][1]).toEqual({ trackIds: ids });
  });

  it("keeps duplicates for the queue", async () => {
    item(selectionMenu(["a", "a", "b"]), t.selection.addToQueue)!.action();
    await vi.waitFor(() => expect(calls("queue_add")).toHaveLength(1));
    expect(calls("queue_add")[0][1]).toEqual({ trackIds: ["a", "a", "b"], position: "end" });
  });

  it("opens the playlist picker with the ids", async () => {
    item(selectionMenu(["a", "b"]), t.selection.addToPlaylist)!.action();
    await vi.waitFor(() => expect(playlistPicker.trackIds).toEqual(["a", "b"]));
  });

  it("a mix of a single id is a mix with one seed", async () => {
    item(selectionMenu(["a"]), t.selection.mix)!.action();
    await vi.waitFor(() => expect(calls("mix_start_seeds")).toHaveLength(1));
    expect(calls("mix_start_seeds")[0][1]).toEqual({ trackIds: ["a"] });
  });

  it("without ids it acts on the live selection, resolved when the item is chosen", async () => {
    const rows = new Fixed<{ id: string }>(["x", "y", "z", "w"].map((id) => ({ id })));
    const owner = {};
    selection.toggle(owner, rows, 3);
    selection.toggle(owner, rows, 1);
    const menu = selectionMenu();
    // The selection changes after the menu opened; the menu acts on what is selected when chosen.
    selection.toggle(owner, rows, 0);
    item(menu, t.selection.addToQueue)!.action();
    await vi.waitFor(() => expect(calls("queue_add")).toHaveLength(1));
    expect(calls("queue_add")[0][1]).toEqual({ trackIds: ["x", "y", "w"], position: "end" });
    expect(selection.size).toBe(0);
  });

  it("disables only the mix without an account", () => {
    downloads.ready = true;
    downloads.account = { connected: false };
    const menu = selectionMenu(["a", "b"]);
    expect(item(menu, t.selection.mix)!.disabled).toBe(true);
    expect(item(menu, t.selection.play)!.disabled).toBeFalsy();
  });
});

describe("a live broadcast's menu", () => {
  const labels = (menu: MenuItem[]) => menu.map((i) => (i === "separator" ? "-" : i.label));
  afterEach(() => Object.assign(player.state, { live: false, trackId: undefined }));

  it("has no «Download» and no separator left hanging; the rest is unchanged", () => {
    const live = labels(trackMenu(track(), { live: true }));
    const file = labels(trackMenu(track()));
    expect(file.slice(-2)).toEqual(["-", t.track.download]);
    expect(live).toEqual(file.slice(0, -2));
  });

  it("is told by the player for the playing track, whatever opened the menu", () => {
    Object.assign(player.state, { live: true, trackId: track().id });
    expect(item(trackMenu(track()), t.track.download)).toBeUndefined();
    expect(item(trackMenu(track({ id: "bbbbbbbbbbb" })), t.track.download)).toBeDefined();
  });

  it("offers «Download» again when the playing track turned out to be a normal video", () => {
    Object.assign(player.state, { live: false, trackId: track().id });
    expect(item(trackMenu(track(), { live: true }), t.track.download)).toBeDefined();
  });

  it("keeps «Remove» for a track that has a file", () => {
    expect(item(trackMenu(track({ state: "downloaded" }), { live: true }), t.track.remove)).toBeDefined();
  });
});

describe("«About the track» in a song's menu (specs/016)", () => {
  const labels = (menu: MenuItem[]) => items(menu).map((i) => i.label);
  const about = (menu: MenuItem[]) => item(menu, t.related.title)!;

  it("follows «Go to artist», with «Start mix» still first", () => {
    const all = labels(trackMenu(track()));
    expect(all[0]).toBe(t.track.mix);
    expect(all[all.indexOf(t.track.openArtist) + 1]).toBe(t.related.title);
  });

  it("is disabled for a file, SoundCloud and Bandcamp", () => {
    for (const id of ["local0000000001", "sc0123456789abcdef", "bc0123456789abcdef"])
      expect(about(trackMenu(track({ id }))).disabled).toBe(true);
    expect(about(trackMenu(track())).disabled).toBe(false);
  });

  it("is offered for a broadcast and for a track YouTube will not play", () => {
    expect(about(trackMenu(track(), { live: true })).disabled).toBe(false);
    expect(about(trackMenu(track({ unplayable: { kind: "region", reason: "no" } }))).disabled).toBe(false);
  });

  it("closes the full-screen player and opens the song's page", () => {
    layout.fullscreen = true;
    about(trackMenu(track({ artists: [{ name: "One" }, { name: "Two" }], coverKey: "k" }))).action();
    expect(layout.fullscreen).toBe(false);
    expect(router.current).toEqual({ name: "about", id: "aaaaaaaaaaa", title: "Song", artist: "One, Two", coverKey: "k" });
    router.current = { name: "home" };
  });
});
