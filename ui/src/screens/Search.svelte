<script lang="ts" module>
  // Which tab the search was on last time.
  let lastScope: "library" | "catalog" = "library";
</script>

<script lang="ts">
  import type { Snippet } from "svelte";
  import { invoke } from "$lib/ipc";
  import CatalogResults from "$lib/ui/CatalogResults.svelte";
  import LinkCard from "$lib/ui/LinkCard.svelte";
  import { liveLinkCard } from "$lib/ui/linkCardLive";
  import { hasYoutubeHost, mayBeLink } from "$lib/ipc/linkHint";
  import type { SharedLink } from "$lib/ipc/bindings/SharedLink";
  import type { SearchResult } from "$lib/ipc/bindings/SearchResult";
  import type { Track } from "$lib/ipc/bindings/Track";
  import { Fixed } from "$lib/stores/paged.svelte";
  import { player } from "$lib/stores/player.svelte";
  import { router } from "$lib/stores/router.svelte";
  import { openAlbum } from "$lib/stores/actions";
  import TrackList from "$lib/ui/TrackList.svelte";
  import Card from "$lib/ui/Card.svelte";
  import { albumMenu, artistMenu, playlistMenu } from "$lib/ui/collectionMenu";
  import EmptyState from "$lib/ui/EmptyState.svelte";
  import { layout } from "$lib/stores/layout.svelte";
  import { downloads } from "$lib/stores/downloads.svelte";
  import { net } from "$lib/stores/net.svelte";
  import { t } from "$lib/i18n";
  import IconSearch from "~icons/solar/magnifier-linear";
  import IconNothing from "~icons/solar/magnifier-bug-linear";
  import IconX from "~icons/solar/close-circle-linear";
  import Cover from "$lib/ui/Cover.svelte";
  import Recognize from "$lib/ui/Recognize.svelte";
  import IconRecognize from "~icons/solar/soundwave-linear";
  import { recentSearch, type RecentItem } from "$lib/stores/recentSearch.svelte";
  import type { Album } from "$lib/ipc/bindings/Album";
  import type { Artist } from "$lib/ipc/bindings/Artist";
  import type { Playlist } from "$lib/ipc/bindings/Playlist";

  let { query = "" }: { query?: string } = $props();
  let scope = $state(lastScope);
  $effect(() => {
    lastScope = scope;
  });

  let input = $state<HTMLInputElement>();
  let recognizing = $state(false);
  // The route keeps the query; the input only needs it once on open.
  // svelte-ignore state_referenced_locally
  let text = $state(query);

  // Focus on open and whenever Ctrl+K / "/" asks for it.
  $effect(() => {
    void layout.searchFocus;
    input?.focus();
    input?.select();
  });

  function onInput() {
    router.replace({ name: "search", query: text });
  }

  let result = $state.raw<SearchResult | null>(null);
  const tracks = new Fixed<Track>([]);
  let seq = 0;

  // A pasted YouTube Music link becomes a card instead of a search. Only text that could be
  // a link is sent to Rust, so ordinary typing costs no IPC. `probed` is the text Rust has
  // answered for. A pasted address shows nothing until then, or the catalog would get the
  // link as plain text; a bare id may show the old results for the few ms it takes.
  const card = liveLinkCard();
  let probed = $state<string | null>(null);
  const waiting = $derived(hasYoutubeHost(query) && probed !== query.trim());
  const linked = $derived(!!card.link && probed === query.trim());

  $effect(() => {
    const q = query.trim();
    const mine = ++seq;
    if (!q) {
      result = null;
      tracks.items = [];
      probed = null;
      card.set(null);
      return;
    }
    const timer = setTimeout(async () => {
      const hit = mayBeLink(q) ? await invoke<SharedLink | null>("link_parse", { text: q }).catch(() => null) : null;
      if (mine !== seq) return;
      probed = q;
      card.set(hit);
      if (hit) {
        result = null;
        tracks.items = [];
        return;
      }
      const r = await invoke<SearchResult>("library_search", { query: q, limit: 30 });
      if (mine !== seq) return;
      result = r;
      tracks.items = r.tracks;
    }, 60);
    return () => clearTimeout(timer);
  });

  // Enter plays a pasted track link; any other text is remembered as before.
  function onEnter() {
    if (linked && card.link?.kind === "track") void card.play();
    else recentSearch.add({ kind: "query", text: text.trim() });
  }

  const empty = $derived(
    !!result && !result.tracks.length && !result.albums.length && !result.artists.length && !result.playlists.length,
  );

  function playTrack(i: number) {
    if (!result) return;
    if (result.tracks[i]) recentSearch.add(trackItem(result.tracks[i]));
    void player.play({ kind: "tracks", trackIds: result.tracks.map((t) => t.id) }, i);
  }

  // Recent: what was opened or played from the results, and queries confirmed with Enter.
  const names = (a: { name: string }[]) => a.map((x) => x.name).join(", ");
  const trackItem = (x: Track): RecentItem => ({ kind: "track", id: x.id, title: x.title, subtitle: names(x.artists), coverKey: x.coverKey });
  const albumItem = (a: Album): RecentItem => ({ kind: "album", id: a.id, title: a.title, subtitle: names(a.artists), coverKey: a.coverKey });
  const artistItem = (a: Artist): RecentItem => ({ kind: "artist", id: a.id, title: a.name, coverKey: a.imageKey });
  const playlistItem = (p: Playlist): RecentItem => ({ kind: "playlist", id: p.id, title: p.title, coverKey: p.coverKey });

  function openRecent(item: RecentItem) {
    recentSearch.add(item);
    if (item.kind === "query") {
      text = item.text;
      router.replace({ name: "search", query: item.text });
      input?.focus();
    } else if (item.kind === "track") void player.play({ kind: "tracks", trackIds: [item.id] });
    else router.go({ name: item.kind, id: item.id });
  }
</script>

{#snippet recent(fallback: Snippet)}
  {#if recentSearch.items.length}
    <section class="px-7">
      <div class="flex items-baseline justify-between px-1 pb-3">
        <h2 class="text-[20px] font-bold">{t.searchScreen.recent}</h2>
        <button type="button" class="text-[13px] font-medium text-ink-3 hover:text-ink" onclick={() => recentSearch.clear()}>{t.searchScreen.clear}</button>
      </div>
      <div class="grid grid-cols-[repeat(auto-fill,minmax(280px,1fr))] gap-x-4 gap-y-1">
        {#each recentSearch.items as item (item.kind === "query" ? `q:${item.text}` : `${item.kind}:${item.id}`)}
          <div
            role="button"
            tabindex="0"
            class="group flex h-14 cursor-pointer items-center gap-3 rounded-md px-2 transition-colors hover:bg-fill-2"
            onclick={() => openRecent(item)}
            onkeydown={(e) => e.key === "Enter" && e.target === e.currentTarget && openRecent(item)}
          >
            {#if item.kind === "query"}
              <span class="grid size-10 shrink-0 place-items-center rounded-md bg-fill-1 text-ink-3 ring-1 ring-line"><IconSearch class="size-4" /></span>
            {:else}
              <Cover coverKey={item.coverKey} size={40} rounded={item.kind === "artist" ? "full" : "sm"} />
            {/if}
            <div class="min-w-0 flex-1">
              <div class="truncate text-[13.5px] text-ink">{item.kind === "query" ? item.text : item.title}</div>
              <div class="truncate text-[12px] text-ink-3">{item.kind === "query" ? t.searchScreen.query : [t.catalog.kind[item.kind], item.subtitle].filter(Boolean).join(" · ")}</div>
            </div>
            <button
              type="button"
              aria-label={t.searchScreen.removeRecent}
              class="grid size-8 shrink-0 place-items-center rounded-full text-ink-3 opacity-0 transition-opacity group-hover:opacity-100 hover:text-ink"
              onclick={(e) => {
                e.stopPropagation();
                recentSearch.remove(item);
              }}
            >
              <IconX class="size-4" />
            </button>
          </div>
        {/each}
      </div>
    </section>
  {:else}
    {@render fallback()}
  {/if}
{/snippet}

{#snippet catalogHint()}
  <EmptyState icon={IconSearch} title={t.searchScreen.catalogTitle} hint={t.searchScreen.catalogHint} />
{/snippet}
{#snippet libraryHint()}
  <EmptyState icon={IconSearch} title={t.searchScreen.libraryTitle} hint={t.searchScreen.libraryHint} />
{/snippet}

<div class="pb-10">
  <div class="search-head flex items-center gap-2 px-8 pt-[54px] pb-4">
    <label class="flex h-12 min-w-0 flex-1 items-center gap-3 rounded-xl bg-fill-1 px-4 ring-1 ring-line transition-colors focus-within:bg-fill-2 focus-within:ring-white/15">
      <IconSearch class="size-5 shrink-0 text-ink-3" />
      <input
        bind:this={input}
        bind:value={text}
        oninput={onInput}
        onkeydown={(e) => e.key === "Enter" && onEnter()}
        placeholder={t.search.placeholder}
        spellcheck="false"
        class="min-w-0 flex-1 bg-transparent text-[16px] text-ink outline-none placeholder:text-ink-3"
      />
    </label>
    <button
      type="button"
      title={t.recognize.open}
      aria-label={t.recognize.open}
      class="grid size-12 shrink-0 place-items-center rounded-xl bg-fill-1 text-ink-2 ring-1 ring-line transition-colors hover:bg-fill-2 hover:text-ink"
      onclick={() => (recognizing = true)}
    >
      <IconRecognize class="size-5" />
    </button>
  </div>
  {#if waiting}
    <!-- Rust is checking whether this is a link: nothing shows for a moment. -->
  {:else if linked}
    <LinkCard {card} raw={query.trim()} />
  {:else}
  <div class="flex gap-6 px-8 pb-4">
    {#each [["library", t.nav.library], ["catalog", "YouTube Music"]] as [id, label] (id)}
      <button
        type="button"
        class="relative pb-1.5 text-[14.5px] font-semibold transition-colors {scope === id ? 'text-ink' : 'text-ink-3 hover:text-ink-2'}"
        onclick={() => (scope = id as typeof scope)}
      >
        {label}
        {#if scope === id}<span class="absolute inset-x-0 -bottom-px h-0.5 rounded-full bg-ink"></span>{/if}
      </button>
    {/each}
  </div>
  {#if scope === "catalog"}
    {#if query.trim()}
      <CatalogResults {query} onpick={(item) => recentSearch.add(item)} />
    {:else}
      {@render recent(catalogHint)}
    {/if}
  {:else if !query.trim()}
    {@render recent(libraryHint)}
  {:else if empty && downloads.account.connected && net.online}
    <!-- Nothing in the library: YouTube Music answers right here, without switching tabs. -->
    <p class="px-8 pb-2 text-[13px] text-ink-3">{t.searchScreen.fromCatalog(query.trim())}</p>
    <CatalogResults {query} onpick={(item) => recentSearch.add(item)} />
  {:else if empty}
    <EmptyState icon={IconNothing} title={t.searchScreen.nothing} hint={t.searchScreen.nothingHint(query)}>
      <button type="button" class="h-9 rounded-full bg-ink px-4 text-[13px] font-semibold text-black" onclick={() => (scope = "catalog")}>
        {t.searchScreen.searchCatalog}
      </button>
    </EmptyState>
  {:else if result}
    <div class="space-y-8">
      {#if result.tracks.length}
        <section>
          <h2 class="px-7 pb-2 text-[20px] font-bold">{t.library.tracks}</h2>
          <TrackList rows={tracks} onplay={playTrack} />
        </section>
      {/if}
      {#if result.artists.length}
        <section class="px-7">
          <h2 class="pb-4 text-[20px] font-bold">{t.library.artists}</h2>
          <div class="grid grid-cols-[repeat(auto-fill,minmax(150px,1fr))] gap-5">
            {#each result.artists.slice(0, 12) as a (a.id)}
              <Card round coverKey={a.imageKey} title={a.name} onopen={() => {
                  recentSearch.add(artistItem(a));
                  router.go({ name: "artist", id: a.id });
                }} menu={() => artistMenu(a)} />
            {/each}
          </div>
        </section>
      {/if}
      {#if result.albums.length}
        <section class="px-7">
          <h2 class="pb-4 text-[20px] font-bold">{t.library.albums}</h2>
          <div class="grid grid-cols-[repeat(auto-fill,minmax(170px,1fr))] gap-5">
            {#each result.albums.slice(0, 12) as a (a.id)}
              <Card
                coverKey={a.coverKey}
                title={a.title}
                artists={a.artists}
                onopen={() => {
                  recentSearch.add(albumItem(a));
                  openAlbum(a);
                }}
                onplay={() => {
                  recentSearch.add(albumItem(a));
                  void player.play({ kind: "album", id: a.id });
                }}
                menu={() => albumMenu(a)}
                current={!!a && player.track?.album?.id === a.id}
              />
            {/each}
          </div>
        </section>
      {/if}
      {#if result.playlists.length}
        <section class="px-7">
          <h2 class="pb-4 text-[20px] font-bold">{t.library.playlists}</h2>
          <div class="grid grid-cols-[repeat(auto-fill,minmax(170px,1fr))] gap-5">
            {#each result.playlists.slice(0, 12) as p (p.id)}
              <Card
                coverKey={p.coverKey}
                title={p.title}
                subtitle={t.count.tracks(p.trackCount)}
                onopen={() => {
                  recentSearch.add(playlistItem(p));
                  router.go({ name: "playlist", id: p.id });
                }}
                onplay={() => {
                  recentSearch.add(playlistItem(p));
                  void player.play({ kind: "playlist", id: p.id });
                }}
                menu={() => playlistMenu(p)}
              />
            {/each}
          </div>
        </section>
      {/if}
    </div>
  {/if}
  {/if}
</div>

<Recognize
  open={recognizing}
  onclose={() => (recognizing = false)}
  onsearch={(q) => {
    text = q;
    scope = "catalog";
    router.replace({ name: "search", query: q });
  }}
/>
