import { beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import { downloads } from "./downloads.svelte";
import { toasts } from "./overlay.svelte";
import { t } from "$lib/i18n";
import type { AccountStatus } from "$lib/ipc/sync";

const core = vi.hoisted(() => ({
  events: new Map<string, (payload: unknown) => unknown>(),
  account: { connected: false } as {
    connected: boolean;
    name?: string;
    kind?: "browser" | "window";
  },
  caps: true,
  calls: [] as string[],
}));

vi.mock("$lib/ipc", async (original) => ({
  ...(await original<typeof import("$lib/ipc")>()),
  Channel: class {
    onmessage = (_: unknown) => {};
  },
  hostHas: vi.fn(() => Promise.resolve(core.caps)),
  invoke: vi.fn((cmd: string) => {
    core.calls.push(cmd);
    if (cmd === "account_status") return Promise.resolve(core.account);
    if (cmd === "account_connect_browser")
      return Promise.resolve({ code: "AB", url: "u", expiresAt: Date.now() + 60_000 });
    if (cmd === "downloads_failed") return Promise.resolve([]);
    return Promise.resolve(null);
  }),
  on: vi.fn((name: string, handler: (payload: unknown) => unknown) => {
    core.events.set(name, handler);
    return Promise.resolve(() => {});
  }),
}));

const event = async (name: string, payload?: unknown) => await core.events.get(name)!(payload);
const signedIn: AccountStatus = { connected: true, name: "Demo", kind: "browser" };

beforeAll(async () => {
  await downloads.init();
});

beforeEach(() => {
  downloads.closeConnect();
  downloads.account = { connected: false };
  core.account = { connected: false };
  core.calls.length = 0;
  for (const x of [...toasts.list]) toasts.dismiss(x.id);
});

const said = () => toasts.list.map((x) => x.text);

describe("sign-in in the store", () => {
  it("knows whether the host signs in through the browser", () => {
    expect(downloads.hasBrowser).toBe(true);
  });

  it("closes the dialog with one toast when success comes twice and the call answers too", async () => {
    downloads.connectOpen = true;
    await downloads.browserFlow.start();
    core.account = signedIn;
    await Promise.all([event("account:changed"), event("account:changed")]);
    downloads.finishConnect();
    expect(downloads.connectOpen).toBe(false);
    expect(downloads.browser.step).toBe("idle");
    expect(said()).toEqual([t.connect.connected("Demo")]);
    expect(core.calls).not.toContain("account_connect_cancel");
  });

  it("keeps waiting when the account changes but nobody is signed in", async () => {
    downloads.connectOpen = true;
    await downloads.browserFlow.start();
    await event("account:changed");
    expect(downloads.connectOpen).toBe(true);
    expect(downloads.browser.step).toBe("waiting");
  });

  it("cancels on closing, and a late failure changes nothing", async () => {
    downloads.connectOpen = true;
    await downloads.browserFlow.start();
    downloads.closeConnect();
    await event("account:browser", { reason: "refused" });
    expect(core.calls).toContain("account_connect_cancel");
    expect(downloads.browser.step).toBe("idle");
    expect(said()).toEqual([]);
  });

  it("shows a failure the core reports while waiting", async () => {
    downloads.connectOpen = true;
    await downloads.browserFlow.start();
    await event("account:browser", { reason: "refused" });
    expect(downloads.browser).toMatchObject({ step: "failed", reason: "refused" });
  });

  it.each(["browser", "window"] as const)(
    "offers to repeat the %s way when the session ends",
    async (kind) => {
      downloads.account = { connected: true, name: "Demo", kind };
      await event("account:expired");
      expect(downloads.account.connected).toBe(false);
      toasts.list[0].action!.run();
      expect(downloads.connectOpen).toBe(true);
      expect(downloads.connectStart).toBe(kind);
    },
  );

  it("remembers the way when the status is already signed out as the end is told", async () => {
    downloads.account = signedIn;
    downloads.account = { connected: false };
    await event("account:expired");
    toasts.list[0].action!.run();
    expect(downloads.connectStart).toBe("browser");
  });

  it("does not sign in again when the account is back already", async () => {
    downloads.account = signedIn;
    await event("account:expired");
    downloads.account = signedIn;
    toasts.list[0].action!.run();
    expect(downloads.connectOpen).toBe(false);
  });

  it("opens just the dialog when the way is not known", () => {
    downloads.signInAgain(undefined);
    expect(downloads.connectOpen).toBe(true);
    expect(downloads.connectStart).toBeNull();
  });
});
