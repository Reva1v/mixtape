<script lang="ts">
  // Header of album / playlist / artist pages: big cover over a wash of its colours.
  import type { Snippet } from "svelte";
  import Cover from "./Cover.svelte";
  import PauseGlyph from "./PauseGlyph.svelte";
  import PlayGlyph from "./PlayGlyph.svelte";
  import { player } from "$lib/stores/player.svelte";
  import { layout } from "$lib/stores/layout.svelte";
  import IconShuffle from "~icons/solar/shuffle-linear";
  import IconMix from "~icons/solar/radio-minimalistic-linear";
  import { t } from "$lib/i18n";
  import { pressable } from "$lib/motion";

  interface Props {
    kind: string;
    title: string;
    coverKey?: string | null;
    palette?: string[];
    round?: boolean;
    meta?: Snippet;
    onplay?: () => void;
    /** The collection is what is playing now: the button pauses and resumes. */
    current?: boolean;
    onshuffle?: () => void;
    onmix?: () => void;
    actions?: Snippet;
  }

  let { kind, title, coverKey, palette = [], round = false, meta, onplay, onshuffle, onmix, actions, current = false }: Props = $props();
  const showPause = $derived(current && player.playing);
  const wash = $derived(palette[0] ?? "#2a2a35");
</script>

<header class="relative overflow-hidden px-7 pt-10 pb-7">
  <div
    class="pointer-events-none absolute inset-0 opacity-60"
    style:background="radial-gradient(120% 140% at 0% 0%, {wash} 0%, transparent 60%)"
  ></div>
  <div class="pointer-events-none absolute inset-x-0 bottom-0 h-24 bg-gradient-to-b from-transparent to-panel"></div>

  <!-- Narrow (the queue beside the page): a smaller cover and title, the buttons on their own row
       under both (the text column dissolves into the grid). -->
  <div class="relative flex items-end gap-7 narrow:grid narrow:grid-cols-[128px_minmax(0,1fr)] narrow:gap-x-5 narrow:gap-y-0">
    <Cover {coverKey} size={layout.narrow ? 128 : 208} rounded={round ? "full" : "lg"} class="shadow-[0_24px_60px_-20px_rgb(0_0_0/0.8)]" />
    <div class="min-w-0 pb-1 narrow:contents">
      <div class="min-w-0 narrow:pb-1">
        <div class="text-[12px] font-semibold tracking-wider text-ink-2 uppercase">{kind}</div>
        <h1 class="mt-1 line-clamp-2 text-[40px] leading-[1.1] font-extrabold tracking-tight wrap-break-word narrow:text-[26px]">{title}</h1>
        {#if meta}
          <div class="mt-3 flex flex-wrap items-center gap-x-1.5 text-[13px] text-ink-2">{@render meta()}</div>
        {/if}
      </div>
      <div class="mt-5 flex flex-wrap items-center gap-2.5 narrow:col-span-2">
        {#if onplay}
          <button
            type="button"
            aria-label={showPause ? t.player.pause : t.player.play}
            class="relative grid size-12 place-items-center rounded-full bg-ink text-black
              transition-[background-color] hover:bg-[#dcdcdc]"
            {@attach pressable(0.9)}
            onclick={() => (current ? player.toggle() : onplay?.())}
          >
            {#if showPause}<PauseGlyph size={20} box={48} />{:else}<PlayGlyph size={20} box={48} />{/if}
          </button>
        {/if}
        {#if onshuffle}
          <button
            type="button"
            class="flex h-10 items-center gap-2 rounded-full bg-fill-2 px-4 text-[13px] font-medium backdrop-blur hover:bg-fill-3"
            onclick={onshuffle}
          >
            <IconShuffle class="size-4" />{t.player.shuffle}
          </button>
        {/if}
        {#if onmix}
          <button
            type="button"
            class="flex h-10 items-center gap-2 rounded-full bg-fill-2 px-4 text-[13px] font-medium backdrop-blur hover:bg-fill-3"
            onclick={onmix}
          >
            <IconMix class="size-4" />{t.track.mix}
          </button>
        {/if}
        {#if actions}{@render actions()}{/if}
      </div>
    </div>
  </div>
</header>
