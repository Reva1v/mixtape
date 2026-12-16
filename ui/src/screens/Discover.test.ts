import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { render } from "svelte/server";
import { invoke } from "$lib/ipc";
import * as core from "$lib/ipc/discover";
import type { Card, Round, Summary } from "$lib/ipc/discover";
import type { Track } from "$lib/ipc/bindings/Track";
import { t } from "$lib/i18n";
import { discover } from "$lib/stores/discover.svelte";
import { keyAction } from "$lib/stores/discoverDeck";
import { net } from "$lib/stores/net.svelte";
import Discover from "./Discover.svelte";

// The screen is rendered on the server (this repo's component tests have no DOM) while the real
// store runs against a fake core: the same events the screen would raise go through `discover`,
// and each state is read back from the markup. Keys are answered by the same `keyAction` the
// screen's capture listener uses. `$lib/ipc/discover` is faked whole and `invoke` is a spy that
// must stay silent: nothing here can reach the player, so no sound and no window.
vi.mock("$lib/ipc", async (original) => ({
  ...(await original<typeof import("$lib/ipc")>()),
  invoke: vi.fn(),
}));
vi.mock("$lib/ipc/discover", async (original) => {
  const real = await original<typeof import("$lib/ipc/discover")>();
  const quiet = () => vi.fn(async () => () => {});
  return {
    ...real,
    discoverStatus: vi.fn(),
    discoverStart: vi.fn(),
    discoverPlay: vi.fn(),
    discoverReplay: vi.fn(),
    discoverFull: vi.fn(),
    discoverJudge: vi.fn(),
    discoverUndo: vi.fn(),
    discoverEnd: vi.fn(),
    discoverClose: vi.fn(),
    discoverPlayFinds: vi.fn(),
    discoverMixFinds: vi.fn(),
    onDiscoverPreview: quiet(),
    onDiscoverReplace: quiet(),
    onDiscoverEnded: quiet(),
  };
});

const track = (n: number): Track => ({
  id: `trk${n}`.padEnd(11, "x"),
  title: `Song ${n}`,
  artists: [{ name: `Artist ${n}` }],
  durationMs: 200_000,
  state: "remote",
  liked: false,
  myPlays: 0,
});
const card = (n: number): Card => ({
  track: track(n),
  reason: { kind: "forYou" },
  startMs: 60_000,
  lenMs: 30_000,
});
const round: Round = {
  id: "r1",
  cards: [card(0), card(1), card(2)],
  short: false,
  emptyHistory: false,
};
const summary: Summary = { finds: [track(0)], judged: 1, total: 1, playlistId: "finds", short: false };

const html = () => render(Discover).body;
/** Lets every promise the store chained settle. */
const flush = () => new Promise((r) => setTimeout(r, 0));
const key = (code: string) => ({ code, typing: false, covered: false });
/** What the screen's key listener does with a key press. */
function press(code: string) {
  const action = keyAction(key(code), discover.deck);
  if (action) discover.act(action);
  return action;
}

beforeEach(async () => {
  vi.mocked(invoke).mockReset();
  vi.mocked(core.discoverStatus).mockResolvedValue({
    online: true,
    guest: false,
    roundSize: 15,
    finds: 0,
  });
  vi.mocked(core.discoverStart).mockResolvedValue(round);
  vi.mocked(core.discoverPlay).mockResolvedValue(undefined);
  vi.mocked(core.discoverJudge).mockResolvedValue({ judged: 1, finds: 1, total: 1, done: true });
  vi.mocked(core.discoverEnd).mockResolvedValue(summary);
  net.online = true;
  await discover.open();
});

afterEach(async () => {
  discover.leave();
  await flush();
  vi.clearAllMocks();
});

describe("the discovery screen", () => {
  it("starts on the start card, with the sizes and an enabled Start", () => {
    const out = html();
    expect(out).toContain(t.discover.title);
    expect(out).toContain(t.discover.roundSize);
    expect(out).toContain(t.discover.start);
    expect(out).not.toContain("Song 0");
  });

  it("start → loading → the first card with its progress", async () => {
    discover.begin();
    expect(discover.deck.phase).toBe("loading");
    expect(html()).toContain(t.discover.loading);
    await flush();
    expect(core.discoverStart).toHaveBeenCalledWith(discover.size);
    const out = html();
    expect(out).toContain("Song 0");
    expect(out).toContain("Artist 0");
    expect(out).toContain(t.discover.progress(1, 3));
    // The fragment of the first card is asked for by id, from this round.
    expect(core.discoverPlay).toHaveBeenCalledWith("r1", track(0).id);
  });

  it("the right key finds the card; once it has flown out the next one shows with the new counts", async () => {
    discover.begin();
    await flush();
    expect(press("ArrowRight")).toBe("find");
    discover.exitDone();
    await flush();
    expect(core.discoverJudge).toHaveBeenCalledWith("r1", track(0).id, "find");
    const out = html();
    expect(out).toContain("Song 1");
    expect(out).toContain(t.discover.progress(2, 3));
    expect(out).toContain(t.discover.finds(1));
    expect(core.discoverPlay).toHaveBeenLastCalledWith("r1", track(1).id);
  });

  it("a second key while the card is flying out is kept from the app and judges nothing twice", async () => {
    discover.begin();
    await flush();
    expect(press("ArrowRight")).toBe("find");
    expect(press("ArrowLeft")).toBe("skip");
    discover.exitDone();
    await flush();
    expect(core.discoverJudge).toHaveBeenCalledTimes(1);
  });

  it("Esc ends the round and shows the summary of what was found", async () => {
    discover.begin();
    await flush();
    press("ArrowRight");
    discover.exitDone();
    await flush();
    expect(press("Escape")).toBe("end");
    await flush();
    expect(core.discoverEnd).toHaveBeenCalledWith("r1");
    const out = html();
    expect(out).toContain(t.discover.summary.found(1, 1));
    // The list of finds fills in an effect, which the server render does not run; the store has them.
    expect(discover.deck.phase === "summary" && discover.deck.summary?.finds.map((x) => x.id)).toEqual([track(0).id]);
    expect(out).toContain(t.discover.summary.playAll);
  });

  it("keys are not the game's outside a shown card", () => {
    expect(press("ArrowRight")).toBeNull();
    expect(press("Escape")).toBeNull();
  });

  it("offline: Start is disabled and says an internet connection is needed; starting never asks the core", () => {
    net.online = false;
    const out = html();
    expect(out).toContain(t.discover.needInternet);
    discover.begin();
    expect(discover.deck.phase).toBe("offline");
    expect(core.discoverStart).not.toHaveBeenCalled();
    const offline = html();
    expect(offline).toContain(t.discover.offline.title);
    expect(offline).toContain(t.discover.offline.retry);
  });

  it("the core reporting no network shows the same offline state", async () => {
    vi.mocked(core.discoverStart).mockRejectedValue({ kind: "offline", message: "offline" });
    discover.begin();
    await flush();
    expect(discover.deck.phase).toBe("offline");
    expect(html()).toContain(t.discover.offline.title);
  });

  it("never reaches the player: no command of its own, only the faked core's", async () => {
    discover.begin();
    await flush();
    press("ArrowRight");
    discover.exitDone();
    await flush();
    press("Escape");
    await flush();
    expect(invoke).not.toHaveBeenCalled();
  });
});
