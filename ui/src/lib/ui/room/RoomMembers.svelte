<script lang="ts">
  // Who is in the room (019): name, what they are doing, and how the connection goes. A guest
  // is connected to the host only, so only the host's row carries the kind of connection
  // there. Names come from strangers: text only, cut to the line.
  import { slide } from "svelte/transition";
  import { t } from "$lib/i18n";
  import { springCurve, springs } from "$lib/motion";
  import { shortName, type RoomStore } from "$lib/stores/room.svelte";
  import IconRemove from "~icons/solar/close-circle-linear";

  let { store }: { store: RoomStore } = $props();

  const smooth = springCurve(springs.smooth);
  const hosting = $derived(store.phase === "hosting");
  const members = $derived(store.view.members);
</script>

<div class="text-[12px] font-medium text-ink-3">{t.room.members}</div>
<ul class="mt-1" data-room-members>
  {#each members as m (m.id)}
    <li transition:slide={smooth}>
      <div class="flex items-center gap-2 py-1.5">
        <span class="grid size-8 shrink-0 place-items-center rounded-full bg-fill-3 text-[13px] font-semibold uppercase" aria-hidden="true">
          {[...m.name][0] ?? "?"}
        </span>
        <div class="min-w-0 flex-1">
          <div class="flex items-baseline gap-1.5 text-[13px]">
            <span class="truncate text-ink" title={shortName(m.name)}>{m.name}</span>
            {#if m.me}<span class="shrink-0 text-[11.5px] text-ink-3">{t.room.you}</span>
            {:else if m.host}<span class="shrink-0 text-[11.5px] text-ink-3">{t.room.host}</span>{/if}
          </div>
          <div class="truncate text-[11.5px] text-ink-3">
            {t.room.states[m.state] ?? m.state}{#if !m.me && (hosting || m.host)}{" · "}{m.relay ? t.room.relay : t.room.direct}{/if}
          </div>
        </div>
        {#if hosting && !m.me && !m.host}
          <button
            type="button"
            aria-label={t.room.remove(shortName(m.name))}
            data-tip={t.room.remove(shortName(m.name))}
            data-room-remove={m.id}
            class="grid size-8 shrink-0 place-items-center rounded-md text-ink-3 transition-colors hover:bg-fill-2 hover:text-ink"
            onclick={() => store.remove(m.id)}
          >
            <IconRemove class="size-[18px]" />
          </button>
        {/if}
      </div>
    </li>
  {/each}
</ul>
{#if hosting && members.every((m) => m.me || m.host) && store.view.requests.length === 0}
  <p transition:slide={smooth} class="text-[12px] leading-snug text-ink-3">{t.room.alone}</p>
{/if}
