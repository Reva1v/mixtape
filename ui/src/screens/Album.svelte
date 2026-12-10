<script lang="ts" module>
  import type { AlbumPage as Cached } from "$lib/ipc/bindings/AlbumPage";
  // Recently shown pages: going back renders at full height at once, so the scroll
  // position is restored without a jump; a fresh copy replaces it quietly.
  const cache = new Map<string, Cached>();
  function remember(id: string, page: Cached) {
    cache.delete(id);
    cache.set(id, page);
    if (cache.size > 20) cache.delete(cache.keys().next().value!);
  }
</script>

<script lang="ts">
  import { invoke, on } from "$lib/ipc";
  import type { AlbumPage } from "$lib/ipc/bindings/AlbumPage";
  import { Fixed } from "$lib/stores/paged.svelte";
  import { formatTime, player } from "$lib/stores/player.svelte";
  import { router } from "$lib/stores/router.svelte";
  import { t } from "$lib/i18n";
  import type { Track } from "$lib/ipc/bindings/Track";
  import CollectionHeader from "$lib/ui/CollectionHeader.svelte";
  import TrackList from "$lib/ui/TrackList.svelte";
  import EmptyState from "$lib/ui/EmptyState.svelte";
  import Skeleton from "$lib/ui/Skeleton.svelte";
  import IconAlert from "~icons/solar/danger-circle-linear";
  import DownloadButton from "$lib/ui/DownloadButton.svelte";

  let { id }: { id: string } = $props();

  // svelte-ignore state_referenced_locally
  let page = $state.raw<AlbumPage | null>(cache.get(id) ?? null);
  let error = $state<string | null>(null);
  // svelte-ignore state_referenced_locally
  const rows = new Fixed<Track>(page?.tracks ?? []);

  // A newer load (another id, a library change) wins; a late answer from an older one is dropped.
  let seq = 0;
  async function load() {
    const n = ++seq;
    try {
      const p = await invoke<AlbumPage>("album_get", { id });
      if (n !== seq) return;
      page = p;
      error = null;
      remember(id, p);
      rows.items = p.tracks;
    } catch (e) {
      if (n === seq) error = (e as Error).message;
    }
  }

  $effect(() => {
    void load();
    const un = on("library:changed", () => void load());
    return () => void un.then((f) => f());
  });

  const total = $derived(page ? page.tracks.reduce((s, t) => s + t.durationMs, 0) : 0);

  function play(i = 0, shuffle = false) {
    if (shuffle !== player.state.shuffle) void player.toggleShuffle();
    void player.play({ kind: "album", id }, i);
  }
</script>

{#if error}
  <EmptyState icon={IconAlert} title={t.album.openFailed} hint={error} />
{:else if !page}
  <div class="flex items-end gap-7 px-7 pt-10">
    <Skeleton class="size-52 rounded-lg" />
    <div class="flex-1 space-y-3"><Skeleton class="h-10 w-1/2" /><Skeleton class="h-4 w-1/3" /></div>
  </div>
{:else}
  <CollectionHeader
    kind={t.albumType[page.album.albumType]}
    title={page.album.title}
    coverKey={page.album.coverKey}
    palette={page.album.palette}
    onplay={() => play(0)}
    current={page.tracks.some((x) => x.id === player.currentId)}
    onshuffle={() => play(0, true)}
    onmix={page.tracks[0] ? () => player.mix(page!.tracks[0].id) : undefined}
  >
    {#snippet actions()}
      {#if page!.tracks.some((t) => t.state === "remote" || t.state === "cached")}
        <DownloadButton kind="album" {id} label={t.album.download} />
      {/if}
    {/snippet}
    {#snippet meta()}
      {#each page!.album.artists as a, i (i)}
        {#if i > 0}<span>,</span>{/if}
        {#if a.id}
          <button type="button" class="font-semibold text-ink hover:underline" onclick={() => router.go({ name: "artist", id: a.id! })}>{a.name}</button>
        {:else}<span class="font-semibold text-ink">{a.name}</span>{/if}
      {/each}
      {#if page!.album.year}<span>• {page!.album.year}</span>{/if}
      <span>• {t.count.tracks(page!.tracks.length)}, {formatTime(total)}</span>
    {/snippet}
  </CollectionHeader>
  <!-- Air between the header's buttons and the first row, which lights up on hover (owner). -->
  <div class="pt-3 pb-10">
    <TrackList {rows} numbered showAlbum={false} showCover={false} onplay={(i) => play(i)} />
  </div>
{/if}
