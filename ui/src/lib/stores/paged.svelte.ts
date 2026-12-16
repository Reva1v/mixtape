// Lazily paged rows for virtual lists: a row asks for its index, the page that holds
// it is fetched once, and everything stays in `$state.raw` pages (no deep proxies).

import { SvelteMap } from "svelte/reactivity";

export const PAGE = 100;

/** `range` was asked for rows of a list that has been reset since; the caller drops the result. */
export class RangeStale extends Error {
  constructor() {
    super("the list was reset while its rows were loading");
    this.name = "RangeStale";
  }
}

export class Paged<T> {
  count = $state(0);
  /** Bumped by `reset`; a selection made under another epoch no longer points at the same rows. */
  epoch = $state(0);
  #pages = new SvelteMap<number, readonly T[]>();
  /**
   * Pages from before the last `reset`, drawn until the fresh page replaces them, so a reload
   * (`library:changed` during downloads, a like from the phone) does not blank the list on screen.
   * Rendering only: `range` never reads them.
   */
  #stale = new Map<number, readonly T[]>();
  /** In-flight page loads, shared by `get` (rendering) and `range` (selection actions). */
  #loading = new Map<number, Promise<readonly T[] | undefined>>();
  #fetch: (offset: number, limit: number) => Promise<T[]>;
  #generation = 0;

  constructor(count: number, fetch: (offset: number, limit: number) => Promise<T[]>) {
    this.count = count;
    this.#fetch = fetch;
  }

  get(index: number): T | undefined {
    const p = Math.floor(index / PAGE);
    const page = this.#pages.get(p);
    if (page) return page[index % PAGE];
    void this.#load(p);
    return index < this.count ? this.#stale.get(p)?.[index % PAGE] : undefined;
  }

  /** Resolves to the page, or `undefined` when a `reset` made it stale on the way. */
  #load(p: number): Promise<readonly T[] | undefined> {
    const running = this.#loading.get(p);
    if (running) return running;
    const gen = this.#generation;
    let job!: Promise<readonly T[] | undefined>;
    job = (async () => {
      // Defer so `get` stays side-effect free during rendering.
      await Promise.resolve();
      try {
        const rows = await this.#fetch(p * PAGE, PAGE);
        if (gen !== this.#generation) return undefined;
        this.#stale.delete(p);
        this.#pages.set(p, rows);
        return rows;
      } finally {
        // A reset may already have started a newer load of the same page.
        if (this.#loading.get(p) === job) this.#loading.delete(p);
      }
    })();
    this.#loading.set(p, job);
    return job;
  }

  /**
   * Rows `from..to` (exclusive, clamped to the list), fetching only the pages that are not loaded,
   * one after another in list order. Pages already loading for the viewport are awaited, not
   * fetched twice. A failing page rejects the whole call. If the list is reset meanwhile the rows
   * would belong to the old list, so it rejects with `RangeStale` instead of returning them.
   */
  async range(from: number, to: number): Promise<T[]> {
    const gen = this.#generation;
    from = Math.max(0, from);
    to = Math.min(to, this.count);
    if (from >= to) return [];
    const first = Math.floor(from / PAGE);
    const last = Math.floor((to - 1) / PAGE);
    const out: T[] = [];
    for (let p = first; p <= last; p++) {
      const page = this.#pages.get(p) ?? (await this.#load(p));
      if (!page || gen !== this.#generation) throw new RangeStale();
      const lo = Math.max(from, p * PAGE) - p * PAGE;
      const hi = Math.min(to, (p + 1) * PAGE) - p * PAGE;
      out.push(...page.slice(lo, hi));
    }
    return out;
  }

  /** Drops cached pages, e.g. after `library:changed`; the old rows stay on screen until fresh ones load. */
  reset(count: number, fetch?: (offset: number, limit: number) => Promise<T[]>) {
    this.#generation++;
    this.epoch++;
    for (const [p, rows] of this.#pages) this.#stale.set(p, rows);
    this.#pages.clear();
    this.#loading.clear();
    this.count = count;
    if (fetch) this.#fetch = fetch;
  }
}

/** An in-memory list behind the same interface, for albums and playlists. */
export class Fixed<T> {
  items = $state.raw<readonly T[]>([]);
  constructor(items: readonly T[]) {
    this.items = items;
  }
  get count() {
    return this.items.length;
  }
  /** Assigning new `items` is a reload: it is the identity a selection compares. */
  get epoch(): unknown {
    return this.items;
  }
  get(index: number): T | undefined {
    return this.items[index];
  }
  range(from: number, to: number): T[] {
    return this.items.slice(Math.max(0, from), Math.max(0, to));
  }
}

export type RowSource<T> = {
  readonly count: number;
  /** Changes when the rows behind the indices change (reset, reload); selections compare it. */
  readonly epoch?: unknown;
  get(index: number): T | undefined;
  /** Rows `from..to` (exclusive); loads what is missing for a paged list. */
  range?(from: number, to: number): Promise<T[]> | T[];
};
