<script lang="ts">
  // The equalizer (spec 018): a floating, non-modal panel above the player bar; beside the
  // full-screen player it is the side panel's content (`side`). Clicks outside leave it open, so tracks can be changed while tuning.
  import { onMount, tick } from "svelte";
  import { Tween } from "svelte/motion";
  import { slide } from "svelte/transition";
  import { t } from "$lib/i18n";
  import { locale } from "$lib/i18n/locale.svelte";
  import { fadeSpring, rise, springCurve, springs } from "$lib/motion";
  import { escapeLayer } from "$lib/stores/escape";
  import { layout } from "$lib/stores/layout.svelte";
  import { embedded } from "$lib/ipc/embed";
  import { eqTextFormat } from "$lib/ipc/eq";
  import { toasts } from "$lib/stores/overlay.svelte";
  import { eq, type EqStore } from "$lib/stores/eq.svelte";
  import EqCurve from "./EqCurve.svelte";
  import EqPresets from "./EqPresets.svelte";
  import EqBandFields from "./EqBandFields.svelte";
  import EqCompare from "./EqCompare.svelte";
  import HeadphoneRow from "./HeadphoneRow.svelte";
  import HeadphonePicker from "./HeadphonePicker.svelte";
  import EqImport from "./EqImport.svelte";
  import Switch from "../Switch.svelte";
  import { curveHeight, escape, eqUi, isShort, panelKey, signedDb } from "./panel.svelte";
  import { copyCurve } from "./importing";
  import IconClose from "~icons/solar/close-circle-linear";
  import IconUndo from "~icons/solar/undo-left-linear";
  import IconRedo from "~icons/solar/undo-right-linear";
  import IconSpectrum from "~icons/solar/soundwave-linear";
  import IconCopy from "~icons/solar/copy-linear";

  let {
    store = eq,
    fill: page_ = false,
    side = false,
  }: {
    store?: EqStore;
    /** Inside Droplet Island: a page over the whole content area instead of a floating panel, which
     * would cover half of it at a time. The graph takes the height that is left. */
    fill?: boolean;
    /** Beside the full-screen player: over its backdrop, laid out as the page is. The side panel
     * brings the motion. */
    side?: boolean;
  } = $props();
  const fill = $derived(page_ || side);

  const titleId = $props.id();
  const texts = $derived({ ...t.eq, tag: locale.tag });
  const settings = $derived(store.settings);
  const page = $derived(eqUi.page);

  let root = $state<HTMLDivElement>();
  let curve = $state<ReturnType<typeof EqCurve>>();
  let innerHeight = $state<number>();
  const short = $derived(isShort(innerHeight));
  // Nothing in the panel changes size with a jump; «reduce motion» does without the movement.
  const smooth = springCurve(springs.smooth);
  const ms = () => (store.reducedMotion ? 0 : smooth.duration);
  const graphHeight = Tween.of(() => curveHeight(innerHeight, settings.expert), {
    easing: smooth.easing,
    get duration() {
      return ms();
    },
  });
  /** With `fill`: what the graph gets, and its size does not jump when the band fields open. */
  let graphRoom = $state(0);
  const GRAPH_MIN = 120;
  const graph = $derived(
    fill ? Math.max(GRAPH_MIN, graphRoom || GRAPH_MIN) : Math.round(graphHeight.current),
  );
  /** The main page's height, which the other pages keep so the panel does not jump. */
  let mainHeight = $state(0);
  let focused = false;

  // Focus goes to the first dot once there is one (again after another page, so the keys stay in
  // the panel), and back to where it came from on close.
  onMount(() => {
    const opener = document.activeElement as HTMLElement | null;
    return () => {
      const at = document.activeElement;
      if (at === document.body || root?.contains(at)) opener?.focus?.({ preventScroll: true });
      eqUi.page = "main";
      eqUi.query = "";
    };
  });
  $effect(() => {
    if (page !== "main") focused = false;
    if (!store.ready || focused || page !== "main" || !curve) return;
    focused = true;
    void tick().then(() => curve?.focus());
  });

  // Put on top again when the full-screen player opens under it, so Esc takes the panel first.
  $effect(() => {
    void layout.fullscreen;
    let off: (() => void) | undefined;
    let gone = false;
    queueMicrotask(() => {
      if (!gone) off = escapeLayer(() => escape(store));
    });
    return () => {
      gone = true;
      off?.();
    };
  });

  /** Beside the player the side panel moves, and only that. */
  const come: typeof rise = (node, _opts, ctx) => (side ? { duration: 0 } : rise(node, { y: 12 }, ctx));

  async function copy() {
    const done = await copyCurve([...settings.curve], {
      format: eqTextFormat,
      write: (text) => navigator.clipboard.writeText(text),
    });
    toasts.push(done ? t.eq.copied : t.share.copyFailed, done ? "info" : "error");
  }

  const iconClass =
    "grid size-8 shrink-0 place-items-center rounded-md text-ink-2 transition duration-200 hover:bg-fill-2 hover:text-ink disabled:pointer-events-none disabled:opacity-30";
</script>

<svelte:window bind:innerHeight />

<div
  bind:this={root}
  role={side ? "group" : "dialog"}
  aria-labelledby={titleId}
  tabindex="-1"
  data-eq-panel
  data-fill={fill || undefined}
  data-side={side || undefined}
  class="flex flex-col outline-none {side ? '' : 'rounded-xl'} {side
    ? '@container absolute inset-0 pt-[62px] pb-5'
    : fill
      ? '@container absolute inset-0 z-30 bg-panel'
      : `above-bar fixed right-(--gap) z-[45] w-[640px] max-w-[calc(100vw-2*var(--gap))] bg-raised shadow-pop ring-1 ring-line ${embedded ? 'embedded' : ''}`}"
  onkeydown={(e) => panelKey(e, store)}
  transition:come
>
  <header class="flex shrink-0 flex-wrap items-center gap-x-3 gap-y-2 {side ? 'px-2 pb-2.5' : fill ? 'pt-6 pr-6 pb-2.5 pl-7' : short ? 'px-4 pt-2 pb-2' : 'px-4 pt-3 pb-2.5'}">
    <h2 id={titleId} class="text-[15px] font-semibold text-ink">{t.eq.title}</h2>
    <Switch checked={settings.on} label={t.eq.turnOn} onchange={(on) => store.setOn(on)} />
    <div class="ml-auto flex items-center gap-1">
      {#if page === "main"}
        <span class="mr-1.5 flex items-center gap-2 text-[12.5px] text-ink-2">
          <!-- No room for the word beside an open queue; the switch says it itself. -->
          <span aria-hidden="true" class={fill ? "@max-[460px]:hidden" : ""}>{t.eq.expert}</span>
          <Switch checked={settings.expert} label={t.eq.expert} onchange={(v) => store.setExpert(v)} />
        </span>
        <button type="button" aria-label={t.eq.undo} data-tip={t.eq.undo} data-eq-undo class={iconClass} disabled={!store.canUndo} onclick={() => store.undo()}>
          <IconUndo class="size-[18px]" />
        </button>
        <button type="button" aria-label={t.eq.redo} data-tip={t.eq.redo} data-eq-redo class={iconClass} disabled={!store.canRedo} onclick={() => store.redo()}>
          <IconRedo class="size-[18px]" />
        </button>
        <button
          type="button"
          aria-label={t.eq.spectrum}
          aria-pressed={store.spectrumOn}
          data-tip={t.eq.spectrum}
          data-eq-spectrum-toggle
          class="{iconClass} {store.spectrumOn ? 'bg-fill-2 text-ink' : 'text-ink-3'}"
          onclick={() => store.setSpectrum(!store.spectrumOn)}
        >
          <IconSpectrum class="size-[18px]" />
        </button>
      {/if}
      <button type="button" aria-label={t.eq.close} data-tip={t.eq.close} data-eq-close class={iconClass} onclick={() => (store.open = false)}>
        <!-- On the page: the size and place of the button that leaves Mixtape, which it covers. -->
        <IconClose class={fill ? "size-[18px]" : "size-[19px]"} />
      </button>
    </div>
  </header>

  <!-- One cell for every page, so one fades into the next in the same place. -->
  <div class="grid min-h-0 grid-cols-[minmax(0,1fr)] overflow-y-auto pt-0.5 *:col-start-1 *:row-start-1 {side ? 'flex-1 px-2 pb-1' : fill ? 'flex-1 px-7 pb-4' : 'px-4 pb-3'}">
    {#if store.loadFailed && !store.ready}
      <div transition:fadeSpring class="flex flex-col items-center gap-3 py-14" data-eq-load-failed>
        <div class="text-[13px] text-ink-2">{t.eq.loadFailed}</div>
        <button type="button" class="h-9 rounded-full bg-fill-2 px-4 text-[13px] font-medium text-ink hover:bg-fill-3" onclick={() => store.load()}>
          {t.common.retry}
        </button>
      </div>
    {:else if !store.ready}
      <div transition:fadeSpring class="flex flex-col gap-3" data-eq-loading aria-busy="true">
        <div class="flex gap-1.5">
          {#each [64, 96, 100, 110, 112, 64] as w, i (i)}
            <div class="animate-pulse h-7 rounded-full bg-fill-1" style:width="{w}px"></div>
          {/each}
        </div>
        <div class="animate-pulse rounded-lg bg-fill-1 {fill ? 'min-h-[120px] flex-1' : ''}" style:height={fill ? undefined : `${curveHeight(innerHeight)}px`}></div>
        <div class="animate-pulse h-9 rounded-lg bg-fill-1"></div>
        <div class="animate-pulse h-[52px] rounded-lg bg-fill-1"></div>
      </div>
    {:else if page === "picker"}
      <div transition:fadeSpring style:height={fill ? undefined : `${Math.max(360, mainHeight || 440)}px`} class={fill ? "min-h-0" : "max-h-[calc(100vh-var(--player-h)-160px)]"}>
        <HeadphonePicker {store} />
      </div>
    {:else if page === "import"}
      <div transition:fadeSpring style:height={fill ? undefined : `${Math.max(320, mainHeight || 440)}px`} class={fill ? "min-h-0" : "max-h-[calc(100vh-var(--player-h)-160px)]"}>
        <EqImport {store} />
      </div>
    {:else}
      <div transition:fadeSpring class="flex flex-col {fill ? '*:shrink-0' : 'self-start'} {short ? 'gap-2' : 'gap-3'}" bind:clientHeight={mainHeight}>
        <EqPresets {store} full={fill} />
        <div class={fill ? "flex flex-1 flex-col" : ""}>
          <!-- The graph lies over its place, so its height never feeds back into the measure. -->
          <div
            class={fill ? "relative flex-1" : ""}
            style:min-height={fill ? `${GRAPH_MIN}px` : undefined}
            bind:clientHeight={graphRoom}
          >
            <div class={fill ? "absolute inset-0" : ""}>
              <EqCurve bind:this={curve} {store} {texts} height={graph} />
            </div>
          </div>
          {#if settings.expert}
            <!-- The gap is inside, so it opens together with the fields. -->
            <div transition:slide={{ duration: ms(), easing: smooth.easing }} class={short ? "pt-2" : "pt-3"}>
              <EqBandFields {store} />
            </div>
          {/if}
        </div>
        <div class="flex flex-wrap items-center gap-x-3 gap-y-2">
          <div
            class="min-w-0 flex-1 basis-[220px] transition-opacity {settings.on ? '' : 'opacity-60'}"
            data-tip={short ? t.eq.headroomHint : undefined}
          >
            <div class="tnum text-[13px] font-medium text-ink" data-eq-headroom>{t.eq.headroom(signedDb(store.headroom, locale.tag))}</div>
            {#if !short}<div class="text-[11.5px] leading-snug text-ink-3">{t.eq.headroomHint}</div>{/if}
          </div>
          <div class="ml-auto flex items-center gap-1.5">
            <button type="button" aria-label={t.eq.copy} data-tip={t.eq.copy} data-eq-copy class={iconClass} onclick={copy}>
              <IconCopy class="size-[17px]" />
            </button>
            <button
              type="button"
              data-eq-reset
              class="h-9 shrink-0 rounded-full px-3.5 text-[13px] font-medium text-ink-2 transition duration-200 hover:bg-fill-2 hover:text-ink disabled:pointer-events-none disabled:opacity-35"
              disabled={settings.preset === "flat"}
              onclick={() => store.reset()}
            >
              {t.eq.reset}
            </button>
            <EqCompare {store} />
          </div>
        </div>
        <HeadphoneRow {store} />
      </div>
    {/if}
  </div>
</div>
