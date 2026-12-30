import { beforeEach, describe, expect, it, vi } from "vitest";
import { invoke, IpcError } from "$lib/ipc";
import type { RelatedPage } from "$lib/ipc/bindings/RelatedPage";
import { RelatedView } from "./related.svelte";

vi.mock("$lib/ipc", async (original) => ({
  ...(await original<typeof import("$lib/ipc")>()),
  invoke: vi.fn(),
}));

const A = "aaaaaaaaaaa";
const B = "bbbbbbbbbbb";
const empty: RelatedPage = { similar: [], playlists: [], versions: [], artists: [] };
const page = (title: string): RelatedPage => ({ ...empty, similar: [{ id: B, title, artist: "", explicit: false, video: false }] });

/** An answer the test gives when it wants to. */
function later() {
  let resolve!: (v: unknown) => void;
  let reject!: (e: unknown) => void;
  const promise = new Promise((res, rej) => ((resolve = res), (reject = rej)));
  vi.mocked(invoke).mockReturnValueOnce(promise);
  return { resolve, reject };
}
const settle = () => new Promise((r) => setTimeout(r));
const calls = () => vi.mocked(invoke).mock.calls;

beforeEach(() => vi.mocked(invoke).mockReset());

describe("RelatedView", () => {
  it("loads, then is ready", async () => {
    const answer = later();
    const view = new RelatedView();
    expect(view.state).toBe("idle");
    view.load(A, "en");
    expect(view.state).toBe("loading");
    expect(calls()).toEqual([["track_related", { id: A }]]);
    answer.resolve(page("x"));
    await settle();
    expect(view.state).toBe("ready");
    expect(view.page).toEqual(page("x"));
  });

  it("is empty when YouTube has nothing", async () => {
    later().resolve(empty);
    const view = new RelatedView();
    view.load(A, "en");
    await settle();
    expect(view.state).toBe("empty");
  });

  it("drops a late answer of the previous track", async () => {
    const first = later();
    const second = later();
    const view = new RelatedView();
    view.load(A, "en");
    view.load(B, "en");
    second.resolve(page("second"));
    await settle();
    first.resolve(page("first"));
    await settle();
    expect(view.id).toBe(B);
    expect(view.page).toEqual(page("second"));
  });

  it("drops a late error of the previous track too", async () => {
    const first = later();
    const second = later();
    const view = new RelatedView();
    view.load(A, "en");
    view.load(B, "en");
    first.reject(new IpcError("network", "down"));
    await settle();
    expect(view.state).toBe("loading");
    second.resolve(page("second"));
    await settle();
    expect(view.state).toBe("ready");
  });

  it("does not ask twice for the same id and language; a new language does, keeping the page meanwhile", async () => {
    later().resolve(page("en"));
    const view = new RelatedView();
    view.load(A, "en");
    view.load(A, "en");
    await settle();
    view.load(A, "en");
    expect(calls()).toHaveLength(1);
    const answer = later();
    view.load(A, "ru");
    expect(calls()).toHaveLength(2);
    expect(view.state).toBe("ready");
    expect(view.page).toEqual(page("en"));
    answer.resolve(page("ru"));
    await settle();
    expect(view.page).toEqual(page("ru"));
  });

  it("says offline or error, and retry asks again", async () => {
    later().reject(new IpcError("internal", "YouTube changed"));
    const view = new RelatedView();
    view.load(A, "en");
    await settle();
    expect(view.state).toBe("error");
    expect(view.error).toBe("YouTube changed");
    later().resolve(page("x"));
    view.retry();
    expect(view.state).toBe("loading");
    expect(view.error).toBe("");
    await settle();
    expect(view.state).toBe("ready");
    // Nothing failed: nothing to ask again.
    view.retry();
    expect(calls()).toHaveLength(2);
  });

  it("reloads on the network's return only from offline", async () => {
    later().reject(new IpcError("network", "down"));
    const view = new RelatedView();
    view.load(A, "en");
    await settle();
    expect(view.state).toBe("offline");
    later().reject(new IpcError("internal", "broken"));
    view.reconnected();
    await settle();
    expect(view.state).toBe("error");
    view.reconnected();
    expect(calls()).toHaveLength(2);
  });

  it("never calls the core for an id that is not YouTube's", () => {
    const view = new RelatedView();
    for (const id of ["local0000000001", "sc0123456789abcdef", "bc0123456789abcdef"]) {
      view.load(id, "en");
      expect(view.state).toBe("local");
      view.retry();
      view.reconnected();
    }
    expect(calls()).toHaveLength(0);
  });

  it("drops the answer on its way when the track turns to a local file", async () => {
    const first = later();
    const view = new RelatedView();
    view.load(A, "en");
    view.load("local0000000001", "en");
    first.resolve(page("late"));
    await settle();
    expect(view.state).toBe("local");
    expect(view.page).toBeNull();
  });

  it("shows nothing of the previous track while another one is read", async () => {
    later().resolve(page("first"));
    const view = new RelatedView();
    expect([view.id, view.page, view.error]).toEqual([null, null, ""]);
    view.load(A, "en");
    await settle();
    later();
    view.load(B, "en");
    expect(view.state).toBe("loading");
    expect(view.page).toBeNull();
  });

  it("drops the page when the next track is a local file", async () => {
    later().resolve(page("first"));
    const view = new RelatedView();
    view.load(A, "en");
    await settle();
    view.load("local0000000001", "en");
    expect(view.page).toBeNull();
  });

  it("drops the page kept for a language change when reading it again fails", async () => {
    later().resolve(page("en"));
    const view = new RelatedView();
    view.load(A, "en");
    await settle();
    later().reject(new IpcError("network", "down"));
    view.load(A, "ru");
    await settle();
    expect(view.state).toBe("offline");
    expect(view.page).toBeNull();
  });

  it("goes back to loading, without the old words, when the language changes after an error", async () => {
    later().reject(new IpcError("internal", "broken"));
    const view = new RelatedView();
    view.load(A, "en");
    await settle();
    later();
    view.load(A, "ru");
    expect(view.state).toBe("loading");
    expect(view.error).toBe("");
  });
});
