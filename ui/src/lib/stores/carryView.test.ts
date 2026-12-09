import { describe, expect, it } from "vitest";
import type { CarryHint, CarryStatus } from "$lib/ipc/carry";
import { carryEn } from "$lib/i18n/en/carry";
import { button, clock, refusalText, showHint, type HintContext } from "./carryView";

const w = carryEn;
const ready: CarryStatus = { paired: true, peerName: "Pixel 8", reachable: true, peerOutdated: false, sending: false };

describe("carry button", () => {
  it("is hidden when nothing is paired or the status is unknown", () => {
    expect(button({ ...ready, paired: false }, false, w).visible).toBe(false);
    expect(button(null, false, w).visible).toBe(false);
    expect(button(undefined, false, w).visible).toBe(false);
  });

  it("is ready with the phone's name", () => {
    expect(button(ready, false, w)).toEqual({
      visible: true,
      disabled: false,
      label: "Continue on Pixel 8",
      reason: "",
      sending: false,
    });
  });

  it("falls back to a generic label without a name", () => {
    expect(button({ ...ready, peerName: null }, false, w).label).toBe(w.continuePhone);
  });

  it("is disabled with a reason on an empty queue", () => {
    const b = button(ready, true, w);
    expect(b).toMatchObject({ visible: true, disabled: true, reason: w.emptyQueue });
  });

  it("is disabled when the phone isn't reachable", () => {
    expect(button({ ...ready, reachable: false }, false, w)).toMatchObject({ disabled: true, reason: w.unreachable });
  });

  it("is disabled when the phone is outdated, even if reachable", () => {
    expect(button({ ...ready, peerOutdated: true }, false, w)).toMatchObject({ disabled: true, reason: w.outdated });
  });

  it("is disabled and busy while sending", () => {
    expect(button({ ...ready, sending: true }, false, w)).toMatchObject({
      disabled: true,
      sending: true,
      reason: w.sending,
    });
  });

  it("names the most specific reason first: sending, outdated, unreachable, empty", () => {
    const all = { ...ready, reachable: false, peerOutdated: true };
    expect(button({ ...all, sending: true }, true, w).reason).toBe(w.sending);
    expect(button(all, true, w).reason).toBe(w.outdated);
    expect(button({ ...ready, reachable: false }, true, w).reason).toBe(w.unreachable);
  });
});

describe("refusal text", () => {
  it("maps each reason", () => {
    expect(refusalText("busy", w)).toBe(w.refused.busy);
    expect(refusalText("nothing", w)).toBe(w.refused.nothing);
    expect(refusalText("timeout", w)).toBe(w.refused.timeout);
    expect(refusalText({ failed: "Disk full" }, w)).toBe("Disk full");
    expect(refusalText({ failed: "" }, w)).toBe(w.refused.failed);
    expect(refusalText(null, w)).toBe(w.refused.failed);
  });
});

describe("hint window", () => {
  const hint: CarryHint = { stamp: 7, peerName: "Pixel 8", title: "Song", coverKey: null, positionMs: 83_000 };
  const open = 1_000_000;
  const ctx = (over: Partial<HintContext> = {}): HintContext => ({
    visibleSince: open,
    hiddenFor: Infinity,
    receivedAt: open,
    playing: false,
    dismissed: null,
    ...over,
  });

  it("shows on a cold start", () => expect(showHint(hint, ctx())).toBe(true));
  it("never shows without a hint", () => expect(showHint(null, ctx())).toBe(false));

  it("hidden for 4:59 stays quiet, 5:00 shows", () => {
    expect(showHint(hint, ctx({ hiddenFor: 4 * 60_000 + 59_000 }))).toBe(false);
    expect(showHint(hint, ctx({ hiddenFor: 5 * 60_000 }))).toBe(true);
  });

  it("a late hint shows at 14 s and not at 16 s", () => {
    expect(showHint(hint, ctx({ receivedAt: open + 14_000 }))).toBe(true);
    expect(showHint(hint, ctx({ receivedAt: open + 15_000 }))).toBe(true);
    expect(showHint(hint, ctx({ receivedAt: open + 16_000 }))).toBe(false);
  });

  it("a hint that was there before the window opened shows", () => {
    expect(showHint(hint, ctx({ receivedAt: open - 60_000 }))).toBe(true);
  });

  it("not while local playback runs", () => expect(showHint(hint, ctx({ playing: true }))).toBe(false));

  it("not after it was dismissed, but a new stamp shows", () => {
    expect(showHint(hint, ctx({ dismissed: 7 }))).toBe(false);
    expect(showHint(hint, ctx({ dismissed: 6 }))).toBe(true);
  });
});

describe("clock", () => {
  it("formats m:ss", () => {
    expect(clock(0)).toBe("0:00");
    expect(clock(59_999)).toBe("0:59");
    expect(clock(83_000)).toBe("1:23");
    expect(clock(3_600_000)).toBe("60:00");
    expect(clock(-5)).toBe("0:00");
  });
});
