<script lang="ts">
  // «Played on <phone>: continue?» above the player bar: cover, title, the second it stopped
  // at, «Continue» and ✕. What decides whether it shows lives in carryView.ts; it hides when
  // local playback starts.
  import { carry } from "$lib/stores/carry.svelte";
  import { player } from "$lib/stores/player.svelte";
  import { clock } from "$lib/stores/carryView";
  import { t } from "$lib/i18n";
  import { pressable, rise } from "$lib/motion";
  import Cover from "./Cover.svelte";
  import IconClose from "~icons/solar/close-circle-linear";

  // Local playback changes whether the hint may stay.
  $effect(() => {
    void player.playing;
    carry.refreshHint();
  });

  const hint = $derived(carry.hint);
</script>

{#if carry.hintShown && hint}
  <div
    role="region"
    aria-label={t.carry.hint(hint.peerName)}
    data-continue-hint
    transition:rise={{ y: 12 }}
    class="fixed right-4 bottom-[calc(var(--player-h)+12px)] z-50 flex w-[360px] max-w-[calc(100vw-32px)] items-center gap-3 rounded-2xl bg-raised p-2.5 pr-2 shadow-pop"
  >
    <Cover coverKey={hint.coverKey} size={44} rounded="sm" />
    <div class="min-w-0 flex-1">
      <div class="truncate text-[12px] text-ink-3">{t.carry.hint(hint.peerName)}</div>
      <div class="truncate text-[14px] leading-tight font-medium text-ink">{hint.title}</div>
      <div class="tnum text-[12px] text-ink-3">{clock(hint.positionMs)}</div>
    </div>
    <button
      type="button"
      {@attach pressable(0.92)}
      class="h-8 shrink-0 rounded-full bg-ink px-3.5 text-[13px] font-semibold text-black transition-opacity hover:opacity-90"
      onclick={() => void carry.accept()}
    >
      {t.carry.hintAction}
    </button>
    <button
      type="button"
      aria-label={t.carry.hintDismiss}
      data-tip={t.carry.hintDismiss}
      {@attach pressable(0.86)}
      class="grid size-8 shrink-0 place-items-center rounded-full text-ink-3 transition-colors hover:text-ink"
      onclick={() => carry.dismiss()}
    >
      <IconClose class="size-[18px]" />
    </button>
  </div>
{/if}
