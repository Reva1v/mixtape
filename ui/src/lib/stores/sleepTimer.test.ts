import { describe, expect, it, vi } from "vitest";
import {
  formatCountdown,
  parseMinutes,
  sameSleep,
  sleepMenuItems,
  sleepRemaining,
  type SleepActions,
} from "./sleepTimer";
import { t } from "$lib/i18n";
import type { SleepView } from "$lib/ipc/bindings/SleepView";
import type { MenuItem } from "./overlay.svelte";

const after = (minutes: number, over: Partial<SleepView> = {}): SleepView => ({
  kind: "after",
  minutes,
  deadlineMs: 1_000_000 + minutes * 60_000,
  fadeStartMs: 1_000_000 + minutes * 60_000 - 30_000,
  fading: false,
  ...over,
});
const endOfTrack: SleepView = { kind: "endOfTrack", fading: false };

describe("sleepRemaining", () => {
  it("counts an «after» timer to its deadline", () => {
    expect(sleepRemaining(after(15), 1_000_000, 0, 0)).toBe(15 * 60_000);
    expect(sleepRemaining(after(15), 1_000_000 + 5 * 60_000, 0, 0)).toBe(10 * 60_000);
  });

  it("counts an end-of-track timer to the end of the playing track", () => {
    expect(sleepRemaining(endOfTrack, 0, 200_000, 50_000)).toBe(150_000);
  });

  it("is null without a timer", () => {
    expect(sleepRemaining(undefined, 0, 200_000, 50_000)).toBeNull();
    expect(sleepRemaining(null, 0, 200_000, 50_000)).toBeNull();
  });

  it("is never negative", () => {
    expect(sleepRemaining(after(1), 9_999_999, 0, 0)).toBe(0);
    expect(sleepRemaining(endOfTrack, 0, 100_000, 130_000)).toBe(0);
    expect(sleepRemaining(endOfTrack, 0, 0, 0)).toBe(0);
  });
});

describe("formatCountdown", () => {
  it("uses mm:ss below an hour", () => {
    expect(formatCountdown(59 * 60_000 + 59_000)).toBe("59:59");
    expect(formatCountdown(15 * 60_000)).toBe("15:00");
    expect(formatCountdown(61_000)).toBe("1:01");
  });

  it("switches to h:mm:ss at an hour", () => {
    expect(formatCountdown(60 * 60_000)).toBe("1:00:00");
    expect(formatCountdown(12 * 3_600_000)).toBe("12:00:00");
    expect(formatCountdown(3_600_000 + 61_000)).toBe("1:01:01");
  });

  it("shows 0:00 at zero and never goes negative; a started second counts", () => {
    expect(formatCountdown(0)).toBe("0:00");
    expect(formatCountdown(-5000)).toBe("0:00");
    expect(formatCountdown(1)).toBe("0:01");
  });
});

describe("parseMinutes", () => {
  it("accepts 1 to 720", () => {
    expect(parseMinutes("1")).toBe(1);
    expect(parseMinutes("720")).toBe(720);
    expect(parseMinutes(" 45 ")).toBe(45);
    expect(parseMinutes("007")).toBe(7);
  });

  it("refuses 0 and 721", () => {
    expect(parseMinutes("0")).toBeNull();
    expect(parseMinutes("721")).toBeNull();
    expect(parseMinutes("1234567")).toBeNull();
  });

  it("refuses empty input, letters, signs and fractions", () => {
    for (const bad of ["", "   ", "abc", "12a", "-5", "+5", "1.5", "1,5", "1e2"]) {
      expect(parseMinutes(bad), bad).toBeNull();
    }
  });
});

describe("sameSleep", () => {
  it("tells equal states from changed ones", () => {
    expect(sameSleep(undefined, undefined)).toBe(true);
    expect(sameSleep(undefined, after(15))).toBe(false);
    expect(sameSleep(after(15), after(15))).toBe(true);
    expect(sameSleep(after(15), after(15, { fading: true }))).toBe(false);
    expect(sameSleep(after(15), after(30))).toBe(false);
    expect(sameSleep(endOfTrack, after(15))).toBe(false);
  });
});

describe("the sleep menu", () => {
  const actions = (): SleepActions => ({ set: vi.fn(), custom: vi.fn(), off: vi.fn() });
  const labelled = (items: MenuItem[]) => items.filter((i) => i !== "separator");
  const find = (items: MenuItem[], label: string) =>
    labelled(items).find((i) => i.label === label)!;

  it("offers the presets, custom and end of track, and no «Turn off» without a timer", () => {
    const items = labelled(sleepMenuItems(undefined, true, actions()));
    expect(items.map((i) => i.label)).toEqual([
      t.sleep.minutes(15),
      t.sleep.minutes(30),
      t.sleep.minutes(45),
      t.sleep.minutes(60),
      t.sleep.custom,
      t.sleep.endOfTrack,
    ]);
    expect(items.some((i) => i.checked)).toBe(false);
  });

  it("shows «Turn off timer» only while a timer runs", () => {
    expect(
      sleepMenuItems(after(30), true, actions()).some(
        (i) => i !== "separator" && i.label === t.sleep.off,
      ),
    ).toBe(true);
    expect(
      sleepMenuItems(endOfTrack, true, actions()).some(
        (i) => i !== "separator" && i.label === t.sleep.off,
      ),
    ).toBe(true);
  });

  it("disables «Until end of track» without a track", () => {
    expect(find(sleepMenuItems(undefined, false, actions()), t.sleep.endOfTrack)).toMatchObject({
      disabled: true,
    });
    expect(find(sleepMenuItems(undefined, true, actions()), t.sleep.endOfTrack)).toMatchObject({
      disabled: false,
    });
  });

  it("disables «Until end of track» for a live broadcast and says why, the presets stay", () => {
    const items = sleepMenuItems(undefined, true, actions(), true);
    expect(find(items, t.sleep.endOfTrack)).toMatchObject({ disabled: true, hint: t.sleep.liveNoEnd });
    expect(find(items, t.sleep.minutes(15))).not.toHaveProperty("disabled");
    expect(find(sleepMenuItems(undefined, true, actions(), false), t.sleep.endOfTrack)).not.toHaveProperty("hint");
  });

  it("marks the current choice", () => {
    const checked = (v: SleepView) =>
      labelled(sleepMenuItems(v, true, actions()))
        .filter((i) => i.checked)
        .map((i) => i.label);
    expect(checked(after(45))).toEqual([t.sleep.minutes(45)]);
    expect(checked(after(25))).toEqual([t.sleep.custom]);
    expect(checked(endOfTrack)).toEqual([t.sleep.endOfTrack]);
  });

  it("runs the matching action", () => {
    const a = actions();
    const items = sleepMenuItems(after(30), true, a);
    const run = (label: string) => (find(items, label) as { action: () => void }).action();
    run(t.sleep.minutes(60));
    expect(a.set).toHaveBeenCalledWith({ kind: "after", minutes: 60 });
    run(t.sleep.endOfTrack);
    expect(a.set).toHaveBeenLastCalledWith({ kind: "endOfTrack" });
    run(t.sleep.custom);
    expect(a.custom).toHaveBeenCalled();
    run(t.sleep.off);
    expect(a.off).toHaveBeenCalled();
  });
});
