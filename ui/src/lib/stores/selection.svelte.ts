// The one live selection (spec 011). Only one list has a selection at a time: selecting in
// another list replaces it, so «Выбрано: N» always means one place. The model is `selection.ts`;
// this file owns when it is thrown away: another screen, a reloaded list, Esc, or an action done.

import * as model from "./selection";
import type { Selection } from "./selection";
import type { RowSource } from "./paged.svelte";
import { escapeLayer } from "./escape";
import { router } from "./router.svelte";

/** Identifies a list on screen (one per `TrackList`); any object will do. */
export type Owner = object;

type Rows = RowSource<{ id: string }>;

interface Active {
  owner: Owner;
  rows: Rows;
  /** `rows.epoch` when the selection began; a different value means the list was reloaded. */
  epoch: unknown;
  sel: Selection;
}

/** A list on screen that Ctrl+A can reach. */
interface Attached {
  owner: Owner;
  rows: () => Rows;
  el: () => HTMLElement | undefined;
}

class SelectionStore {
  // `$state.raw`: the model is replaced, never mutated, and a deep proxy would wrap 20 000-row sets.
  #active = $state.raw<Active | null>(null);
  #lists = new Set<Attached>();
  /** Removes the Esc layer; set exactly while a selection exists. */
  #offEsc: (() => void) | null = null;

  constructor() {
    // A selection never follows the user to another screen.
    router.onChange(() => this.clear());
  }

  /**
   * The only place `#active` changes. While a selection exists Esc clears it; the layer is added
   * once, when the selection appears, so a menu opened over it stays above it and closes first.
   */
  #set(next: Active | null) {
    this.#active = next;
    if (next && !this.#offEsc) this.#offEsc = escapeLayer(() => this.clear());
    if (!next && this.#offEsc) (this.#offEsc(), (this.#offEsc = null));
  }

  get size() {
    return this.#active ? model.count(this.#active.sel) : 0;
  }

  get owner(): Owner | null {
    return this.#active?.owner ?? null;
  }

  /** Whether row `i` of this list is selected; reactive, so rows re-render on change. */
  has(owner: Owner, i: number): boolean {
    const a = this.#active;
    return !!a && a.owner === owner && model.has(a.sel, i);
  }

  /** Ctrl-click. */
  toggle(owner: Owner, rows: Rows, i: number) {
    this.#apply(owner, rows, (sel) => model.toggle(sel, i));
  }

  /** Shift-click. */
  extend(owner: Owner, rows: Rows, i: number) {
    this.#apply(owner, rows, (sel) => model.extend(sel, i));
  }

  /** Ctrl+A. */
  selectAll(owner: Owner, rows: Rows) {
    this.#apply(owner, rows, () => model.all(rows.count));
  }

  clear() {
    this.#set(null);
  }

  /** Ids of the selected rows in list order; loads rows that were never shown. */
  async resolve(limit?: number): Promise<string[]> {
    const a = this.#active;
    if (!a) return [];
    // The list was reloaded and its effect has not cleared us yet: these indices are stale.
    if (a.epoch !== a.rows.epoch) return (this.clear(), []);
    return model.resolveIds(a.rows, a.sel, limit);
  }

  /**
   * Called by the list whenever its `rows` or the rows' epoch change: a selection of that list is
   * dropped, since the indices may point at other tracks now.
   */
  validate(owner: Owner, rows: Rows) {
    const a = this.#active;
    if (a && a.owner === owner && (a.rows !== rows || a.epoch !== rows.epoch)) this.#set(null);
  }

  /** A list on screen, so Ctrl+A can find it; the returned function detaches it. */
  attach(owner: Owner, rows: () => Rows, el: () => HTMLElement | undefined): () => void {
    const entry = { owner, rows, el };
    this.#lists.add(entry);
    return () => {
      this.#lists.delete(entry);
      // A list that leaves the screen takes its selection with it.
      if (this.#active?.owner === owner) this.#set(null);
    };
  }

  /**
   * Ctrl+A: selects the whole list that has the pointer over it, else the one holding focus.
   * Returns false when no list is meant (the key then stays with the page).
   */
  selectAllHere(): boolean {
    const doc = typeof document === "undefined" ? undefined : document;
    const lists = [...this.#lists].filter((l) => l.el());
    const hovered = lists.find((l) => l.el()!.matches(":hover"));
    const focused = lists.find((l) => doc?.activeElement && l.el()!.contains(doc.activeElement));
    const target = hovered ?? focused;
    if (!target) return false;
    this.selectAll(target.owner, target.rows());
    return true;
  }

  #apply(owner: Owner, rows: Rows, step: (sel: Selection) => Selection) {
    const a = this.#active;
    // Another list (or a reloaded one) starts from nothing.
    const same = a && a.owner === owner && a.rows === rows && a.epoch === rows.epoch;
    const sel = step(same ? a.sel : model.empty);
    this.#set(model.isEmpty(sel) ? null : { owner, rows, epoch: rows.epoch, sel });
  }
}

export const selection = new SelectionStore();
