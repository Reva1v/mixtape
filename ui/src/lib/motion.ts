// Motion design: every movement is a physical spring (motion.dev), never a linear or
// stock ease. Springs drive Svelte transitions through a sampled easing curve, and
// gestures (press, hover) through Motion's WAAPI animations, so the work stays on the
// compositor.

import { animate, hover, press, spring } from "motion";
import type { Attachment } from "svelte/attachments";
import type { TransitionConfig } from "svelte/transition";
import { columnStops, nextStop, releaseStop } from "./columnStep";

export type Spring = { stiffness: number; damping: number; mass?: number };

export const springs = {
  /** Buttons and small UI: quick, a hint of bounce. */
  snappy: { stiffness: 520, damping: 32 },
  /** Panels, menus, screens: settles without visible overshoot. */
  smooth: { stiffness: 340, damping: 36 },
  /** Large surfaces like the full-screen player. */
  gentle: { stiffness: 220, damping: 30 },
  /** Release after a press: springs back with a small overshoot. */
  bounce: { stiffness: 620, damping: 18 },
  /** Soft release for navigation icons: no overshoot, eases back. */
  soft: { stiffness: 380, damping: 30 },
} satisfies Record<string, Spring>;

export const reduced = () => typeof matchMedia !== "undefined" && matchMedia("(prefers-reduced-motion: reduce)").matches;

/** Turns a spring into a Svelte transition duration + easing curve (may overshoot 1). */
export function springCurve(s: Spring): { duration: number; easing: (t: number) => number } {
  const gen = spring({ keyframes: [0, 1], ...s });
  const duration = parseFloat(String(gen)) || 400;
  return { duration, easing: (t) => (t >= 1 ? 1 : gen.next(t * duration).value) };
}

const curves = new Map<Spring, ReturnType<typeof springCurve>>();
function curve(s: Spring) {
  let c = curves.get(s);
  if (!c) curves.set(s, (c = springCurve(s)));
  return c;
}

/** Exits are short and never bounce: things leave faster than they arrive. */
const exitEase = (t: number) => 1 - (1 - t) ** 3;

type PopOpts = { scale?: number; y?: number; x?: number; spring?: Spring; origin?: string };

/** Fade + slight scale/offset in, quick fade out. For menus, dialogs, toasts. */
export function pop(node: Element, opts: PopOpts = {}, ctx?: { direction: "in" | "out" | "both" }): TransitionConfig {
  const { scale = 0.96, y = 0, x = 0, origin } = opts;
  if (origin) (node as HTMLElement).style.transformOrigin = origin;
  if (reduced()) return { duration: 120, css: (t) => `opacity:${t}` };
  const out = ctx?.direction === "out";
  const { duration, easing } = out ? { duration: 140, easing: exitEase } : curve(opts.spring ?? springs.snappy);
  return {
    duration,
    easing,
    css: (t, u) =>
      `opacity:${Math.min(1, t * 1.6)};transform:translate(${u * x}px,${u * y}px) scale(${scale + (1 - scale) * t})`,
  };
}

/**
 * Dialog entrance: fades in and rises by whole pixels. No scaling — a scaled layer is
 * drawn as a bitmap, so its text looks soft until the spring settles.
 */
export function rise(_node: Element, opts: { y?: number } = {}, ctx?: { direction: "in" | "out" | "both" }): TransitionConfig {
  if (reduced()) return { duration: 120, css: (t) => `opacity:${t}` };
  const y = opts.y ?? 8;
  const out = ctx?.direction === "out";
  const { duration, easing } = out ? { duration: 140, easing: exitEase } : curve(springs.snappy);
  return { duration, easing, css: (t, u) => `opacity:${Math.min(1, t * 1.6)};transform:translateY(${Math.round(u * y)}px)` };
}

/** Entrance for whole screens: content rises a few pixels and fades in. */
export function enter(_node: Element, opts: { y?: number; x?: number } = {}): TransitionConfig {
  if (reduced()) return { duration: 0 };
  const { duration, easing } = curve(springs.smooth);
  const y = opts.y ?? 8;
  const x = opts.x ?? 0;
  // Back/forward slide sideways only, so the restored scroll position never moves.
  return {
    duration,
    easing,
    css: (t, u) => `opacity:${Math.min(1, t * 1.4)};transform:translate(${Math.round(u * x)}px,${Math.round(u * y)}px)`,
  };
}

/** Plain opacity on a spring, for backdrops. */
export function fadeSpring(_node: Element, _opts?: unknown, ctx?: { direction: "in" | "out" | "both" }): TransitionConfig {
  const { duration, easing } = ctx?.direction === "out" ? { duration: 160, easing: exitEase } : curve(springs.smooth);
  return { duration, easing: (t) => Math.min(1, easing(t)), css: (t) => `opacity:${t}` };
}

/**
 * Backdrop blur that grows from 0 to `px`. The blurred layer must never have its
 * opacity animated: WebView2 re-rasterises it when the transition ends and the backdrop
 * blinks. Animating the radius keeps the layer fully opaque throughout.
 */
export function blurIn(_node: Element, opts: { px?: number } = {}, ctx?: { direction: "in" | "out" | "both" }): TransitionConfig {
  const px = opts.px ?? 8;
  if (reduced()) return { duration: 0 };
  const { duration, easing } = ctx?.direction === "out" ? { duration: 160, easing: exitEase } : curve(springs.smooth);
  return { duration, easing: (t) => Math.min(1, easing(t)), css: (t) => `backdrop-filter:blur(${(t * px).toFixed(2)}px)` };
}

/**
 * Press feedback: shrinks while held and springs back on release. Replaces CSS
 * `active:scale-*`, which snaps linearly.
 */
export function pressable(amount = 0.92, release: Spring = springs.bounce): Attachment<HTMLElement> {
  return (el) => {
    if (reduced()) return;
    return press(el, (target) => {
      if ((target as HTMLButtonElement).disabled || target.getAttribute("aria-current") === "page") return;
      animate(target, { scale: amount }, { type: "spring", ...springs.snappy });
      // Drop the leftover transform once settled, so the element leaves its GPU layer
      // and is drawn with normal anti-aliasing again.
      return () =>
        void animate(target, { scale: 1 }, { type: "spring", ...release }).finished.then(() => {
          (target as HTMLElement).style.removeProperty("scale");
          (target as HTMLElement).style.removeProperty("transform");
        });
    });
  };
}

/** Hover lift for cards: rises a little and settles back, on a spring. */
export function liftable(px = 3): Attachment<HTMLElement> {
  return (el) => {
    if (reduced()) return;
    return hover(el, (target) => {
      animate(target, { y: -px }, { type: "spring", ...springs.smooth });
      return () =>
        void animate(target, { y: 0 }, { type: "spring", ...springs.smooth }).finished.then(() =>
          (target as HTMLElement).style.removeProperty("transform"),
        );
    });
  };
}

/** Animates an element's width with a spring; resolves when it settles. */
export function springWidth(el: HTMLElement, to: number | string, s: Spring = springs.smooth) {
  if (reduced()) {
    el.style.width = typeof to === "number" ? `${to}px` : to;
    return Promise.resolve();
  }
  return animate(el, { width: to }, { type: "spring", ...s }).finished;
}

export { animate };

/** A spring as a CSS duration (`"512ms"`) and `linear()` easing, for CSS and WAAPI. */
export function springCss(s: Spring): { ms: string; ease: string } {
  const [ms, ...rest] = String(spring({ keyframes: [0, 1], ...s })).split(" ");
  return { ms, ease: rest.join(" ") };
}

/**
 * Makes plain CSS transitions spring-shaped: `--ease-spring` / `--ease-out-soft` and
 * Tailwind's default timing function become `linear()` curves sampled from springs.
 */
export function installSpringCss() {
  const root = document.documentElement.style;
  const css = springCss;
  const smooth = css(springs.smooth);
  const snappy = css(springs.snappy);
  root.setProperty("--ease-out-soft", smooth.ease);
  root.setProperty("--spring-smooth-ms", smooth.ms);
  root.setProperty("--ease-snappy", snappy.ease);
  root.setProperty("--default-transition-timing-function", smooth.ease);
  root.setProperty("--default-transition-duration", "220ms");
}

/**
 * The first backdrop-filter the webview draws stalls the GPU for 50–200 ms while it sets
 * up the blur pass, and a transition running at that moment skips straight to its end
 * (first modal, first lyrics panel). An invisible window-sized blur layer drawn for a
 * few frames once the window is on screen pays that cost up front.
 */
export function warmUpCompositor() {
  const run = () => {
    const el = document.createElement("div");
    el.style.cssText =
      "position:fixed;inset:0;pointer-events:none;opacity:0.01;z-index:-1;backdrop-filter:blur(8px)";
    document.body.append(el);
    requestAnimationFrame(() => requestAnimationFrame(() => requestAnimationFrame(() => el.remove())));
  };
  const idle = () => requestIdleCallback(run, { timeout: 1500 });
  if (!document.hidden) return void idle();
  // Started hidden (autostart to the tray): warm up when the window first shows.
  const shown = () => {
    if (document.hidden) return;
    document.removeEventListener("visibilitychange", shown);
    idle();
  };
  document.addEventListener("visibilitychange", shown);
}

/** Bottom sheet: slides up from below on a gentle spring, drops away quickly. */
export function sheet(_node: Element, _opts?: unknown, ctx?: { direction: "in" | "out" | "both" }): TransitionConfig {
  if (reduced()) return { duration: 120, css: (t) => `opacity:${t}` };
  const out = ctx?.direction === "out";
  const { duration, easing } = out ? { duration: 220, easing: (t: number) => t * t } : curve(springs.smooth);
  return { duration, easing, css: (t, u) => `transform:translateY(${u * 100}%)` };
}

/**
 * Drag-to-scroll for horizontal shelves: hold the left mouse button and pull. The shelf
 * follows the pointer, keeps gliding with the release speed, then snapping resumes.
 * A drag never ends in a click on the card under the pointer.
 * With `step` it moves column by column instead: a flick, or a sideways turn of the wheel, brings exactly one.
 */
export function dragScroll({ step = false }: { step?: boolean } = {}): Attachment<HTMLElement> {
  return (el) => {
    const THRESHOLD = 5;
    let startX = 0;
    let startLeft = 0;
    let dragging = false;
    let pressed = false;
    let lastX = 0;
    let lastT = 0;
    let velocity = 0; // px per ms
    let raf = 0;
    let snap = "";

    let toColumn: { stop: () => void } | null = null;
    let wheelAt = 0;
    let wheelStep = 0;

    const stopGlide = () => {
      toColumn?.stop();
      toColumn = null;
      cancelAnimationFrame(raf);
      raf = 0;
    };
    const restoreSnap = () => {
      el.style.scrollSnapType = snap;
      el.style.cursor = "";
    };

    const stops = () => {
      const left = el.getBoundingClientRect().left + (parseFloat(getComputedStyle(el).scrollPaddingLeft) || 0) - el.scrollLeft;
      return columnStops(
        Array.from(el.children, (c) => c.getBoundingClientRect().left - left),
        el.scrollWidth - el.clientWidth,
      );
    };
    /** Brings the column at `to`, starting with the hand's speed; CSS snapping is off on the way. */
    const goTo = (to: number, speed = 0) => {
      if (reduced() || Math.abs(to - el.scrollLeft) < 1) {
        el.scrollLeft = to;
        return restoreSnap();
      }
      toColumn = animate(el.scrollLeft, to, {
        type: "spring",
        ...springs.smooth,
        velocity: speed * 1000,
        onUpdate: (x) => (el.scrollLeft = x),
        onComplete: () => ((toColumn = null), restoreSnap()),
      });
    };
    /** Sideways only: the page keeps the ordinary wheel. A touchpad's long tail of events is one gesture. */
    const wheel = (e: WheelEvent) => {
      const d = e.shiftKey && !e.deltaX ? e.deltaY : e.deltaX;
      if (!d || Math.abs(d) < Math.abs(e.shiftKey ? 0 : e.deltaY)) return;
      e.preventDefault();
      const tail = e.timeStamp - wheelAt < 120;
      wheelAt = e.timeStamp;
      const notch = Math.abs(d) >= 100 || e.deltaMode !== 0;
      if (tail && !(notch && e.timeStamp - wheelStep > 200)) return;
      wheelStep = e.timeStamp;
      stopGlide();
      snap = "";
      el.style.scrollSnapType = "none";
      goTo(nextStop(stops(), el.scrollLeft, d > 0 ? 1 : -1));
    };

    function down(e: PointerEvent) {
      if (e.button !== 0 || e.pointerType !== "mouse") return;
      stopGlide();
      pressed = true;
      dragging = false;
      startX = lastX = e.clientX;
      startLeft = el.scrollLeft;
      lastT = e.timeStamp;
      velocity = 0;
      // The button may be released outside the shelf (before the drag captured the
      // pointer): the window still hears it, so the shelf never stays "pressed".
      window.addEventListener("pointerup", up, true);
      window.addEventListener("pointercancel", up, true);
    }

    function move(e: PointerEvent) {
      if (!pressed) return;
      // Released where no listener heard it (outside the window): end the press.
      if (e.buttons === 0) return up(e);
      const dx = e.clientX - startX;
      if (!dragging) {
        if (Math.abs(dx) < THRESHOLD) return;
        dragging = true;
        // While a column is on its way the snapping is off by our own hand.
        if (!step) snap = el.style.scrollSnapType;
        el.style.scrollSnapType = "none";
        el.style.cursor = "grabbing";
        el.setPointerCapture(e.pointerId);
      }
      const dt = Math.max(1, e.timeStamp - lastT);
      velocity = 0.8 * ((lastX - e.clientX) / dt) + 0.2 * velocity;
      lastX = e.clientX;
      lastT = e.timeStamp;
      el.scrollLeft = startLeft - dx;
    }

    function up(e: PointerEvent) {
      window.removeEventListener("pointerup", up, true);
      window.removeEventListener("pointercancel", up, true);
      if (!pressed) return;
      pressed = false;
      // A press that stopped a column half-way: it goes on to the nearest.
      if (!dragging) return step ? goTo(releaseStop(stops(), el.scrollLeft, el.scrollLeft, 0)) : undefined;
      if (el.hasPointerCapture(e.pointerId)) el.releasePointerCapture(e.pointerId);
      // Swallow the click that follows the drag (only a real release is followed by one,
      // and only right away, so a stray listener never eats a later click).
      if (e.type === "pointerup") {
        const swallow = (c: MouseEvent) => (c.preventDefault(), c.stopPropagation());
        el.addEventListener("click", swallow, { capture: true, once: true });
        setTimeout(() => el.removeEventListener("click", swallow, { capture: true }));
      }
      setTimeout(() => (dragging = false));
      if (step) return goTo(releaseStop(stops(), startLeft, el.scrollLeft, velocity), velocity);
      // Glide with exponential decay, then hand back to CSS snapping.
      let prev = performance.now();
      const glide = (now: number) => {
        const dt = now - prev;
        prev = now;
        velocity *= Math.pow(0.995, dt);
        if (Math.abs(velocity) < 0.02) {
          raf = 0;
          restoreSnap();
          return;
        }
        el.scrollLeft += velocity * dt;
        raf = requestAnimationFrame(glide);
      };
      if (reduced() || Math.abs(velocity) < 0.05) restoreSnap();
      else raf = requestAnimationFrame(glide);
    }

    // Native image dragging would hijack the gesture.
    const noNativeDrag = (e: DragEvent) => e.preventDefault();

    el.addEventListener("pointerdown", down);
    el.addEventListener("pointermove", move);
    el.addEventListener("pointerup", up);
    el.addEventListener("pointercancel", up);
    el.addEventListener("dragstart", noNativeDrag);
    if (step) el.addEventListener("wheel", wheel, { passive: false });
    return () => {
      stopGlide();
      window.removeEventListener("pointerup", up, true);
      window.removeEventListener("pointercancel", up, true);
      el.removeEventListener("pointerdown", down);
      el.removeEventListener("pointermove", move);
      el.removeEventListener("pointerup", up);
      el.removeEventListener("pointercancel", up);
      el.removeEventListener("dragstart", noNativeDrag);
      el.removeEventListener("wheel", wheel);
    };
  };
}

/** Non-passive wheel listener, so the handler can stop the page from scrolling. */
export function onWheel(handler: (e: WheelEvent) => void): Attachment<HTMLElement> {
  return (el) => {
    el.addEventListener("wheel", handler, { passive: false });
    return () => el.removeEventListener("wheel", handler);
  };
}
