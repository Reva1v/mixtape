<script lang="ts">
  // The equalizer's graph (spec 018, US1/US5): his curve, the correction as a dashed line, the
  // spectrum behind and a dot per band. What the pointer and the keys do is in
  // `$lib/eq/controls.ts`; here it is drawn, and moved smoothly from one state to the next.
  import { tick, untrack } from "svelte";
  import { createCurveControls, type CurveState } from "$lib/eq/controls";
  import {
    audible,
    blend,
    curvePaths,
    scaleRange,
    xScale,
    yScale,
    type Frame,
  } from "$lib/eq/curve";
  import {
    dotName,
    formatDb,
    formatHz,
    formatQ,
    roundDb,
    valueText,
    type CurveTexts,
  } from "$lib/eq/edit";
  import { cursorFor, dotPoint, plotRect } from "$lib/eq/gestures";
  import type { EqBand } from "$lib/ipc/bindings/EqBand";
  import { fadeSpring, onWheel, springCurve, springs } from "$lib/motion";
  import { eq, type EqStore } from "$lib/stores/eq.svelte";
  import { menu, toasts } from "$lib/stores/overlay.svelte";
  import { visible } from "$lib/stores/visible.svelte";
  import EqSpectrum from "./EqSpectrum.svelte";

  let {
    texts,
    store = eq,
    height = 232,
    class: cls = "",
  }: { texts: CurveTexts; store?: EqStore; height?: number; class?: string } = $props();

  const uid = $props.id();
  const HZ_LINES = [20, 50, 100, 200, 500, 1000, 2000, 5000, 10000, 20000];

  let width = $state(608);
  let svg = $state<SVGSVGElement>();
  const gestures = $state<CurveState>({ drag: null, hover: null, range: null });
  /** The dot with keyboard focus, which keeps its label up. */
  let keyed = $state<number | null>(null);
  let labelWidth = $state(0);
  let labelHeight = $state(0);

  const curve = $derived(store.settings.curve);
  const expert = $derived(store.settings.expert);
  const correction = $derived(store.correctionBands);
  const rate = $derived(store.rate);
  const range = $derived(gestures.range ?? scaleRange(curve, correction, rate));
  /** What the equalizer is doing now; otherwise the lines are only what it would do. */
  const active = $derived(store.settings.on && !store.comparing);

  // Preset, undo, keys and the scale move there; a drag and «reduce motion» jump.
  const motion = springCurve(springs.smooth);
  const target = $derived<Frame>({ dots: curve, curve, correction, range });
  let moving = $state.raw<Frame | null>(null);
  let last: Frame | null = null;
  let raf = 0;

  function moveTo(to: Frame) {
    const from = moving ?? last;
    last = to;
    cancelAnimationFrame(raf);
    moving = null;
    if (!from || gestures.drag !== null || store.reducedMotion || !visible.page) return;
    moving = from;
    const start = performance.now();
    const step = (now: number) => {
      const t = (now - start) / motion.duration;
      moving = t >= 1 ? null : blend(from, to, motion.easing(Math.max(0, t)));
      if (t < 1) raf = requestAnimationFrame(step);
    };
    raf = requestAnimationFrame(step);
  }
  $effect.pre(() => {
    const to = target;
    untrack(() => moveTo(to));
  });
  $effect(() => () => cancelAnimationFrame(raf));

  const shown = $derived(moving ?? target);
  const plot = $derived(plotRect(width, height, shown.range));
  const line = $derived(curvePaths(shown.curve, rate, plot.width, plot.height, plot.range));
  const corrected = $derived(
    shown.correction.length
      ? curvePaths(shown.correction, rate, plot.width, plot.height, plot.range).line
      : null,
  );
  const heard = $derived(active ? [...shown.curve, ...shown.correction] : []);

  const dbLines = $derived(range > 12 ? [24, 12, 0, -12, -24] : [12, 6, 0, -6, -12]);
  /** Half a pixel off, so a one pixel line stays one pixel. */
  const crisp = (v: number) => Math.round(v) + 0.5;
  const gridX = (hz: number) =>
    crisp(plot.x + Math.min(plot.width - 1, xScale(plot.width).toPx(hz)));
  const gridY = (db: number) => crisp(plot.y + yScale(plot.height, plot.range).toPx(db));
  const hzLabel = (hz: number) => (hz >= 1000 ? `${hz / 1000}k` : String(hz));
  const dbLabel = (db: number) => (db > 0 ? `+${db}` : db < 0 ? `−${-db}` : "0");

  function at(e: { clientX: number; clientY: number }) {
    const r = svg!.getBoundingClientRect();
    // The panel may be drawn scaled (its entrance, the island's frame).
    const k = r.width ? width / r.width : 1;
    return { x: (e.clientX - r.left) * k, y: (e.clientY - r.top) * k };
  }

  const dot = (i: number) => svg?.querySelector<SVGGElement>(`[data-eq-dot="${i}"]`);

  /** Moves focus to dot `i` (the panel does so when it opens); `pointer` hides the ring. */
  export async function focus(i = 0, pointer = false) {
    if (!dot(i)) await tick();
    dot(i)?.focus({ preventScroll: true, ...(pointer ? { focusVisible: false } : {}) });
  }

  const controls = createCurveControls(
    {
      store: () => store,
      texts: () => texts,
      plot: () => plotRect(width, height, range),
      point: at,
      focusDot: (i, pointer) => void focus(i, pointer),
      capture: (id) => svg?.setPointerCapture(id),
      menu: (items, x, y) => menu.show(items, x, y),
      toast: (text) => toasts.push(text),
    },
    gestures,
  );
  $effect(() => () => controls.destroy());

  const dotOf = (target: EventTarget | null) => {
    const i = (target as Element | null)?.closest?.("[data-eq-dot]")?.getAttribute("data-eq-dot");
    return i == null ? null : Number(i);
  };

  const inaudible = (b: EqBand) => b.on && !audible(b, rate);
  const note = (b: EqBand) => (!b.on ? texts.off : inaudible(b) ? texts.inaudible : null);
  const spoken = (b: EqBand, i: number) => {
    const extra = note(b);
    return extra ? `${valueText(b, i, texts)}, ${extra}` : valueText(b, i, texts);
  };

  const cursor = $derived(
    cursorFor({ over: gestures.hover !== null, dragging: gestures.drag !== null, expert }),
  );

  // The label at the pointer (or at the dot the keys are on).
  const labelled = $derived(gestures.drag ?? gestures.hover ?? keyed);
  /** Where dots overlap, this one shows whole. */
  const front = $derived(gestures.drag ?? gestures.hover ?? store.selected);
  /** Bright for the dot the keys are on, also when the mouse took it first. */
  const ring = (i: number) =>
    keyed === i
      ? "stroke-white stroke-2"
      : store.selected === i
        ? "stroke-white/40"
        : gestures.hover === i
          ? "stroke-white/20"
          : "stroke-transparent";
  const label = $derived.by(() => {
    const b = labelled === null ? undefined : curve[labelled];
    if (!b || labelled === null) return null;
    const p = dotPoint(shown.dots[labelled] ?? b, plot);
    const text = expert
      ? [formatHz(b.hz, texts), formatDb(b.gainDb, texts), formatQ(b.q, texts)]
      : [dotName(b, labelled, texts), formatDb(b.gainDb, texts)];
    const above = p.y - 14 - labelHeight;
    return {
      text: text.join(" · "),
      note: note(b),
      left: Math.round(Math.max(0, Math.min(width - labelWidth, p.x - labelWidth / 2))),
      top: Math.round(above >= 0 ? above : p.y + 14),
    };
  });
</script>

{#snippet face(b: EqBand)}
  {#if inaudible(b)}
    <circle r="6.25" class="fill-raised stroke-white/60" stroke-width="1.5" data-eq-hollow />
  {:else}
    <circle
      r="8"
      class="stroke-raised transition-[fill] duration-200 {b.on ? 'fill-ink' : 'fill-[#6a6a6c]'}"
      stroke-width="2"
      data-eq-off={b.on ? undefined : true}
    />
  {/if}
{/snippet}

<div
  class="relative w-full touch-none select-none {cls}"
  style:height="{height}px"
  bind:clientWidth={width}
  data-eq-curve
>
  <EqSpectrum
    {store}
    bands={heard}
    {rate}
    width={plot.width}
    height={plot.height}
    class="absolute"
    style="left: {plot.x}px; top: {plot.y}px"
  />

  <!-- The dots inside are the controls; the graph itself only listens for them. -->
  <!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
  <svg
    bind:this={svg}
    class="absolute inset-0 block overflow-visible"
    {width}
    {height}
    role="group"
    aria-label={texts.title}
    style:cursor
    onpointerdown={controls.pointerDown}
    onpointermove={controls.pointerMove}
    onpointerup={controls.pointerUp}
    onpointercancel={controls.pointerUp}
    onlostpointercapture={controls.pointerUp}
    onpointerleave={controls.pointerLeave}
    ondblclick={controls.doubleClick}
    oncontextmenu={(e) => controls.contextMenu(e, dotOf(e.target))}
    {@attach onWheel(controls.wheel)}
  >
    <defs>
      <clipPath id="eq-plot-{uid}">
        <rect x="0" y="-1" width={plot.width} height={plot.height + 2} />
      </clipPath>
    </defs>

    <g aria-hidden="true" shape-rendering="crispEdges">
      {#each HZ_LINES as hz (hz)}
        <line
          class="stroke-white/[0.055]"
          x1={gridX(hz)}
          x2={gridX(hz)}
          y1={plot.y}
          y2={plot.y + plot.height}
        />
      {/each}
      {#each dbLines as db (db)}
        <line
          transition:fadeSpring
          class={db === 0 ? "stroke-white/[0.16]" : "stroke-white/[0.055]"}
          x1={plot.x}
          x2={plot.x + plot.width}
          y1={gridY(db)}
          y2={gridY(db)}
        />
      {/each}
    </g>
    <g aria-hidden="true" class="tnum fill-ink-3 text-[10.5px]">
      {#each HZ_LINES as hz, i (hz)}
        <text
          x={gridX(hz)}
          y={height - 5}
          text-anchor={i === 0 ? "start" : i === HZ_LINES.length - 1 ? "end" : "middle"}
        >
          {hzLabel(hz)}
        </text>
      {/each}
      {#each dbLines as db (db)}
        <text transition:fadeSpring x={plot.x - 8} y={gridY(db) + 3.5} text-anchor="end">{dbLabel(db)}</text>
      {/each}
    </g>

    <g
      aria-hidden="true"
      transform="translate({plot.x} {plot.y})"
      clip-path="url(#eq-plot-{uid})"
      fill="none"
      stroke-linejoin="round"
    >
      <path
        d={line.area}
        class="fill-white transition-opacity duration-200 {active
          ? 'opacity-[0.07]'
          : 'opacity-[0.025]'}"
        stroke="none"
      />
      {#if corrected}
        <g transition:fadeSpring>
          <path
            d={corrected}
            class="stroke-white transition-opacity duration-200 {active
              ? 'opacity-45'
              : 'opacity-25'}"
            stroke-width="1.25"
            stroke-dasharray="4 4"
            data-eq-correction
          />
        </g>
      {/if}
      <path
        d={line.line}
        class="stroke-white transition-opacity duration-200 {active ? '' : 'opacity-40'}"
        stroke-width="2"
        data-eq-line
      />
    </g>

    <g class="transition-opacity duration-200 {active ? '' : 'opacity-70'}">
      {#each curve as band, i (i)}
        {@const p = dotPoint(shown.dots[i] ?? band, plot)}
        <g
          transition:fadeSpring
          data-eq-dot={i}
          role="slider"
          tabindex="0"
          aria-label={dotName(band, i, texts)}
          aria-orientation="vertical"
          aria-valuemin={-range}
          aria-valuemax={range}
          aria-valuenow={roundDb(band.gainDb)}
          aria-valuetext={spoken(band, i)}
          transform="translate({p.x} {p.y})"
          class="eq-dot outline-none"
          style="cursor: inherit"
          onfocus={(e) => {
            store.selected = i;
            keyed = e.currentTarget.matches(":focus-visible") ? i : null;
          }}
          onblur={() => {
            keyed = null;
            controls.blur();
          }}
          onkeydown={(e) => {
            if (controls.keyDown(e, i)) keyed = store.selected;
          }}
          onkeyup={controls.keyUp}
        >
          <circle r="16" fill="transparent" />
          <circle r="11.5" fill="none" class="ring transition-[stroke] duration-150 {ring(i)}" stroke-width="1.5" />
          {@render face(band)}
        </g>
      {/each}
      <!-- That one again on top; it takes no events of its own. -->
      {#if front !== null && curve[front]}
        {@const p = dotPoint(shown.dots[front] ?? curve[front], plot)}
        <g aria-hidden="true" pointer-events="none" transform="translate({p.x} {p.y})">
          <circle r="11.5" fill="none" class={ring(front)} stroke-width="1.5" />
          {@render face(curve[front])}
        </g>
      {/if}
    </g>
  </svg>

  {#if label}
    <div
      aria-hidden="true"
      transition:fadeSpring
      class="tnum pointer-events-none absolute rounded-md bg-[#242427] px-2 py-1 text-[11.5px] leading-4 whitespace-nowrap text-ink shadow-pop
        {gestures.drag === null && !moving ? 'transition-[left,top] duration-150' : ''}"
      style:left="{label.left}px"
      style:top="{label.top}px"
      bind:offsetWidth={labelWidth}
      bind:offsetHeight={labelHeight}
      data-eq-label
    >
      {label.text}
      {#if label.note}<span class="block text-ink-2">{label.note}</span>{/if}
    </div>
  {/if}
</div>

<style>
  .eq-dot:focus-visible .ring {
    stroke: rgb(255 255 255 / 0.95);
    stroke-width: 2;
  }
</style>
