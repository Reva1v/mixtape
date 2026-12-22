<script lang="ts">
  // The correction of the output that plays: which headphones, whose profile, how strong.
  import { t } from "$lib/i18n";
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

  const iconClass =
    "grid size-8 shrink-0 place-items-center rounded-md text-ink-2 transition-colors hover:bg-fill-2 hover:text-ink";
  const pill =
    "h-8 shrink-0 rounded-full bg-fill-2 px-3.5 text-[12.5px] font-medium text-ink transition-colors hover:bg-fill-3";
</script>

<div data-eq-headphones class="flex min-h-[52px] flex-wrap items-center gap-x-3 gap-y-2 rounded-lg bg-white/[0.04] py-2 pr-2 pl-3">
  <IconHeadphones class="size-[18px] shrink-0 text-ink-2" />
  <div class="min-w-0 flex-1 basis-[180px]">
    {#if !output}
      <div class="text-[12.5px] leading-snug text-ink-2" data-eq-no-output>{t.eq.noOutput}</div>
    {:else if correction}
      <div class="truncate text-[13px] leading-tight font-medium text-ink" title={correction.profile.model}>
        {correction.profile.model}
      </div>
      <div class="truncate text-[12px] leading-tight text-ink-3" title={t.eq.forOutput(output.name)}>
        {#if correction.profile.author}<span class="text-ink-2">{t.eq.by(correction.profile.author)}</span> · {/if}{t.eq.forOutput(output.name)}
      </div>
    {:else}
      <div class="text-[13px] leading-tight font-medium text-ink">{t.eq.headphones}</div>
      <div class="truncate text-[12px] leading-tight text-ink-3" title={output.name}>{t.eq.forOutput(output.name)}</div>
    {/if}
  </div>

  {#if output && correction}
    <div class="flex shrink-0 items-center gap-2" data-eq-strength>
      <span class="text-[12px] text-ink-3">{t.eq.strength}</span>
      <Slider
        class="w-24 {correction.on ? '' : 'opacity-40'}"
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
      <button type="button" aria-label={t.eq.paste} data-tip={t.eq.paste} data-eq-paste class={iconClass} onclick={() => (eqUi.page = "import")}>
        <IconPaste class="size-[17px]" />
      </button>
      <button type="button" aria-label={t.eq.remove} data-tip={t.eq.remove} data-eq-unlink class={iconClass} onclick={() => store.unlink()}>
        <IconRemove class="size-[17px]" />
      </button>
    </div>
  {:else}
    <button type="button" aria-label={t.eq.paste} data-tip={t.eq.paste} data-eq-paste class={iconClass} onclick={() => (eqUi.page = "import")}>
      <IconPaste class="size-[17px]" />
    </button>
    {#if output}
      <button type="button" data-eq-choose class={pill} onclick={() => (eqUi.page = "picker")}>{t.eq.choose}</button>
    {/if}
  {/if}
</div>
