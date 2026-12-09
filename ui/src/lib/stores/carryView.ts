// What the «Continue on phone» button and hint show, as pure functions of the core's state
// (010 T032). The words come in as a parameter so the tray menu, which has a smaller
// dictionary, can use the same logic.

import type { CarryHint, CarryReason, CarryStatus } from "$lib/ipc/carry";

export type CarryWords = {
  continueOn: (name: string) => string;
  continuePhone: string;
  unreachable: string;
  outdated: string;
  emptyQueue: string;
  sending: string;
  refused: { nothing: string; busy: string; invalid: string; timeout: string; unreachable: string; failed: string };
};

export type ButtonView = {
  /** Only a paired phone gets a button. */
  visible: boolean;
  disabled: boolean;
  label: string;
  /** Why it is disabled (the tooltip); empty when it isn't. */
  reason: string;
  sending: boolean;
};

export function button(status: CarryStatus | null | undefined, queueEmpty: boolean, w: CarryWords): ButtonView {
  if (!status?.paired) return { visible: false, disabled: true, label: "", reason: "", sending: false };
  const label = status.peerName ? w.continueOn(status.peerName) : w.continuePhone;
  const view = (disabled: boolean, reason: string): ButtonView => ({
    visible: true,
    disabled,
    label,
    reason,
    sending: status.sending,
  });
  if (status.sending) return view(true, w.sending);
  if (status.peerOutdated) return view(true, w.outdated);
  if (!status.reachable) return view(true, w.unreachable);
  if (queueEmpty) return view(true, w.emptyQueue);
  return view(false, "");
}

/** The toast for a refused or failed handoff. */
export function refusalText(reason: CarryReason | null | undefined, w: CarryWords): string {
  if (!reason) return w.refused.failed;
  if (typeof reason === "object") return reason.failed || w.refused.failed;
  return w.refused[reason] ?? w.refused.failed;
}

/** A hint shows after the app was away this long (cold start counts as infinitely long). */
export const HINT_AFTER_HIDDEN_MS = 5 * 60_000;
/** A hint that arrives later than this after the window opened is too late to pop up. */
export const HINT_LATE_MS = 15_000;

export type HintContext = {
  /** When the window became visible (ms, epoch): cold start or back from hiding. */
  visibleSince: number;
  /** How long it was hidden before that; `Infinity` for a cold start. */
  hiddenFor: number;
  /** When the hint reached the page (ms, epoch). */
  receivedAt: number;
  /** Something plays on this PC now. */
  playing: boolean;
  /** The stamp of the hint the user dismissed last, if any. */
  dismissed: number | null;
};

export function showHint(hint: CarryHint | null | undefined, c: HintContext): boolean {
  if (!hint) return false;
  if (c.playing) return false;
  if (c.dismissed === hint.stamp) return false;
  if (c.hiddenFor < HINT_AFTER_HIDDEN_MS) return false;
  // A hint already there when the window opened passes; a late one only within 15 s of it.
  return c.receivedAt - c.visibleSince <= HINT_LATE_MS;
}

/** `m:ss` of a position in ms. */
export function clock(ms: number): string {
  const s = Math.max(0, Math.floor(ms / 1000));
  return `${Math.floor(s / 60)}:${String(s % 60).padStart(2, "0")}`;
}
