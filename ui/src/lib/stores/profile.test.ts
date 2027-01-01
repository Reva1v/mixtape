import { describe, expect, it } from "vitest";
import type { OwnProfile } from "$lib/ipc/bindings/OwnProfile";
import { middle } from "$lib/picture";
import { ProfileStore, type ProfileDeps } from "./profile.svelte";

function setup(more: Partial<ProfileDeps> = {}) {
  const sent: OwnProfile[] = [];
  const said: string[] = [];
  const state = { fails: false };
  const store = new ProfileStore({
    get: async () => ({}),
    set: async (p) => {
      if (state.fails) throw new Error("disk");
      sent.push(p);
      return p;
    },
    accountName: () => "Account",
    accountPicture: () => "cover",
    notify: (text) => void said.push(text),
    ...more,
  });
  return { store, sent, said, state };
}

describe("the profile of this device", () => {
  it("shows the account's until something of one's own is set, and gives it back", async () => {
    const { store, sent } = setup();
    expect([store.name, store.picture, store.changed]).toEqual(["Account", "cover", false]);
    await store.setName("Owl");
    expect(store.changed).toBe(true);
    await store.setPicture("data:x");
    expect([store.name, store.picture, store.changed]).toEqual(["Owl", "data:x", true]);
    await store.setName("  ");
    expect(store.name).toEqual("Account");
    await store.reset();
    expect([store.picture, store.changed]).toEqual(["cover", false]);
    expect(sent.at(-1)).toEqual({});
  });

  it("saves the last of what is typed fast, and never an older one after it", async () => {
    const { store, sent } = setup();
    store.setName("O");
    store.setName("Ow");
    await store.setName("Owl");
    expect(sent.map((p) => p.name)).toEqual(["Owl"]);
  });

  it("goes back to what is kept when saving fails, and says so", async () => {
    const { store, state, said } = setup();
    await store.setName("Kept");
    state.fails = true;
    await store.setName("Lost");
    expect([store.name, said.length]).toEqual(["Kept", 1]);
  });

  it("an answer older than a change does not undo it; a core without profiles is no trouble", async () => {
    let answer: (p: OwnProfile) => void = () => {};
    const { store } = setup({ get: () => new Promise((r) => (answer = r)) });
    const loading = store.load();
    await store.setName("New");
    answer({ name: "Old" });
    await loading;
    expect(store.name).toEqual("New");
    const old = setup({ get: () => Promise.reject(new Error("no command")) });
    await old.store.load();
    expect(old.store.name).toEqual("Account");
  });
});

describe("a chosen picture", () => {
  it("is cut to the square in its middle", () => {
    expect(middle(400, 300)).toEqual({ x: 50, y: 0, side: 300 });
    expect(middle(301, 600)).toEqual({ x: 0, y: 149, side: 301 });
  });
});
