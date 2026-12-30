<script lang="ts">
  // Bottom bar, right of the sidebar and as wide as the content: now playing on the left
  // (its background fills up as the track plays), three buttons in the exact centre,
  // everything else in one capsule on the right. `compact` (Droplet Island) is the narrow variant.
  import type { Component } from "svelte";
  import { followProgress, formatTime, player } from "$lib/stores/player.svelte";
  import LiveBadge from "./LiveBadge.svelte";
  import { layout } from "$lib/stores/layout.svelte";
  import { visible } from "$lib/stores/visible.svelte";
  import { router } from "$lib/stores/router.svelte";
  import { menu } from "$lib/stores/overlay.svelte";
  import { eq } from "$lib/stores/eq.svelte";
  import { playerSide } from "./playerSide";
  import { room } from "$lib/stores/room.svelte";
  import { t } from "$lib/i18n";
  import { pressable, springCurve, springs } from "$lib/motion";
  import { flip } from "svelte/animate";
  import { slide } from "svelte/transition";
  import { barActions, barOrder, splitBar, type BarAction } from "./barActions";
  import { setLiked, trackMenu } from "./trackMenu";
  import { unplayableOf } from "$lib/stores/unplayable.svelte";
  import Cover from "./Cover.svelte";
  import ArtistLinks from "./ArtistLinks.svelte";
  import Transport from "./Transport.svelte";
  import Volume from "./Volume.svelte";
  import SleepTimer from "./SleepTimer.svelte";
  import PlayerMore from "./PlayerMore.svelte";
  import ContinueButton from "./ContinueButton.svelte";
  import IconHeart from "~icons/solar/heart-bold";
  import IconHeartLine from "~icons/solar/heart-linear";
  import IconShuffle from "~icons/solar/shuffle-linear";
  import IconRepeat from "~icons/solar/repeat-linear";
  import IconRepeatOne from "~icons/solar/repeat-one-linear";
  import IconQueue from "~icons/solar/panel-right-linear";
  import IconLyrics from "~icons/solar/microphone-2-linear";
  import IconEq from "~icons/solar/tuning-linear";
  import { embedded } from "$lib/ipc/embed";

  // Inside Droplet Island the frame is narrow: the transport sits in the flow instead of the exact
  // centre, the title shrinks, and the capsule drops what the island has no room or use for
  // (window-sized extras always, shuffle/repeat on the narrowest frames, by container width).
  let { compact = embedded }: { compact?: boolean } = $props();

  const track = $derived(player.track);
  /** The playing track is one YouTube will not play (spec 017): its reason shows under the title. */
  const grey = $derived(track ? unplayableOf(track) : undefined);

  // Progress of the now-playing block, redrawn about once per pixel of movement while
  // playing (see `followProgress`); paused under the full-screen player, which covers
  // the bar. While the user scrubs, the fill follows the pointer instead.
  let pct = $state(0);
  let scrub = $state<{ x: number; ms: number } | null>(null);
  let barWidth = $state(0);
  const scrubbing = $derived(scrub !== null);
  $effect(() => {
    if (scrubbing) return;
    const live = visible.live && !layout.fullscreen;
    return followProgress(barWidth, (ms) => {
      const d = player.state.durationMs;
      pct = d > 0 ? Math.min(100, (ms / d) * 100) : 0;
    }, live);
  });

  const smooth = springCurve(springs.smooth);
  // With a room open its mark stands beside «⋯», in place of the button.
  const quick = $derived(compact ? [] : splitBar(barActions(), barWidth).quick.filter((a) => a.id !== "room" || !room.active));

  const order = $derived(barOrder());

  // Press anywhere on the bar's empty space and release: playback jumps there. Holding
  // and dragging scrubs: the fill and a time bubble follow the pointer, and nothing
  // happens to playback until the release, so holding at the end never ends the track.
  let bar = $state<HTMLElement>();
  /** A live broadcast: the bar is no timeline, so no fill, no scrubbing, not a slider. */
  const live = $derived(!!player.state.live);
  /** Nothing to drag: a broadcast, or a room where only the host seeks. */
  const fixed = $derived(live || room.locked);
  function scrubTo(e: PointerEvent) {
    if (!bar || fixed || !player.state.durationMs) return;
    const r = bar.getBoundingClientRect();
    const f = Math.min(1, Math.max(0, (e.clientX - r.left) / r.width));
    pct = f * 100;
    scrub = { x: f * r.width, ms: f * player.state.durationMs };
  }
  function seekNow() {
    if (!scrub) return;
    void player.scrubTo(scrub.ms);
  }

  // Misclick guard: the whole bar seeks, so a press that just misses a button must not
  // jump the track. A press this close to a button counts as that button; right after a
  // button press (next, next…) the margin around that same button is wider.
  const NEAR_PX = 12;
  const REPEAT_PX = 40;
  const REPEAT_MS = 600;
  let lastButton: { el: HTMLElement; at: number } | null = null;
  let forward: { el: HTMLElement; x: number; y: number } | null = null;

  function distance(el: Element, x: number, y: number) {
    const r = el.getBoundingClientRect();
    return Math.hypot(Math.max(r.left - x, 0, x - r.right), Math.max(r.top - y, 0, y - r.bottom));
  }

  /** The button a press on empty space should go to instead of seeking, if any. */
  function nearButton(e: PointerEvent): HTMLElement | null {
    if (!bar) return null;
    const recent = lastButton && performance.now() - lastButton.at < REPEAT_MS ? lastButton.el : null;
    let best: HTMLElement | null = null;
    let bestD = Infinity;
    for (const el of bar.querySelectorAll<HTMLButtonElement>("button:not(:disabled)")) {
      const d = distance(el, e.clientX, e.clientY);
      if (d < bestD && (d <= NEAR_PX || (el === recent && d <= REPEAT_PX))) {
        best = el;
        bestD = d;
      }
    }
    return best;
  }
</script>

{#snippet capsuleButton(label: string, Icon: Component, active: boolean, onclick: () => void, disabled = false, extra = "")}
  <button
    type="button"
    aria-label={label}
    data-tip={label}
    {disabled}
    {@attach pressable(0.86)}
    class="grid size-8 place-items-center rounded-md transition-colors disabled:opacity-30 {extra}
      {active ? 'text-ink' : 'text-[#8a8a8e] hover:text-ink'}"
    {onclick}
  >
    <Icon class="size-[19px]" />
  </button>
{/snippet}

{#snippet quickButton(a: BarAction)}
    {#if a.id === "phone"}
      <ContinueButton />
    {:else if a.id === "sleep"}
      <SleepTimer />
    {:else}
      {@render capsuleButton(a.label, a.icon, a.active, a.run, a.disabled)}
    {/if}
{/snippet}

<div
  data-bar
  bind:this={bar}
  bind:clientWidth={barWidth}
  role={fixed ? "group" : "slider"}
  tabindex="-1"
  aria-label={fixed ? undefined : t.miniPlayer.position}
  aria-valuemin={fixed ? undefined : 0}
  aria-valuemax={fixed ? undefined : Math.round(player.state.durationMs / 1000)}
  aria-valuenow={fixed ? undefined : Math.round(player.state.positionMs / 1000)}
  data-compact={compact || undefined}
  class="@container relative h-(--player-h) shrink-0 {fixed ? '' : 'cursor-pointer'} items-center overflow-hidden rounded-xl bg-panel pr-2.5 select-none
    {compact ? 'compact-grid grid rounded-b-[22px] pl-2.5' : 'flex'}
    {scrub ? 'cursor-grabbing' : ''}"
  onpointerdown={(e) => {
    if (e.button !== 0) return;
    const pressed = (e.target as HTMLElement).closest<HTMLElement>("button");
    if (pressed) lastButton = { el: pressed, at: performance.now() };
    if (!track || pressed || (e.target as HTMLElement).closest("[data-no-seek], [role=slider]:not([data-bar])")) return;
    const near = nearButton(e);
    bar?.setPointerCapture(e.pointerId);
    if (near) {
      forward = { el: near, x: e.clientX, y: e.clientY };
      return;
    }
    scrubTo(e);
  }}
  onpointermove={(e) => {
    // A press handed to a button turns into a scrub only when dragged away.
    if (forward && Math.hypot(e.clientX - forward.x, e.clientY - forward.y) > 8) {
      forward = null;
      scrubTo(e);
    }
    if (!scrub) return;
    scrubTo(e);
  }}
  onpointerup={(e) => {
    if (forward) {
      const el = forward.el;
      forward = null;
      lastButton = { el, at: performance.now() };
      el.click();
      return;
    }
    if (!scrub) return;
    scrubTo(e);
    seekNow();
    scrub = null;
  }}
  onpointercancel={() => {
    scrub = null;
    forward = null;
  }}
  oncontextmenu={(e) => {
    e.preventDefault();
    if (track) menu.show(trackMenu(track), e.clientX, e.clientY);
  }}
>
  {#if track && !live}
    <!-- Full width, slid left by what is still to play: moving it needs no layout. -->
    <div
      class="glow-fill pointer-events-none absolute inset-0"
      style:transform="translateX({pct - 100}%)"
      style:background="color-mix(in srgb, var(--glow-fill) 70%, rgb(255 255 255 / 0.08))"
    ></div>
  {/if}
  {#if scrub && !live}
    <!-- Where the scrub lands: a hairline and the time. -->
    <div class="pointer-events-none absolute inset-y-0 z-10 w-px bg-white/70" style:left="{scrub.x}px"></div>
    <div
      class="pointer-events-none absolute top-1.5 z-10 -translate-x-1/2 rounded-md bg-black/80 px-1.5 py-0.5 text-[11.5px] font-medium text-ink tnum"
      style:left="clamp(24px, {scrub.x}px, calc(100% - 24px))"
    >
      {formatTime(scrub.ms)}
    </div>
  {/if}
  <!-- Now playing. Compact: the left column of three, so the transport stays centred and a
       long title truncates instead of pushing it. -->
  {#if track}
    <div class="relative flex h-full items-center {compact ? 'min-w-0 flex-1 gap-2.5 pr-1 pl-0.5' : 'max-w-[34%] min-w-[260px] gap-3.5 pr-4 pl-4'}">
      <button
        type="button"
        {@attach pressable(0.94)}
        class="relative shrink-0"
        aria-label={t.player.fullscreen}
        onclick={() => (layout.fullscreen = true)}
      >
        <Cover coverKey={track.coverKey} size={40} rounded="sm" />
      </button>
      <div class="relative min-w-0">
        <button
          type="button"
          class="block max-w-full truncate text-[15px] leading-tight font-medium text-ink hover:underline"
          onclick={() => (layout.fullscreen = true)}
        >
          {track.title}
        </button>
        {#if live}
          <div class="mt-0.5 flex items-center gap-2 text-[13px] text-ink-3">
            <LiveBadge paused={layout.fullscreen} />
            <span class="min-w-0 truncate"><ArtistLinks artists={track.artists} /></span>
          </div>
        {:else}
          <div class="mt-0.5 truncate text-[13px] text-ink-3">
            <ArtistLinks artists={track.artists} />
          </div>
        {/if}
        {#if grey}<div class="truncate text-[12px] text-ink-3" data-unplayable={grey.kind} title={grey.reason || undefined}>{t.unplayable[grey.kind]}</div>{/if}
      </div>
      <button
        type="button"
        aria-label={track.liked ? t.track.unlike : t.track.like}
        {@attach pressable(0.8)}
        class="relative ml-auto grid size-8 shrink-0 place-items-center transition-colors {compact ? '@max-[400px]:hidden' : ''}
          {track.liked ? 'text-ink' : 'text-[#8a8a8e] hover:text-ink'}"
        onclick={() => setLiked(track, !track.liked)}
      >
        {#if track.liked}<IconHeart class="size-[19px]" />{:else}<IconHeartLine class="size-[19px]" />{/if}
      </button>
    </div>
  {:else if compact}
    <div></div>
  {/if}

  <!-- Exactly centred on the bar. -->
  {#if compact}
    <div data-transport class="relative px-2"><Transport /></div>
  {:else}
    <div class="pointer-events-none absolute inset-0 flex items-center justify-center">
      <div class="pointer-events-auto"><Transport /></div>
    </div>
  {/if}

  <div data-no-seek class="relative ml-auto flex h-10 shrink-0 items-center rounded-[10px] bg-fill-1 px-1.5 ring-1 ring-line {compact ? 'gap-0.5 justify-self-end' : ''}">
    {#if compact}
      {@render capsuleButton(t.player.shuffle, IconShuffle, player.state.shuffle && !room.guest, () => player.toggleShuffle(), room.guest, "@max-[460px]:hidden")}
      {@render capsuleButton(
        player.state.repeat === "one" ? t.player.repeatOne : t.player.repeat,
        player.state.repeat === "one" ? IconRepeatOne : IconRepeat,
        player.state.repeat !== "off" && !room.guest,
        () => player.cycleRepeat(),
        room.guest,
        "@max-[460px]:hidden",
      )}
      <Volume compact />
      <!-- No «⋯» in the island: a fixed set, the timer among it. -->
      <SleepTimer class="@max-[460px]:hidden" />
      {@render capsuleButton(t.eq.title, IconEq, eq.settings.on, () => (eq.open = !eq.open), false, "@max-[460px]:hidden")}
      {@render capsuleButton(t.player.lyrics, IconLyrics, false, () => playerSide.toggle("lyrics"), !track)}
      <ContinueButton class="@max-[460px]:hidden" />
      {@render capsuleButton(t.player.queue, IconQueue, layout.drawer === "queue", () => layout.toggleDrawer("queue"))}
    {:else}
      <!-- The listener's choice and order (barActions.ts). The space between two buttons is the
           left one's own padding, not a gap: it goes and comes with the button's width. -->
      <!-- Every action has its place here, an empty one for a hidden button: `flip` takes an element
           that leaves its list out of the flow at once, and the bar would shrink in one frame. -->
      {#each order as id (id)}
        <div class="shrink-0" animate:flip={{ duration: 260, easing: (x) => 1 - (1 - x) ** 3 }}>
          {#if id === "volume"}
            <div class="pr-1 whitespace-nowrap" data-bar-action={id}><Volume compact /></div>
          {:else}
            {@const action = quick.find((a) => a.id === id)}
            {#if action}
              <div class="pr-1 whitespace-nowrap" data-bar-action={id} transition:slide={{ axis: "x", ...smooth }}>{@render quickButton(action)}</div>
            {/if}
          {/if}
        </div>
      {/each}
      <PlayerMore {barWidth} sleepButton={quick.some((a) => a.id === "sleep")} />
    {/if}
  </div>
</div>

<style>
  /* Compact (Droplet Island): three columns, the middle one the transport. The left one may
     shrink to nothing (the title truncates); the right one never below the capsule. While
     there is room both sides are equal, so the transport sits exactly in the middle. */
  .compact-grid {
    grid-template-columns: minmax(0, 1fr) auto 1fr;
  }
</style>
