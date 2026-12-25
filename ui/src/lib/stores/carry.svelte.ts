// «Continue on phone»: the core's status, the hint and the in-flight send as page state.
// What to show is decided by the pure functions in carryView.ts.

import {
  carryAcceptHint,
  carryDismissHint,
  carryHint,
  carrySend,
  carryStatus,
  onCarryHint,
  onCarryResult,
  onCarryStatus,
  type CarryHint,
  type CarryStatus,
} from "$lib/ipc/carry";
import { t } from "$lib/i18n";
import { player } from "./player.svelte";
import { toasts } from "./overlay.svelte";
import { room } from "./room.svelte";
import { button, HINT_AFTER_HIDDEN_MS, refusalText, showHint } from "./carryView";

class CarryStore {
  status = $state<CarryStatus | null>(null);
  hint = $state<CarryHint | null>(null);
  /** The hint is on screen; once shown it stays until it is dismissed, accepted or local play starts. */
  hintShown = $state(false);
  /** A press is on its way to the core (before `carry:status` says `sending`). */
  pending = $state(false);

  #receivedAt = 0;
  #visibleSince = Date.now();
  #hiddenFor = Infinity; // cold start
  #hiddenAt: number | null = null;
  #dismissed: number | null = null;
  #started = false;

  /** The button as it should look right now. */
  view = $derived(
    (() => {
      const v = button(this.status, !player.track, t.carry);
      // A room's queue is not handed to the phone (019).
      if (room.active && v.visible) return { ...v, disabled: true, reason: t.room.guestOnly };
      return this.pending && !v.sending ? { ...v, disabled: true, sending: true, reason: t.carry.sending } : v;
    })(),
  );

  async init() {
    if (this.#started) return;
    this.#started = true;
    await Promise.all([
      onCarryStatus((s) => {
        this.status = s;
        if (s.sending) this.pending = false;
      }),
      onCarryHint((h) => this.#setHint(h)),
      onCarryResult((r) => {
        this.pending = false;
        if (r.ok) toasts.push(t.carry.playingOn(this.status?.peerName ?? ""));
        else toasts.push(refusalText(r.reason, t.carry), "error");
      }),
    ]);
    this.status = await carryStatus().catch(() => this.status);
    this.#setHint(await carryHint().catch(() => null));

    document.addEventListener("visibilitychange", () => void this.#visibility());
  }

  async #visibility() {
    if (document.visibilityState !== "visible") {
      this.#hiddenAt = Date.now();
      return;
    }
    if (this.#hiddenAt === null) return;
    const hidden = Date.now() - this.#hiddenAt;
    this.#hiddenAt = null;
    this.#hiddenFor = hidden;
    this.#visibleSince = Date.now();
    this.hintShown = false;
    // The core re-evaluates when the window is shown; ask too, in case the event raced.
    if (hidden >= HINT_AFTER_HIDDEN_MS) this.#setHint(await carryHint().catch(() => null));
  }

  #setHint(h: CarryHint | null) {
    this.hint = h;
    this.#receivedAt = Date.now();
    this.hintShown = false;
    this.refreshHint();
  }

  /** Re-checks the hint against local playback; called when playback changes. */
  refreshHint() {
    // Local playback ends the offer for this state for good (FR-010).
    if (player.playing && this.hint) this.#dismissed = this.hint.stamp;
    if (this.hintShown) {
      if (!this.hint || player.playing) this.hintShown = false;
      return;
    }
    this.hintShown = showHint(this.hint, {
      visibleSince: this.#visibleSince,
      hiddenFor: this.#hiddenFor,
      receivedAt: this.#receivedAt,
      playing: player.playing,
      dismissed: this.#dismissed,
    });
  }

  /** The hotkey: nothing without a paired phone, the reason as a toast when it can't work. */
  hotkey() {
    const v = this.view;
    if (!v.visible) return;
    if (v.disabled) {
      if (v.reason) toasts.push(v.reason);
      return;
    }
    void this.send();
  }

  async send() {
    if (this.view.disabled || this.pending) return;
    this.pending = true;
    try {
      await carrySend();
    } catch (e) {
      this.pending = false;
      toasts.push(refusalText({ failed: e instanceof Error ? e.message : "" }, t.carry), "error");
    }
  }

  async accept() {
    const stamp = this.hint?.stamp;
    this.hintShown = false;
    if (stamp === undefined) return;
    try {
      await carryAcceptHint(stamp);
    } catch (e) {
      toasts.push(refusalText({ failed: e instanceof Error ? e.message : "" }, t.carry), "error");
    }
  }

  dismiss() {
    const stamp = this.hint?.stamp;
    this.hintShown = false;
    if (stamp === undefined) return;
    this.#dismissed = stamp;
    void carryDismissHint(stamp).catch(() => {});
  }
}

export const carry = new CarryStore();
