import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { islandWindow } from "./embed";

const tauri = vi.hoisted(() => ({
  invoke: vi.fn((..._a: unknown[]) => Promise.resolve(null as unknown)),
  listen: vi.fn((..._a: unknown[]) => Promise.resolve(() => {})),
}));
vi.mock("@tauri-apps/api/core", () => ({
  invoke: tauri.invoke,
  Channel: class {
    onmessage = () => {};
    toJSON() {
      return "__CHANNEL__:7";
    }
  },
}));
vi.mock("@tauri-apps/api/event", () => ({ listen: tauri.listen }));

/** A top page (or a frame) at `search`. */
function page(search: string, framed = false): Window {
  const w = { location: { search }, addEventListener() {} } as unknown as { parent: unknown };
  w.parent = framed ? { postMessage() {} } : w;
  return w as unknown as Window;
}

/** `$lib/ipc` as loaded by a page at `search`. */
async function ipc(search: string) {
  vi.resetModules();
  vi.stubGlobal("window", page(search));
  vi.stubGlobal("location", { search });
  return await import("./index");
}

beforeEach(() => {
  tauri.invoke.mockClear();
  tauri.listen.mockClear();
});
afterEach(() => vi.unstubAllGlobals());

describe("the island's large window", () => {
  it("is a top page asked with ?host=island-window, without the mock", () => {
    expect(islandWindow(page("?host=island-window"))).toBe(true);
    expect(islandWindow(page("?host=island-window", true))).toBe(false);
    expect(islandWindow(page("?host=island-window&mock"))).toBe(false);
    expect(islandWindow(page("?host=island"))).toBe(false);
    expect(islandWindow(page(""))).toBe(false);
  });

  it("sends the session's calls through mixtape_invoke", async () => {
    const { invoke } = await ipc("?host=island-window");
    await invoke("queue_get", { from: 2 });
    await invoke("play");
    expect(tauri.invoke.mock.calls).toEqual([
      ["mixtape_invoke", { cmd: "queue_get", args: { from: 2 } }],
      ["mixtape_invoke", { cmd: "play", args: {} }],
    ]);
  });

  it("keeps a channel inside the arguments, and events as Tauri's", async () => {
    const { invoke, on, Channel } = await ipc("?host=island-window");
    await invoke("player_subscribe", { opts: { channel: new Channel() } });
    const sent = JSON.parse(JSON.stringify(tauri.invoke.mock.calls[0][1]));
    expect(sent).toEqual({ cmd: "player_subscribe", args: { opts: { channel: "__CHANNEL__:7" } } });
    await on("covers:ready", () => {});
    expect(tauri.listen.mock.calls[0][0]).toBe("covers:ready");
  });

  it("leaves the island's own commands as they are", async () => {
    tauri.invoke.mockImplementationOnce(() => Promise.resolve(["app_version"]));
    const { invoke } = await ipc("?host=island-window");
    await invoke("app_version");
    expect(tauri.invoke.mock.calls).toEqual([
      ["mixtape_invoke", { cmd: "host_caps", args: {} }],
      ["app_version", undefined],
    ]);
  });

  it("changes nothing in the Mixtape app", async () => {
    const { invoke } = await ipc("");
    await invoke("queue_get", { from: 2 });
    expect(tauri.invoke.mock.calls).toEqual([["plugin:mixtape|queue_get", { from: 2 }]]);
  });

  it("changes nothing under the dev mock", async () => {
    const { invoke } = await ipc("?host=island-window&mock");
    await invoke("play");
    expect(tauri.invoke.mock.calls).toEqual([["plugin:mixtape|play", undefined]]);
  });
});
