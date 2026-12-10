import { describe, expect, it } from "vitest";
import { t } from "$lib/i18n";
import type { MixStartReport } from "$lib/ipc/bindings/MixStartReport";
import { mixNotice, queueTitle } from "./mixSeeds";

const report = (over: Partial<MixStartReport> = {}): MixStartReport => ({
  seeds: 3,
  selected: 3,
  failed: 0,
  localOnly: false,
  outcome: "blend",
  ...over,
});
const w = t.selection.mixToast;

describe("mixNotice for a blend", () => {
  it("is silent when every selected track seeded the mix", () => {
    expect(mixNotice(report())).toBeNull();
  });

  it("says how many were used when the selection was spread", () => {
    expect(mixNotice(report({ seeds: 5, selected: 7 }))).toEqual({
      text: w.spread(5, 7),
      level: "info",
    });
  });

  it("counts seeds that got no radio", () => {
    expect(mixNotice(report({ failed: 2 }))).toEqual({ text: w.failed(2), level: "info" });
  });

  it("tells both when both happened", () => {
    const n = mixNotice(report({ seeds: 5, selected: 40, failed: 1 }))!;
    expect(n.text).toBe(`${w.spread(5, 40)}. ${w.failed(1)}`);
    expect(n.connect).toBeUndefined();
  });
});

describe("mixNotice when only the seeds play", () => {
  const only = (reason: MixStartReport["reason"], over: Partial<MixStartReport> = {}) =>
    mixNotice(report({ outcome: "seedsOnly", reason, ...over }));

  it("offline", () => {
    expect(only("offline")).toEqual({ text: w.offline, level: "error" });
  });

  it("no account: offers to connect one", () => {
    expect(only("noAccount")).toEqual({ text: w.noAccount, level: "error", connect: true });
  });

  it("no radio could be built", () => {
    expect(only("noRadio")).toEqual({ text: w.noRadio, level: "error" });
  });

  it("only local files: not an error", () => {
    expect(only("localOnly", { localOnly: true })).toEqual({ text: w.localOnly, level: "info" });
  });

  it("falls back to the flag, then to «no radio», when the reason is missing", () => {
    expect(only(undefined, { localOnly: true })?.text).toBe(w.localOnly);
    expect(only(undefined)?.text).toBe(w.noRadio);
  });

  it("does not mention the spread: the seeds are all that plays", () => {
    expect(only("offline", { seeds: 5, selected: 9 })?.text).toBe(w.offline);
  });
});

describe("queueTitle", () => {
  it("names the blend from two seeds on", () => {
    expect(queueTitle(2)).toBe(t.selection.queueHeader(2));
    expect(queueTitle(5)).toBe(t.selection.queueHeader(5));
  });

  it("is plain «Queue» for no mix or a one-track mix", () => {
    expect(queueTitle(undefined)).toBe(t.queue.title);
    expect(queueTitle(1)).toBe(t.queue.title);
    expect(queueTitle(0)).toBe(t.queue.title);
  });
});
