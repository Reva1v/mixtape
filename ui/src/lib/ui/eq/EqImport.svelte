<script lang="ts">
  // Paste a profile in the AutoEq / squig.link format (spec 018, US7).
  import { onMount } from "svelte";
  import { t } from "$lib/i18n";
  import { eqTextParse } from "$lib/ipc/eq";
  import { eq, type EqStore } from "$lib/stores/eq.svelte";
  import { importProfile, type ImportResult, type ImportTarget } from "./importing";
  import { eqUi } from "./panel.svelte";
  import IconBack from "~icons/solar/alt-arrow-left-linear";

  let {
    store = eq,
    text = "",
    result = null,
  }: { store?: EqStore; text?: string; result?: ImportResult | null } = $props();

  // svelte-ignore state_referenced_locally
  let value = $state(text);
  // svelte-ignore state_referenced_locally
  let outcome = $state.raw(result);
  let busy = $state(false);
  let area = $state<HTMLTextAreaElement>();

  onMount(() => area?.focus({ preventScroll: true }));

  async function apply(target: ImportTarget) {
    busy = true;
    const answer = await importProfile(value, target, { parse: eqTextParse, store, name: t.eq.pasted });
    busy = false;
    outcome = answer;
    // All understood and all taken: nothing to read here, back to the curve.
    if (answer.kind === "done" && !answer.skipped.length && !answer.cut) eqUi.page = "main";
  }

  const empty = $derived(!value.trim());
  const action =
    "h-9 shrink-0 rounded-full px-4 text-[13px] font-medium transition duration-200 disabled:opacity-40";
</script>

<div data-eq-import class="flex h-full min-h-0 flex-col gap-2.5">
  <div class="flex items-center gap-2">
    <button
      type="button"
      aria-label={t.nav.back}
      data-tip={t.nav.back}
      class="grid size-8 shrink-0 place-items-center rounded-full text-ink-2 transition-colors hover:bg-fill-2 hover:text-ink"
      onclick={() => (eqUi.page = "main")}
    >
      <IconBack class="size-[18px]" />
    </button>
    <div class="min-w-0 flex-1 truncate text-[14px] font-semibold text-ink">{t.eq.paste}</div>
  </div>

  <textarea
    bind:this={area}
    bind:value
    aria-label={t.eq.pasteHint}
    placeholder={t.eq.pasteHint}
    spellcheck="false"
    class="min-h-24 flex-1 resize-none rounded-lg bg-fill-1 p-3 font-mono text-[12px] leading-relaxed text-ink ring-1 ring-line outline-none transition-colors placeholder:font-sans placeholder:text-[13px] placeholder:text-ink-3 focus:bg-fill-2 focus:ring-white/25"
    oninput={() => (outcome = null)}
  ></textarea>

  <div aria-live="polite" data-eq-outcome class="text-[12.5px] leading-snug">
    {#if outcome?.kind === "bad"}
      <span class="text-danger">{t.eq.badText}</span>
    {:else if outcome?.kind === "error"}
      <span class="text-danger">{outcome.message}</span>
    {:else if outcome?.kind === "noOutput"}
      <span class="text-ink-2">{t.eq.noOutput}</span>
    {:else if outcome?.kind === "done"}
      <div class="text-ink">{t.common.ok}</div>
      {#if outcome.skipped.length}<div class="text-ink-2">{t.eq.skipped(outcome.skipped.join(", "))}</div>{/if}
      {#if outcome.cut}<div class="text-ink-2">{t.eq.full}</div>{/if}
    {/if}
  </div>

  <div class="flex flex-wrap items-center justify-end gap-2">
    {#if !store.output}<span class="mr-auto min-w-0 text-[12px] leading-snug text-ink-3" data-eq-no-output>{t.eq.noOutput}</span>{/if}
    <button
      type="button"
      data-eq-as-correction
      disabled={empty || busy || !store.output}
      class="{action} bg-fill-2 text-ink hover:bg-fill-3 disabled:hover:bg-fill-2"
      onclick={() => apply("correction")}
    >
      {t.eq.asCorrection}
    </button>
    <button
      type="button"
      data-eq-as-curve
      disabled={empty || busy || !store.ready}
      class="{action} bg-ink font-semibold text-black hover:bg-[#dcdcdc] disabled:hover:bg-ink"
      onclick={() => apply("curve")}
    >
      {t.eq.asCurve}
    </button>
  </div>
</div>
