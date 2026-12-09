// «Continue on phone» (crates/session/src/commands/carry.rs): hand the queue to the paired phone,
// and the hint «Played on the phone — continue?». State arrives as `carry:*` events.

import { invoke, on } from "./index";

// Provisional until bindings land (010 T029)
export type CarryStatus = {
  paired: boolean;
  peerName: string | null;
  /** A live link to the phone is up right now. */
  reachable: boolean;
  /** The phone runs a build that can't take a handoff (peer_rev < 2). */
  peerOutdated: boolean;
  sending: boolean;
};
export type CarryHint = {
  /** Identifies the remembered state; the dismissed stamp is compared against it. */
  stamp: number;
  peerName: string;
  title: string;
  coverKey: string | null;
  /** Where the phone stopped, ms. */
  positionMs: number;
};
export type CarryReason = "nothing" | "busy" | "invalid" | "timeout" | "unreachable" | { failed: string };
export type CarryResult = { ok: boolean; reason?: CarryReason | null };
/** `TrayMenuSnapshot` once it carries the status (the core adds `carry`); `tray_menu_action` gets `"continue"`. */
export type WithCarry<T> = T & { carry?: CarryStatus | null };
// End of provisional block

export const carryStatus = () => invoke<CarryStatus>("carry_status");
/** Hands the queue to the phone and pauses here; the answer comes as `carry:result`. */
export const carrySend = () => invoke<void>("carry_send");
export const carryHint = () => invoke<CarryHint | null>("carry_hint");
export const carryAcceptHint = () => invoke<void>("carry_accept_hint");
export const carryDismissHint = (stamp: number) => invoke<void>("carry_dismiss_hint", { stamp });

export const onCarryStatus = (h: (s: CarryStatus) => void) => on<CarryStatus>("carry:status", h);
export const onCarryHint = (h: (s: CarryHint | null) => void) => on<CarryHint | null>("carry:hint", h);
export const onCarryResult = (h: (r: CarryResult) => void) => on<CarryResult>("carry:result", h);
