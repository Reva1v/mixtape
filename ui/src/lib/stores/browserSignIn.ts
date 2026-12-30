// The sign-in through the person's own browser (spec 022), as the dialog sees it. The core waits for
// Google by itself; this only follows one attempt, so a double press, a late event or a start that
// answers after «Cancel» changes nothing.

import type { BrowserSignInFailure, BrowserSignInStart } from "$lib/ipc/sync";

export type BrowserSignIn =
  | { step: "idle" }
  /** Asked the core for a code. */
  | { step: "starting" }
  | ({ step: "waiting" } & BrowserSignInStart)
  | ({ step: "failed" } & BrowserSignInFailure);

export type BrowserSignInDeps = {
  start: () => Promise<BrowserSignInStart>;
  cancel: () => Promise<unknown>;
  change: (state: BrowserSignIn) => void;
  now?: () => number;
};

export function createBrowserSignIn({ start, cancel, change, now = Date.now }: BrowserSignInDeps) {
  let state: BrowserSignIn = { step: "idle" };
  /** Grows whenever the current attempt stops being the one on screen. */
  let run = 0;

  const set = (next: BrowserSignIn) => change((state = next));
  const busy = () => state.step === "starting" || state.step === "waiting";
  const drop = () => void cancel().catch(() => {});

  return {
    async start() {
      if (busy()) return;
      const mine = ++run;
      set({ step: "starting" });
      try {
        const got = await start();
        if (mine === run) set({ step: "waiting", ...got });
        // Cancelled before the core had an attempt to cancel: it has one now. Left alone when a
        // newer attempt is on screen, which the core shares.
        else if (!busy()) drop();
      } catch (e) {
        if (mine !== run) return;
        set({
          step: "failed",
          reason: "failed",
          message: (e instanceof Error && e.message) || undefined,
        });
      }
    },

    /** «Cancel», a closed dialog, a fresh opening: back to the beginning, the core told if it waits. */
    reset() {
      if (busy()) {
        run++;
        drop();
      }
      if (state.step !== "idle") set({ step: "idle" });
    },

    /** The core's `account:browser`. Heard only while waiting: anything else is of an old attempt. */
    fail({ reason, message }: BrowserSignInFailure) {
      if (state.step !== "waiting") return;
      run++;
      set({
        step: "failed",
        reason: reason === "refused" || reason === "expired" ? reason : "failed",
        message,
      });
    },

    /** Signed in (by any way): the attempt is over, with nothing to cancel. */
    succeed() {
      run++;
      if (state.step !== "idle") set({ step: "idle" });
    },

    /** The code's time, by the clock: the core is told too, so the next start gets a new code. */
    tick() {
      if (state.step !== "waiting" || now() < state.expiresAt) return;
      run++;
      drop();
      set({ step: "failed", reason: "expired" });
    },
  };
}

/** Time left as `m:ss`; a started second counts as whole, so `0:00` means over. */
export function timeLeft(ms: number): string {
  const s = Math.max(0, Math.ceil(ms / 1000));
  return `${Math.floor(s / 60)}:${String(s % 60).padStart(2, "0")}`;
}
