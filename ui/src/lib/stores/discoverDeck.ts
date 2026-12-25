// The discovery game's deck as a pure state machine (specs/012-discovery-game, plan «Rules»).
// No IPC, no timers, no DOM: `step` takes the state and an event and returns the next state plus
// the effects the store must run (commands, a toast). The store (discover.svelte.ts) feeds it
// clicks, keys, animation ends and the core's answers, which is what the tests do as well.
//
// Why a machine: a card has many ways to be answered at once (a drag, an arrow key, a button,
// the core replacing it, the round ending under it), and the spec wants exactly one verdict per
// card and no stale load ever to play over the next card.

import type { Card, Round, StartFailure, Summary, Verdict, PreviewState } from "$lib/ipc/discover";
import type { Track } from "$lib/ipc/bindings/Track";

/** A drag past this share of the card's width decides it (plan: 30 %). */
export const SWIPE_FRACTION = 0.3;
/** …or a fling faster than this, in px per ms (plan: 0.6). */
export const FLING_PX_PER_MS = 0.6;
/** A fling must also have travelled this far, so a twitch of the pointer on release is not a verdict. */
export const MIN_FLING_PX = 24;

export type Judged = { track: Track; verdict: Verdict };

type Base = {
  /** Bumped on every start and on every leave; a load that carries an older number is stale. */ seq: number;
};

export type Deck = Base &
  (
    | { phase: "idle" }
    | { phase: "loading" }
    | {
        phase: "card";
        roundId: string;
        /** The round's cards; a replacement swaps one in place, a missing reserve removes one. */
        cards: Card[];
        /** The card on show. Equals `judged.length`. */
        index: number;
        judged: Judged[];
        short: boolean;
        emptyHistory: boolean;
        /** What the core last said about each card's fragment, by track id. */
        previews: Record<string, PreviewState>;
        /** Hearts pressed in this round, by track id; the card's own `liked` is the start. */
        liked: Record<string, boolean>;
        /** The verdict being animated out. Everything is ignored until `exitDone`. */
        exiting: Verdict | null;
        /** An undo is on its way to the core. */
        undoing: boolean;
      }
    | { phase: "failed"; message: string }
    | { phase: "empty" }
    | { phase: "offline" }
    | {
        phase: "summary";
        roundId: string;
        /** Null while the core is asked; the screen shows the local one meanwhile. */
        summary: Summary | null;
        judged: Judged[];
        /** Cards in the round when it ended (replacements keep it, a drained reserve lowers it). */
        total: number;
        short: boolean;
      }
  );

type Card_ = Extract<Deck, { phase: "card" }>;
type Summary_ = Extract<Deck, { phase: "summary" }>;

/** What a person can ask of a card (keys, buttons, drag). */
export type Action = Verdict | "undo" | "end" | "replay" | "full" | "like" | "toggle" | "retry";

export type Effect =
  | { cmd: "start"; token: number; size: number }
  | { cmd: "play"; roundId: string; trackId: string }
  | { cmd: "judge"; roundId: string; trackId: string; verdict: Verdict }
  | { cmd: "undo"; roundId: string }
  | { cmd: "end"; roundId: string }
  | { cmd: "replay" }
  | { cmd: "full" }
  /** Pause or resume the fragment through the player (the core has no pause command of its own). */
  | { cmd: "toggle" }
  | { cmd: "like"; trackId: string; liked: boolean }
  | { cmd: "toast"; kind: "replaced" | "shorter" };

export type Ev =
  | { type: "begin"; size: number; online: boolean }
  | { type: "loaded"; token: number; round: Round }
  | { type: "loadFailed"; token: number; failure: StartFailure }
  | { type: "input"; action: Action }
  | { type: "exitDone" }
  | { type: "undone"; card: Card | null }
  | { type: "preview"; trackId: string; state: PreviewState }
  | { type: "replace"; failed: string; card: Card | null }
  /** `discover:ended`: something else took the player, the round is over. */
  | { type: "ended"; roundId: string }
  | { type: "summary"; roundId: string; summary: Summary }
  | { type: "summaryFailed"; roundId: string }
  /** Leaving the screen. */
  | { type: "reset" };

export type Step = { deck: Deck; effects: Effect[] };

export const initial = (): Deck => ({ phase: "idle", seq: 0 });

const same = (deck: Deck): Step => ({ deck, effects: [] });

// ---- Reading the state ----

export function currentCard(deck: Deck): Card | null {
  return deck.phase === "card" ? (deck.cards[deck.index] ?? null) : null;
}

export const findsOf = (judged: Judged[]) => judged.filter((j) => j.verdict === "find");

/** «3 / 15 · Finds: 1»: the number on show is 1-based and never above the total. */
export function progressOf(deck: Deck): { position: number; total: number; finds: number } {
  if (deck.phase !== "card") return { position: 0, total: 0, finds: 0 };
  const total = deck.cards.length;
  return { position: Math.min(deck.index + 1, total), total, finds: findsOf(deck.judged).length };
}

/** Undo is for the cards of this round only, so there is nothing to take back on the first card. */
export const canUndo = (deck: Deck): boolean =>
  deck.phase === "card" && deck.judged.length > 0 && !deck.exiting && !deck.undoing;

/** The current card's fragment; before the core says anything it is loading. */
export function previewOf(deck: Deck): PreviewState {
  const card = currentCard(deck);
  return card && deck.phase === "card" ? (deck.previews[card.track.id] ?? "loading") : "loading";
}

export function isLiked(deck: Deck, card: Card): boolean {
  return deck.phase === "card" ? (deck.liked[card.track.id] ?? card.track.liked) : card.track.liked;
}

/** The summary to draw: the core's, or what this machine knows until the core answers. */
export function summaryOf(deck: Summary_): Summary {
  return (
    deck.summary ?? {
      finds: findsOf(deck.judged).map((j) => j.track),
      judged: deck.judged.length,
      total: deck.total,
      playlistId: null,
      short: deck.short,
    }
  );
}

/** Which headline the summary gets: none of K = 0 reads «nothing caught your ear», no play buttons. */
export function summaryKind(s: Pick<Summary, "finds" | "judged" | "short">): {
  kind: "none" | "found";
  short: boolean;
} {
  return { kind: s.finds.length === 0 ? "none" : "found", short: s.short };
}

// ---- Drag ----

/** Whether a release at `dx` px from the centre, moving `vx` px/ms, decides the card; the sign of
 * the fling wins over the side the card was dragged to (a flick back is a change of mind). */
export function decide(dx: number, vx: number, width: number): Verdict | null {
  if (!(width > 0)) return null;
  const fling = Math.abs(vx) >= FLING_PX_PER_MS && Math.abs(dx) >= MIN_FLING_PX;
  if (!fling && Math.abs(dx) < width * SWIPE_FRACTION) return null;
  return (fling ? vx : dx) > 0 ? "find" : "skip";
}

// ---- Keys ----

export type KeyInfo = {
  code: string;
  ctrlKey?: boolean;
  metaKey?: boolean;
  altKey?: boolean;
  shiftKey?: boolean;
  isComposing?: boolean;
  /** The target is a text field. */
  typing: boolean;
  /** A dialog, the shortcuts help or the full-screen player is over the deck. */
  covered?: boolean;
};

/** The action of a key, or null when the key is not the game's. It answers even while a card
 * animates out (and `step` then ignores it), so the key is still kept from the global hotkeys:
 * ← must never seek the fragment under a flying card. Only a shown deck owns keys; text fields
 * and any modifier (Alt+← is back, Ctrl+L is the link box) go to the app. */
export function keyAction(e: KeyInfo, deck: Deck): Action | null {
  if (deck.phase !== "card" || e.typing || e.covered || e.isComposing) return null;
  if (e.ctrlKey || e.metaKey || e.altKey || e.shiftKey) return null;
  switch (e.code) {
    case "ArrowRight":
      return "find";
    case "ArrowLeft":
      return "skip";
    case "Backspace":
      return "undo";
    case "Escape":
      return "end";
    case "KeyL":
      return "like";
    case "Space": {
      // A fragment that ended is replayed; one that failed is retried; otherwise pause / resume.
      const p = previewOf(deck);
      return p === "ended" ? "replay" : p === "failed" ? "retry" : "toggle";
    }
  }
  return null;
}

// ---- The machine ----

export const input = (deck: Deck, action: Action): Step => step(deck, { type: "input", action });

function toSummary(deck: Card_): Summary_ {
  return {
    phase: "summary",
    seq: deck.seq,
    roundId: deck.roundId,
    summary: null,
    judged: deck.judged,
    total: deck.cards.length,
    short: deck.short,
  };
}

/** Moves to the summary and asks the core for it. */
function finish(deck: Card_, effects: Effect[] = []): Step {
  return { deck: toSummary(deck), effects: [...effects, { cmd: "end", roundId: deck.roundId }] };
}

function play(deck: Card_, card: Card): Effect {
  return { cmd: "play", roundId: deck.roundId, trackId: card.track.id };
}

export function step(deck: Deck, ev: Ev): Step {
  switch (ev.type) {
    case "begin": {
      // A round in progress is left by ending it, never by starting another over it.
      if (deck.phase === "loading" || deck.phase === "card") return same(deck);
      const seq = deck.seq + 1;
      if (!ev.online) return { deck: { phase: "offline", seq }, effects: [] };
      return {
        deck: { phase: "loading", seq },
        effects: [{ cmd: "start", token: seq, size: ev.size }],
      };
    }

    case "loaded": {
      if (deck.phase !== "loading" || ev.token !== deck.seq) return same(deck);
      const { round } = ev;
      if (round.cards.length === 0) return { deck: { phase: "empty", seq: deck.seq }, effects: [] };
      const next: Card_ = {
        phase: "card",
        seq: deck.seq,
        roundId: round.id,
        cards: round.cards,
        index: 0,
        judged: [],
        short: round.short,
        emptyHistory: round.emptyHistory,
        previews: {},
        liked: {},
        exiting: null,
        undoing: false,
      };
      return { deck: next, effects: [play(next, round.cards[0])] };
    }

    case "loadFailed": {
      if (deck.phase !== "loading" || ev.token !== deck.seq) return same(deck);
      const f = ev.failure;
      const next: Deck =
        f.kind === "offline"
          ? { phase: "offline", seq: deck.seq }
          : f.kind === "empty"
            ? { phase: "empty", seq: deck.seq }
            : { phase: "failed", seq: deck.seq, message: f.message ?? "" };
      return { deck: next, effects: [] };
    }

    case "reset":
      return { deck: { phase: "idle", seq: deck.seq + 1 }, effects: [] };

    case "input":
      return onInput(deck, ev.action);

    case "exitDone": {
      if (deck.phase !== "card" || !deck.exiting) return same(deck);
      const next = { ...deck, index: deck.index + 1, exiting: null };
      // The last card went: the summary. Its fragment was never started, there is no next one.
      if (next.index >= next.cards.length) return finish(next);
      return { deck: next, effects: [] };
    }

    case "undone": {
      if (deck.phase !== "card" || !deck.undoing) return same(deck);
      const back = deck.judged[deck.judged.length - 1];
      // The core had nothing to take back, or took back another card: keep what is on show.
      if (!ev.card || !back || back.track.id !== ev.card.track.id)
        return { deck: { ...deck, undoing: false }, effects: [] };
      const cards = deck.cards.slice();
      cards[deck.index - 1] = ev.card;
      const previews = { ...deck.previews, [ev.card.track.id]: "loading" as const };
      const next: Card_ = {
        ...deck,
        cards,
        index: deck.index - 1,
        judged: deck.judged.slice(0, -1),
        previews,
        undoing: false,
      };
      return { deck: next, effects: [play(next, ev.card)] };
    }

    case "preview": {
      if (deck.phase !== "card") return same(deck);
      // A late event of a card already judged is kept under its own id and never reaches the card on show.
      if (!deck.cards.some((c) => c.track.id === ev.trackId)) return same(deck);
      if (deck.previews[ev.trackId] === ev.state) return same(deck);
      return {
        deck: { ...deck, previews: { ...deck.previews, [ev.trackId]: ev.state } },
        effects: [],
      };
    }

    case "replace": {
      if (deck.phase !== "card") return same(deck);
      const at = deck.cards.findIndex((c) => c.track.id === ev.failed);
      // Only a card not yet judged is replaced; the one flying out has its verdict.
      const first = deck.exiting ? deck.index + 1 : deck.index;
      if (at < first) return same(deck);
      const previews = { ...deck.previews };
      delete previews[ev.failed];
      const cards = deck.cards.slice();
      if (ev.card) {
        cards[at] = ev.card;
        const next: Card_ = { ...deck, cards, previews };
        const effects: Effect[] = [{ cmd: "toast", kind: "replaced" }];
        // The card that is (or, under a fly-out, is about to be) on show gets its fragment now.
        if (at === first) effects.push(play(next, ev.card));
        return { deck: next, effects };
      }
      // The reserve is out: the round gets shorter.
      cards.splice(at, 1);
      const next: Card_ = { ...deck, cards, previews, short: true };
      const effects: Effect[] = [{ cmd: "toast", kind: "shorter" }];
      if (next.index >= cards.length && !next.exiting) return finish(next, effects);
      if (at === first && cards[at]) effects.push(play(next, cards[at]));
      return { deck: next, effects };
    }

    case "ended": {
      if (deck.phase !== "card" || deck.roundId !== ev.roundId) return same(deck);
      return finish(deck);
    }

    case "summary": {
      if (deck.phase !== "summary" || deck.roundId !== ev.roundId) return same(deck);
      return { deck: { ...deck, summary: ev.summary }, effects: [] };
    }

    case "summaryFailed":
      return same(deck);
  }
}

function onInput(deck: Deck, action: Action): Step {
  if (deck.phase === "loading") {
    // «Cancel» while the pool is built: the answer that comes later is stale.
    return action === "end"
      ? { deck: { phase: "idle", seq: deck.seq + 1 }, effects: [] }
      : same(deck);
  }
  // One verdict per card; nothing else is taken while it animates out or an undo is on its way.
  if (deck.phase !== "card" || deck.exiting || deck.undoing) return same(deck);
  const card = deck.cards[deck.index];
  if (!card) return same(deck);
  const id = card.track.id;

  switch (action) {
    case "find":
    case "skip": {
      const next: Card_ = {
        ...deck,
        judged: [...deck.judged, { track: card.track, verdict: action }],
        exiting: action,
      };
      const effects: Effect[] = [
        { cmd: "judge", roundId: deck.roundId, trackId: id, verdict: action },
      ];
      // The next fragment starts now, under the fly-out, so it is ready when its card lands.
      const after = deck.cards[deck.index + 1];
      if (after) effects.push(play(next, after));
      return { deck: next, effects };
    }
    case "undo":
      if (deck.judged.length === 0) return same(deck);
      return {
        deck: { ...deck, undoing: true },
        effects: [{ cmd: "undo", roundId: deck.roundId }],
      };
    case "end":
      return finish(deck);
    case "replay":
    case "full":
      return {
        deck: { ...deck, previews: { ...deck.previews, [id]: "loading" } },
        effects: [{ cmd: action }],
      };
    case "retry":
      return {
        deck: { ...deck, previews: { ...deck.previews, [id]: "loading" } },
        effects: [play(deck, card)],
      };
    case "toggle":
      return { deck, effects: [{ cmd: "toggle" }] };
    case "like": {
      const liked = !isLiked(deck, card);
      return {
        deck: { ...deck, liked: { ...deck.liked, [id]: liked } },
        effects: [{ cmd: "like", trackId: id, liked }],
      };
    }
  }
}

// ---- The fragment's window ----

/** Mirrors `preview_window` in crates/library/src/discover.rs (the core picks the window, the UI
 *  only draws it): short tracks play whole, others play 30 s from 30 % of the way in, never in
 *  the intro nor too close to the end. Keep the two in step. */
export function fragmentWindow(durationMs: number): { startMs: number; lengthMs: number } {
  if (durationMs <= 0) return { startMs: 0, lengthMs: 30_000 };
  if (durationMs < 75_000) return { startMs: 0, lengthMs: durationMs };
  const thirty = Math.floor((durationMs * 3) / 10 / 1000) * 1000;
  const startMs = Math.min(Math.max(thirty, 25_000), durationMs - 40_000);
  return { startMs, lengthMs: 30_000 };
}

/**
 * The length the fragment is counted by: the player's once it plays this card, else the card's.
 * Popular songs come without one (0), and the core cuts their fragment by the real length.
 */
export function cardLength(mine: boolean, playerMs: number, cardMs: number): number {
  return (mine && playerMs) || cardMs;
}

/** How far into its fragment the player is, 0..1, for a position in the whole track. */
export function fragmentProgress(positionMs: number, durationMs: number): number {
  const { startMs, lengthMs } = fragmentWindow(durationMs);
  return Math.max(0, Math.min(1, (positionMs - startMs) / lengthMs));
}
