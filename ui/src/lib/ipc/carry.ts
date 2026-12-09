// «Continue on phone» (crates/session/src/commands/carry.rs): hand the queue to the paired phone,
// and the hint «Played on the phone — continue?». State arrives as `carry:*` events.

import { invoke, on } from "./index";

import type { CarryStatus } from "./bindings/CarryStatus";
import type { CarryHint } from "./bindings/CarryHint";
import type { CarryResult } from "./bindings/CarryResult";
export type { CarryStatus } from "./bindings/CarryStatus";
export type { CarryHint } from "./bindings/CarryHint";
export type { CarryReason } from "./bindings/CarryReason";
export type { CarryResult } from "./bindings/CarryResult";
/** `TrayMenuSnapshot` already carries `carry`; kept as an alias for the tray code. */
export type WithCarry<T> = T & { carry?: CarryStatus | null };

export const carryStatus = () => invoke<CarryStatus>("carry_status");
/** Hands the queue to the phone and pauses here; the answer comes as `carry:result`. */
export const carrySend = () => invoke<void>("carry_send");
export const carryHint = () => invoke<CarryHint | null>("carry_hint");
export const carryAcceptHint = (stamp: number) => invoke<void>("carry_accept_hint", { stamp });
export const carryDismissHint = (stamp: number) => invoke<void>("carry_dismiss_hint", { stamp });

export const onCarryStatus = (h: (s: CarryStatus) => void) => on<CarryStatus>("carry:status", h);
export const onCarryHint = (h: (s: CarryHint | null) => void) => on<CarryHint | null>("carry:hint", h);
export const onCarryResult = (h: (r: CarryResult) => void) => on<CarryResult>("carry:result", h);
