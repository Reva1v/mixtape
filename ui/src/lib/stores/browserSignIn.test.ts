import { describe, expect, it, vi } from "vitest";
import { createBrowserSignIn, timeLeft, type BrowserSignIn } from "./browserSignIn";
import type { BrowserSignInFailure, BrowserSignInStart } from "$lib/ipc/sync";

const code = (over: Partial<BrowserSignInStart> = {}): BrowserSignInStart => ({
  code: "GQVK-JBQR",
  url: "https://www.google.com/device",
  expiresAt: 10_000,
  ...over,
});

/** A core whose start is answered by hand. */
function setup() {
  const answers: { resolve: (s: BrowserSignInStart) => void; reject: (e: unknown) => void }[] = [];
  const clock = { now: 0 };
  const seen: BrowserSignIn[] = [];
  const start = vi.fn(
    () => new Promise<BrowserSignInStart>((resolve, reject) => answers.push({ resolve, reject })),
  );
  const cancel = vi.fn(() => Promise.resolve());
  const flow = createBrowserSignIn({
    start,
    cancel,
    change: (s) => seen.push(s),
    now: () => clock.now,
  });
  const step = () => seen.at(-1)?.step ?? "idle";
  const waiting = async (over?: Partial<BrowserSignInStart>) => {
    const done = flow.start();
    answers.at(-1)!.resolve(code(over));
    await done;
  };
  return { flow, start, cancel, answers, clock, seen, step, waiting };
}

describe("browser sign-in", () => {
  it("shows the code once the core gives it", async () => {
    const { seen, waiting } = setup();
    await waiting();
    expect(seen.map((s) => s.step)).toEqual(["starting", "waiting"]);
    expect(seen.at(-1)).toMatchObject(code());
  });

  it("asks once when pressed twice, before and after the code came", async () => {
    const { flow, start, answers, step } = setup();
    const first = flow.start();
    void flow.start();
    answers[0].resolve(code());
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

  it("drops a code that arrives after «Cancel», and cancels it", async () => {
    const { flow, cancel, answers, step } = setup();
    const done = flow.start();
    flow.reset();
    answers[0].resolve(code());
    await done;
    expect(step()).toBe("idle");
    expect(cancel).toHaveBeenCalledTimes(2);
  });

  it("leaves the newer attempt alone when an older start answers late", async () => {
    const { flow, cancel, answers, step, seen } = setup();
    const old = flow.start();
    flow.reset();
    const next = flow.start();
    answers[0].resolve(code({ code: "OLD" }));
    await old;
    expect(step()).toBe("starting");
    answers[1].resolve(code({ code: "NEW" }));
    await next;
    expect(seen.at(-1)).toMatchObject({ step: "waiting", code: "NEW" });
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

  it("expires by the clock, at the very millisecond, and only once", async () => {
    const { flow, cancel, waiting, clock, seen, step } = setup();
    await waiting({ expiresAt: 5000 });
    clock.now = 4999;
    flow.tick();
    expect(step()).toBe("waiting");
    clock.now = 5000;
    flow.tick();
    flow.tick();
    flow.fail({ reason: "failed" });
    expect(seen.at(-1)).toEqual({ step: "failed", reason: "expired" });
    expect(cancel).toHaveBeenCalledTimes(1);
  });

  it("writes the time left as minutes and seconds", () => {
    expect(timeLeft(1_800_000)).toBe("30:00");
    expect(timeLeft(61_000)).toBe("1:01");
    expect(timeLeft(1)).toBe("0:01");
    expect(timeLeft(0)).toBe("0:00");
    expect(timeLeft(-5000)).toBe("0:00");
  });
});
