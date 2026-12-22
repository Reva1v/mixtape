<script lang="ts">
  // Ready and own presets as chips (spec 018, US2). Own ones are renamed and deleted from
  // their context menu (right click or the menu key).
  import { t } from "$lib/i18n";
  import { fadeSpring } from "$lib/motion";
  import { menu, prompt, toasts } from "$lib/stores/overlay.svelte";
  import { eq, type EqStore } from "$lib/stores/eq.svelte";
  import type { EqPreset } from "$lib/ipc/bindings/EqPreset";
  import { presetMenu } from "./presetMenu";
  import IconSave from "~icons/solar/add-circle-linear";

  let {
    store = eq,
    full = false,
  }: {
    store?: EqStore;
    /** Every row at its height, for a page that scrolls as a whole. */
    full?: boolean;
  } = $props();

  const settings = $derived(store.settings);

  async function save() {
    const name = await prompt.ask(t.eq.name);
    if (name !== null && !store.savePreset(name)) toasts.push(t.eq.badName, "error");
  }
</script>

{#snippet chip(preset: EqPreset, name: string)}
  {@const on = settings.preset === preset.id}
  <button
    type="button"
    aria-pressed={on}
    data-preset={preset.id}
    class="h-7 max-w-full shrink-0 truncate rounded-full px-3 text-[12.5px] font-medium transition-colors duration-200
      {on ? 'bg-ink text-black' : 'bg-fill-1 text-ink-2 hover:bg-fill-3 hover:text-ink'}"
    onclick={() => store.pickPreset(preset.id)}
    oncontextmenu={(e) => {
      const items = presetMenu(store, preset);
      if (!items) return;
      e.preventDefault();
      const r = e.currentTarget.getBoundingClientRect();
      menu.show(items, e.clientX || r.left, e.clientY || r.bottom + 4);
    }}
  >
    {name}
  </button>
{/snippet}

<div
  role="group"
  aria-label={t.eq.presets}
  class="flex flex-wrap gap-1.5 {full ? '' : 'max-h-[66px] overflow-y-auto'}"
>
  {#each store.builtin as p (p.id)}
    {@render chip(p, t.eq.presetNames[p.id] ?? p.name)}
  {/each}
  {#each settings.ownPresets as p (p.id)}
    {@render chip(p, p.name)}
  {/each}
  {#if settings.preset === null}
    <span transition:fadeSpring data-eq-custom class="flex h-7 shrink-0 items-center rounded-full bg-ink px-3 text-[12.5px] font-medium text-black">
      {t.eq.custom}
    </span>
    <button
      transition:fadeSpring
      type="button"
      data-eq-save
      class="flex h-7 shrink-0 items-center gap-1.5 rounded-full pr-3 pl-2.5 text-[12.5px] font-medium text-ink-2 ring-1 ring-line transition-colors ring-inset hover:bg-fill-2 hover:text-ink"
      onclick={save}
    >
      <IconSave class="size-4" />{t.eq.save}
    </button>
  {/if}
</div>
