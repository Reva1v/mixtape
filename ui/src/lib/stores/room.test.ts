import { describe, expect, it, vi } from "vitest";
import { clampName, createRoomStore, NAME_MAX, NO_ROOM, shortName, type RoomDeps } from "./room.svelte";
import { t } from "$lib/i18n";
import type { RoomView } from "$lib/ipc/room";

const view = (more: Partial<RoomView> = {}): RoomView => ({ ...NO_ROOM, ...more });
const hosting = (more: Partial<RoomView> = {}) => view({ phase: "hosting", ...more });
const following = (more: Partial<RoomView> = {}) => view({ phase: "following", ...more });

/** A store on a fake core; `fire` is the core's `room:changed`. */
function setup(more: Partial<Omit<RoomDeps, "notify">> = {}) {
  let listener: (v: RoomView) => void = () => {};
  const saved = new Map<string, string>();
  const state = { on: true };
  const deps = {
    has: vi.fn(async () => true),
    status: vi.fn(async () => view()),
    onChange: vi.fn(async (h: (v: RoomView) => void) => void (listener = h)),
    open: vi.fn(async () => view({ phase: "opening" })),
    join: vi.fn(async () => view({ phase: "connecting" })),
    leave: vi.fn(async () => {}),
    admit: vi.fn(async () => {}),
    remove: vi.fn(async () => {}),
    rights: vi.fn(async () => {}),
    ask: vi.fn(async () => {}),
    profileName: () => "",
    saveName: vi.fn<RoomDeps["saveName"]>(),
    enabled: () => state.on,
    direct: () => false,
    saveEnabled: vi.fn(async (on: boolean) => void (state.on = on)),
    notify: vi.fn<RoomDeps["notify"]>(),
    storage: () => ({ getItem: (k: string) => saved.get(k) ?? null, setItem: (k: string, v: string) => void saved.set(k, v) }),
    ...more,
  } satisfies RoomDeps;
  const store = createRoomStore(deps);
  return { store, deps, state, saved, fire: (v: RoomView) => listener(v) };
}

async function ready(more: Partial<Omit<RoomDeps, "notify">> = {}) {
  const s = setup(more);
  await s.store.init();
  return s;
}

/** A promise settled by hand, to put answers and events in a chosen order. */
function held<T>() {
  let resolve!: (v: T) => void;
  let reject!: (e: unknown) => void;
  const promise = new Promise<T>((a, b) => ((resolve = a), (reject = b)));
  return { promise, resolve, reject };
}

describe("rooms where they are missing", () => {
  it("ask the core nothing and show nothing without the feature", async () => {
    const { store, deps } = await ready({ has: vi.fn(async () => false) });
    expect(deps.status).not.toHaveBeenCalled();
    expect(deps.onChange).not.toHaveBeenCalled();
    expect(store.visible).toBe(false);
    store.open = true;
    expect(store.open).toBe(false);
  });

  it("stay hidden when the status command fails (the host did not say)", async () => {
    const { store } = await ready({ status: vi.fn(async () => Promise.reject(new Error("no command"))) });
    expect(store.visible).toBe(false);
  });

  it("show nothing with the preference off, not even a request or names", async () => {
    const { store, deps, state, fire } = await ready();
    state.on = false;
    fire(following({ canControl: false, addedBy: { "1": "Anya" }, requests: [{ id: 1, name: "Max" }] }));
    expect([store.phase, store.active, store.guest, store.locked]).toEqual(["none", false, false, false]);
    expect(store.addedBy(1)).toBeUndefined();
    expect(deps.notify).not.toHaveBeenCalled();
  });

  it("do not let a room be opened while off", async () => {
    const { store, deps, state } = await ready();
    store.setName("Sasha");
    state.on = false;
    await store.create();
    expect(deps.open).not.toHaveBeenCalled();
  });
});

describe("the switch in Settings", () => {
  it("off closes the panel and ends an open room", async () => {
    const { store, deps, fire } = await ready();
    fire(hosting());
    store.open = true;
    await store.setEnabled(false);
    expect(deps.saveEnabled).toHaveBeenCalledWith(false);
    expect(deps.leave).toHaveBeenCalledOnce();
    expect(store.open).toBe(false);
    await store.setEnabled(true);
    expect(store.open).toBe(false);
  });

  it("off with no room leaves nothing, and a core that already ended it is no error", async () => {
    const idle = await ready();
    await idle.store.setEnabled(false);
    expect(idle.deps.leave).not.toHaveBeenCalled();
    const ended = await ready({ leave: vi.fn(async () => Promise.reject(new Error("no room"))) });
    ended.fire(hosting());
    await ended.store.setEnabled(false);
    expect(ended.deps.notify).not.toHaveBeenCalled();
  });
});

describe("a request to be let in", () => {
  it("is announced once while the panel is closed, and its button opens the panel", async () => {
    const { store, deps, fire } = await ready();
    fire(hosting({ requests: [{ id: 7, name: "Max" }] }));
    fire(hosting({ requests: [{ id: 7, name: "Max" }] }));
    expect(deps.notify).toHaveBeenCalledOnce();
    const [text, , action] = deps.notify.mock.calls[0];
    expect(text).toBe(t.room.knock("Max"));
    action!.run();
    expect(store.open).toBe(true);
  });

  it("is one toast with the core's, which comes first and has no button", async () => {
    const { toasts } = await import("./overlay.svelte");
    const run = vi.fn();
    toasts.push(t.room.knock("Max"));
    toasts.push(t.room.knock("Max"), "info", 1000, { label: t.room.show, run });
    const mine = toasts.list.filter((x) => x.text === t.room.knock("Max"));
    expect(mine).toHaveLength(1);
    mine[0].action!.run();
    expect(run).toHaveBeenCalledOnce();
    toasts.dismiss(mine[0].id);
  });

  it("is not announced while the panel is open", async () => {
    const { store, deps, fire } = await ready();
    fire(hosting());
    store.open = true;
    fire(hosting({ requests: [{ id: 7, name: "Max" }] }));
    expect(deps.notify).not.toHaveBeenCalled();
  });

  it("is announced again when the same person asks a second time", async () => {
    const { deps, fire } = await ready();
    fire(hosting({ requests: [{ id: 7, name: "Max" }] }));
    fire(hosting());
    fire(hosting({ requests: [{ id: 7, name: "Max" }] }));
    expect(deps.notify).toHaveBeenCalledTimes(2);
  });

  it("cuts a very long name", async () => {
    const { deps, fire } = await ready();
    fire(hosting({ requests: [{ id: 1, name: "x".repeat(500) }] }));
    expect([...deps.notify.mock.calls[0][0]].length).toBeLessThan(NAME_MAX + 30);
  });
});

describe("a room that ended", () => {
  it("keeps the reason the core says only once, and announces it while the panel is closed", async () => {
    const { store, deps, fire } = await ready();
    fire(following());
    fire(view({ ended: "The room is closed" }));
    fire(view());
    expect(store.ended).toBe("The room is closed");
    expect(deps.notify).toHaveBeenCalledWith("The room is closed");
    store.dismissEnded();
    expect(store.ended).toBeNull();
  });

  it("is not told twice when the join fails too", async () => {
    const answer = held<RoomView>();
    const { store, fire } = await ready({ join: vi.fn(() => answer.promise) });
    store.setName("Sasha");
    const done = store.join("x");
    fire(view({ ended: "The room is closed" }));
    answer.reject(new Error("The room is closed"));
    await done;
    store.dismissEnded();
    expect([store.ended, store.error]).toEqual([null, null]);
  });

  it("says nothing more with the panel open, and a new room forgets the reason", async () => {
    const { store, deps, fire } = await ready();
    fire(following());
    store.open = true;
    fire(view({ ended: "gone" }));
    expect(deps.notify).not.toHaveBeenCalled();
    expect(store.open).toBe(true);
    fire(view({ phase: "connecting" }));
    expect(store.ended).toBeNull();
  });
});

describe("a guest", () => {
  it("is locked only without the right to control", async () => {
    const { store, fire } = await ready();
    fire(following());
    expect([store.guest, store.locked]).toEqual([true, false]);
    fire(following({ hostOnly: true, canControl: false }));
    expect([store.guest, store.locked]).toEqual([true, true]);
    fire(view({ phase: "reconnecting", canControl: false }));
    expect([store.guest, store.locked]).toEqual([true, true]);
  });

  it("is nobody while connecting, waiting or hosting", async () => {
    const { store, fire } = await ready();
    for (const phase of ["opening", "hosting", "connecting", "waiting"] as const) {
      fire(view({ phase, canControl: false }));
      expect([phase, store.guest, store.locked]).toEqual([phase, false, false]);
    }
  });

  it("reads who added a queue item, only while the room is open", async () => {
    const { store, fire } = await ready();
    fire(following({ addedBy: { "3": "Anya" } }));
    expect(store.addedBy(3)).toBe("Anya");
    expect(store.addedBy(4)).toBeUndefined();
    fire(view({ addedBy: { "3": "Anya" } }));
    expect(store.addedBy(3)).toBeUndefined();
  });
});

describe("opening and joining", () => {
  it("need a name", async () => {
    const { store, deps } = await ready();
    store.setName("   ");
    await store.create();
    await store.join("text");
    expect(deps.open).not.toHaveBeenCalled();
    expect(deps.join).not.toHaveBeenCalled();
  });

  it("send the trimmed name and take the answer when no event came first", async () => {
    const { store, deps } = await ready();
    store.setName("  Sasha ");
    await store.join("invitation");
    expect(deps.join).toHaveBeenCalledWith("invitation", "Sasha");
    expect(store.phase).toBe("connecting");
  });

  it("drop an answer older than an event", async () => {
    const answer = held<RoomView>();
    const { store, fire } = await ready({ open: vi.fn(() => answer.promise) });
    store.setName("Sasha");
    const done = store.create();
    fire(hosting());
    answer.resolve(view({ phase: "opening" }));
    await done;
    expect(store.phase).toBe("hosting");
    expect(store.busy).toBeNull();
  });

  it("do not start twice", async () => {
    const answer = held<RoomView>();
    const { store, deps } = await ready({ open: vi.fn(() => answer.promise) });
    store.setName("Sasha");
    void store.create();
    void store.create();
    void store.join("x");
    expect(deps.open).toHaveBeenCalledOnce();
    expect(deps.join).not.toHaveBeenCalled();
  });

  it("show the core's words when they fail", async () => {
    const { store } = await ready({ open: vi.fn(async () => Promise.reject(new Error("Rooms are not available now"))) });
    store.setName("Sasha");
    await store.create();
    expect(store.error).toBe("Rooms are not available now");
    expect(store.phase).toBe("none");
  });

  it("say nothing about a join that was cancelled", async () => {
    const answer = held<RoomView>();
    const { store, deps } = await ready({ join: vi.fn(() => answer.promise) });
    store.setName("Sasha");
    const done = store.join("x");
    await store.leave();
    answer.reject(new Error("cancelled"));
    await done;
    expect(deps.leave).toHaveBeenCalledOnce();
    expect([store.error, store.busy, store.phase]).toEqual([null, null, "none"]);
  });
});

describe("the host's commands", () => {
  it("go to the core, and the rights only when they change", async () => {
    const { store, deps, fire } = await ready();
    fire(hosting());
    await store.admit(7, false);
    await store.remove(2);
    await store.setHostOnly(false);
    expect(deps.rights).not.toHaveBeenCalled();
    await store.setHostOnly(true);
    expect(deps.admit).toHaveBeenCalledWith(7, false);
    expect(deps.remove).toHaveBeenCalledWith(2);
    expect(deps.rights).toHaveBeenCalledWith(true);
  });

  it("report a failure", async () => {
    const { store, deps } = await ready({ admit: vi.fn(async () => Promise.reject(new Error("the request is gone"))) });
    await store.admit(1, true);
    expect(deps.notify).toHaveBeenCalledWith("the request is gone", "error");
  });
});

describe("the name and the notice", () => {
  it("takes the profile's name, cut to what the core takes, and types nothing", async () => {
    const { store, deps } = await ready({ profileName: () => `  ${"x".repeat(40)}` });
    await store.create();
    expect(deps.open).toHaveBeenCalledWith("x".repeat(NAME_MAX - 2));
  });

  it("gives a name typed here to the profile", async () => {
    const { store, deps } = await ready();
    store.setName("Sasha");
    expect(deps.saveName).toHaveBeenCalledWith("Sasha");
  });

  it("are remembered on this device", async () => {
    const first = await ready();
    first.store.setName("Sasha");
    first.store.hideNotice();
    const second = createRoomStore(first.deps);
    expect([second.name, second.noticeHidden]).toEqual(["Sasha", true]);
  });

  it("work without storage", async () => {
    const { store } = await ready({
      storage: () => {
        throw new Error("blocked");
      },
    });
    store.setName("Sasha");
    store.hideNotice();
    expect([store.name, store.noticeHidden]).toEqual(["Sasha", true]);
  });

  it("limit names by characters, not UTF-16 units", () => {
    expect([...clampName("😀".repeat(40))]).toHaveLength(NAME_MAX);
    expect(clampName("Sasha")).toBe("Sasha");
    expect(shortName("Sasha")).toBe("Sasha");
    expect([...shortName("😀".repeat(40))]).toHaveLength(NAME_MAX);
    expect(shortName("a".repeat(40)).endsWith("…")).toBe(true);
  });
});

describe("the door", () => {
  it("is asked of the core only when it changes", async () => {
    const { store, deps, fire } = await ready();
    fire(view({ phase: "hosting" }));
    await store.setAskFirst(false);
    expect(deps.ask).not.toHaveBeenCalled();
    await store.setAskFirst(true);
    expect(deps.ask).toHaveBeenCalledWith(true);
    fire(view({ phase: "hosting", askFirst: true }));
    await store.setAskFirst(false);
    expect(deps.ask).toHaveBeenLastCalledWith(false);
  });
});
