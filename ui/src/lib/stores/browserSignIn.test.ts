import { describe, expect, it, vi } from "vitest";
import { createBrowserSignIn, type BrowserSignIn } from "./browserSignIn";
import type { BrowserSignInFailure, BrowserSignInStart } from "$lib/ipc/sync";

const attempt = (over: Partial<BrowserSignInStart> = {}): BrowserSignInStart => ({
  url: "https://accounts.google.com/o/oauth2/v2/auth?state=demo",
  expiresAt: 10_000,
  ...over,
});

/** A core whose start is answered by hand. */
function setup() {
  const answers: { resolve: (s: BrowserSignInStart) => void; reject: (e: unknown) => void }[] = [];
  const seen: BrowserSignIn[] = [];
  const start = vi.fn(
    () => new Promise<BrowserSignInStart>((resolve, reject) => answers.push({ resolve, reject })),
  );
  const cancel = vi.fn(() => Promise.resolve());
  const flow = createBrowserSignIn({
    start,
    cancel,
    change: (s) => seen.push(s),
  });
  const step = () => seen.at(-1)?.step ?? "idle";
  const waiting = async (over?: Partial<BrowserSignInStart>) => {
    const done = flow.start();
    answers.at(-1)!.resolve(attempt(over));
    await done;
  };
  return { flow, start, cancel, answers, seen, step, waiting };
}

describe("browser sign-in", () => {
  it("waits once the core has opened the browser", async () => {
    const { seen, waiting } = setup();
    await waiting();
    expect(seen.map((s) => s.step)).toEqual(["starting", "waiting"]);
    expect(seen.at(-1)).toMatchObject(attempt());
  });

  it("asks once when pressed twice, before and after the browser opened", async () => {
    const { flow, start, answers, step } = setup();
    const first = flow.start();
    void flow.start();
    answers[0].resolve(attempt());
    await first;
    await flow.start();
    expect(start).toHaveBeenCalledTimes(1);
    expect(step()).toBe("waiting");
  });

  it("cancels a waiting attempt and tells the core once", async () => {
    const { flow, cancel, waiting, step } = setup();
    await waiting();
    flow.reset();
    flow.reset();
    expect(step()).toBe("idle");
    expect(cancel).toHaveBeenCalledTimes(1);
  });

  it("does not tell the core when there is nothing to cancel", () => {
    const { flow, cancel, seen } = setup();
    flow.reset();
    expect(cancel).not.toHaveBeenCalled();
    expect(seen).toEqual([]);
  });

  it("drops an attempt that starts after «Cancel», and cancels it", async () => {
    const { flow, cancel, answers, step } = setup();
    const done = flow.start();
    flow.reset();
    answers[0].resolve(attempt());
    await done;
    expect(step()).toBe("idle");
    expect(cancel).toHaveBeenCalledTimes(2);
  });

  it("leaves the newer attempt alone when an older start answers late", async () => {
    const { flow, cancel, answers, step, seen } = setup();
    const old = flow.start();
    flow.reset();
    const next = flow.start();
    answers[0].resolve(attempt({ url: "old" }));
    await old;
    expect(step()).toBe("starting");
    answers[1].resolve(attempt({ url: "new" }));
    await next;
    expect(seen.at(-1)).toMatchObject({ step: "waiting", url: "new" });
    expect(cancel).toHaveBeenCalledTimes(1);
  });

  it.each(["refused", "expired", "failed"] as const)(
    "says a %s attempt, and starts again from there",
    async (reason) => {
      const { flow, seen, waiting, start, step } = setup();
      await waiting();
      flow.fail({ reason });
      expect(seen.at(-1)).toMatchObject({ step: "failed", reason });
      await waiting();
      expect(step()).toBe("waiting");
      expect(start).toHaveBeenCalledTimes(2);
    },
  );

  it("treats a reason it does not know as a plain failure", async () => {
    const { flow, seen, waiting } = setup();
    await waiting();
    flow.fail({ reason: "boom" as BrowserSignInFailure["reason"], message: "why" });
    expect(seen.at(-1)).toEqual({ step: "failed", reason: "failed", message: "why" });
  });

  it("ignores a failure that comes after «Cancel», success or a failure already shown", async () => {
    const { flow, step, waiting, seen } = setup();
    await waiting();
    flow.reset();
    flow.fail({ reason: "refused" });
    expect(step()).toBe("idle");
    await waiting();
    flow.succeed();
    flow.fail({ reason: "failed" });
    expect(step()).toBe("idle");
    await waiting();
    flow.fail({ reason: "refused" });
    flow.fail({ reason: "failed" });
    expect(seen.at(-1)).toMatchObject({ reason: "refused" });
  });

  it("says why the core could not start", async () => {
    const { flow, answers, seen } = setup();
    const done = flow.start();
    answers[0].reject(new Error("no network"));
    await done;
    expect(seen.at(-1)).toEqual({ step: "failed", reason: "failed", message: "no network" });
  });

  it("says nothing of a start that failed after «Cancel»", async () => {
    const { flow, answers, step } = setup();
    const done = flow.start();
    flow.reset();
    answers[0].reject(new Error("late"));
    await done;
    expect(step()).toBe("idle");
  });

  it("takes success reported twice as one change, with nothing to cancel", async () => {
    const { flow, cancel, waiting, seen } = setup();
    await waiting();
    flow.succeed();
    flow.succeed();
    expect(seen.map((s) => s.step)).toEqual(["starting", "waiting", "idle"]);
    expect(cancel).not.toHaveBeenCalled();
  });
});
