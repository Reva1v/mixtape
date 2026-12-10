<script lang="ts">
  // A card that can be dragged left or right (mouse, touch or pen), tilts with the drag, shows
  // a stamp that fades in with the distance, and either flies out or springs back on release.
  // The decision itself (30 % of the width or a fling) is `decide` in discoverDeck.ts; keys and
  // buttons reach the same fly-out through the `exit` prop, so every way of answering looks alike.
  import type { Snippet } from "svelte";
  import { animate } from "motion";
  import { springs, springCurve } from "$lib/motion";
  import { decide, SWIPE_FRACTION } from "$lib/stores/discoverDeck";
  import type { Verdict } from "$lib/ipc/discover";
  import { t } from "$lib/i18n";

  interface Props {
    /** The verdict to fly out with (set by a key, a button or a finished drag); null while the card is on show. */
    exit: Verdict | null;
    /** No dragging: a card is leaving, the deck is busy. */
    disabled?: boolean;
    onswipe: (verdict: Verdict) => void;
    /** The fly-out is over; the deck moves to the next card. */
    onexited: () => void;
    children: Snippet;
  }

  let { exit, disabled = false, onswipe, onexited, children }: Props = $props();

  /** The tilt at the threshold, in degrees (plan: ±12). */
  const MAX_TILT = 12;
  /** Velocity is read over this window before release. */
  const WINDOW_MS = 90;

  let width = $state(0);
  let x = $state(0);
  let dragging = $state(false);

  const tilt = $derived(
    width ? Math.max(-MAX_TILT, Math.min(MAX_TILT, (x / (width * SWIPE_FRACTION)) * MAX_TILT)) : 0,
  );
  /** Flying out, the card fades over the second half of its way, so it never pops out of sight. */
  const fade = $derived(exit && width ? Math.max(0, Math.min(1, 2 - (2 * Math.abs(x)) / (Math.max(width, 320) * 1.25))) : 1);
  const reach = $derived(width ? Math.min(1, Math.abs(x) / (width * SWIPE_FRACTION)) : 0);

  const reduced = () => matchMedia("(prefers-reduced-motion: reduce)").matches;
  let motion: { stop: () => void } | null = null;

  /** Moves `x` to `to` with a spring; resolves when it settles (or was stopped). */
  function slide(to: number, spring: { stiffness: number; damping: number }): Promise<void> {
    motion?.stop();
    if (reduced()) {
      x = to;
      return Promise.resolve();
    }
    const run = animate(x, to, { type: "spring", ...spring, onUpdate: (v: number) => (x = v) });
    motion = run;
    return run.then(
      () => {},
      () => {},
    );
  }

  /** The next card starts exactly where the first card of the stack under it sat (10 px lower,
   *  95.5 % size, fully opaque) and settles into place, so the swap has no blank frame. */
  function fromStack(_node: Element) {
    if (reduced()) return { duration: 0 };
    const { duration, easing } = springCurve(springs.smooth);
    return {
      duration,
      easing,
      css: (t: number, u: number) =>
        `opacity:${Math.min(1, 0.4 + t * 0.9)};transform:translate3d(0, ${(u * 10).toFixed(2)}px, 0) scale(${1 - u * 0.045})`,
    };
  }

  let flown = false;
  $effect(() => {
    if (!exit || flown) return;
    flown = true;
    dragging = false;
    // Off the edge plus the tilt's overhang; the direction is the verdict's even from the centre.
    const dir = exit === "find" ? 1 : -1;
    void slide(dir * Math.max(width, 320) * 1.25, { stiffness: 380, damping: 40 }).then(onexited);
  });

  let samples: { t: number; x: number }[] = [];
  let startX = 0;

  function down(e: PointerEvent) {
    if (disabled || exit || (e.pointerType === "mouse" && e.button !== 0)) return;
    // Buttons, links and fields inside the card keep their own clicks.
    if ((e.target as HTMLElement).closest("button, a, input, textarea, select")) return;
    motion?.stop();
    dragging = true;
    startX = e.clientX - x;
    samples = [{ t: e.timeStamp, x: e.clientX }];
    (e.currentTarget as HTMLElement).setPointerCapture(e.pointerId);
  }

  function move(e: PointerEvent) {
    if (!dragging) return;
    x = e.clientX - startX;
    samples.push({ t: e.timeStamp, x: e.clientX });
    while (samples.length > 2 && e.timeStamp - samples[0].t > WINDOW_MS) samples.shift();
  }

  function up(e: PointerEvent) {
    if (!dragging) return;
    dragging = false;
    const first = samples[0];
    const dt = Math.max(1, e.timeStamp - first.t);
    const vx = (e.clientX - first.x) / dt;
    const verdict = decide(x, vx, width);
    if (verdict) onswipe(verdict);
    else void slide(0, springs.bounce);
  }

  function cancel() {
    if (!dragging) return;
    dragging = false;
    void slide(0, springs.bounce);
  }
</script>

<div
  bind:clientWidth={width}
  role="group"
  class="relative touch-pan-y select-none {disabled || exit
    ? ''
    : dragging
      ? 'cursor-grabbing'
      : 'cursor-grab'}"
  style:transform="translate3d({x}px, 0, 0) rotate({tilt}deg)"
  style:will-change={dragging || exit ? "transform" : undefined}
  style:opacity={fade}
  in:fromStack
  onpointerdown={down}
  onpointermove={move}
  onpointerup={up}
  onpointercancel={cancel}
>
  {@render children()}

  <!-- Stamps: the verdict the drag is heading for, stronger the closer to the threshold.
       White on black and white outline only, like the rest of the app. -->
  <span
    class="pointer-events-none absolute top-6 left-6 -rotate-12 rounded-md bg-ink px-3 py-1 text-[15px] font-bold tracking-wide text-black uppercase"
    style:opacity={x > 0 ? reach : 0}
    aria-hidden="true">{t.discover.stampFind}</span
  >
  <span
    class="pointer-events-none absolute top-6 right-6 rotate-12 rounded-md px-3 py-1 text-[15px] font-bold tracking-wide text-ink uppercase ring-2 ring-ink"
    style:opacity={x < 0 ? reach : 0}
    aria-hidden="true">{t.discover.stampSkip}</span
  >
</div>
