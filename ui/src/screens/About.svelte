<script lang="ts">
  // «About the track» as a page (specs/016): a song's menu opens it. It looks as the full-screen
  // player does with that panel open (owner, 2026-12-26): the cover's drifting colours behind, the
  // song on the left in its place, the lists scrolling on the right. The route carries the song, so
  // it is there on the first frame; the page stays with it, whatever plays.
  import { coverUrl } from "$lib/ipc";
  import { t } from "$lib/i18n";
  import { pressable } from "$lib/motion";
  import { layout } from "$lib/stores/layout.svelte";
  import { player } from "$lib/stores/player.svelte";
  import { visible } from "$lib/stores/visible.svelte";
  import AboutTrack from "$lib/ui/AboutTrack.svelte";
  import CollectionHeader from "$lib/ui/CollectionHeader.svelte";
  import Cover from "$lib/ui/Cover.svelte";
  import CoverBackdrop from "$lib/ui/CoverBackdrop.svelte";
  import PauseGlyph from "$lib/ui/PauseGlyph.svelte";
  import PlayGlyph from "$lib/ui/PlayGlyph.svelte";
  import { mixRow, playRow } from "$lib/ui/relatedActions";
  import IconMix from "~icons/solar/radio-minimalistic-linear";

  let { id, title, artist, coverKey }: { id: string; title: string; artist: string; coverKey?: string } = $props();

  /** Two halves need this much; with less the song is a header over the lists. */
  const SPLIT_MIN = 760;
  const split = $derived(!layout.mainWidth || layout.mainWidth >= SPLIT_MIN);

  /** The height of the scrolling area: the song and the backdrop stand still in it. */
  let room = $state(layout.scrollEl?.clientHeight ?? 0);
  $effect(() => {
    const el = layout.scrollEl;
    if (!el) return;
    const ro = new ResizeObserver(() => (room = el.clientHeight));
    ro.observe(el);
    return () => ro.disconnect();
  });
  const height = $derived(room ? `${room}px` : "100vh");
  const coverSize = $derived(Math.round(Math.min(300, Math.max(200, room * 0.37))));

  const key = $derived(coverKey ?? id);
  const current = $derived(player.currentId === id);
  const showPause = $derived(current && player.playing);
</script>

{#snippet byline()}
  <span class="font-semibold text-ink">{artist}</span>
{/snippet}

{#if split}
  <div class="relative flex" style:min-height={height} data-split>
    <!-- No height of its own in the flow: the lists scroll over it. -->
    <div class="pointer-events-none sticky top-0 w-0 self-start" style:height>
      <div class="absolute inset-y-0 left-0 overflow-hidden" style:width="{layout.mainWidth}px" data-backdrop>
        <CoverBackdrop src={coverUrl(key, 64)} running={visible.live && !layout.fullscreen} />
        <div class="absolute inset-0 bg-black/70"></div>
        <div class="vignette absolute inset-0"></div>
      </div>
    </div>

    <section class="sticky top-0 flex w-1/2 shrink-0 flex-col items-center justify-center self-start px-8" style:height>
      <Cover coverKey={key} size={coverSize} rounded="lg" class="shadow-[0_30px_80px_-24px_rgb(0_0_0/0.95)]" />
      <div class="mt-6 max-w-full text-center" style:width="{coverSize + 80}px">
        <div class="text-[11px] font-semibold tracking-wider text-ink-3 uppercase">{t.related.title}</div>
        <h1 class="mt-1 line-clamp-2 text-[22px] leading-tight font-bold tracking-tight wrap-break-word">{title}</h1>
        {#if artist}<div class="mt-1 truncate text-[14px] text-ink-2">{artist}</div>{/if}
      </div>
      <div class="mt-6 flex items-center gap-3">
        <button
          type="button"
          aria-label={showPause ? t.player.pause : t.player.play}
          class="relative grid size-12 place-items-center rounded-full bg-ink text-black transition-colors hover:bg-[#dcdcdc]"
          {@attach pressable(0.9)}
          onclick={() => void playRow(id)}
        >
          {#if showPause}<PauseGlyph size={20} box={48} />{:else}<PlayGlyph size={20} box={48} />{/if}
        </button>
        <button
          type="button"
          class="flex h-10 items-center gap-2 rounded-full bg-white/10 px-4 text-[13px] font-medium transition-colors hover:bg-white/16"
          {@attach pressable()}
          onclick={() => void mixRow(id)}
        >
          <IconMix class="size-4" />{t.track.mix}
        </button>
      </div>
    </section>

    <!-- Clear of the caption buttons above. -->
    <div class="relative w-1/2 min-w-0 pt-12 pr-8 pb-10 pl-4">
      <AboutTrack {id} variant="page" />
    </div>
  </div>
{:else}
  <CollectionHeader
    kind={t.related.title}
    {title}
    coverKey={key}
    meta={artist ? byline : undefined}
    onplay={() => void playRow(id)}
    {current}
    onmix={() => void mixRow(id)}
  />
  <div class="px-5 pt-2 pb-10"><AboutTrack {id} variant="page" /></div>
{/if}

<style>
  /* The player's, with the light where the song stands. */
  .vignette {
    background: radial-gradient(60% 75% at 30% 50%, transparent 0%, rgb(0 0 0 / 0.55) 70%, rgb(0 0 0 / 0.85) 100%);
  }
</style>
