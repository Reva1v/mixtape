// What the graph does with the pointer, the wheel and the keys (spec 018, T029), apart from
// drawing it: `EqCurve.svelte` passes its events here. No DOM of its own, so it is tested
// directly.

import type { MenuItem } from "$lib/stores/overlay.svelte";
import type { EqStore } from "$lib/stores/eq.svelte";
import { xScale, yScale } from "./curve";
import { clamp, DRAG_DB, moveBand, nudge, roundDb, roundHz, toggleBand, wheelQ } from "./edit";
import type { CurveTexts } from "./edit";
import {
  dotKey,
  dotPoint,
  dragTo,
  hitDot,
  neighbour,
  startDrag,
  type Drag,
  type KeyLike,
  type Plot,
  type Point,
} from "./gestures";

/** A wheel that has rested this long ends its undo step. */
export const WHEEL_IDLE_MS = 400;

/** What the graph draws from the gestures; the component makes it reactive. */
export interface CurveState {
  /** The dot being dragged. */
  drag: number | null;
  /** The dot under the pointer. */
  hover: number | null;
  /** The scale stays as it was while a dot is dragged, so it does not move under the pointer. */
  range: number | null;
}

export interface CurveHost {
  store: () => EqStore;
  texts: () => CurveTexts;
  plot: () => Plot;
  /** The pointer's position inside the graph. */
  point: (e: { clientX: number; clientY: number }) => Point;
  /** `pointer`: taken by the mouse, so no keyboard focus ring. */
  focusDot: (i: number, pointer?: boolean) => void;
  capture: (pointerId: number) => void;
  menu: (items: MenuItem[], x: number, y: number) => void;
  toast: (text: string) => void;
}

export interface PointerLike {
  button: number;
  buttons: number;
  pointerId: number;
  clientX: number;
  clientY: number;
  altKey: boolean;
  shiftKey: boolean;
  preventDefault: () => void;
}

export interface WheelLike {
  clientX: number;
  clientY: number;
  deltaY: number;
  deltaMode: number;
  preventDefault: () => void;
  stopPropagation: () => void;
}

export interface DotKeyEvent extends KeyLike {
  repeat: boolean;
  preventDefault: () => void;
  stopPropagation: () => void;
}

export function createCurveControls(host: CurveHost, state: CurveState) {
  let drag: Drag | null = null;
  let dragEpoch = 0;
  let wheeled: number | null = null;
  let wheelTimer: ReturnType<typeof setTimeout> | null = null;
  /** The key whose release ends the step it started. */
  let held: string | null = null;

  const curve = () => host.store().settings.curve;
  const expert = () => host.store().settings.expert;
  const dots = () => curve().map((b) => dotPoint(b, host.plot()));
  const under = (at: Point) => hitDot(dots(), at, host.store().selected);

  function endWheel() {
    if (wheelTimer === null) return;
    clearTimeout(wheelTimer);
    wheelTimer = null;
    wheeled = null;
    host.store().commit();
  }

  function endDrag() {
    if (!drag) return;
    drag = null;
    state.drag = null;
    state.range = null;
    host.store().commit();
  }

  function endKey() {
    if (held === null) return;
    held = null;
    host.store().commit();
  }

  function remove(i: number) {
    const store = host.store();
    store.removeBand(i);
    if (store.selected !== null) host.focusDot(store.selected);
  }

  return {
    pointerDown(e: PointerLike) {
      const store = host.store();
      if (e.button !== 0 || !store.ready) return;
      endWheel();
      const at = host.point(e);
      const i = under(at);
      if (i === null) return;
      e.preventDefault();
      store.commit();
      // Focus first: a number still being typed for another band is finished by it.
      host.focusDot(i, true);
      store.selected = i;
      if (expert() && e.altKey) {
        store.edit((s) => toggleBand(s, i));
        return;
      }
      drag = startDrag(i, curve()[i], at);
      dragEpoch = store.epoch;
      state.drag = i;
      state.range = host.plot().range;
      host.capture(e.pointerId);
    },

    pointerMove(e: PointerLike) {
      const store = host.store();
      const at = host.point(e);
      if (!drag) {
        state.hover = under(at);
        return;
      }
      // Undo, a preset or a removal replaced the curve, or the release was never heard.
      if (store.epoch !== dragEpoch || !(e.buttons & 1)) return endDrag();
      const plot = { ...host.plot(), range: state.range ?? host.plot().range };
      const value = dragTo(drag, at, { shift: e.shiftKey, expert: expert(), plot });
      const i = drag.index;
      if (value) store.edit((s) => moveBand(s, i, value), { commit: false });
    },

    pointerUp: endDrag,

    pointerLeave() {
      state.hover = null;
    },

    doubleClick(e: { clientX: number; clientY: number }) {
      const store = host.store();
      if (!store.ready || !expert()) return;
      const at = host.point(e);
      const plot = host.plot();
      const x = at.x - plot.x;
      const y = at.y - plot.y;
      if (under(at) !== null || x < 0 || x > plot.width || y < 0 || y > plot.height) return;
      const hz = roundHz(xScale(plot.width).toHz(x));
      const db = clamp(roundDb(yScale(plot.height, plot.range).toDb(y)), -DRAG_DB, DRAG_DB);
      if (!store.addBand(hz, db)) return host.toast(host.texts().full);
      if (store.selected !== null) host.focusDot(store.selected, true);
    },

    /** Right click or the menu key on a dot; `dot` when the event came from a focused one. */
    contextMenu(
      e: { button: number; clientX: number; clientY: number; preventDefault: () => void },
      dot: number | null,
    ) {
      e.preventDefault();
      const store = host.store();
      if (!store.ready || !expert()) return;
      const i = dot ?? under(host.point(e));
      if (i === null) return;
      endWheel();
      endDrag();
      store.selected = i;
      const band = curve()[i];
      const texts = host.texts();
      const change = (fn: Parameters<EqStore["edit"]>[0]) => () => {
        store.commit();
        store.edit(fn);
        host.focusDot(i, e.button === 2);
      };
      host.menu(
        [
          ...(["peak", "lowShelf", "highShelf"] as const).map((kind) => ({
            label: texts.kinds[kind],
            checked: band.kind === kind,
            action: change((s) => moveBand(s, i, { kind })),
          })),
          "separator",
          { label: texts.enabled, checked: band.on, action: change((s) => toggleBand(s, i)) },
          { label: texts.reset, action: change((s) => moveBand(s, i, { gainDb: 0 })) },
          { label: texts.delete, danger: true, action: () => remove(i) },
        ],
        e.clientX,
        e.clientY,
      );
    },

    /** Over a dot in the expert view the wheel sets its width; elsewhere the page scrolls. */
    wheel(e: WheelLike) {
      const store = host.store();
      if (!store.ready || !expert() || !e.deltaY) return;
      const i = drag?.index ?? under(host.point(e));
      if (i === null) return;
      e.preventDefault();
      e.stopPropagation();
      if (drag) return;
      if (wheeled !== i) endWheel();
      wheeled = i;
      store.selected = i;
      store.edit((s) => wheelQ(s, i, e.deltaY, e.deltaMode), { commit: false });
      if (wheelTimer !== null) clearTimeout(wheelTimer);
      wheelTimer = setTimeout(endWheel, WHEEL_IDLE_MS);
    },

    /** `true` when the key was the dot's: it then reaches neither the panel nor the player. */
    keyDown(e: DotKeyEvent, i: number): boolean {
      const store = host.store();
      if (!store.ready) return false;
      const action = dotKey(e, expert());
      if (!action) return false;
      e.preventDefault();
      e.stopPropagation();
      endWheel();
      if (action.type === "focus") {
        endKey();
        const next = neighbour(curve(), i, action.step);
        store.selected = next;
        host.focusDot(next);
      } else if (action.type === "delete") {
        // A held key deletes one dot, not the row of them.
        if (!e.repeat) remove(i);
      } else {
        if (held !== null && held !== e.code) endKey();
        store.edit((s) => nudge(s, i, action), { commit: false });
        held = e.code;
      }
      return true;
    },

    keyUp(e: { code: string }) {
      if (e.code === held) endKey();
    },

    blur: endKey,

    destroy() {
      endWheel();
      endKey();
      endDrag();
    },
  };
}
