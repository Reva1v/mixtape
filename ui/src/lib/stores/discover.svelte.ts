// The discovery game's store: runs the pure deck machine (discoverDeck.ts) against the core.
// Every click, key, animation end and answer of the core becomes one event; the machine says
// what to do next and this file does it (commands, toasts). It holds no rules of its own.

import {
  discoverClose,
  discoverEnd,
  discoverFull,
  discoverJudge,
  discoverMixFinds,
  discoverPlay,
  discoverPlayFinds,
  discoverReplay,
  discoverStart,
  discoverStatus,
  discoverUndo,
  onDiscoverEnded,
  onDiscoverPreview,
  onDiscoverReplace,
  startFailure,
  type DiscoverStatus,
} from "$lib/ipc/discover";
import { t } from "$lib/i18n";
import { setLiked } from "$lib/ui/trackMenu";
import { toasts } from "./overlay.svelte";
import { net } from "./net.svelte";
import { player } from "./player.svelte";
import { router } from "./router.svelte";
import {
  currentCard,
  initial,
  step,
  type Action,
  type Deck,
  type Effect,
  type Ev,
} from "./discoverDeck";

export const ROUND_SIZES = [10, 15, 20] as const;
const DEFAULT_SIZE = 15;

const message = (e: unknown) => (e instanceof Error ? e.message : String(e));

class DiscoverStore {
  deck = $state.raw<Deck>(initial());
  status = $state.raw<DiscoverStatus | null>(null);
  size = $state<number>(DEFAULT_SIZE);

  /** Commands that must reach the core in the order they were given (a verdict, then the next
   * fragment, then the summary) run through this chain; the invoke calls themselves are not
   * ordered. */
  #chain: Promise<unknown> = Promise.resolve();
  #unlisten: (() => void)[] = [];
  #open = false;

  get guest() {
    return this.status?.guest ?? false;
  }
  get online() {
    return net.online && (this.status?.online ?? true);
  }

  /** The screen is shown: read the status and listen to the core. */
  async open() {
    this.#open = true;
    const offs = await Promise.all([
      onDiscoverPreview((e) => this.send({ type: "preview", trackId: e.trackId, state: e.state })),
      onDiscoverReplace((e) => this.send({ type: "replace", failed: e.failed, card: e.card })),
      onDiscoverEnded((e) => this.send({ type: "ended", roundId: e.roundId })),
    ]).catch(() => []);
    // Closed again before the listeners were ready.
    if (!this.#open) return void offs.forEach((off) => off());
    this.#unlisten = offs;
    await this.refreshStatus();
  }

  async refreshStatus() {
    const s = await discoverStatus().catch(() => null);
    if (!s) return;
    this.status = s;
    // The size chosen before is kept; the core's is the start value of a fresh screen.
    if (this.deck.phase === "idle" && (ROUND_SIZES as readonly number[]).includes(s.roundSize))
      this.size = s.roundSize;
  }

  /** The screen is left: the game ends, the music from before comes back (core side), and a
   * load still on its way is dropped by the new token. */
  leave() {
    this.#open = false;
    for (const off of this.#unlisten) off();
    this.#unlisten = [];
    const wasIn = this.deck.phase !== "idle";
    this.send({ type: "reset" });
    if (wasIn) this.#queue(() => discoverClose());
  }

  begin() {
    this.send({ type: "begin", size: this.size, online: this.online });
  }

  act(action: Action) {
    // A guest has no likes to give; the heart is disabled and so is its key.
    if (action === "like" && this.guest) return;
    this.send({ type: "input", action });
  }

  exitDone() {
    this.send({ type: "exitDone" });
  }

  playFinds() {
    const d = this.deck;
    if (d.phase === "summary") this.#queue(() => discoverPlayFinds(d.roundId), true);
  }
  mixFinds() {
    const d = this.deck;
    if (d.phase === "summary") this.#queue(() => discoverMixFinds(d.roundId), true);
  }
  openFinds() {
    const d = this.deck;
    if (d.phase === "summary" && d.summary?.playlistId)
      router.go({ name: "playlist", id: d.summary.playlistId });
  }

  /** Feeds one event to the machine and runs what it asks for. */
  send(ev: Ev) {
    const s = step(this.deck, ev);
    this.deck = s.deck;
    for (const e of s.effects) this.#run(e);
  }

  #queue(fn: () => Promise<unknown>, toast = false) {
    this.#chain = this.#chain.then(fn).catch((e) => {
      if (toast) toasts.push(message(e), "error");
    });
  }

  #run(e: Effect) {
    switch (e.cmd) {
      case "start": {
        discoverStart(e.size).then(
          (round) => this.send({ type: "loaded", token: e.token, round }),
          (err) => this.send({ type: "loadFailed", token: e.token, failure: startFailure(err) }),
        );
        return;
      }
      case "play":
        this.#queue(() =>
          discoverPlay(e.roundId, e.trackId).catch(() =>
            this.send({ type: "preview", trackId: e.trackId, state: "failed" }),
          ),
        );
        return;
      case "judge":
        this.#queue(() =>
          discoverJudge(e.roundId, e.trackId, e.verdict).catch(
            (err) => void toasts.push(message(err), "error"),
          ),
        );
        return;
      case "undo":
        this.#queue(() =>
          discoverUndo(e.roundId).then(
            (card) => this.send({ type: "undone", card }),
            () => this.send({ type: "undone", card: null }),
          ),
        );
        return;
      case "end":
        this.#queue(() =>
          discoverEnd(e.roundId).then(
            (summary) => this.send({ type: "summary", roundId: e.roundId, summary }),
            () => this.send({ type: "summaryFailed", roundId: e.roundId }),
          ),
        );
        return;
      case "replay":
        this.#queue(() => discoverReplay());
        return;
      case "full":
        this.#queue(() => discoverFull());
        return;
      case "toggle":
        // The core has no pause of its own for the game: the fragment is the player's track.
        void player.toggle();
        return;
      case "like": {
        const track = currentCard(this.deck)?.track;
        if (track) void setLiked(track, e.liked);
        return;
      }
      case "toast":
        toasts.push(e.kind === "replaced" ? t.discover.replaced : t.discover.shorter);
        return;
    }
  }
}

export const discover = new DiscoverStore();
