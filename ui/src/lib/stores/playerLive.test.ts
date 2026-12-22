import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { invoke } from "$lib/ipc";
import { t } from "$lib/i18n";
import { player } from "./player.svelte";
import { toasts } from "./overlay.svelte";
import { handleHotkey } from "./hotkeys";
import type { PlaybackState } from "$lib/ipc/bindings/PlaybackState";

const ipc = vi.hoisted(() => ({
  channel: null as null | { onmessage: (s: unknown) => void },
  events: new Map<string, (payload: unknown) => void>(),
}));

vi.mock("$lib/ipc", async (original) => ({
  ...(await original<typeof import("$lib/ipc")>()),
  Channel: class {
    onmessage = (_: unknown) => {};
    constructor() {
      ipc.channel = this;
    }
  },
  invoke: vi.fn(() => Promise.resolve(null)),
  on: vi.fn((name: string, handler: (payload: unknown) => void) => {
    ipc.events.set(name, handler);
    return Promise.resolve(() => {});
  }),
}));

const state = (over: Partial<PlaybackState> = {}): PlaybackState => ({
  trackId: "live0000001",
  status: "playing",
  positionMs: 5_000,
  durationMs: 0,
  volume: 0.8,
  repeat: "off",
  shuffle: false,
  timestampMs: 0,
  ...over,
});

const seeks = () => vi.mocked(invoke).mock.calls.filter(([cmd]) => cmd === "player_seek");
const key = (code: string) =>
  handleHotkey({ code, key: "", ctrlKey: false, metaKey: false, shiftKey: false, altKey: false, target: null } as never);
const SEEK_KEYS = ["ArrowRight", "ArrowLeft", "Semicolon", "KeyJ", "Digit0", "Digit5", "Digit9"];

beforeEach(() => {
  vi.mocked(invoke).mockClear();
  toasts.list = [];
});

afterEach(() => {
  vi.restoreAllMocks();
  Object.assign(player.state, state({ status: "idle", trackId: undefined, positionMs: 0 }), { live: false });
});

describe("the player store and a live broadcast", () => {
  it("mirrors `live` and reads a state without the key as false", async () => {
    await player.init();
    ipc.channel!.onmessage(state({ live: true }));
    expect(player.state.live).toBe(true);
    ipc.channel!.onmessage(state());
    expect(player.state.live).toBe(false);
  });

  it("says so when the broadcast ends", async () => {
    await player.init();
    ipc.events.get("live:ended")!("live0000001");
    expect(toasts.list.map((x) => x.text)).toEqual([t.playerToasts.liveEnded]);
  });

  it("ignores seek and scrub while live, and takes them otherwise", async () => {
    Object.assign(player.state, state({ live: true }));
    await player.seek(10_000);
    await player.scrubTo(10_000);
    expect(seeks()).toHaveLength(0);
    expect(player.state.positionMs).toBe(5_000);
    player.state.live = false;
    player.state.durationMs = 200_000;
    await player.scrubTo(10_000);
    expect(seeks()).toHaveLength(1);
  });

  it("knows the playing track best, and takes the row's mark for any other", () => {
    Object.assign(player.state, state({ live: false }));
    expect(player.isLive("live0000001", true)).toBe(false); // was live, now a normal video
    expect(player.isLive("other000001", true)).toBe(true);
    expect(player.isLive("other000001")).toBe(false);
    player.state.live = true;
    expect(player.isLive("live0000001")).toBe(true);
    expect(player.isLive("other000001")).toBe(false);
  });
});

describe("seek hotkeys", () => {
  it("do nothing while live, even if a duration is left over", () => {
    const scrub = vi.spyOn(player, "scrubTo");
    const seek = vi.spyOn(player, "seek");
    Object.assign(player.state, state({ live: true, durationMs: 200_000 }));
    for (const code of SEEK_KEYS) key(code);
    expect(scrub).not.toHaveBeenCalled();
    expect(seek).not.toHaveBeenCalled();
  });

  it("seek in a track", () => {
    Object.assign(player.state, state({ live: false, durationMs: 200_000 }));
    for (const code of SEEK_KEYS) key(code);
    expect(seeks()).toHaveLength(SEEK_KEYS.length);
  });
});
