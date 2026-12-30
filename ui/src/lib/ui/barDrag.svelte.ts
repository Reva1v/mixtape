// A button of the player bar is dragged right in the bar (owner, 2026-12-30): it follows the
// pointer, its neighbours step aside, and it stays where it is let go. A press without a drag is
// the button's usual click.

import { reduced } from "$lib/motion";
import { escapeLayer } from "$lib/stores/escape";
import { moveInBar, type BarItem } from "./barActions";

/** Where an item stands in the capsule, without what a drag adds. */
export interface Span {
  left: number;
  width: number;
}
const end = (s: Span) => s.left + s.width;

/** How far the item `from` may go: from the first place to the last. */
export const keepIn = (spans: Span[], from: number, dx: number) =>
  Math.min(end(spans[spans.length - 1]) - end(spans[from]), Math.max(spans[0].left - spans[from].left, dx));

/** The place under the item `from` moved by `dx`: it takes a neighbour's once it covers half of it.
 * Widths differ, the volume opens to four buttons. */
export function dropAt(spans: Span[], from: number, dx: number): number {
  const middle = (s: Span) => s.left + s.width / 2;
  let to = from;
  while (to + 1 < spans.length && to >= from && end(spans[from]) + dx > middle(spans[to + 1])) to++;
  while (to > 0 && to <= from && spans[from].left + dx < middle(spans[to - 1])) to--;
  return to;
}

/** How far item `i` stands from its place while `from` is to land on `to`; for `from` itself, the landing. */
export function shiftOf(spans: Span[], i: number, from: number, to: number): number {
  if (i === from) return to > from ? end(spans[to]) - end(spans[from]) : spans[to].left - spans[from].left;
  if (i > from && i <= to) return -spans[from].width;
  if (i < from && i >= to) return spans[from].width;
  return 0;
}

const START_PX = 5;
export const SETTLE_MS = 200;

interface Drag {
  id: BarItem;
  ids: BarItem[];
  spans: Span[];
  from: number;
  to: number;
  dx: number;
  /** Let go: it glides to its place, and only then the order changes, so nothing jumps. */
  settling: boolean;
}

class BarDrag {
  now = $state<Drag | null>(null);
  /** From the press on: the volume neither opens nor closes under the pointer. */
  pressed = $state(false);

  #press: { place: HTMLElement; id: BarItem; x: number; pointer: number; grab: number } | null = null;
  #timer = 0;
  #dragged = false;
  /** While dragging, Escape is for the button, not for the list open above. */
  #offEscape: (() => void) | null = null;

  /** The item of the bar at this point, also under the list's backdrop. */
  placeAt(x: number, y: number): HTMLElement | undefined {
    for (const el of document.elementsFromPoint(x, y)) {
      const place = el.closest<HTMLElement>("[data-bar-place]");
      if (place) return place;
    }
  }

  /** True when the press is on an item of the bar. */
  press(e: PointerEvent): boolean {
    const place = e.button === 0 ? this.placeAt(e.clientX, e.clientY) : undefined;
    if (!place) return false;
    this.#finish();
    this.#dragged = false;
    this.#press = { place, id: place.dataset.barPlace as BarItem, x: e.clientX, pointer: e.pointerId, grab: 0 };
    this.pressed = true;
    return true;
  }

  move = (e: PointerEvent) => {
    const p = this.#press;
    if (!p || e.pointerId !== p.pointer) return;
    // Released outside the window, where nothing heard it.
    if (e.buttons === 0) return this.cancel();
    if (!this.now && Math.abs(e.clientX - p.x) < START_PX) return;
    // Measured anew each time: the volume may still be opening. `offsetLeft` ignores the drag's own shifts.
    const capsule = p.place.offsetParent as HTMLElement | null;
    const places = [...(capsule?.querySelectorAll<HTMLElement>("[data-bar-place]") ?? [])].filter((el) => el.offsetWidth > 0);
    const from = places.indexOf(p.place);
    if (!capsule || from < 0) return this.#clear();
    const spans = places.map((el) => ({ left: el.offsetLeft, width: el.offsetWidth }));
    const left = capsule.getBoundingClientRect().left;
    if (!this.now) {
      p.grab = p.x - left - spans[from].left;
      this.#dragged = true;
      this.#offEscape = escapeLayer(this.cancel);
      // Keeps the moves coming when the pointer leaves the window.
      p.place.setPointerCapture(p.pointer);
    }
    const dx = keepIn(spans, from, e.clientX - left - p.grab - spans[from].left);
    this.now = { id: p.id, ids: places.map((el) => el.dataset.barPlace as BarItem), spans, from, to: dropAt(spans, from, dx), dx, settling: false };
  };

  up = (e: PointerEvent) => {
    if (this.#press?.pointer !== e.pointerId) return;
    this.#settle();
    // The click of this release comes before the timer; a later one is a real click.
    setTimeout(() => (this.#dragged = false));
  };

  /** Back to where it was. */
  cancel = () => {
    if (this.now && !this.now.settling) this.now.to = this.now.from;
    this.#settle();
  };

  /** The click that ends a drag presses nothing. */
  click = (e: MouseEvent) => {
    if (!this.#dragged) return;
    this.#dragged = false;
    e.preventDefault();
    e.stopPropagation();
  };

  /** Where the item stands now, in px from its place. */
  shift(id: BarItem): number | undefined {
    const d = this.now;
    const i = d ? d.ids.indexOf(id) : -1;
    if (!d || i < 0) return undefined;
    return i === d.from && !d.settling ? d.dx : shiftOf(d.spans, i, d.from, d.to);
  }

  #settle() {
    this.#release();
    if (!this.now || this.now.settling) return;
    this.now.settling = true;
    if (reduced()) this.#finish();
    else this.#timer = window.setTimeout(() => this.#finish(), SETTLE_MS);
  }

  #finish() {
    const d = this.now;
    this.#clear();
    if (d?.settling) moveInBar(d.id, d.to, d.ids);
  }

  #release() {
    this.#offEscape?.();
    this.#offEscape = null;
    this.#press = null;
    this.pressed = false;
  }

  #clear() {
    clearTimeout(this.#timer);
    this.#release();
    this.now = null;
  }
}

export const barDrag = new BarDrag();
