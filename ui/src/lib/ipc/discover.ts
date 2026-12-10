// «Поиск новых интересов» (specs/012-discovery-game): commands and events of the game.
//
// Types come from the generated bindings (ts-rs, crates/session commands/discover.rs); only
// `Verdict` is the UI's own, because the core takes it as a plain string.
//
// Division of labour the UI assumes (plan «Rules»): the UI asks for every fragment itself with
// `discover_play` (first card, the card after a verdict, after an undo, a replacement for a failed
// one, a retry); `discover_judge` only records the verdict and moves the core's current card on.

import { invoke, on } from "./index";
import type { Card } from "./bindings/Card";
import type { DiscoverError } from "./bindings/DiscoverError";
import type { DiscoverErrorKind } from "./bindings/DiscoverErrorKind";
import type { DiscoverStatus } from "./bindings/DiscoverStatus";
import type { EndedEvent } from "./bindings/EndedEvent";
import type { PreviewEvent } from "./bindings/PreviewEvent";
import type { Progress } from "./bindings/Progress";
import type { ReplaceEvent } from "./bindings/ReplaceEvent";
import type { Round } from "./bindings/Round";
import type { Summary } from "./bindings/Summary";

export type {
  Card,
  DiscoverError,
  DiscoverErrorKind,
  DiscoverStatus,
  EndedEvent,
  PreviewEvent,
  Progress,
  ReplaceEvent,
  Round,
  Summary,
};
export type { PreviewState } from "./bindings/PreviewState";
export type { Reason } from "./bindings/Reason";
export type { DropCount } from "./bindings/DropCount";
export type { DropReason } from "./bindings/DropReason";

export type Verdict = "find" | "skip";

/** What `discover_start` can end in besides a round: the core's `DiscoverError`, of which the deck needs only the kind and the message. */
export type StartFailure = { kind: DiscoverErrorKind; message?: string };

export const discoverStatus = () => invoke<DiscoverStatus>("discover_status");
export const discoverStart = (size: number) => invoke<Round>("discover_start", { size });
export const discoverPlay = (roundId: string, trackId: string) =>
  invoke<void>("discover_play", { roundId, trackId });
export const discoverReplay = () => invoke<void>("discover_replay");
/** The whole track from 0:00, still inside the game (not logged as a play). */
export const discoverFull = () => invoke<void>("discover_full");
export const discoverJudge = (roundId: string, trackId: string, verdict: Verdict) =>
  invoke<Progress>("discover_judge", { roundId, trackId, verdict });
/** Takes back the last verdict of this round and returns that card, or null when there is none. */
export const discoverUndo = (roundId: string) => invoke<Card | null>("discover_undo", { roundId });
export const discoverEnd = (roundId: string) => invoke<Summary>("discover_end", { roundId });
/** Leaves the game: the music from before comes back, paused. */
export const discoverClose = () => invoke<void>("discover_close");
export const discoverPlayFinds = (roundId: string) =>
  invoke<void>("discover_play_finds", { roundId });
export const discoverMixFinds = (roundId: string) =>
  invoke<void>("discover_mix_finds", { roundId });

export const onDiscoverPreview = (h: (e: PreviewEvent) => void) =>
  on<PreviewEvent>("discover:preview", h);
export const onDiscoverReplace = (h: (e: ReplaceEvent) => void) =>
  on<ReplaceEvent>("discover:replace", h);
/** Something else started playing (tray, another screen): the round is over, the old queue is dropped. */
export const onDiscoverEnded = (h: (e: EndedEvent) => void) =>
  on<EndedEvent>("discover:ended", h);

/** Reads the core's `DiscoverError`; anything else (a thrown Error, a string) counts as `failed`. */
export function startFailure(e: unknown): StartFailure {
  if (e && typeof e === "object" && "kind" in e) {
    const { kind, message } = e as Partial<DiscoverError>;
    if (kind === "offline" || kind === "empty" || kind === "failed")
      return { kind, message: typeof message === "string" ? message : undefined };
  }
  return { kind: "failed", message: e instanceof Error ? e.message : String(e) };
}
