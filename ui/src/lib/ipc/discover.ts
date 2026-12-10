// «Поиск новых интересов» (specs/012-discovery-game): commands and events of the game.
//
// TODO(012 T022): replace with generated bindings. The backend (crates/session
// commands/discover.rs) does not exist yet, so the types below are written by hand from
// plan.md «Interfaces»; the shapes of `Reason`, `Progress` and `Summary` are a best guess
// and are the first thing to check against the ts-rs output.
//
// Division of labour the UI assumes (plan «Rules»): the UI asks for every fragment itself with
// `discover_play` (first card, the card after a verdict, after an undo, a replacement for a failed
// one, a retry); `discover_judge` only records the verdict and moves the core's current card on.

import { invoke, on } from "./index";
import type { Track } from "./bindings/Track";

export type DiscoverStatus = {
  online: boolean;
  /** A YouTube Music guest session: cards work, the heart does not. */
  guest: boolean;
  /** The last chosen round size (10, 15 or 20). */
  roundSize: number;
  /** How many tracks «Находки» holds. */
  finds: number;
};

/** Why a card was picked; shown as a chip. */
export type Reason =
  | { kind: "likeArtist"; artist: string }
  | { kind: "newRelease" }
  | { kind: "chart"; rank: number }
  | { kind: "forYou" }
  | { kind: "popular" };

export type Card = {
  track: Track;
  reason: Reason;
  /** Where the fragment starts and how long it is (from `preview_window`). */
  startMs: number;
  lenMs: number;
};

export type Round = {
  id: string;
  /** Only the round's own cards; the reserve stays in the core, which replaces failed cards. */
  cards: Card[];
  /** Fewer cards than asked: not enough new tracks. */
  short: boolean;
  /** No play history yet, so the cards are the popular ones. */
  emptyHistory: boolean;
};

export type Verdict = "find" | "skip";

export type Progress = { judged: number; finds: number };

export type Summary = {
  /** The round's finds in swipe order. */
  finds: Track[];
  /** Cards judged (the «M» of «K из M»). */
  judged: number;
  /** «Находки», to open it. */
  playlistId: string | null;
  /** The reserve ran out after replacements, so the round ended early. */
  short: boolean;
};

export type PreviewState = "loading" | "playing" | "ended" | "failed";
export type PreviewEvent = { trackId: string; state: PreviewState };
/** `failed` is the id of the card that could not play; `card` is its replacement, or null when the reserve is empty. */
export type ReplaceEvent = { roundId: string; failed: string; card: Card | null };

/** What `discover_start` can end in besides a round. */
export type StartFailure =
  { kind: "offline" } | { kind: "empty" } | { kind: "other"; message: string };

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
export const onDiscoverEnded = (h: (e: { roundId: string }) => void) =>
  on<{ roundId: string }>("discover:ended", h);

/** Turns the core's error into the game's outcomes. `offline` and `empty` are the error kinds of the same name once T017 defines them; `network` is today's nearest kind. */
export function startFailure(e: unknown): StartFailure {
  const kind =
    e && typeof e === "object" && "kind" in e ? String((e as { kind: unknown }).kind) : "";
  if (kind === "offline" || kind === "network") return { kind: "offline" };
  if (kind === "empty") return { kind: "empty" };
  return { kind: "other", message: e instanceof Error ? e.message : String(e) };
}
