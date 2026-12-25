<script lang="ts">
  // «⋯» in the player bar: the sleep timer, the full-screen player, the mini player and rooms.
  // While a timer runs its moon with the countdown slides out beside the dots; while a room is
  // open its mark does the same.
  import { untrack } from "svelte";
  import { slide } from "svelte/transition";
  import { t } from "$lib/i18n";
  import { pressable, springCurve, springs } from "$lib/motion";
  import { layout } from "$lib/stores/layout.svelte";
  import { menu } from "$lib/stores/overlay.svelte";
  import { player } from "$lib/stores/player.svelte";
  import { room } from "$lib/stores/room.svelte";
  import { playerMoreMenu } from "./playerMore";
  import { openSleepMenu } from "./sleepActions";
  import SleepTimer from "./SleepTimer.svelte";
  import RoomButton from "./room/RoomButton.svelte";
  import IconMore from "~icons/solar/menu-dots-bold";

  const smooth = springCurve(springs.smooth);

  const openSleep = () => openSleepMenu();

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

{#if room.active}
  <div class="shrink-0 whitespace-nowrap" transition:slide={{ axis: "x", ...smooth }}><RoomButton /></div>
{/if}
{#if player.sleep}
  <div class="shrink-0 whitespace-nowrap" transition:slide={{ axis: "x", ...smooth }}><SleepTimer /></div>
{/if}
<button
  type="button"
  aria-label={t.trackRow.more}
  aria-haspopup="menu"
  data-tip={t.trackRow.more}
  data-player-more
  {@attach pressable(0.86)}
  class="grid size-8 place-items-center rounded-md text-[#8a8a8e] transition-colors hover:text-ink"
  onclick={() => menu.dock(playerMoreMenu(openSleep))}
>
  <IconMore class="size-[19px]" />
</button>
