<script lang="ts">
  // The room's quiet mark in the player bar (019): how many are in it, and a dot when
  // somebody asks to join. Opens the panel.
  import { t } from "$lib/i18n";
  import { pop, pressable } from "$lib/motion";
  import { room, shortName, type RoomStore } from "$lib/stores/room.svelte";
  import IconUsers from "~icons/solar/users-group-rounded-linear";

  let { store = room }: { store?: RoomStore } = $props();

  const count = $derived(store.view.members.length);
  const request = $derived(store.view.requests[0]);
  const label = $derived(request ? t.room.asks(shortName(request.name)) : t.room.indicator(count));
</script>

<button
  type="button"
  aria-label={label}
  aria-haspopup="dialog"
  aria-expanded={store.open}
  data-tip={label}
  data-room-button
  {@attach pressable(0.86)}
  class="relative inline-flex h-8 min-w-8 items-center justify-center gap-1 rounded-md px-1 transition-colors {store.open || request
    ? 'text-ink'
    : 'text-[#8a8a8e] hover:text-ink'}"
  onclick={() => (store.open = !store.open)}
>
  <IconUsers class="size-[19px] shrink-0 {store.phase === 'reconnecting' ? 'animate-pulse' : ''}" />
  {#if count > 0}<span class="tnum text-[12px] font-medium" data-room-count>{count}</span>{/if}
  {#if request}
    <span class="absolute top-1 right-0 size-2 animate-pulse rounded-full bg-[#ff9f43]" data-room-badge transition:pop></span>
  {/if}
</button>
