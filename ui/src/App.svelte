<script lang="ts">
  import { net } from "$lib/stores/net.svelte";
  import { updates } from "$lib/stores/updates.svelte";
  import { onMount, untrack } from "svelte";
  import { router, type Route } from "$lib/stores/router.svelte";
  import type { SharedLink } from "$lib/ipc/bindings/SharedLink";
  import { layout } from "$lib/stores/layout.svelte";
  import { player } from "$lib/stores/player.svelte";
  import { downloads } from "$lib/stores/downloads.svelte";
  import { profile } from "$lib/stores/profile.svelte";
  import { audioVersions } from "$lib/stores/audioVersions.svelte";
  import { handleHotkey } from "$lib/stores/hotkeys";
  import { enter, fadeSpring, pressable, springWidth } from "$lib/motion";
  import { toasts } from "$lib/stores/overlay.svelte";
  import { on } from "$lib/ipc";
  import { embedded, toIsland } from "$lib/ipc/embed";
  import { t } from "$lib/i18n";
  import Sidebar from "$lib/ui/Sidebar.svelte";
  import MiniPlayer from "$lib/ui/MiniPlayer.svelte";
  import SelectionBar from "$lib/ui/SelectionBar.svelte";
  import { selection } from "$lib/stores/selection.svelte";
  import MiniWindow from "$lib/ui/MiniWindow.svelte";
  import { mini } from "$lib/stores/mini";
  import QueuePanel from "$lib/ui/QueuePanel.svelte";
  import ContextMenu from "$lib/ui/ContextMenu.svelte";
  import Toaster from "$lib/ui/Toaster.svelte";
  import Dialogs from "$lib/ui/Dialogs.svelte";
  import Tooltip from "$lib/ui/Tooltip.svelte";
  import Shortcuts from "$lib/ui/Shortcuts.svelte";
  import SleepCustom from "$lib/ui/SleepCustom.svelte";
  import ContinueHint from "$lib/ui/ContinueHint.svelte";
  import { carry } from "$lib/stores/carry.svelte";
  import { eq } from "$lib/stores/eq.svelte";
  import { room } from "$lib/stores/room.svelte";
  import { openInvite } from "$lib/ui/room/panel.svelte";
  import RoomPanel from "$lib/ui/room/RoomPanel.svelte";
  import EqPanel from "$lib/ui/eq/EqPanel.svelte";
  import BarEditor from "$lib/ui/BarEditor.svelte";
  import { barEditor } from "$lib/ui/barEdit.svelte";
  import ConnectAccount from "$lib/ui/ConnectAccount.svelte";
  import ImportUrlModal from "$lib/ui/ImportUrlModal.svelte";
  import EmptyState from "$lib/ui/EmptyState.svelte";
  import Home from "./screens/Home.svelte";
  import Library from "./screens/Library.svelte";
  import Album from "./screens/Album.svelte";
  import Artist from "./screens/Artist.svelte";
  import Playlist from "./screens/Playlist.svelte";
  import Search from "./screens/Search.svelte";
  import Settings from "./screens/Settings.svelte";
  import Downloads from "./screens/Downloads.svelte";
  import Stats from "./screens/Stats.svelte";
  import Discover from "./screens/Discover.svelte";
  import About from "./screens/About.svelte";
  import FullscreenPlayer from "./screens/FullscreenPlayer.svelte";
  import IconSoon from "~icons/solar/widget-bold";
  import IconBack from "~icons/solar/alt-arrow-left-linear";
  import IconForward from "~icons/solar/alt-arrow-right-linear";
  import IconLeave from "~icons/solar/close-circle-linear";

  /** The full-screen player shows the equalizer itself, beside the cover. */
  const eqInPlayer = $derived(layout.fullscreen && !!player.track);
  /** In the island the equalizer is a page of the content area. */
  const eqAsPage = $derived(embedded && !eqInPlayer);

  // It belongs to the player it was opened beside, so it closes with it.
  let wasFullscreen = false;
  $effect.pre(() => {
    const now = layout.fullscreen;
    if (wasFullscreen && !now) untrack(() => (eq.open = false));
    wasFullscreen = now;
  });

  // The room panel stands where the equalizer does: opening one closes the other.
  $effect(() => {
    if (eq.open) untrack(() => (room.open = false));
  });
  $effect(() => {
    if (room.open) untrack(() => (eq.open = false));
  });

  // The page covers the others, so going to one of them leaves it.
  onMount(() => router.onChange(() => { if (eqAsPage) eq.open = false; }));

  onMount(() => {
    player.init().catch((e) => console.error("player init failed", e));
    void downloads.init();
    void profile.load();
    void audioVersions.init();
    void net.init();
    void updates.init();
    void mini.init();
    void carry.init().catch((e) => console.error("carry init failed", e));
    void room.init().catch((e) => console.error("room init failed", e));
    // The bar's button and the Settings switch show whether the equalizer is on.
    void eq.start();
    const un = on<{ level: "info" | "error"; text: string }>("toast", (e) => toasts.push(e.text, e.level));
    // The tray menu's «Settings».
    const unSettings = on("app:open-settings", () => router.go({ name: "settings" }));
    // A link handed to the app from outside (mixtape://, the browser extension): an album,
    // playlist or artist opens its page; a failure says why. Tracks are played in Rust.
    const unRoute = on<SharedLink>("link://route", (l) => router.go({ name: l.kind, id: l.id } as Route));
    const unRoom = on<string>("link://room", (text) => void openInvite(room, text));
    const unFailed = on<string>("link://failed", (text) => toasts.push(text, "error"));
    return () => {
      void un.then((f) => f());
      void unSettings.then((f) => f());
      void unRoute.then((f) => f());
      void unFailed.then((f) => f());
      void unRoom.then((f) => f());
    };
  });

  /** Whether the page is scrolled: its content is under the buttons of the corner. */
  let scrolled = $state(false);

  // New pages open at the top; back/forward return to where the page was scrolled.
  // The search screen keeps its scroll while typing.
  router.scrollSource = () => layout.scrollEl?.scrollTop ?? 0;
  let lastRoute = "";
  let stopRestore: (() => void) | null = null;
  $effect(() => {
    const key = JSON.stringify(router.current.name === "search" ? { name: "search" } : router.current);
    if (key !== lastRoute) {
      stopRestore?.();
      stopRestore = restoreScroll(router.restoreScroll ?? 0);
    }
    lastRoute = key;
  });

  /** Puts the page back where it was. Cached screens have their height at once; a screen
   * still filling in gets the offset the moment it is tall enough — never a visible jump
   * from the top, and the user's own scrolling cancels it. */
  function restoreScroll(top: number): (() => void) | null {
    const el = layout.scrollEl;
    if (!el) return null;
    el.scrollTop = top;
    if (top <= 0 || el.scrollTop >= top - 1) return null;
    const content = el.firstElementChild;
    let done = false;
    const stop = () => {
      if (done) return;
      done = true;
      ro.disconnect();
      clearTimeout(timer);
      el.removeEventListener("wheel", stop);
      el.removeEventListener("pointerdown", stop);
      el.removeEventListener("keydown", stop);
    };
    const ro = new ResizeObserver(() => {
      el.scrollTop = top;
      if (el.scrollTop >= top - 1) stop();
    });
    if (content) ro.observe(content);
    const timer = setTimeout(stop, 2000);
    el.addEventListener("wheel", stop, { passive: true });
    el.addEventListener("pointerdown", stop);
    el.addEventListener("keydown", stop);
    return stop;
  }

  // Toasts sit above the player; while the selection bar is up they must clear it too.
  $effect(() => {
    document.documentElement.style.setProperty("--bar-h", selection.size > 0 ? "calc(48px + var(--gap))" : "0px");
  });

  function onKey(e: KeyboardEvent) {
    if (handleHotkey(e)) e.preventDefault();
  }

  const route = $derived(router.current);
  // Screens animate in when they change, but not while typing a search or switching tabs.
  const screenKey = $derived(
    route.name === "search" || route.name === "library" ? route.name : JSON.stringify(route),
  );

  // Panel content shown in the drawer; lags behind `layout.drawer` while closing.
  let shownDrawer = $state<"queue" | null>(null);
  let drawerCol = $state<HTMLDivElement>();
  $effect(() => {
    const open = layout.drawer;
    if (open) shownDrawer = open;
    if (!drawerCol) return;
    const css = getComputedStyle(document.documentElement);
    const width = parseFloat(css.getPropertyValue("--drawer-w")) + parseFloat(css.getPropertyValue("--gap"));
    void springWidth(drawerCol, open ? width : 0).then(() => {
      if (!layout.drawer) shownDrawer = null;
    });
  });
</script>

<svelte:window
  onkeydown={onKey}
  onmouseup={(e) => (e.button === 3 ? router.back() : e.button === 4 && router.forward())}
/>

<!-- Every block is its own rounded panel on a black window, separated by --gap. -->
<!-- Kept (hidden) under the mini player, so pages and scroll positions survive it. -->
<!-- Inside the island: more room at the bottom and rounder bottom corners on the sidebar and the
     player bar (the bottom row), to sit in the island's own 32 px corners. -->
<div class="flex h-screen gap-(--gap) p-(--gap) {embedded ? 'pb-[14px]' : ''}" style:display={layout.mini ? "none" : undefined} data-tauri-drag-region>
  <Sidebar />

  <div class="flex min-w-0 flex-1 flex-col gap-(--gap)" data-tauri-drag-region>
    <div class="flex min-h-0 flex-1 gap-(--gap)" data-tauri-drag-region>
      <div class="relative min-w-0 flex-1 overflow-hidden rounded-xl bg-panel">
        <!-- Artwork glow, fixed behind the scrolling content. -->
        <div
          data-page-glow
          class="pointer-events-none absolute inset-x-0 top-0 h-[300px]"
          style:--page-glow={layout.pageGlow ?? "var(--glow)"}
          style:background="linear-gradient(180deg, color-mix(in srgb, var(--page-glow) 55%, transparent) 0%, transparent 100%)"
        ></div>
        <!-- Drag strip along the top edge, clear of the caption buttons. -->
        {#if !embedded}
          <div class="absolute top-0 right-[150px] left-0 z-10 h-7" data-tauri-drag-region></div>
        {/if}
        <!-- Under the corner's buttons (the arrows, the window's own or the island's «close») once the page is
             scrolled: they float over its text and covers. In px, as the buttons are: here 1rem is 14px. -->
        <div
          data-corner-back
          class="pointer-events-none absolute z-10 rounded-xl bg-panel/80 backdrop-blur-md transition-[opacity,width] duration-(--spring-smooth-ms) ease-(--spring-smooth)
            {embedded ? 'top-[18px] right-[18px] h-[44px]' : 'top-0 right-0 h-12 rounded-t-none rounded-br-none'}
            {scrolled ? 'opacity-100' : 'opacity-0'}"
          style:width="{(embedded ? 44 : 136) + (router.canBack || router.canForward ? (embedded ? 66 : 76) : 0)}px"
        ></div>
        {#if embedded}
          <!-- Inside Droplet Island there is no window: back to the island's Home instead. -->
          <!-- Up in the top-right corner (user 2026-10-28), on the page header's middle line (22 px top + half the 36 px disc = 40, minus 16 = 24) and 24 px from the panel's right edge, where the island's phone view puts its own close button (user 2026-11-18). The history arrows sit just left of it (24 + 32). -->
          <div data-corner="close" class="absolute top-[24px] right-[24px] z-20 flex h-[32px] items-center">
            <button
              type="button"
              aria-label={t.island.back}
              data-tip={t.island.back}
              data-tip-pos="bottom"
              class="grid size-[32px] cursor-pointer place-items-center rounded-md text-ink-2 transition-[background-color,color] hover:bg-white/[0.08] hover:text-ink"
              {@attach pressable(0.88)}
              onclick={() => toIsland("close")}
            >
              <IconLeave class="size-[18px]" />
            </button>
          </div>
        {/if}
        {#if router.canBack || router.canForward}
          <!-- History arrows sit in the caption row, just left of the window buttons
               (~136 px wide), styled like them, so they never crowd page headers. -->
          <div data-corner="history" class="absolute {embedded ? 'top-[24px] right-[56px] h-[32px]' : 'top-1 right-[140px] h-10'} z-20 flex items-center gap-[2px]" transition:fadeSpring>
            {#each [{ id: "back", label: t.nav.back, tip: t.app.backTip, ok: router.canBack, go: () => router.back(), Icon: IconBack }, { id: "forward", label: t.nav.forward, tip: t.app.forwardTip, ok: router.canForward, go: () => router.forward(), Icon: IconForward }] as b (b.id)}
              <button
                type="button"
                aria-label={b.label}
                data-tip={b.tip}
                data-tip-pos="bottom"
                disabled={!b.ok}
                class="grid size-[32px] place-items-center rounded-md text-ink-2 transition-[background-color,color,opacity] hover:bg-white/[0.08] hover:text-ink
                  disabled:opacity-30 disabled:hover:bg-transparent disabled:hover:text-ink-2"
                {@attach pressable(0.88)}
                onclick={b.go}
              >
                <b.Icon class="size-[18px]" />
              </button>
            {/each}
          </div>
        {/if}

        <main
          bind:this={layout.scrollEl}
          bind:clientWidth={layout.mainWidth}
          class="relative h-full overflow-x-hidden overflow-y-auto {embedded ? 'in-island-main' : ''}"
          onscroll={(e) => (scrolled = e.currentTarget.scrollTop > 8)}
          data-narrow={layout.narrow ? "" : undefined}
          data-history={embedded && (router.canBack || router.canForward) ? "" : undefined}
        >
          {#key screenKey}
          <div in:enter={router.direction === "new" ? { y: 8 } : { y: 0, x: router.direction === "back" ? -24 : 24 }}>
          {#if route.name === "home"}
            <Home />
          {:else if route.name === "library"}
            <Library tab={route.tab} />
          {:else if route.name === "album"}
            {#key route.id}<Album id={route.id} />{/key}
          {:else if route.name === "artist"}
            {#key route.id}<Artist id={route.id} />{/key}
          {:else if route.name === "playlist"}
            {#key route.id}<Playlist id={route.id} />{/key}
          {:else if route.name === "about"}
            {#key route.id}<About id={route.id} title={route.title} artist={route.artist} coverKey={route.coverKey} />{/key}
          {:else if route.name === "search"}
            <Search query={route.query} />
          {:else if route.name === "stats"}
            <Stats />
          {:else if route.name === "discover"}
            <Discover />
          {:else if route.name === "downloads"}
            <Downloads />
          {:else if route.name === "settings"}
            <Settings />
          {:else}
            <EmptyState icon={IconSoon} title={t.common.soon} />
          {/if}
          </div>
          {/key}
        </main>
        {#if eq.open && eqAsPage}
          <EqPanel fill />
        {/if}
      </div>

      <!-- Side panel: the column width animates, so the content area narrows smoothly;
           the panel stays mounted until the closing animation ends. In the window its top
           40 px are left to the caption buttons; in the island there are none, so the 56 px
           header row starts 12 px down and its middle line meets the page header's (40 px). -->
      <div bind:this={drawerCol} class="w-0 shrink-0 overflow-hidden" style:margin-left="calc(-1 * var(--gap))">
        <aside
          class="ml-(--gap) h-full w-(--drawer-w) overflow-hidden rounded-xl bg-panel {embedded ? 'pt-3' : 'pt-10'} transition-opacity duration-(--spring-smooth-ms)
            {layout.drawer ? 'opacity-100' : 'opacity-0'}"
        >
          {#if shownDrawer === "queue"}
            <QueuePanel />
          {/if}
        </aside>
      </div>
    </div>

    <SelectionBar />

    <!-- Also inside Droplet Island: the bar is the player there too (its compact variant). -->
    <MiniPlayer />
  </div>
</div>

{#if layout.mini}
  <MiniWindow />
{:else if layout.fullscreen && player.track}
  <FullscreenPlayer />
{/if}

{#if eq.open && !layout.mini && !eqAsPage && !eqInPlayer}
  <EqPanel />
{/if}
{#if room.open && !layout.mini}
  <RoomPanel />
{/if}

<ContextMenu />
{#if barEditor.open && !layout.mini && !layout.fullscreen}<BarEditor />{/if}
{#if !layout.mini}
  <Dialogs />
  <ConnectAccount />
  <ImportUrlModal />
  <Toaster />
  <Shortcuts />
  <SleepCustom />
  <ContinueHint />
{/if}
<Tooltip />
