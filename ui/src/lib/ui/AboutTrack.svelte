<script lang="ts">
  // «About the track» (specs/016): what YouTube Music shows under «Related», in its order, for one
  // song. It stands beside the full-screen player (`panel`, following the playing track) and on a
  // song's own page (`page`). Each state is a layer of its own, keyed by the track and the state,
  // and a change cross-fades: in the panel every layer scrolls by itself, on the page the layers
  // share one grid cell and the page scrolls.
  import { untrack } from "svelte";
  import { invoke } from "$lib/ipc";
  import { locale, t } from "$lib/i18n";
  import type { RelatedPage } from "$lib/ipc/bindings/RelatedPage";
  import { dragScroll, fadeSpring, pressable } from "$lib/motion";
  import { net } from "$lib/stores/net.svelte";
  import { toasts } from "$lib/stores/overlay.svelte";
  import { RelatedView } from "$lib/stores/related.svelte";
  import { router, type Route } from "$lib/stores/router.svelte";
  import AboutText from "./AboutText.svelte";
  import Card from "./Card.svelte";
  import Cover from "./Cover.svelte";
  import RelatedRows from "./RelatedRows.svelte";
  import Skeleton from "./Skeleton.svelte";
  import { albumLine, artistLine, detailsLines, pageColumns, playlistLine, sections, type RelatedState, type SectionKey } from "./related";
  import IconOffline from "~icons/solar/plug-circle-linear";
  import IconAlert from "~icons/solar/danger-circle-linear";
  import IconInfo from "~icons/solar/info-circle-linear";

  interface Props {
    id: string;
    variant: "panel" | "page";
    /** The tests hand in one already in the state they look at. */
    view?: RelatedView;
  }

  let { id, variant, view: given }: Props = $props();
  // svelte-ignore state_referenced_locally
  const view = given ?? new RelatedView();
  const tr = $derived(t.related);
  const panel = $derived(variant === "panel");

  $effect.pre(() => {
    const track = id;
    const lang = locale.lang;
    untrack(() => view.load(track, lang));
  });
  $effect(() => {
    if (net.online) untrack(() => view.reconnected());
  });

  /** What one layer shows. An outgoing layer keeps the last one it had. */
  const layer = $derived.by(() => {
    const track = view.id ?? id;
    const state: Exclude<RelatedState, "idle"> = view.state === "idle" ? "loading" : view.state;
    return { key: `${track}:${state}`, id: track, state, page: view.page, error: view.error };
  });

  /** On the page six cards fill the width, within reason; more of them scroll. */
  const card = $derived(panel ? "w-36" : "w-[clamp(154px,(100%-5*var(--card-gap))/6,230px)]");
  /** The side padding of headings, of row rails (a row adds 8 px of its own) and of card rails.
   * In the panel a rail ends in mid-air, so it fades out there, with room to scroll the last
   * item clear of the fade. */
  const pad = $derived(
    panel
      ? { head: "px-2", rows: "edge-fade pr-7", cards: "edge-fade pl-2 pr-7 scroll-pl-2" }
      : { head: "px-8", rows: "px-6 scroll-px-6", cards: "px-8 scroll-px-8" },
  );
  const heading = $derived(panel ? "mb-3 text-[17px]" : "mb-4 text-[20px]");

  function open(route: Route) {
    router.go(route);
  }

  function openUrl(url: string) {
    void invoke("open_url", { url }).catch((e) => toasts.push(e instanceof Error && e.message ? e.message : t.trackMenu.failed, "error"));
  }

  /** A layer on its way out takes no clicks and no focus. */
  const retire = (e: Event) => ((e.currentTarget as HTMLElement).inert = true);
</script>

{#snippet title(text: string)}
  <h2 class="truncate font-bold tracking-tight {heading} {pad.head}">{text}</h2>
{/snippet}

{#snippet rail(items: { coverKey?: string; title: string; subtitle: string; route: Route }[], round = false)}
  <div
    class="no-scrollbar -mt-2 flex snap-x overflow-x-auto pt-2 pb-1 {panel ? 'gap-4' : 'gap-(--card-gap)'} {pad.cards}"
    data-rail
    {@attach dragScroll()}
  >
    {#each items as item, i (i)}
      <div class="shrink-0 snap-start {card}">
        <Card coverKey={item.coverKey} title={item.title} subtitle={item.subtitle} {round} onopen={() => open(item.route)} />
      </div>
    {/each}
  </div>
{/snippet}

{#snippet note(Icon: typeof IconInfo, text: string, retry: boolean)}
  <div class="flex flex-col items-center justify-center gap-3 px-8 text-center text-ink-3 {panel ? 'h-full' : 'py-20'}" role={retry ? "alert" : undefined}>
    <Icon class="size-9 opacity-60" />
    <p class="max-w-sm text-[15px]">{text}</p>
    {#if retry}
      <button
        type="button"
        class="mt-1 rounded-full bg-white/8 px-3.5 py-1.5 text-[13px] text-ink transition-colors hover:bg-white/14"
        {@attach pressable()}
        onclick={() => view.retry()}
      >
        {t.common.retry}
      </button>
    {/if}
  </div>
{/snippet}

{#snippet section(s: SectionKey, l: typeof layer, page: RelatedPage)}
  <section class="mt-7 first:mt-0" data-section={s}>
    {#if s === "similar"}
      {@render title(tr.similar)}
      <RelatedRows rows={page.similar} class={pad.rows} fill={!panel} />
    {:else if s === "playlists"}
      {@render title(tr.playlists)}
      {@render rail(
        page.playlists.map((c) => ({ coverKey: c.coverKey, title: c.title, subtitle: playlistLine(c, tr, locale.tag), route: { name: "playlist", id: c.id } })),
      )}
    {:else if s === "versions"}
      {@render title(tr.versions)}
      <RelatedRows rows={page.versions} class={pad.rows} fill={!panel} />
    {:else if s === "artists"}
      {@render title(tr.artists)}
      {@render rail(
        page.artists.map((c) => ({ coverKey: c.coverKey, title: c.name, subtitle: artistLine(c, tr, locale.tag), route: { name: "artist", id: c.id } })),
        true,
      )}
    {:else if s === "moreFrom" && page.moreFrom}
      {@const more = page.moreFrom}
      <div class="mb-3 {pad.head}">
        <button type="button" data-more-from class="group flex max-w-full items-center gap-3 rounded-md text-left" onclick={() => open({ name: "artist", id: more.artistId })}>
          <Cover coverKey={more.avatarKey ?? more.artistId} size={40} rounded="full" />
          <span class="block min-w-0">
            <span class="block truncate text-[11px] font-semibold tracking-wider text-ink-3 uppercase">{tr.moreFrom}</span>
            <span class="block truncate font-bold tracking-tight group-hover:underline {panel ? 'text-[17px]' : 'text-[20px]'}">{more.name}</span>
          </span>
        </button>
      </div>
      {@render rail(
        more.albums.map((c) => ({ coverKey: c.coverKey, title: c.title, subtitle: albumLine(c, tr), route: { name: "album", id: c.id } })),
      )}
    {:else if s === "details" && page.details}
      {@const d = page.details}
      {@const lines = detailsLines(d, tr, locale.tag)}
      {@render title(tr.details)}
      <div class="flex items-start gap-4 {pad.head}">
        {#if d.albumId}
          {@const albumId = d.albumId}
          <button type="button" data-details-cover aria-label={d.albumTitle ?? d.line} class="shrink-0 rounded-md" {@attach pressable(0.96)} onclick={() => open({ name: "album", id: albumId })}>
            <Cover coverKey={d.coverKey ?? albumId} size={panel ? 96 : 112} />
          </button>
        {:else}
          <Cover coverKey={d.coverKey ?? l.id} size={panel ? 96 : 112} />
        {/if}
        <div class="flex min-w-0 flex-1 flex-col gap-0.5 text-[13px] leading-[18px] text-ink-3">
          {#if d.albumTitle}<span class="text-[15px] leading-5 font-semibold text-ink">{d.albumTitle}</span>{/if}
          <span class="text-ink-2">{d.line}</span>
          {#if lines.plays}<span>{lines.plays}</span>{/if}
          {#if lines.likes}<span>{lines.likes}</span>{/if}
        </div>
      </div>
    {:else if s === "about" && page.about}
      {@const about = page.about}
      {@render title(tr.about)}
      <div class={pad.head}>
        <div class="max-w-3xl">
          <AboutText text={about.text} lines={panel ? 5 : 10} />
          {#if about.source.length}
            <p class="mt-2 text-[12px] leading-[18px] wrap-anywhere text-ink-3" data-source>
              {#each about.source as run, i (i)}{#if run.url}{@const url = run.url}<button type="button" class="inline text-left text-ink-2 underline hover:text-ink" onclick={() => openUrl(url)}>{run.text}</button>{:else}{run.text}{/if}{/each}
            </p>
          {/if}
        </div>
      </div>
    {/if}
  </section>
{/snippet}

{#snippet body(l: typeof layer)}
  {#if l.state === "loading"}
    <!-- Shown after 150 ms, so a page from the core's cache never flashes it. -->
    <div class="skeleton" role="status" aria-label={t.catalog.loading}>
      <Skeleton class="h-5 w-52 {panel ? 'mx-2 mb-3' : 'mx-8 mb-4'}" />
      <div class="flex flex-col gap-1 {panel ? '' : 'max-w-[480px] px-6'}">
        {#each [0, 1, 2, 3] as r (r)}
          <div class="flex h-14 items-center gap-3 px-2">
            <Skeleton class="size-11 shrink-0 rounded-sm" />
            <div class="flex-1 space-y-2"><Skeleton class="h-3.5 w-1/2" /><Skeleton class="h-3 w-1/3" /></div>
          </div>
        {/each}
      </div>
      <Skeleton class="mt-8 h-5 w-52 {panel ? 'mx-2 mb-3' : 'mx-8 mb-4'}" />
      <div class="flex overflow-hidden {panel ? 'gap-4 px-2' : 'gap-(--card-gap) px-8'}">
        {#each [0, 1, 2, 3, 4, 5] as c (c)}
          <div class="shrink-0 {card}"><Card /></div>
        {/each}
      </div>
    </div>
  {:else if l.state === "offline"}
    {@render note(IconOffline, tr.offline, true)}
  {:else if l.state === "error"}
    {@render note(IconAlert, l.error || tr.empty, true)}
  {:else if l.state === "local" || l.state === "empty"}
    {@render note(IconInfo, l.state === "local" ? tr.local : tr.empty, false)}
  {:else if l.page}
    {@const page = l.page}
    {#if panel}
      {#each sections(page) as s (s)}{@render section(s, l, page)}{/each}
    {:else}
      {@const cols = pageColumns(sections(page))}
      <div class="columns" class:beside={cols.aside.length > 0}>
        <div class="min-w-0">
          {#each cols.main as s (s)}{@render section(s, l, page)}{/each}
        </div>
        {#if cols.aside.length}
          <aside class="min-w-0" data-aside>
            {#each cols.aside as s (s)}{@render section(s, l, page)}{/each}
          </aside>
        {/if}
      </div>
    {/if}
  {/if}
{/snippet}

{#if panel}
  <div class="relative h-full min-w-0" data-about="panel">
    {#each [layer] as l (l.key)}
      <div
        class="scroller no-scrollbar absolute inset-0 overflow-x-hidden overflow-y-auto pt-[62px] pb-8"
        data-about-layer={l.state}
        transition:fadeSpring
        onoutrostart={retire}
      >
        {@render body(l)}
      </div>
    {/each}
  </div>
{:else}
  <div class="page grid grid-cols-[minmax(0,1fr)] pt-3 pb-12" data-about="page">
    {#each [layer] as l (l.key)}
      <div class="min-w-0 [grid-area:1/1]" data-about-layer={l.state} transition:fadeSpring onoutrostart={retire}>
        {@render body(l)}
      </div>
    {/each}
  </div>
{/if}

<style>
  /* Content starts under the switch and fades beneath it. A mask, no backdrop blur: the panel
     fades in, and WebView2 blinks blurred layers whose opacity animates. */
  .scroller {
    mask-image: linear-gradient(180deg, transparent 0, transparent 44px, #000 64px, #000 calc(100% - 32px), transparent 100%);
  }
  .scroller :global(.edge-fade) {
    mask-image: linear-gradient(90deg, #000 calc(100% - 28px), transparent 100%);
  }
  .page {
    container-type: inline-size;
    --card-gap: 20px;
  }
  .columns {
    display: grid;
    grid-template-columns: minmax(0, 1fr);
    row-gap: 28px;
  }
  /* Wide enough for both: the song and its artist stand beside the lists and stay in sight. */
  @container (min-width: 1180px) {
    .beside {
      grid-template-columns: minmax(0, 1fr) clamp(340px, 26%, 460px);
    }
    /* A rail ends beside the other column, so it fades there; the fade lies over its padding. */
    .beside :global(:is([data-rows], [data-rail])) {
      mask-image: linear-gradient(90deg, #000 calc(100% - 28px), transparent 100%);
    }
    .beside > aside {
      position: sticky;
      top: 24px;
      align-self: start;
    }
  }
  .skeleton {
    opacity: 0;
    animation: appear 220ms var(--ease-out-soft) 150ms forwards;
  }
  @keyframes appear {
    to {
      opacity: 1;
    }
  }
</style>
