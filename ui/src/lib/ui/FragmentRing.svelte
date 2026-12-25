<script lang="ts">
  // The discovery card's fragment clock: a ring that fills over the fragment, a pause/play
  // button in its middle and the seconds left under it. It follows the player only while the
  // player is on this card's track, so a card under a fly-out never shows the next one's time.
  import { t } from "$lib/i18n";
  import { player, followProgress } from "$lib/stores/player.svelte";
  import { cardLength, fragmentWindow, fragmentProgress } from "$lib/stores/discoverDeck";
  import type { PreviewState } from "$lib/ipc/discover";
  import IconPlay from "~icons/solar/play-bold";
  import IconPause from "~icons/solar/pause-bold";
  import IconReplay from "~icons/solar/restart-bold";

  interface Props {
    trackId: string;
    durationMs: number;
    state: PreviewState;
    ontoggle: () => void;
  }
  let { trackId, durationMs, state: preview, ontoggle }: Props = $props();

  const R = 26;
  const C = 2 * Math.PI * R;
  const mine = $derived(player.currentId === trackId);
  const trackMs = $derived(cardLength(mine, player.state.durationMs, durationMs));
  const lengthMs = $derived(fragmentWindow(trackMs).lengthMs);

  let progress = $state(0);
  $effect(() => {
    if (preview === "ended") return void (progress = 1);
    if (!mine || preview !== "playing") return void (progress = 0);
    return followProgress(C, (ms) => (progress = fragmentProgress(ms, trackMs)), true, 250);
  });

  const left = $derived(Math.ceil(((1 - progress) * lengthMs) / 1000));
  const playing = $derived(mine && preview === "playing" && player.playing);
</script>

<div class="flex shrink-0 flex-col items-center gap-1">
  <button
    type="button"
    class="ring-btn relative grid size-16 place-items-center rounded-full text-ink transition-transform hover:scale-105 active:scale-95 disabled:opacity-40"
    aria-label={preview === "ended" ? t.discover.replay : playing ? t.player.pause : t.player.play}
    disabled={preview === "loading" || preview === "failed"}
    onclick={(e) => {
      ontoggle();
      (e.currentTarget as HTMLElement).blur();
    }}
  >
    <svg class="absolute inset-0 -rotate-90" viewBox="0 0 64 64" aria-hidden="true">
      <circle cx="32" cy="32" r={R} fill="none" stroke="currentColor" stroke-opacity="0.12" stroke-width="3" />
      <circle
        class="arc"
        class:spin={preview === "loading"}
        cx="32"
        cy="32"
        r={R}
        fill="none"
        stroke="currentColor"
        stroke-width="3"
        stroke-linecap="round"
        stroke-dasharray={C}
        stroke-dashoffset={preview === "loading" ? C * 0.75 : C * (1 - progress)}
      />
    </svg>
    {#if preview === "ended"}<IconReplay class="size-5" />{:else if playing}<IconPause class="size-5" />{:else}<IconPlay class="size-5 translate-x-px" />{/if}
  </button>
  <span class="text-[12px] text-ink-3 tnum" aria-live="off">
    {preview === "playing" && mine ? `0:${String(left).padStart(2, "0")}` : " "}
  </span>
</div>

<style>
  .arc {
    transition: stroke-dashoffset 260ms linear;
  }
  .spin {
    transform-origin: 32px 32px;
    animation: spin 0.9s linear infinite;
    transition: none;
  }
  @keyframes spin {
    to {
      transform: rotate(360deg);
    }
  }
  @media (prefers-reduced-motion: reduce) {
    .spin {
      animation: none;
    }
  }
</style>
