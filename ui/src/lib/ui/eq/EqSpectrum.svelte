<script lang="ts">
  // The spectrum of what plays, behind the curve (spec 018, US4). The core sends it before the
  // equalizer; the curve is added here. It is asked for only while there is something to see,
  // and drawn by one animation loop that stops when the picture has fallen.
  import { untrack } from "svelte";
  import { responder } from "$lib/eq/curve";
  import {
    afterEq,
    bandHz,
    FramePlayer,
    Reveal,
    shouldSubscribe,
    SPECTRUM_BANDS,
    subscribeSpectrum,
  } from "$lib/eq/spectrum";
  import type { EqBand } from "$lib/ipc/bindings/EqBand";
  import { eqSpectrum, eqSpectrumStop } from "$lib/ipc/eq";
  import { eq, type EqStore } from "$lib/stores/eq.svelte";
  import { player } from "$lib/stores/player.svelte";
  import { visible } from "$lib/stores/visible.svelte";

  let {
    store = eq,
    bands,
    rate,
    width,
    height,
    class: cls = "",
    style = "",
  }: {
    store?: EqStore;
    /** What is added to the picture; empty while the equalizer changes nothing. */
    bands: EqBand[];
    rate: number;
    /** Size in CSS pixels. */
    width: number;
    height: number;
    class?: string;
    style?: string;
  } = $props();

  /** The loudest level stops a little under the top, clear of the scale's labels. */
  const TOP = 0.94;

  let canvas = $state<HTMLCanvasElement>();
  const frames = new FramePlayer();
  const reveal = new Reveal();
  /** Switched off, but the waves are still on their way down. */
  let sinking = $state(false);
  const shown = new Float32Array(SPECTRUM_BANDS);
  const response = $derived.by(() => {
    const at = responder(bands, rate);
    return Float32Array.from({ length: SPECTRUM_BANDS }, (_, i) => at(bandHz(i)));
  });

  /** The response in the picture; it follows `response` softly, also when the equalizer is
   * switched off or compared. */
  const eased = new Float32Array(SPECTRUM_BANDS);
  let easedAt = 0;
  const FOLLOW_MS = 90;
  /** Whether it has arrived. */
  function follow(now: number, atOnce: boolean): boolean {
    const k = atOnce ? 1 : 1 - Math.exp(-Math.max(0, now - easedAt) / FOLLOW_MS);
    easedAt = now;
    let far = 0;
    for (let i = 0; i < eased.length; i++) {
      eased[i] += (response[i] - eased[i]) * k;
      far = Math.max(far, Math.abs(response[i] - eased[i]));
    }
    if (far < 0.02) eased.set(response);
    return far < 0.02;
  }

  let raf = 0;
  /** The track's tint, read again with each message (it follows the artwork). */
  let colour: string | null = null;

  function trace(ctx: CanvasRenderingContext2D, levels: Float32Array) {
    const x = (i: number) => ((i + 0.5) / levels.length) * width;
    const y = (i: number) => height - levels[i] * height * TOP;
    const last = levels.length - 1;
    ctx.moveTo(0, y(0));
    // Through the midpoints, so 96 points read as one line.
    for (let i = 0; i < last; i++) {
      ctx.quadraticCurveTo(x(i), y(i), (x(i) + x(i + 1)) / 2, (y(i) + y(i + 1)) / 2);
    }
    ctx.lineTo(x(last), y(last));
    ctx.lineTo(width, y(last));
  }

  /** `part` is how far the waves are out of the floor, 0…1. */
  function draw(levels: Float32Array, part: number) {
    const ctx = canvas?.getContext("2d");
    if (!canvas || !ctx) return;
    const dpr = window.devicePixelRatio || 1;
    const w = Math.round(width * dpr);
    const h = Math.round(height * dpr);
    if (canvas.width !== w || canvas.height !== h) {
      canvas.width = w;
      canvas.height = h;
    }
    ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
    ctx.clearRect(0, 0, width, height);
    afterEq(levels, eased, shown);
    if (part === 0 || shown.every((v) => v === 0)) return;
    for (let i = 0; i < shown.length; i++) shown[i] *= part;
    // The lower half of the way they also fade, so no flat line is left on the floor.
    const alpha = Math.min(1, part * 2);
    colour ??= getComputedStyle(canvas).color;

    ctx.beginPath();
    trace(ctx, shown);
    ctx.lineTo(width, height);
    ctx.lineTo(0, height);
    ctx.closePath();
    ctx.globalAlpha = alpha;
    ctx.fillStyle = colour;
    ctx.fill();
    ctx.globalAlpha = 1;
    // Fades towards the floor, whatever the tint.
    const fade = ctx.createLinearGradient(0, 0, 0, height);
    fade.addColorStop(0, "rgb(0 0 0 / 0.34)");
    fade.addColorStop(1, "rgb(0 0 0 / 0.08)");
    ctx.globalCompositeOperation = "destination-in";
    ctx.fillStyle = fade;
    ctx.fillRect(0, 0, width, height);
    ctx.globalCompositeOperation = "source-over";

    ctx.beginPath();
    trace(ctx, shown);
    ctx.globalAlpha = 0.45 * alpha;
    ctx.strokeStyle = colour;
    ctx.lineWidth = 1;
    ctx.stroke();
    ctx.globalAlpha = 1;
  }

  function tick() {
    raf = 0;
    const now = performance.now();
    const levels = frames.at(now);
    const silent = levels.every((v) => v === 0);
    const arrived = follow(now, silent || store.reducedMotion);
    // A rise waits for the first sound: before it there is nothing to see growing.
    const part = reveal.target && !reveal.settled && silent ? 0 : reveal.at(now);
    draw(levels, part);
    if (!reveal.target && reveal.settled) {
      frames.reset();
      sinking = false;
    } else if (!reveal.target || !arrived || !frames.idle(now)) wake();
  }

  function wake() {
    if (raf || !canvas || !visible.page) return;
    easedAt = performance.now();
    raf = requestAnimationFrame(tick);
  }

  const wanted = $derived(
    shouldSubscribe({
      open: store.open,
      playing: player.playing,
      visible: visible.page,
      // While they sink the waves keep moving with the music.
      setting: store.spectrumOn || sinking,
      reducedMotion: store.reducedMotion,
    }),
  );

  // His switch: the waves grow out of the floor, or sink into it. Stands before the
  // subscription and runs first, so that one goes on without a break while they sink.
  $effect.pre(() => {
    const on = store.spectrumOn;
    untrack(() => {
      const instant = store.reducedMotion;
      sinking = !on && !instant && reveal.at(performance.now()) > 0;
      reveal.turn(on, instant);
      wake();
    });
  });

  $effect(() => {
    if (!wanted) return;
    return untrack(() =>
      subscribeSpectrum({ start: eqSpectrum, stop: eqSpectrumStop }, (f) => {
        frames.push(f.frames, performance.now());
        colour = null;
        wake();
      }),
    );
  });

  // A new size, curve or a page shown again redraws what there is.
  $effect(() => {
    void [width, height, response, visible.page];
    untrack(wake);
  });

  $effect(() => () => {
    cancelAnimationFrame(raf);
    raf = 0;
  });
</script>

<canvas
  bind:this={canvas}
  aria-hidden="true"
  data-eq-spectrum
  class="pointer-events-none block {cls}"
  style="width: {width}px; height: {height}px; color: color-mix(in oklab, var(--glow) 55%, white); {style}"
></canvas>
