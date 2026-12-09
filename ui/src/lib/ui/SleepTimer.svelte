<script lang="ts">
  // Sleep timer button: a moon with the time left while a timer runs. Opens a menu (15 / 30 /
  // 45 / 60 min, custom, until the end of the track, turn off). The core owns the timer; the
  // button counts the time left itself, once a second and only while a timer is armed.
  // Two of these exist (player bar, full-screen player); «Z» opens the one that is on screen.
  import { untrack } from "svelte";
  import { player } from "$lib/stores/player.svelte";
  import { layout } from "$lib/stores/layout.svelte";
  import { menu } from "$lib/stores/overlay.svelte";
  import { formatCountdown, sleepMenuItems } from "$lib/stores/sleepTimer";
  import { t } from "$lib/i18n";
  import { pressable } from "$lib/motion";
  import { startSleep, stopSleep } from "./sleepActions";
  import IconMoon from "~icons/solar/moon-sleep-linear";

  let {
    surface = "bar",
    class: cls = "",
  }: {
    /** Where it sits: «Z» opens the full-screen one while that is up, the bar's otherwise. */
    surface?: "bar" | "fullscreen";
    class?: string;
  } = $props();

  let button = $state<HTMLButtonElement>();
  const sleep = $derived(player.sleep);

  let now = $state(Date.now());
  $effect(() => {
    if (!sleep) return;
    now = Date.now();
    const id = setInterval(() => (now = Date.now()), 1000);
    return () => clearInterval(id);
  });
  const left = $derived(sleep ? formatCountdown(player.sleepRemaining(now) ?? 0) : "");

  function openMenu() {
    if (!button) return;
    const actions = { set: startSleep, custom: () => (layout.sleepCustom = true), off: stopSleep };
    menu.showUnder(sleepMenuItems(sleep, !!player.track, actions), button);
  }

  // «Z»: only the button the user can see reacts.
  let seen = layout.sleepMenu;
  $effect(() => {
    const n = layout.sleepMenu;
    if (n === seen) return;
    seen = n;
    if (layout.fullscreen === (surface === "fullscreen")) untrack(openMenu);
  });
</script>

<button
  bind:this={button}
  type="button"
  aria-label={t.sleep.title}
  aria-haspopup="menu"
  data-tip={sleep ? (sleep.fading ? t.sleep.fading : t.sleep.left(left)) : t.sleep.title}
  {@attach pressable(0.86)}
  class="inline-flex h-8 min-w-8 items-center justify-center gap-1 rounded-md px-1 transition-colors {sleep
    ? 'text-ink'
    : 'text-[#8a8a8e] hover:text-ink'} {cls}"
  onclick={openMenu}
>
  <IconMoon class="size-[19px] shrink-0" />
  {#if sleep}
    <span data-sleep-left class="tnum text-[12px] font-medium {sleep.fading ? 'animate-pulse' : ''}"
      >{left}</span
    >
  {/if}
</button>
