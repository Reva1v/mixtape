<script lang="ts">
  // Which actions stand in the player bar and which in its «⋯» (owner, 2026-12-26). Opens in the
  // menu's place with the menu's movement; the bar changes as the switches do.
  import { onMount } from "svelte";
  import { t } from "$lib/i18n";
  import { rise } from "$lib/motion";
  import { escapeLayer } from "$lib/stores/escape";
  import { barActions, isDefaultBar, isQuick, resetBar, setQuick } from "./barActions";
  import { barEditor } from "./barEdit.svelte";
  import Switch from "./Switch.svelte";

  const titleId = $props.id();
  const close = () => (barEditor.open = false);
  let root = $state<HTMLDivElement>();

  onMount(() => {
    const opener = document.activeElement as HTMLElement | null;
    root?.focus({ preventScroll: true });
    const off = escapeLayer(close);
    return () => {
      off();
      opener?.focus?.({ preventScroll: true });
    };
  });
</script>

<svelte:window onblur={close} />

<div class="fixed inset-0 z-50" role="presentation" onpointerdown={close} oncontextmenu={(e) => (e.preventDefault(), close())}></div>
<div
  bind:this={root}
  role="dialog"
  aria-labelledby={titleId}
  tabindex="-1"
  data-bar-editor
  class="above-bar fixed right-(--gap) z-50 flex w-[320px] flex-col rounded-xl bg-raised shadow-pop ring-1 ring-line outline-none"
  transition:rise|global={{ y: 12 }}
>
  <header class="flex shrink-0 items-start gap-3 px-4 pt-3.5 pb-2">
    <div class="min-w-0 flex-1">
      <h2 id={titleId} class="text-[15px] font-semibold text-ink">{t.bar.title}</h2>
      <p class="mt-0.5 text-[12px] leading-snug text-ink-3">{t.bar.hint}</p>
    </div>
    <button
      type="button"
      disabled={isDefaultBar()}
      class="-mr-1.5 h-7 shrink-0 rounded-full px-2.5 text-[12.5px] font-medium text-ink-2 transition hover:bg-fill-2 hover:text-ink disabled:pointer-events-none disabled:opacity-0"
      onclick={resetBar}
    >
      {t.eq.reset}
    </button>
  </header>
  <ul class="min-h-0 overflow-y-auto px-1.5 pb-1.5">
    {#each barActions() as a (a.id)}
      <li>
        <!-- The whole row answers to the pointer; the keyboard and readers have the switch. -->
        <!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
        <div
          class="flex h-10 cursor-pointer items-center gap-3 rounded-md px-2.5 text-[13px] text-ink transition-colors hover:bg-fill-2"
          data-bar-row={a.id}
          onclick={(e) => !(e.target as Element).closest("button") && setQuick(a.id, !isQuick(a.id))}
        >
          <a.icon class="size-[18px] shrink-0 text-ink-2" />
          <span class="min-w-0 flex-1 truncate">{a.label}</span>
          <Switch checked={isQuick(a.id)} label={a.label} onchange={(v) => setQuick(a.id, v)} />
        </div>
      </li>
    {/each}
  </ul>
</div>
