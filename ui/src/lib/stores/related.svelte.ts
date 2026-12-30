// «About the track» (specs/016): what one shown view holds. The panel beside the player and
// the page of a song each have their own, so they never disturb each other. Nothing is kept
// here between views: the core has the cache, and a cached answer comes in a few ms.

import { invoke } from "$lib/ipc";
import type { Lang } from "$lib/ipc/bindings/Lang";
import type { RelatedPage } from "$lib/ipc/bindings/RelatedPage";
import { stateFor, type RelatedState } from "$lib/ui/related";
import { isYtmTrack } from "$lib/ui/share";

export class RelatedView {
  state = $state<RelatedState>("idle");
  page = $state.raw<RelatedPage | null>(null);
  /** The core's words for the `error` state. */
  error = $state("");
  /** The track `state` and `page` belong to. */
  id = $state<string | null>(null);
  #lang: Lang | null = null;
  /** The newest request wins: a late answer, or a late failure, of an older one is dropped. */
  #seq = 0;

  load(id: string, lang: Lang) {
    if (id === this.id && lang === this.#lang) return;
    // A language change keeps the page on screen until it has been read again.
    const keep = id === this.id && (this.state === "ready" || this.state === "empty");
    this.id = id;
    this.#lang = lang;
    this.error = "";
    if (!isYtmTrack(id)) {
      this.#seq++;
      this.page = null;
      this.state = "local";
      return;
    }
    if (!keep) {
      this.page = null;
      this.state = "loading";
    }
    void this.#ask(id);
  }

  /** «Повторить»: only a failed read can be asked for again. */
  retry() {
    if (this.id === null || (this.state !== "offline" && this.state !== "error")) return;
    this.state = "loading";
    this.error = "";
    void this.#ask(this.id);
  }

  /** The network is back. */
  reconnected() {
    if (this.state === "offline") this.retry();
  }

  async #ask(id: string) {
    const n = ++this.#seq;
    try {
      const page = await invoke<RelatedPage>("track_related", { id });
      if (n !== this.#seq) return;
      this.page = page;
      this.state = stateFor(id, { page });
    } catch (error) {
      if (n !== this.#seq) return;
      this.page = null;
      this.error = error instanceof Error ? error.message : "";
      this.state = stateFor(id, { error });
    }
  }
}
