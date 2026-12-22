<script lang="ts">
  // «⋯» in the player bar: the sleep timer, the full-screen player and the mini player. While a
  // timer runs its moon with the countdown slides out beside the dots.
  import { untrack } from "svelte";
  import { slide } from "svelte/transition";
  import { t } from "$lib/i18n";
  import { pressable, springCurve, springs } from "$lib/motion";
  import { layout } from "$lib/stores/layout.svelte";
  import { menu } from "$lib/stores/overlay.svelte";
  import { player } from "$lib/stores/player.svelte";
  import { playerMoreMenu } from "./playerMore";
  import { openSleepMenu } from "./sleepActions";
  import SleepTimer from "./SleepTimer.svelte";
  import IconMore from "~icons/solar/menu-dots-bold";

  let button = $state<HTMLButtonElement>();
  const smooth = springCurve(springs.smooth);

  /** Above the button: the bar is at the bottom of the window. */
  function at(open: (x: number, y: number) => void) {
    if (!button) return;
    const r = button.getBoundingClientRect();
    open(r.left, r.top - 6);
  }
  const openSleep = () => at(openSleepMenu);

  // «Z» while no timer runs; with one its own button answers.
  let seen = layout.sleepMenu;
  $effect(() => {
    const n = layout.sleepMenu;
    if (n === seen) return;
    seen = n;
    untrack(() => {
      if (!layout.fullscreen && !player.sleep) openSleep();
    });
  });
</script>

{#if player.sleep}
  <div class="shrink-0 whitespace-nowrap" transition:slide={{ axis: "x", ...smooth }}><SleepTimer /></div>
{/if}
<button
  bind:this={button}
  type="button"
  aria-label={t.trackRow.more}
  aria-haspopup="menu"
  data-tip={t.trackRow.more}
  data-player-more
  {@attach pressable(0.86)}
  class="grid size-8 place-items-center rounded-md text-[#8a8a8e] transition-colors hover:text-ink"
  onclick={() => at((x, y) => menu.show(playerMoreMenu(openSleep), x, y))}
>
  <IconMore class="size-[19px]" />
</button>
