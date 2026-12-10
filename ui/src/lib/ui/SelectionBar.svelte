<script lang="ts">
  // «Выбрано: N» above the player while tracks are selected (spec 011): the mix and the plain
  // actions. It lives in the layout column, so the list shrinks instead of hiding its last rows
  // behind it. Resolving ids may load pages, so the buttons lock and a spinner shows meanwhile;
  // an error leaves the selection (and the bar) where it was.
  import { t } from "$lib/i18n";
  import { pressable, rise } from "$lib/motion";
  import { selection } from "$lib/stores/selection.svelte";
  import {
    mixBlocked,
    selectionActions,
    type SelectionAction,
  } from "$lib/stores/selectionActions.svelte";
  import IconButton from "./IconButton.svelte";
  import IconMix from "~icons/solar/radio-minimalistic-linear";
  import IconPlay from "~icons/solar/play-linear";
  import IconNext from "~icons/solar/list-arrow-up-linear";
  import IconQueue from "~icons/solar/list-arrow-down-linear";
  import IconPlaylist from "~icons/solar/playlist-linear";
  import IconClose from "~icons/solar/close-circle-linear";
  import IconLoader from "~icons/lucide/loader-circle";

  const count = $derived(selection.size);
  const busy = $derived(selectionActions.busy);
  const blocked = $derived(mixBlocked());

  const plain = [
    { action: "play", label: () => t.selection.play, Icon: IconPlay },
    { action: "next", label: () => t.selection.playNext, Icon: IconNext },
    { action: "queue", label: () => t.selection.addToQueue, Icon: IconQueue },
    { action: "playlist", label: () => t.selection.addToPlaylist, Icon: IconPlaylist },
  ] as const satisfies readonly { action: SelectionAction; label: () => string; Icon: unknown }[];

  const pill =
    "inline-flex h-8 shrink-0 items-center gap-1.5 rounded-full bg-fill-2 px-3 text-[13px] font-medium text-ink-2 transition-colors hover:bg-fill-3 hover:text-ink disabled:pointer-events-none disabled:opacity-40";
</script>

{#if count > 0}
  <!-- `@container`: the secondary buttons keep only their icon (and a tooltip) on a narrow bar. -->
  <div
    role="toolbar"
    aria-label={t.selection.barLabel}
    data-selection-bar
    class="@container flex h-12 shrink-0 items-center gap-2 rounded-xl bg-panel pr-2 pl-5"
    transition:rise={{ y: 10 }}
  >
    <span class="shrink-0 text-[13.5px] font-semibold tnum">{t.selection.count(count)}</span>
    {#if busy}
      <IconLoader
        class="size-4 shrink-0 animate-spin text-ink-3"
        role="status"
        aria-label={t.selection.resolving}
      />
    {/if}

    <div class="ml-auto flex min-w-0 items-center gap-1.5">
      <button
        type="button"
        class="inline-flex h-8 shrink-0 items-center gap-1.5 rounded-full bg-ink px-3.5 text-[13px] font-semibold text-black transition-opacity hover:opacity-90 disabled:pointer-events-none disabled:opacity-40"
        disabled={blocked || !!busy}
        data-tip={blocked ? t.selection.needAccount : undefined}
        data-tip-pos="top"
        aria-label={t.selection.mix}
        onclick={() => void selectionActions.run("mix")}
        {@attach pressable()}
      >
        <IconMix class="size-4" />
        <span class="truncate">{t.selection.mix}</span>
      </button>

      {#each plain as p (p.action)}
        <button
          type="button"
          class={pill}
          disabled={!!busy}
          aria-label={p.label()}
          data-tip={p.label()}
          data-tip-pos="top"
          onclick={() => void selectionActions.run(p.action)}
          {@attach pressable()}
        >
          <p.Icon class="size-4" />
          <span class="hidden @min-[760px]:inline">{p.label()}</span>
        </button>
      {/each}

      <IconButton label={t.selection.clear} size="sm" onclick={() => selection.clear()}>
        <IconClose />
      </IconButton>
    </div>
  </div>
{/if}
