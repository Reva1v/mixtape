<script lang="ts">
  // Which actions stand in the player bar and which in its «⋯» (owner, 2026-12-26). Opens in the
  // menu's place with the menu's movement; the bar changes as the switches do. A row dragged by
  // any part of it, or moved with the arrows on its handle, changes the order in the bar; the
  // buttons themselves can be dragged in the bar (barDrag.svelte.ts), also while this is open.
  import { onMount, tick } from "svelte";
  import { flip } from "svelte/animate";
  import { t } from "$lib/i18n";
  import { embedded } from "$lib/ipc/embed";
  import { rise } from "$lib/motion";
  import { escapeLayer } from "$lib/stores/escape";
  import { barActions, barOrder, isDefaultBar, isQuick, moveInBar, resetBar, setQuick, type BarAction, type BarItem } from "./barActions";
  import { barEditor, dragTo, stepAside } from "./barEdit.svelte";
  import { barDrag } from "./barDrag.svelte";
  import Switch from "./Switch.svelte";
  import IconGrip from "~icons/lucide/grip-vertical";
  import IconVolume from "~icons/solar/volume-loud-linear";

  const titleId = $props.id();
  const close = () => (barEditor.open = false);
  let root = $state<HTMLDivElement>();

  const rows = $derived.by(() => {
    const actions = barActions();
    return barOrder().flatMap((id): { id: BarItem; action?: BarAction }[] => {
      const action = actions.find((a) => a.id === id);
      return action ? [{ id, action }] : id === "volume" ? [{ id }] : [];
    });
  });

  let drag = $state<{ row: number; id: BarItem; from: number; to: number; startY: number; dy: number; active: boolean } | null>(null);
  /** The click that ends a drag switches nothing. */
  let dragged = false;

  function down(e: PointerEvent, id: BarItem, from: number) {
    if (e.button !== 0 || (e.target as Element).closest("[role=switch]")) return;
    dragged = false;
    // As it stands on screen: the height follows the interface's size.
    const row = (e.currentTarget as HTMLElement).offsetHeight;
    drag = { row, id, from, to: from, startY: e.clientY, dy: 0, active: false };
  }
  function move(e: PointerEvent) {
    if (!drag) return;
    // Released outside the window, where nothing heard it.
    if (e.buttons === 0) return void (drag = null);
    const dy = e.clientY - drag.startY;
    if (!drag.active && Math.abs(dy) < 4) return;
    dragged = true;
    drag = { ...drag, dy, active: true, to: dragTo(drag.from, dy, rows.length, drag.row) };
  }
  // The rows glide from where they are to their new places (`animate:flip`).
  function up() {
    const d = drag;
    drag = null;
    if (d?.active) moveInBar(d.id, d.to, rows.map((r) => r.id));
  }

  async function key(e: KeyboardEvent, id: BarItem, at: number) {
    const by = e.key === "ArrowUp" ? -1 : e.key === "ArrowDown" ? 1 : 0;
    if (!by) return;
    e.preventDefault();
    const handle = e.currentTarget as HTMLElement;
    moveInBar(id, at + by, rows.map((r) => r.id));
    await tick();
    handle.focus({ preventScroll: true });
    handle.scrollIntoView({ block: "nearest" });
  }

  function click(e: MouseEvent, id: BarItem) {
    if (dragged) return void (dragged = false);
    if (id !== "volume" && !(e.target as Element).closest("button")) setQuick(id, !isQuick(id));
  }

  onMount(() => {
    const opener = document.activeElement as HTMLElement | null;
    root?.focus({ preventScroll: true });
    const off = escapeLayer(close);
    return () => {
      off();
      opener?.focus?.({ preventScroll: true });
    };
  });
</script>

<svelte:window onblur={close} onpointermove={move} onpointerup={up} onpointercancel={() => (drag = null)} />

<!-- A press on a button of the bar under it moves that button instead of closing the list. -->
<div
  class="fixed inset-0 z-50"
  role="presentation"
  onpointerdown={(e) => barDrag.press(e) || close()}
  onpointermove={(e) => (e.currentTarget.style.cursor = barDrag.placeAt(e.clientX, e.clientY) ? "grab" : "")}
  oncontextmenu={(e) => (e.preventDefault(), close())}
></div>
<div
  bind:this={root}
  role="dialog"
  aria-labelledby={titleId}
  tabindex="-1"
  data-bar-editor
  class="above-bar fixed right-(--gap) z-50 flex w-[320px] flex-col rounded-xl bg-raised shadow-pop ring-1 ring-line outline-none {embedded ? 'embedded' : ''}"
  transition:rise|global={{ y: 12 }}
>
  <header class="flex shrink-0 items-start gap-3 px-4 pt-3.5 pb-2">
    <div class="min-w-0 flex-1">
      <h2 id={titleId} class="text-[15px] font-semibold text-ink">{t.bar.title}</h2>
      <p class="mt-0.5 text-[12px] leading-snug text-ink-3">{t.bar.hint}</p>
    </div>
    <button
      type="button"
      disabled={isDefaultBar()}
      class="-mr-1.5 h-7 shrink-0 rounded-full px-2.5 text-[12.5px] font-medium text-ink-2 transition hover:bg-fill-2 hover:text-ink disabled:pointer-events-none disabled:opacity-0"
      onclick={resetBar}
    >
      {t.eq.reset}
    </button>
  </header>
  <ul class="min-h-0 overflow-y-auto px-1.5 pb-1.5">
    {#each rows as r, i (r.id)}
      {@const label = r.action?.label ?? t.player.volume}
      {@const Icon = r.action?.icon ?? IconVolume}
      {@const held = !!drag?.active && drag.id === r.id}
      <li
        animate:flip={{ duration: 220, easing: (x) => 1 - (1 - x) ** 3 }}
        class="relative {held ? 'z-10' : ''} {drag?.active && !held ? 'transition-transform duration-200 ease-out-soft' : ''}"
        style:transform={drag?.active ? `translateY(${held ? drag.dy : stepAside(i, drag.from, drag.to, drag.row)}px)` : undefined}
      >
        <!-- The whole row answers to the pointer; the keyboard and readers have its buttons. -->
        <!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
        <div
          class="group/row flex h-10 touch-none items-center gap-3 rounded-md pr-2.5 pl-1 text-[13px] text-ink transition-[background-color,box-shadow] select-none
            {held ? 'cursor-grabbing bg-fill-3 shadow-pop' : r.action ? 'cursor-pointer hover:bg-fill-2' : 'cursor-grab hover:bg-fill-2'}"
          data-bar-row={r.id}
          onpointerdown={(e) => down(e, r.id, i)}
          onclick={(e) => click(e, r.id)}
        >
          <button
            type="button"
            aria-label={t.bar.move(label)}
            class="-mr-2 grid h-7 w-5 shrink-0 cursor-grab place-items-center rounded-sm text-ink-3 opacity-60 transition-opacity group-hover/row:opacity-100 focus-visible:opacity-100 {held ? 'cursor-grabbing' : ''}"
            data-bar-move={r.id}
            onkeydown={(e) => key(e, r.id, i)}
          >
            <IconGrip class="size-3.5" />
          </button>
          <Icon class="size-[18px] shrink-0 text-ink-2" />
          <span class="min-w-0 flex-1 truncate">{label}</span>
          {#if r.id !== "volume"}
            {@const id = r.id}
            <Switch checked={isQuick(id)} {label} onchange={(v) => setQuick(id, v)} />
          {/if}
        </div>
      </li>
    {/each}
  </ul>
</div>
