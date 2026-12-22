<script lang="ts">
  // The correction of the output that plays: which headphones, whose profile, how strong.
  import { t } from "$lib/i18n";
  import { fadeSpring } from "$lib/motion";
  import { eq, type EqStore } from "$lib/stores/eq.svelte";
  import Slider from "../Slider.svelte";
  import Switch from "../Switch.svelte";
  import { eqUi } from "./panel.svelte";
  import IconHeadphones from "~icons/solar/headphones-round-linear";
  import IconPaste from "~icons/solar/clipboard-text-linear";
  import IconChange from "~icons/solar/magnifier-linear";
  import IconRemove from "~icons/solar/trash-bin-minimalistic-linear";

  let { store = eq }: { store?: EqStore } = $props();

  const output = $derived(store.output);
  const correction = $derived(store.correction);
  const percent = $derived(correction ? Math.round(correction.strength * 100) : 0);

  const rowClass = "flex flex-wrap items-center gap-x-3 gap-y-2 py-2 pr-2 pl-3";
  const iconClass =
    "grid size-8 shrink-0 place-items-center rounded-md text-ink-2 transition-colors hover:bg-fill-2 hover:text-ink";
  const pill =
    "h-8 shrink-0 rounded-full bg-fill-2 px-3.5 text-[12.5px] font-medium text-ink transition-colors hover:bg-fill-3";
</script>

{#snippet head(title: string, author: string | null, name: string)}
  <IconHeadphones class="size-[18px] shrink-0 text-ink-2" />
  <div class="min-w-0 flex-1 basis-[180px]">
    <div class="truncate text-[13px] leading-tight text-ink" {title}>
      <span class="font-medium">{title}</span>
      {#if author}<span class="text-[12px] text-ink-2">{" · " + t.eq.by(author)}</span>{/if}
    </div>
    <div class="mt-0.5 truncate text-[12px] leading-tight text-ink-3" title={name}>{t.eq.forOutput(name)}</div>
  </div>
{/snippet}

<!-- One cell for every state, so one fades into the next in the same place. -->
<div data-eq-headphones class="grid min-h-[52px] grid-cols-[minmax(0,1fr)] rounded-lg bg-white/[0.04] *:col-start-1 *:row-start-1">
  {#if output && correction}
    <div transition:fadeSpring class={rowClass}>
      {@render head(correction.profile.model, correction.profile.author, output.name)}
      <div class="flex shrink-0 items-center gap-2" data-eq-strength data-tip={t.eq.strength}>
        <Slider
          class="w-24 transition-opacity duration-200 {correction.on ? '' : 'opacity-40'}"
          label={t.eq.strength}
          value={correction.strength}
          valueText="{percent}%"
          wheelStep={0.05}
          oninput={(v) => store.setStrength(Math.round(v * 100) / 100, { commit: false })}
          onchange={(v) => store.setStrength(Math.round(v * 100) / 100)}
        />
        <span class="tnum w-9 text-right text-[12px] text-ink-2">{percent}%</span>
      </div>
      <Switch checked={correction.on} label={t.eq.correctionOn} onchange={(on) => store.setCorrectionOn(on)} />
      <div class="flex shrink-0 items-center">
        <button type="button" aria-label={t.eq.choose} data-tip={t.eq.choose} data-eq-choose class={iconClass} onclick={() => (eqUi.page = "picker")}>
          <IconChange class="size-[17px]" />
        </button>
        <button type="button" aria-label={t.eq.remove} data-tip={t.eq.remove} data-eq-unlink class={iconClass} onclick={() => store.unlink()}>
          <IconRemove class="size-[17px]" />
        </button>
      </div>
    </div>
  {:else}
    <div transition:fadeSpring class={rowClass}>
      {#if output}
        {@render head(t.eq.headphones, null, output.name)}
      {:else}
        <IconHeadphones class="size-[18px] shrink-0 text-ink-2" />
        <div class="min-w-0 flex-1 basis-[180px] text-[12.5px] leading-snug text-ink-2" data-eq-no-output>{t.eq.noOutput}</div>
      {/if}
      <button type="button" aria-label={t.eq.paste} data-tip={t.eq.paste} data-eq-paste class={iconClass} onclick={() => (eqUi.page = "import")}>
        <IconPaste class="size-[17px]" />
      </button>
      {#if output}
        <button type="button" data-eq-choose class={pill} onclick={() => (eqUi.page = "picker")}>{t.eq.choose}</button>
      {/if}
    </div>
  {/if}
</div>
