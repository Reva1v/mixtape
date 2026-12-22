<script lang="ts">
  // The mark of a live broadcast: a red dot and «LIVE». In a player it also counts how long
  // this join has been listened to (there is no timeline to show); `pill` is the small mark
  // of a card or a queue row.
  import { formatTime, player } from "$lib/stores/player.svelte";
  import { visible } from "$lib/stores/visible.svelte";
  import { t } from "$lib/i18n";

  let {
    pill = false,
    paused = false,
    class: cls = "",
  }: { pill?: boolean; /** Stop counting (e.g. while covered). */ paused?: boolean; class?: string } = $props();

  let tick = $state(0);
  $effect(() => {
    if (pill || paused || !player.playing || !visible.live) return;
    const id = setInterval(() => tick++, 500);
    return () => clearInterval(id);
  });

  // Nothing to count while stopped: pause rejoins the live edge, so the core keeps 0 there.
  const listened = $derived.by(() => {
    void tick;
    void player.state.positionMs;
    const ms = player.livePosition();
    return player.playing || ms >= 1000 ? formatTime(ms) : null;
  });
</script>

{#if pill}
  <span data-live-pill class="inline-flex shrink-0 items-center gap-1 rounded-full px-1.5 py-0.5 text-[10.5px] leading-none font-semibold tracking-wide text-ink {cls}">
    <span aria-hidden="true" class="size-1.5 rounded-full bg-danger"></span>{t.player.live}
  </span>
{:else}
  <span data-live class="inline-flex shrink-0 items-center gap-1.5 text-[11.5px] leading-none {cls}">
    <!-- Only the word is announced: a ticking clock would be read out over and over. -->
    <span role="status" class="inline-flex items-center gap-1.5 font-semibold tracking-wide text-ink">
      <span aria-hidden="true" class="size-2 rounded-full bg-danger"></span>{t.player.live}
    </span>
    {#if listened}<span data-live-time class="text-ink-3 tnum">{listened}</span>{/if}
  </span>
{/if}
