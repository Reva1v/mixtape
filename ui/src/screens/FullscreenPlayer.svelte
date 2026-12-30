<script lang="ts">
  // Full-screen player: one compact centred column (cover, title, timeline, transport,
  // volume) over a dark backdrop lit by the cover's colours. With the side panel on, the column
  // moves to the left half and the panel takes the right one: lyrics, «About the track»
  // (specs/016) or the equalizer, picked by the switch at its top and stacked in one box, so only they cross-fade.
  //
  // The backdrop is the 64 px cover stretched over the window in slowly drifting layers
  // (`CoverBackdrop`). While the queue sheet covers the player, everything under its blur
  // holds still, so the blur is not recomputed.
  import { setContext, untrack } from "svelte";
  import { coverUrl } from "$lib/ipc";
  import { player } from "$lib/stores/player.svelte";
  import { unplayableOf } from "$lib/stores/unplayable.svelte";
  import { prefs } from "$lib/stores/prefs.svelte";
  import { layout } from "$lib/stores/layout.svelte";
  import { visible } from "$lib/stores/visible.svelte";
  import { router } from "$lib/stores/router.svelte";
  import { menu } from "$lib/stores/overlay.svelte";
  import { escapeLayer } from "$lib/stores/escape";
  import { t } from "$lib/i18n";
  import { fade } from "svelte/transition";
  import { fadeSpring, pop, pressable, sheet, springs } from "$lib/motion";
  import { setLiked, trackMenu } from "$lib/ui/trackMenu";
  import Cover from "$lib/ui/Cover.svelte";
  import Transport from "$lib/ui/Transport.svelte";
  import Timeline from "$lib/ui/Timeline.svelte";
  import Volume from "$lib/ui/Volume.svelte";
  import { eq } from "$lib/stores/eq.svelte";
  import EqPanel from "$lib/ui/eq/EqPanel.svelte";
  import { playerSide, type PlayerSide } from "$lib/ui/playerSide";
  import IconEq from "~icons/solar/tuning-linear";
  import { openSleepMenu, sleepItemLabel } from "$lib/ui/sleepActions";
  import IconMoon from "~icons/solar/moon-sleep-linear";
  import ContinueButton from "$lib/ui/ContinueButton.svelte";
  import IconCollapse from "~icons/solar/alt-arrow-down-linear";
  import IconHeart from "~icons/solar/heart-bold";
  import IconHeartLine from "~icons/solar/heart-linear";
  import IconLyrics from "~icons/solar/microphone-2-linear";
  import IconQueue from "~icons/solar/playlist-minimalistic-linear";
  import QueuePanel from "$lib/ui/QueuePanel.svelte";
  import LyricsPanel from "$lib/ui/LyricsPanel.svelte";
  import AboutTrack from "$lib/ui/AboutTrack.svelte";
  import CoverBackdrop from "$lib/ui/CoverBackdrop.svelte";
  import { embedded, toIsland } from "$lib/ipc/embed";
  import IconLeave from "~icons/solar/close-linear";

  /** Inside Droplet Island: the backdrop fades out into the island's black at the left, right
   * and bottom, so the player reads as part of the island, not a box pasted into it; and a
   * close button at the top right goes back to the island's Home, as on the home screen. */
  let { island = embedded, queue = false }: { island?: boolean; /** Opens with the queue up. */ queue?: boolean } = $props();
  const soft = $derived(island);

  // Equalizers in the queue here are not hidden by this overlay.
  setContext("fullscreen-player", true);

  const track = $derived(player.track);
  /** The playing track is one YouTube will not play (spec 017): its reason shows under the artists. */
  const grey = $derived(track ? unplayableOf(track) : undefined);
  const bg = $derived(coverUrl(track?.coverKey, 64));
  const side = $derived(playerSide.current);
  // The panel keeps its content while it leaves.
  let lastSide = $state<PlayerSide>(untrack(() => playerSide.current) ?? "lyrics");
  $effect.pre(() => {
    if (side) lastSide = side;
  });
  const shown = $derived(side ?? lastSide);

  /** The equalizer has a tab with its button on, and while it is open (the «E» key). */
  const SIDES = $derived<PlayerSide[]>(
    prefs.value.fullscreenEq || shown === "eq" ? ["lyrics", "about", "eq"] : ["lyrics", "about"],
  );
  const tabName = (s: PlayerSide) => (s === "eq" ? t.eq.title : t.related.tabs[s]);
  let tabs = $state<HTMLElement>();
  /** Arrows move between the tabs of the switch; the keys stay here, not seeking. */
  function tabKeys(e: KeyboardEvent) {
    const at = SIDES.indexOf(shown);
    const to = { ArrowLeft: at - 1, ArrowRight: at + 1, Home: 0, End: SIDES.length - 1 }[e.key];
    if (to === undefined || e.ctrlKey || e.altKey || e.metaKey || e.shiftKey) return;
    e.preventDefault();
    e.stopPropagation();
    const next = SIDES[(to + SIDES.length) % SIDES.length];
    playerSide.pick(next);
    tabs?.querySelector<HTMLElement>(`[data-tab="${next}"]`)?.focus();
  }

  // «Z» opens the sleep timer's menu; with no moon button here it opens mid-screen.
  let seenSleep = layout.sleepMenu;
  $effect(() => {
    const n = layout.sleepMenu;
    if (n === seenSleep) return;
    seenSleep = n;
    if (layout.fullscreen) untrack(() => openSleepMenu(innerWidth / 2 - 100, innerHeight / 2 - 120));
  });

  let height = $state(window.innerHeight);
  const coverSize = $derived(Math.round(Math.min(300, Math.max(200, height * 0.37))));

  function close() {
    layout.fullscreen = false;
  }

  // svelte-ignore state_referenced_locally
  let queueOpen = $state(queue);
  let openedAt = 0;
  $effect(() => {
    if (queueOpen) openedAt = performance.now();
  });

  // Guarded "click outside to close": only a short, still click that starts and ends
  // on truly empty space closes the queue. Gaps between cards, the header and the
  // strip just under the last card do not count, nor does the end of a drag.
  let press: { x: number; y: number; t: number } | null = null;

  function isEmpty(e: PointerEvent): boolean {
    const el = e.target as HTMLElement;
    if (el.closest("[role=listitem], button, [role=slider], input, [data-queue-header]")) return false;
    const list = el.closest<HTMLElement>("[role=list]");
    if (!list) return true;
    const rows = list.querySelectorAll<HTMLElement>("[data-row]");
    const last = rows[rows.length - 1];
    return !!last && e.clientY > last.getBoundingClientRect().bottom + 24;
  }

  function queueDown(e: PointerEvent) {
    press = e.button === 0 && isEmpty(e) ? { x: e.clientX, y: e.clientY, t: performance.now() } : null;
  }

  function queueUp(e: PointerEvent) {
    const p = press;
    press = null;
    if (!p || !isEmpty(e)) return;
    const now = performance.now();
    const still = Math.hypot(e.clientX - p.x, e.clientY - p.y) < 6;
    if (still && now - p.t < 500 && now - openedAt > 400) queueOpen = false;
  }

  // Esc closes the queue sheet first, then the player; layers opened over it (menus,
  // dialogs) take Esc before it does.
  $effect(() =>
    escapeLayer(() => {
      if (queueOpen) queueOpen = false;
      else close();
    }),
  );

  function go(r: Parameters<typeof router.go>[0]) {
    close();
    router.go(r);
  }
</script>

<svelte:window bind:innerHeight={height} />

<div class="fixed inset-0 z-40 overflow-hidden {soft ? 'bg-black' : 'bg-[#070709]'}" data-soft={soft || undefined} transition:fadeSpring data-tauri-drag-region>
  <!-- The backdrop in one layer, so the island's soft edges fade all of it and none of the
       content; inside the island it fades into plain black (the island's own colour), which
       also hides the app under the player. -->
  <div class="pointer-events-none absolute inset-0 {soft ? 'soft-edges bg-[#070709]' : ''}" class:still={!(visible.live && !queueOpen)}>
    {#key bg}
      <div class="pointer-events-none absolute inset-0" transition:fade={{ duration: prefs.value.smoothBackground ? 1400 : 0 }}>
        <CoverBackdrop src={bg} running={player.playing && visible.live && !queueOpen} />
      </div>
    {/key}
    <!-- Darken heavily and keep only a soft glow behind the content. -->
    <div class="pointer-events-none absolute inset-0 bg-black/70"></div>
    <div
      class="vignette pointer-events-none absolute inset-0"
      style:--vx={side ? "30%" : "50%"}
    ></div>
  </div>


  <!-- Solid translucent fills, no backdrop-blur: the player fades in and dims under the
       queue by opacity, and a fading backdrop-filter renders soft in WebView2. -->
  <button
    type="button"
    aria-label={t.fullscreen.collapse}
    data-tip={t.fullscreen.collapseTip}
    data-tip-pos="right"
    class="absolute top-4 left-4 z-10 grid {island ? 'size-8' : 'size-9'} place-items-center rounded-full bg-white/10 text-ink-2
      transition-colors hover:bg-white/16 hover:text-ink"
    onclick={close}
  >
    <IconCollapse class={island ? "size-4" : "size-[18px]"} />
  </button>
  {#if island}
    <!-- The collapse button's twin, mirrored: back to the island's Home. A plain cross (a ring
         in a round capsule shows every half pixel), and in the island both buttons are 32 px
         with a 16 px glyph and 16 px inset: whole device pixels at the island's 0.875 scale
         (28, 14, 14), so neither glyph sits off by half a pixel. -->
    <button
      type="button"
      aria-label={t.island.back}
      data-tip={t.island.back}
      data-tip-pos="bottom"
      data-island-close
      class="absolute top-4 right-4 z-10 grid size-8 place-items-center rounded-full bg-white/10 text-ink-2
        transition-colors hover:bg-white/16 hover:text-ink"
      onclick={() => toIsland("close")}
    >
      <IconLeave class="size-4" />
    </button>
  {/if}

  <div
    data-tauri-drag-region
    class="relative h-full transition-[filter,opacity] duration-500 ease-out-soft"
    style:filter={queueOpen ? "blur(28px)" : "none"}
    style:opacity={queueOpen ? 0.45 : 1}
  >
    {#if track}
      <!-- Player column -->
      <!-- The column slides from the centre to the middle of the left half with the panel on;
           only its transform animates. -->
      <section
        data-tauri-drag-region
        class="absolute inset-0 flex flex-col items-center justify-center px-8 transition-transform duration-[650ms] ease-out-soft motion-reduce:transition-none"
        style:transform="translateX({side ? '-25%' : '0'})"
        in:pop={{ scale: 0.97, y: 18, spring: springs.gentle }}
      >
        <div
          class="relative"
          style:width="{coverSize}px"
          role="img"
          aria-label={track.title}
          oncontextmenu={(e) => {
            e.preventDefault();
            // The sleep timer lives here rather than in the button row (owner, 2026-12-10).
            const { clientX: x, clientY: y } = e;
            menu.show([...trackMenu(track), "separator", { label: sleepItemLabel(), icon: IconMoon, action: () => openSleepMenu(x, y) }], x, y);
          }}
        >
          <Cover coverKey={track.coverKey} size={coverSize} rounded="lg" class="shadow-[0_30px_80px_-24px_rgb(0_0_0/0.95)]" />
          <button
            type="button"
            aria-label={track.liked ? t.track.unlike : t.track.like}
            data-tip={track.liked ? t.track.unlike : t.track.like}
            class="absolute right-2.5 bottom-2.5 grid size-7 place-items-center rounded-full bg-black/55 text-ink transition-colors hover:bg-black/70"
            {@attach pressable(0.8)}
            onclick={() => setLiked(track, !track.liked)}
          >
            {#if track.liked}<IconHeart class="size-4" />{:else}<IconHeartLine class="size-4" />{/if}
          </button>
        </div>

        <div class="mt-6 text-center" style:width="{coverSize + 40}px">
          <!-- A click on the title opens «About the track» beside the player, a second one closes it. -->
          <button
            type="button"
            data-title
            aria-label={t.related.open}
            aria-expanded={side === "about"}
            class="mx-auto block max-w-full truncate rounded-sm text-[15px] font-semibold text-ink hover:underline"
            onclick={() => playerSide.toggle("about")}
          >
            {track.title}
          </button>
          <div class="mt-0.5 truncate text-[13px] text-ink-2">
            {#each track.artists as a, i (i)}
              {#if i > 0},&nbsp;{/if}
              {#if a.id}
                <button type="button" class="hover:text-ink hover:underline" onclick={() => go({ name: "artist", id: a.id! })}>{a.name}</button>
              {:else}{a.name}{/if}
            {/each}
          </div>
          {#if grey}<div class="mt-0.5 truncate text-[12px] text-ink-3" data-unplayable={grey.kind} title={grey.reason || undefined}>{t.unplayable[grey.kind]}</div>{/if}
        </div>

        <Timeline class="mt-6" style="width: {coverSize + 80}px" paused={queueOpen} />

        <div class="mt-5"><Transport variant="full" /></div>

        <div class="mt-6 flex items-center gap-3">
          <Volume class="w-40" />
          {#if prefs.value.fullscreenEq}<button
            type="button"
            aria-label={t.eq.title}
            data-tip={t.eq.title}
            data-eq-button
            class="grid size-7 place-items-center rounded-full transition-colors {eq.open ? 'bg-white/14' : ''} {eq.settings.on ? 'text-ink' : 'text-ink-3 hover:text-ink'}"
            onclick={() => (eq.open = !eq.open)}
          >
            <IconEq class="size-4" />
          </button>{/if}
          <ContinueButton class="size-7 rounded-full" icon="size-4" />
          <button
            type="button"
            aria-label={t.player.lyrics}
            data-tip={t.player.lyrics}
            class="grid size-7 place-items-center rounded-full transition-colors {side === 'lyrics' ? 'bg-white/14 text-ink' : 'text-ink-3 hover:text-ink'}"
            onclick={() => playerSide.toggle("lyrics")}
          >
            <IconLyrics class="size-4" />
          </button>
          <button
            type="button"
            aria-label={t.player.queue}
            data-tip={t.player.queue}
            class="grid size-7 place-items-center rounded-full transition-colors {queueOpen ? 'bg-white/14 text-ink' : 'text-ink-3 hover:text-ink'}"
            onclick={() => (queueOpen = !queueOpen)}
          >
            <IconQueue class="size-4" />
          </button>
        </div>
      </section>

      {#if side}
        <!-- The side panel: lyrics (US5), «About the track» or the equalizer. One element for all, so it
             enters and leaves the same way, and the switch never moves. -->
        <section
          data-tauri-drag-region
          data-side-panel
          class="absolute inset-y-0 right-0 w-1/2 min-w-0 pr-16 pl-4"
          transition:pop={{ x: 48, scale: 1, spring: springs.smooth }}
        >
          <!-- No backdrop blur: the panel fades in, and WebView2 blinks blurred layers. -->
          <div
            bind:this={tabs}
            role="tablist"
            aria-label={t.related.tabs.label}
            class="absolute top-[18px] left-1/2 z-20 flex h-8 -translate-x-1/2 rounded-full bg-black/45 p-0.5 ring-1 ring-line transition-[width] duration-(--spring-smooth-ms) ease-out-soft motion-reduce:transition-none"
            style:width="{SIDES.length * 94}px"
          >
            <span
              aria-hidden="true"
              data-pill
              class="absolute inset-y-0.5 left-0.5 w-[92px] rounded-full bg-white/14 transition-transform duration-(--spring-smooth-ms) ease-out-soft motion-reduce:transition-none"
              style:transform="translateX({SIDES.indexOf(shown) * 100}%)"
            ></span>
            {#each SIDES as s (s)}
              <button
                type="button"
                role="tab"
                id="side-tab-{s}"
                data-tab={s}
                aria-selected={shown === s}
                aria-controls="side-content"
                tabindex={shown === s ? 0 : -1}
                class="relative min-w-0 flex-1 truncate rounded-full px-2 text-[12.5px] font-semibold transition-colors {shown === s ? 'text-ink' : 'text-ink-3 hover:text-ink'}"
                onclick={() => playerSide.pick(s)}
                onkeydown={tabKeys}
              >
                {tabName(s)}
              </button>
            {/each}
          </div>
          <div id="side-content" role="tabpanel" aria-labelledby="side-tab-{shown}" class="relative h-full min-w-0">
            {#each [shown] as s (s)}
              <div class="absolute inset-0" transition:fadeSpring>
                {#if s === "lyrics"}
                  <LyricsPanel trackId={track.id} paused={queueOpen} />
                {:else if s === "eq"}
                  <EqPanel side />
                {:else}
                  <AboutTrack id={track.id} variant="panel" />
                {/if}
              </div>
            {/each}
          </div>
        </section>
      {/if}
    {/if}
  </div>

  <!-- Queue as a bottom sheet over the player, which blurs out behind it. Clicking any
       empty space (outside rows and controls) closes it. -->
  {#if queueOpen}
    <div class="absolute inset-0 z-20 bg-black/50" transition:fadeSpring></div>
    <!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
    <!-- Inside the island there is no title bar to clear: the heading lines up with the
         collapse and close buttons (centre on centre) and keeps 56 px from both sides. -->
    <div
      class="absolute inset-0 z-30 flex justify-center {island ? 'px-14' : ''}"
      data-queue-sheet
      onpointerdown={queueDown}
      onpointerup={queueUp}
    >
      <div class="flex h-full w-full max-w-[720px] flex-col {island ? "pt-1" : "pt-[88px]"}" transition:sheet>
        <div class="min-h-0 flex-1"><QueuePanel variant="cards" /></div>
      </div>
    </div>
  {/if}
</div>

<style>
  /* Droplet Island: feathered left, right and bottom edges into the island's black; the top
     stays (it sits under the island's tab bar). Each fade follows a smoothstep curve, so no line
     shows where it starts; where two fades meet the corner rounds off. The edges breathe a few
     px over a long period, the bottom out of step with the sides; still while the player is
     hidden or under the queue, and static with reduced motion. */
  .soft-edges {
    --side: 28px;
    --foot: 40px;
    --h: linear-gradient(
      to right,
      transparent 0,
      rgb(0 0 0 / 0.16) calc(var(--side) * 0.25),
      rgb(0 0 0 / 0.5) calc(var(--side) * 0.5),
      rgb(0 0 0 / 0.84) calc(var(--side) * 0.75),
      #000 var(--side),
      #000 calc(100% - var(--side)),
      rgb(0 0 0 / 0.84) calc(100% - var(--side) * 0.75),
      rgb(0 0 0 / 0.5) calc(100% - var(--side) * 0.5),
      rgb(0 0 0 / 0.16) calc(100% - var(--side) * 0.25),
      transparent 100%
    );
    --v: linear-gradient(
      to bottom,
      #000 calc(100% - var(--foot)),
      rgb(0 0 0 / 0.84) calc(100% - var(--foot) * 0.75),
      rgb(0 0 0 / 0.5) calc(100% - var(--foot) * 0.5),
      rgb(0 0 0 / 0.16) calc(100% - var(--foot) * 0.25),
      transparent 100%
    );
    -webkit-mask-image: var(--h), var(--v);
    -webkit-mask-composite: source-in;
    mask-image: var(--h), var(--v);
    mask-composite: intersect;
    animation:
      breathe-side 10s ease-in-out infinite alternate,
      breathe-foot 13s ease-in-out -4s infinite alternate;
  }
  .soft-edges.still {
    animation-play-state: paused;
  }
  @keyframes breathe-side {
    from {
      --side: 24px;
    }
    to {
      --side: 32px;
    }
  }
  @keyframes breathe-foot {
    from {
      --foot: 36px;
    }
    to {
      --foot: 44px;
    }
  }
  @media (prefers-reduced-motion: reduce) {
    .soft-edges {
      animation: none;
    }
  }

  /* Follows the player column; --vx is a registered property, so it animates. */
  .vignette {
    background: radial-gradient(60% 75% at var(--vx) 50%, transparent 0%, rgb(0 0 0 / 0.55) 70%, rgb(0 0 0 / 0.85) 100%);
    transition: --vx 650ms var(--ease-out-soft);
  }
  @media (prefers-reduced-motion: reduce) {
    .vignette {
      transition: none;
    }
  }
</style>
