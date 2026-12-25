import { describe, expect, it } from "vitest";
import {
  canUndo,
  cardLength,
  fragmentProgress,
  fragmentWindow,
  currentCard,
  decide,
  initial,
  input,
  isLiked,
  keyAction,
  previewOf,
  progressOf,
  step,
  summaryKind,
  summaryOf,
  type Deck,
  type Effect,
  type Ev,
  type KeyInfo,
} from "./discoverDeck";
import type { Card, Round, Summary } from "$lib/ipc/discover";
import type { Track } from "$lib/ipc/bindings/Track";

const track = (n: number, liked = false): Track => ({
  id: `trk${n}`.padEnd(11, "x"),
  title: `Song ${n}`,
  artists: [{ name: `Artist ${n}` }],
  durationMs: 200_000,
  state: "remote",
  liked,
  myPlays: 0,
});
const card = (n: number, liked = false): Card => ({
  track: track(n, liked),
  reason: { kind: "forYou" },
  startMs: 60_000,
  lenMs: 30_000,
});
const id = (n: number) => track(n).id;
const round = (n: number, over: Partial<Round> = {}): Round => ({
  id: "r1",
  cards: Array.from({ length: n }, (_, i) => card(i)),
  short: false,
  emptyHistory: false,
  ...over,
});

/** Runs events one after another; collects every effect. */
function run(deck: Deck, ...events: Ev[]): { deck: Deck; effects: Effect[] } {
  const effects: Effect[] = [];
  for (const ev of events) {
    const s = step(deck, ev);
    deck = s.deck;
    effects.push(...s.effects);
  }
  return { deck, effects };
}

/** A deck on its first card of an `n`-card round. */
function started(n = 3, over: Partial<Round> = {}): Deck {
  return run(
    initial(),
    { type: "begin", size: n, online: true },
    { type: "loaded", token: 1, round: round(n, over) },
  ).deck;
}

/** Judges the current card and lets its animation end. */
const answer = (deck: Deck, a: "find" | "skip") =>
  run(deck, { type: "input", action: a }, { type: "exitDone" });

function card_(deck: Deck) {
  if (deck.phase !== "card") throw new Error(`phase is ${deck.phase}`);
  return deck;
}

describe("transitions", () => {
  it("goes idle → loading → card → summary", () => {
    let s = step(initial(), { type: "begin", size: 2, online: true });
    expect(s.deck.phase).toBe("loading");
    expect(s.effects).toEqual([{ cmd: "start", token: 1, size: 2 }]);

    s = step(s.deck, { type: "loaded", token: 1, round: round(2) });
    expect(s.deck.phase).toBe("card");
    // The first fragment is asked for at once.
    expect(s.effects).toEqual([{ cmd: "play", roundId: "r1", trackId: id(0) }]);

    s = step(s.deck, { type: "input", action: "find" });
    s = step(s.deck, { type: "exitDone" });
    expect(card_(s.deck).index).toBe(1);

    s = step(s.deck, { type: "input", action: "skip" });
    s = step(s.deck, { type: "exitDone" });
    // The last card gone: the summary, and the core is asked for it.
    expect(s.deck.phase).toBe("summary");
    expect(s.effects).toEqual([{ cmd: "end", roundId: "r1" }]);
  });

  it("starts the next fragment under the fly-out, not after it", () => {
    const s = input(started(3), "find");
    expect(s.effects).toEqual([
      { cmd: "judge", roundId: "r1", trackId: id(0), verdict: "find" },
      { cmd: "play", roundId: "r1", trackId: id(1) },
    ]);
  });

  it("asks for no next fragment after the last card, only the summary", () => {
    let d = answer(started(2), "skip").deck;
    const s = input(d, "skip");
    expect(s.effects).toEqual([{ cmd: "judge", roundId: "r1", trackId: id(1), verdict: "skip" }]);
    expect(step(s.deck, { type: "exitDone" }).effects).toEqual([{ cmd: "end", roundId: "r1" }]);
  });

  it("does not start a round over a round or a load in progress", () => {
    const loading = step(initial(), { type: "begin", size: 10, online: true }).deck;
    expect(step(loading, { type: "begin", size: 10, online: true }).deck).toBe(loading);
    const playing = started();
    expect(step(playing, { type: "begin", size: 10, online: true })).toEqual({
      deck: playing,
      effects: [],
    });
  });

  it("starts again from the summary, with a new token", () => {
    const d = run(started(1), { type: "input", action: "find" }, { type: "exitDone" }).deck;
    expect(d.phase).toBe("summary");
    const s = step(d, { type: "begin", size: 15, online: true });
    expect(s.deck.phase).toBe("loading");
    expect(s.effects).toEqual([{ cmd: "start", token: 2, size: 15 }]);
  });

  it("Esc ends a round with what was judged; undecided cards get no verdict", () => {
    const d = answer(started(5), "find").deck;
    const s = input(d, "end");
    expect(s.deck.phase).toBe("summary");
    expect(s.effects).toEqual([{ cmd: "end", roundId: "r1" }]);
    const sum = summaryOf(s.deck as Extract<Deck, { phase: "summary" }>);
    expect(sum.judged).toBe(1);
    expect(sum.finds.map((t) => t.id)).toEqual([id(0)]);
  });

  it("takes the core's summary when it arrives, only for its own round", () => {
    const d = input(started(3), "end").deck;
    const core: Summary = { finds: [], judged: 0, total: 0, playlistId: "pl1", short: false };
    expect(step(d, { type: "summary", roundId: "other", summary: core }).deck).toBe(d);
    const done = step(d, { type: "summary", roundId: "r1", summary: core }).deck;
    expect(summaryOf(done as Extract<Deck, { phase: "summary" }>)).toBe(core);
  });

  it("goes to the summary when the core says another player took over", () => {
    const d = started(4);
    const s = step(d, { type: "ended", roundId: "r1" });
    expect(s.deck.phase).toBe("summary");
    expect(s.effects).toEqual([{ cmd: "end", roundId: "r1" }]);
    // …but not for a round that is no longer this one.
    expect(step(d, { type: "ended", roundId: "old" }).deck).toBe(d);
  });

  it("goes back to idle on reset and drops a pending load", () => {
    const loading = step(initial(), { type: "begin", size: 10, online: true }).deck;
    const gone = step(loading, { type: "reset" }).deck;
    expect(gone.phase).toBe("idle");
    expect(step(gone, { type: "loaded", token: 1, round: round(3) }).deck).toBe(gone);
  });
});

describe("loading", () => {
  it("ignores a load result whose token is stale", () => {
    // Started, cancelled, started again: the first answer must not open a round.
    const first = step(initial(), { type: "begin", size: 10, online: true }).deck;
    const cancelled = input(first, "end").deck;
    expect(cancelled.phase).toBe("idle");
    const second = step(cancelled, { type: "begin", size: 10, online: true });
    expect(second.effects).toEqual([{ cmd: "start", token: 3, size: 10 }]);

    const late = step(second.deck, { type: "loaded", token: 1, round: round(3) });
    expect(late.deck).toBe(second.deck);
    expect(late.effects).toEqual([]);
    expect(
      step(second.deck, { type: "loadFailed", token: 1, failure: { kind: "offline" } }).deck,
    ).toBe(second.deck);

    expect(step(second.deck, { type: "loaded", token: 3, round: round(3) }).deck.phase).toBe(
      "card",
    );
  });

  it("ignores a result that arrives when no load is pending", () => {
    const d = started();
    expect(step(d, { type: "loaded", token: 1, round: round(9) }).deck).toBe(d);
    const idle = initial();
    expect(step(idle, { type: "loaded", token: 0, round: round(9) }).deck).toBe(idle);
  });

  it("ignores everything but «cancel» while the round is built", () => {
    const loading = step(initial(), { type: "begin", size: 10, online: true }).deck;
    for (const a of [
      "find",
      "skip",
      "undo",
      "replay",
      "full",
      "like",
      "toggle",
      "retry",
    ] as const) {
      expect(input(loading, a)).toEqual({ deck: loading, effects: [] });
    }
  });
});

describe("offline, empty and failed", () => {
  it("shows the offline state without asking the core when the network is off", () => {
    const s = step(initial(), { type: "begin", size: 10, online: false });
    expect(s.deck.phase).toBe("offline");
    expect(s.effects).toEqual([]);
  });

  it("shows the offline state when the core says so", () => {
    const l = step(initial(), { type: "begin", size: 10, online: true }).deck;
    expect(step(l, { type: "loadFailed", token: 1, failure: { kind: "offline" } }).deck.phase).toBe(
      "offline",
    );
  });

  it("shows the empty state when the core has no round, or an empty one", () => {
    const l = step(initial(), { type: "begin", size: 10, online: true }).deck;
    expect(step(l, { type: "loadFailed", token: 1, failure: { kind: "empty" } }).deck.phase).toBe(
      "empty",
    );
    expect(step(l, { type: "loaded", token: 1, round: round(0) }).deck.phase).toBe("empty");
  });

  it("keeps the message of any other failure, and can try again from every dead end", () => {
    const l = step(initial(), { type: "begin", size: 10, online: true }).deck;
    const f = step(l, {
      type: "loadFailed",
      token: 1,
      failure: { kind: "failed", message: "boom" },
    }).deck;
    expect(f).toMatchObject({ phase: "failed", message: "boom" });
    for (const dead of [
      f,
      step(l, { type: "loadFailed", token: 1, failure: { kind: "empty" } }).deck,
    ]) {
      expect(step(dead, { type: "begin", size: 10, online: true }).deck.phase).toBe("loading");
    }
  });

  it("takes no card input in a dead end", () => {
    const e = step(step(initial(), { type: "begin", size: 10, online: false }).deck, {
      type: "reset",
    }).deck;
    expect(input(e, "find")).toEqual({ deck: e, effects: [] });
  });
});

describe("one verdict per card", () => {
  it("ignores every input while a card is animating out", () => {
    const s = input(started(4), "find");
    for (const a of [
      "find",
      "skip",
      "undo",
      "end",
      "replay",
      "full",
      "like",
      "toggle",
      "retry",
    ] as const) {
      expect(input(s.deck, a)).toEqual({ deck: s.deck, effects: [] });
    }
    expect(card_(s.deck).judged).toHaveLength(1);
    // Once the animation ends the next card takes input again.
    expect(input(step(s.deck, { type: "exitDone" }).deck, "skip").effects[0]).toMatchObject({
      cmd: "judge",
      trackId: id(1),
    });
  });

  it("accepts a verdict while the fragment is still loading, once", () => {
    const d = started(3);
    expect(previewOf(d)).toBe("loading");
    const s = input(d, "skip");
    expect(s.effects[0]).toEqual({ cmd: "judge", roundId: "r1", trackId: id(0), verdict: "skip" });
    // A second press before the animation ends adds nothing.
    expect(input(s.deck, "skip").effects).toEqual([]);
    expect(card_(s.deck).judged).toHaveLength(1);
  });

  it("does not let a late event of a judged card touch the card on show", () => {
    let d = started(3);
    d = answer(d, "skip").deck; // judged while loading
    expect(previewOf(d)).toBe("loading");
    d = step(d, { type: "preview", trackId: id(0), state: "ended" }).deck;
    expect(previewOf(d)).toBe("loading");
    d = step(d, { type: "preview", trackId: id(1), state: "playing" }).deck;
    expect(previewOf(d)).toBe("playing");
  });

  it("ignores a preview event of a card that is not in the round", () => {
    const d = started(2);
    expect(step(d, { type: "preview", trackId: "zzzzzzzzzzz", state: "ended" }).deck).toBe(d);
  });

  it("ignores exitDone with nothing leaving", () => {
    const d = started(2);
    expect(step(d, { type: "exitDone" }).deck).toBe(d);
  });
});

describe("undo", () => {
  it("is off on the first card", () => {
    const d = started(3);
    expect(canUndo(d)).toBe(false);
    expect(input(d, "undo")).toEqual({ deck: d, effects: [] });
  });

  it("is on after a verdict, asks the core and brings the card back", () => {
    let d = answer(started(3), "find").deck;
    expect(canUndo(d)).toBe(true);
    const asked = input(d, "undo");
    expect(asked.effects).toEqual([{ cmd: "undo", roundId: "r1" }]);
    expect(canUndo(asked.deck)).toBe(false); // one at a time
    // Nothing else is taken while the core answers.
    expect(input(asked.deck, "skip").effects).toEqual([]);

    const back = step(asked.deck, { type: "undone", card: card(0) });
    const c = card_(back.deck);
    expect(c.index).toBe(0);
    expect(c.judged).toHaveLength(0);
    expect(progressOf(c)).toEqual({ position: 1, total: 3, finds: 0 });
    expect(previewOf(c)).toBe("loading");
    expect(back.effects).toEqual([{ cmd: "play", roundId: "r1", trackId: id(0) }]);
    expect(canUndo(c)).toBe(false);
  });

  it("goes back one verdict at a time", () => {
    let d = answer(answer(started(4), "find").deck, "skip").deck;
    d = step(input(d, "undo").deck, { type: "undone", card: card(1) }).deck;
    expect(card_(d).index).toBe(1);
    expect(canUndo(d)).toBe(true);
    d = step(input(d, "undo").deck, { type: "undone", card: card(0) }).deck;
    expect(card_(d).index).toBe(0);
    expect(canUndo(d)).toBe(false);
  });

  it("stays where it is when the core had nothing to take back", () => {
    const d = answer(started(3), "skip").deck;
    const s = step(input(d, "undo").deck, { type: "undone", card: null });
    expect(card_(s.deck).index).toBe(1);
    expect(card_(s.deck).judged).toHaveLength(1);
    expect(canUndo(s.deck)).toBe(true);
    expect(s.effects).toEqual([]);
  });

  it("stays where it is when the core took back a different card", () => {
    const d = answer(started(3), "skip").deck;
    const s = step(input(d, "undo").deck, { type: "undone", card: card(2) });
    expect(card_(s.deck).index).toBe(1);
  });

  it("is off after the summary", () => {
    const d = run(started(1), { type: "input", action: "find" }, { type: "exitDone" }).deck;
    expect(d.phase).toBe("summary");
    expect(canUndo(d)).toBe(false);
    expect(input(d, "undo")).toEqual({ deck: d, effects: [] });
    // An undo answer that straggles in does nothing either.
    expect(step(d, { type: "undone", card: card(0) }).deck).toBe(d);
  });

  it("is off while a card animates out", () => {
    const d = input(answer(started(3), "find").deck, "skip").deck;
    expect(canUndo(d)).toBe(false);
  });
});

describe("progress and counts", () => {
  it("counts the position and the finds, with the verdict counted as soon as it is given", () => {
    let d = started(15);
    expect(progressOf(d)).toEqual({ position: 1, total: 15, finds: 0 });
    d = input(d, "find").deck;
    expect(progressOf(d)).toEqual({ position: 1, total: 15, finds: 1 });
    d = step(d, { type: "exitDone" }).deck;
    expect(progressOf(d)).toEqual({ position: 2, total: 15, finds: 1 });
    d = answer(d, "skip").deck;
    expect(progressOf(d)).toEqual({ position: 3, total: 15, finds: 1 });
  });

  it("keeps the hearts per track, starting from the card's own", () => {
    let d = started(2);
    const c = currentCard(d)!;
    expect(isLiked(d, c)).toBe(false);
    const s = input(d, "like");
    expect(s.effects).toEqual([{ cmd: "like", trackId: id(0), liked: true }]);
    d = s.deck;
    expect(isLiked(d, c)).toBe(true);
    // The heart does not decide the card.
    expect(card_(d).exiting).toBeNull();
    expect(input(d, "like").effects).toEqual([{ cmd: "like", trackId: id(0), liked: false }]);
  });

  it("starts un-liking from a card that is already liked", () => {
    const d = run(
      initial(),
      { type: "begin", size: 1, online: true },
      { type: "loaded", token: 1, round: { ...round(1), cards: [card(0, true)] } },
    ).deck;
    expect(input(d, "like").effects).toEqual([{ cmd: "like", trackId: id(0), liked: false }]);
  });
});

describe("fragment controls", () => {
  it("replays, plays the whole track and retries, marking the fragment as loading again", () => {
    let d = step(started(2), { type: "preview", trackId: id(0), state: "ended" }).deck;
    expect(previewOf(d)).toBe("ended");
    let s = input(d, "replay");
    expect(s.effects).toEqual([{ cmd: "replay" }]);
    expect(previewOf(s.deck)).toBe("loading");

    d = step(s.deck, { type: "preview", trackId: id(0), state: "ended" }).deck;
    s = input(d, "full");
    expect(s.effects).toEqual([{ cmd: "full" }]);

    d = step(s.deck, { type: "preview", trackId: id(0), state: "failed" }).deck;
    s = input(d, "retry");
    expect(s.effects).toEqual([{ cmd: "play", roundId: "r1", trackId: id(0) }]);
    expect(previewOf(s.deck)).toBe("loading");
  });

  it("passes pause / resume to the player and changes nothing", () => {
    const d = started(2);
    expect(input(d, "toggle")).toEqual({ deck: d, effects: [{ cmd: "toggle" }] });
  });
});

describe("replacing an unplayable card", () => {
  it("swaps the card for the reserve one in place, keeping the index and the total, with no verdict", () => {
    let d = started(3);
    const before = progressOf(d);
    const s = step(d, { type: "replace", failed: id(0), card: card(9) });
    const c = card_(s.deck);
    expect(c.cards[0].track.id).toBe(id(9));
    expect(progressOf(c)).toEqual(before);
    expect(c.judged).toHaveLength(0);
    expect(s.effects).toEqual([
      { cmd: "toast", kind: "replaced" },
      { cmd: "play", roundId: "r1", trackId: id(9) },
    ]);
  });

  it("replaces a card further down without playing it yet", () => {
    const s = step(started(3), { type: "replace", failed: id(2), card: card(9) });
    expect(s.effects).toEqual([{ cmd: "toast", kind: "replaced" }]);
    expect(card_(s.deck).cards[2].track.id).toBe(id(9));
  });

  it("plays the replacement of the card that is next while one flies out", () => {
    const d = input(started(3), "find").deck;
    const s = step(d, { type: "replace", failed: id(1), card: card(9) });
    expect(s.effects).toContainEqual({ cmd: "play", roundId: "r1", trackId: id(9) });
  });

  it("does not replace a card that already has its verdict, or one that is flying out", () => {
    const d = input(started(3), "find").deck;
    expect(step(d, { type: "replace", failed: id(0), card: card(9) }).deck).toBe(d);
    const judged = answer(started(3), "skip").deck;
    expect(step(judged, { type: "replace", failed: id(0), card: card(9) }).deck).toBe(judged);
    expect(step(judged, { type: "replace", failed: "zzzzzzzzzzz", card: card(9) }).deck).toBe(
      judged,
    );
  });

  it("shortens the round when the reserve is empty, and carries on with the next card", () => {
    const s = step(started(3), { type: "replace", failed: id(0), card: null });
    const c = card_(s.deck);
    expect(c.cards.map((x) => x.track.id)).toEqual([id(1), id(2)]);
    expect(c.short).toBe(true);
    expect(c.index).toBe(0);
    expect(s.effects).toEqual([
      { cmd: "toast", kind: "shorter" },
      { cmd: "play", roundId: "r1", trackId: id(1) },
    ]);
  });

  it("goes to the summary when the last card is lost with no reserve", () => {
    const d = answer(started(2), "find").deck;
    const s = step(d, { type: "replace", failed: id(1), card: null });
    expect(s.deck.phase).toBe("summary");
    expect(s.effects).toContainEqual({ cmd: "end", roundId: "r1" });
    expect(summaryOf(s.deck as Extract<Deck, { phase: "summary" }>)).toMatchObject({
      short: true,
      judged: 1,
      total: 1,
    });
  });

  it("ends the round when the last card is lost while the previous one flies out", () => {
    const d = input(started(2), "find").deck;
    const lost = step(d, { type: "replace", failed: id(1), card: null });
    expect(card_(lost.deck).cards).toHaveLength(1);
    const done = step(lost.deck, { type: "exitDone" });
    expect(done.deck.phase).toBe("summary");
    expect(done.effects).toEqual([{ cmd: "end", roundId: "r1" }]);
  });
});

describe("summary wording", () => {
  it("reads «nothing caught your ear» for no finds, otherwise «K of M»", () => {
    expect(summaryKind({ finds: [], judged: 7, short: false })).toEqual({
      kind: "none",
      short: false,
    });
    expect(summaryKind({ finds: [], judged: 0, short: false }).kind).toBe("none");
    expect(summaryKind({ finds: [track(1)], judged: 5, short: false }).kind).toBe("found");
    expect(summaryKind({ finds: [track(1), track(2)], judged: 15, short: true })).toEqual({
      kind: "found",
      short: true,
    });
  });

  it("keeps a short round's note and counts a round cut by Esc by cards judged", () => {
    let d = started(10, { short: true });
    d = answer(answer(d, "find").deck, "skip").deck;
    const s = input(d, "end").deck as Extract<Deck, { phase: "summary" }>;
    expect(summaryOf(s)).toEqual({ finds: [track(0)], judged: 2, total: 10, playlistId: null, short: true });
  });
});

describe("drag", () => {
  const W = 400;
  it("springs back below 30 % of the width when slow", () => {
    expect(decide(0.29 * W, 0.1, W)).toBeNull();
    expect(decide(-0.29 * W, -0.1, W)).toBeNull();
  });
  it("decides past 30 % of the width", () => {
    expect(decide(0.31 * W, 0.1, W)).toBe("find");
    expect(decide(-0.31 * W, -0.1, W)).toBe("skip");
    expect(decide(0.3 * W, 0, W)).toBe("find");
  });
  it("decides on a short fast fling", () => {
    expect(decide(40, 0.7, W)).toBe("find");
    expect(decide(-40, -0.7, W)).toBe("skip");
    expect(decide(40, 0.59, W)).toBeNull();
  });
  it("ignores a twitch of the pointer on release", () => {
    expect(decide(5, 2, W)).toBeNull();
  });
  it("lets a fast flick back win over the side the card was dragged to", () => {
    expect(decide(0.4 * W, -0.8, W)).toBe("skip");
  });
  it("does nothing for a vertical drag", () => {
    expect(decide(3, 0.05, W)).toBeNull();
    expect(decide(0, 0, W)).toBeNull();
  });
  it("does not divide by a zero width", () => {
    expect(decide(100, 0, 0)).toBeNull();
  });
});

describe("keys", () => {
  const key = (code: string, over: Partial<KeyInfo> = {}): KeyInfo => ({
    code,
    typing: false,
    ...over,
  });

  it("maps the game's keys while a card is shown", () => {
    const d = started(2);
    expect(keyAction(key("ArrowRight"), d)).toBe("find");
    expect(keyAction(key("ArrowLeft"), d)).toBe("skip");
    expect(keyAction(key("Backspace"), d)).toBe("undo");
    expect(keyAction(key("Escape"), d)).toBe("end");
    expect(keyAction(key("KeyL"), d)).toBe("like");
    expect(keyAction(key("KeyK"), d)).toBeNull();
    expect(keyAction(key("ArrowUp"), d)).toBeNull();
  });

  it("makes Space pause / resume, replay an ended fragment and retry a failed one", () => {
    let d = started(2);
    expect(keyAction(key("Space"), d)).toBe("toggle");
    d = step(d, { type: "preview", trackId: id(0), state: "playing" }).deck;
    expect(keyAction(key("Space"), d)).toBe("toggle");
    d = step(d, { type: "preview", trackId: id(0), state: "ended" }).deck;
    expect(keyAction(key("Space"), d)).toBe("replay");
    d = step(d, { type: "preview", trackId: id(0), state: "failed" }).deck;
    expect(keyAction(key("Space"), d)).toBe("retry");
  });

  it("takes no key before the deck is shown or after it", () => {
    const loading = step(initial(), { type: "begin", size: 10, online: true }).deck;
    const summary = input(started(2), "end").deck;
    const offline = step(initial(), { type: "begin", size: 10, online: false }).deck;
    for (const d of [initial(), loading, summary, offline]) {
      for (const code of ["ArrowRight", "ArrowLeft", "Space", "Backspace", "Escape", "KeyL"]) {
        expect(keyAction(key(code), d)).toBeNull();
      }
    }
  });

  it("never takes a key typed into a field", () => {
    const d = started(2);
    for (const code of ["ArrowRight", "ArrowLeft", "Space", "Backspace", "Escape", "KeyL"]) {
      expect(keyAction(key(code, { typing: true }), d)).toBeNull();
    }
  });

  it("leaves shortcuts with modifiers to the app (Alt+← is back, Ctrl+L is the link box)", () => {
    const d = started(2);
    expect(keyAction(key("ArrowLeft", { altKey: true }), d)).toBeNull();
    expect(keyAction(key("KeyL", { ctrlKey: true }), d)).toBeNull();
    expect(keyAction(key("ArrowRight", { shiftKey: true }), d)).toBeNull();
    expect(keyAction(key("ArrowRight", { ctrlKey: true }), d)).toBeNull();
    expect(keyAction(key("ArrowRight", { metaKey: true }), d)).toBeNull();
  });

  it("leaves keys to a dialog or the full-screen player over the deck, and to an IME", () => {
    const d = started(2);
    expect(keyAction(key("ArrowRight", { covered: true }), d)).toBeNull();
    expect(keyAction(key("Escape", { isComposing: true }), d)).toBeNull();
  });

  it("still claims the key while a card flies out, so ← does not seek under it", () => {
    const d = input(started(3), "skip").deck;
    expect(keyAction(key("ArrowLeft"), d)).toBe("skip");
    expect(input(d, "skip").effects).toEqual([]);
  });
});

// Same cases as preview_window's tests in crates/library/src/discover.rs.
describe("fragmentWindow", () => {
  it("plays a short track whole", () => {
    expect(fragmentWindow(74_999)).toEqual({ startMs: 0, lengthMs: 74_999 });
  });
  it("starts at 30 % rounded down to a second, 30 s long", () => {
    expect(fragmentWindow(200_500)).toEqual({ startMs: 60_000, lengthMs: 30_000 });
  });
  it("never starts in the intro", () => {
    expect(fragmentWindow(75_000).startMs).toBe(25_000);
  });
  it("never starts closer than 40 s to the end", () => {
    expect(fragmentWindow(80_000).startMs).toBe(25_000);
    expect(fragmentWindow(64_000 + 40_000).startMs).toBe(31_000);
  });
  it("unknown length falls back to 30 s from the start", () => {
    expect(fragmentWindow(0)).toEqual({ startMs: 0, lengthMs: 30_000 });
  });
});

describe("fragmentProgress", () => {
  it("is 0 before, the share inside and 1 after the window", () => {
    expect(fragmentProgress(10_000, 200_000)).toBe(0);
    expect(fragmentProgress(75_000, 200_000)).toBe(0.5);
    expect(fragmentProgress(190_000, 200_000)).toBe(1);
  });

  it("counts a card without a length by the player's", () => {
    // Seen live: the clock stood at 0:00 while the fragment played.
    expect(cardLength(true, 151_661, 0)).toBe(151_661);
    expect(fragmentProgress(60_000, cardLength(true, 151_661, 0))).toBe(0.5);
    expect(cardLength(false, 90_000, 200_000)).toBe(200_000);
    expect(cardLength(true, 0, 200_000)).toBe(200_000);
  });
});
