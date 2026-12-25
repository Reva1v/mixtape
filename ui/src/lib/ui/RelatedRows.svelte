<script lang="ts">
  // A carousel of song rows of «About the track» (specs/016): columns of four rows that scroll
  // sideways, as Home's quick picks do, the next column peeking out. A row plays the song (its mix
  // follows), the button at its end adds it to the queue, the playing mark lies over the cover.
  import type { RelatedRow } from "$lib/ipc/bindings/RelatedRow";
  import { locale, t } from "$lib/i18n";
  import { dragScroll, fadeSpring, pressable } from "$lib/motion";
  import { menu } from "$lib/stores/overlay.svelte";
  import { player } from "$lib/stores/player.svelte";
  import Cover from "./Cover.svelte";
  import Equalizer from "./Equalizer.svelte";
  import { badgeText, rowLine } from "./related";
  import { playRow, queueRow, relatedMenu } from "./relatedActions";
  import IconQueue from "~icons/solar/list-arrow-down-linear";

  interface Props {
    rows: RelatedRow[];
    /** The rail's side padding. */
    class?: string;
    /** On the page: thirds of the width, filled row by row first, so a short list leaves no hole
     * beside it. A column never gets narrower than 300 px; past that the rail scrolls. */
    fill?: boolean;
  }
  let { rows, class: cls = "", fill = false }: Props = $props();
  const lines = $derived(Math.min(4, fill ? Math.ceil(rows.length / 3) : rows.length));
  const column = $derived(
    fill
      ? "min(100% - 40px, max(300px, (100% - 32px) / 3))"
      : rows.length > 4
        ? "min(320px, calc(100% - 40px))"
        : "min(420px, 100%)",
  );
  const tr = $derived(t.related);
</script>

<div
  class="no-scrollbar grid snap-x grid-flow-col gap-x-[16px] gap-y-1 overflow-x-auto pb-1 {cls}"
  style:grid-template-rows="repeat({lines}, 56px)"
  style:grid-auto-columns={column}
  data-rows
  {@attach dragScroll()}
>
  {#each rows as r, i (`${i}:${r.id}`)}
    {@const current = player.currentId === r.id}
    {@const line = rowLine(r, tr, locale.tag)}
    <div
      role="group"
      class="flex h-14 min-w-0 snap-start items-center gap-1 rounded-md pr-1 transition-colors duration-100 hover:bg-fill-2 {current ? 'bg-fill-1' : ''}"
      oncontextmenu={(e) => (e.preventDefault(), menu.show(relatedMenu(r), e.clientX, e.clientY))}
    >
      <button
        type="button"
        class="flex h-full min-w-0 flex-1 items-center gap-3 rounded-md pl-2 text-left"
        aria-current={current ? "true" : undefined}
        onclick={() => void playRow(r.id)}
      >
        <span class="relative block shrink-0">
          <Cover coverKey={r.coverKey ?? r.id} size={44} rounded="sm" />
          {#if current}
            <span class="absolute inset-0 grid place-items-center rounded-sm bg-black/55" data-playing transition:fadeSpring>
              <Equalizer playing={player.playing} />
            </span>
          {/if}
        </span>
        <span class="block min-w-0">
          <span class="block truncate text-[14px] font-medium text-ink">{r.title}</span>
          <span class="flex min-w-0 items-center gap-1.5 text-[12.5px] leading-[18px] text-ink-3">
            {#if r.badge}<span class="shrink-0 rounded bg-fill-3 px-1 text-[10px] leading-4 font-bold tracking-wide text-ink">{badgeText(r.badge, tr)}</span>{/if}
            {#if r.explicit}<span role="img" aria-label={tr.explicit} title={tr.explicit} class="grid size-3.5 shrink-0 place-items-center rounded-[3px] bg-fill-3 text-[9px] leading-none font-extrabold text-ink-2">E</span>{/if}
            {#if line}<span class="truncate">{line}</span>{/if}
          </span>
        </span>
      </button>
      <button
        type="button"
        aria-label={t.track.addToQueue}
        data-tip={t.track.addToQueue}
        class="grid size-8 shrink-0 place-items-center rounded-full text-ink-3 transition-colors hover:bg-fill-2 hover:text-ink"
        {@attach pressable(0.85)}
        onclick={() => void queueRow(r.id)}
      >
        <IconQueue class="size-4" />
      </button>
    </div>
  {/each}
</div>
