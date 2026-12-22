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
  const shown = new Float32Array(SPECTRUM_BANDS);
  const response = $derived.by(() => {
    const at = responder(bands, rate);
    return Float32Array.from({ length: SPECTRUM_BANDS }, (_, i) => at(bandHz(i)));
  });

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

  function draw(levels: Float32Array) {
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
    afterEq(levels, response, shown);
    if (shown.every((v) => v === 0)) return;
    colour ??= getComputedStyle(canvas).color;

    ctx.beginPath();
    trace(ctx, shown);
    ctx.lineTo(width, height);
    ctx.lineTo(0, height);
    ctx.closePath();
    ctx.fillStyle = colour;
    ctx.fill();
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
    ctx.globalAlpha = 0.45;
    ctx.strokeStyle = colour;
    ctx.lineWidth = 1;
    ctx.stroke();
    ctx.globalAlpha = 1;
  }

  function tick() {
    raf = 0;
    const now = performance.now();
    draw(frames.at(now));
    if (!frames.idle(now)) wake();
  }

  function wake() {
    if (!raf && canvas && visible.page) raf = requestAnimationFrame(tick);
  }

  const wanted = $derived(
    shouldSubscribe({
      open: store.open,
      playing: player.playing,
      visible: visible.page,
      setting: store.settings.spectrum,
      reducedMotion: store.reducedMotion,
    }),
  );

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

  // Switched off: gone at once, not falling.
  $effect(() => {
    if (store.spectrumOn) return;
    frames.reset();
    untrack(wake);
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
