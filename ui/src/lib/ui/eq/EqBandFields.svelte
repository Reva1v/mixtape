<script lang="ts">
  // The selected dot as ordinary form controls (spec 018, US5.3): everything the pointer does
  // to it can be done here with Tab and the keyboard.
  import { t } from "$lib/i18n";
  import { locale } from "$lib/i18n/locale.svelte";
  import { eq, type EqStore } from "$lib/stores/eq.svelte";
  import { dotName, MAX_CURVE_BANDS, roundDb, roundHz, roundQ, setField } from "$lib/eq/edit";
  import type { BandKind } from "$lib/ipc/bindings/BandKind";
  import type { EqBand } from "$lib/ipc/bindings/EqBand";
  import { fieldEdit, type NumberField } from "./fieldEdit";
  import Select from "../Select.svelte";
  import Switch from "../Switch.svelte";
  import IconDelete from "~icons/solar/trash-bin-minimalistic-linear";
  import IconAdd from "~icons/lucide/plus";

  let { store = eq }: { store?: EqStore } = $props();

  const curve = $derived(store.settings.curve);
  const index = $derived(Math.min(store.selected ?? 0, curve.length - 1));
  const band = $derived(curve[index]);
  const full = $derived(curve.length >= MAX_CURVE_BANDS);
  const kinds = $derived(
    (["peak", "lowShelf", "highShelf"] as const).map((id) => ({ id, label: t.eq.kinds[id] })),
  );
  const number = (v: number) => v.toLocaleString(locale.tag, { maximumFractionDigits: 2, useGrouping: false });
  const shown = (b: EqBand, field: "hz" | "gainDb" | "q") =>
    number(field === "hz" ? roundHz(b.hz) : field === "gainDb" ? roundDb(b.gainDb) : roundQ(b.q));

  const typed = $derived(fieldEdit(store, () => index));
  /** Rubbish keeps the old value, so the field is written back either way. */
  function change(field: NumberField, input: HTMLInputElement) {
    typed.change(field, input.value);
    if (band) input.value = shown(band, field);
  }

  const inputClass =
    "tnum h-8 rounded-md bg-fill-1 px-2.5 text-[12.5px] text-ink ring-1 ring-line outline-none transition-colors hover:bg-fill-2 focus:bg-fill-2 focus:ring-white/30";
</script>

{#snippet field(label: string, name: "hz" | "gainDb" | "q", width: string)}
  <label class="flex flex-col gap-1">
    <span class="text-[11.5px] text-ink-3">{label}</span>
    <input
      type="text"
      inputmode="decimal"
      data-field={name}
      autocomplete="off"
      spellcheck="false"
      class="{inputClass} {width}"
      value={shown(band, name)}
      onfocus={(e) => e.currentTarget.value === shown(band, name) && typed.focus()}
      oninput={typed.input}
      onchange={(e) => change(name, e.currentTarget)}
    />
  </label>
{/snippet}

<div data-eq-fields class="flex flex-wrap items-end gap-x-2.5 gap-y-2" role="group" aria-label={band ? dotName(band, index, { ...t.eq, tag: locale.tag }) : t.eq.add}>
  {#if band}
    <div class="flex flex-col gap-1">
      <span class="text-[11.5px] text-ink-3" aria-hidden="true">{t.eq.type}</span>
      <Select
        value={band.kind}
        options={kinds}
        label={t.eq.type}
        class="w-[136px] justify-between"
        onchange={(kind: BandKind) => {
          store.commit();
          store.edit((s) => setField(s, index, "kind", kind));
        }}
      />
    </div>
    {@render field(t.eq.freqField, "hz", "w-[84px]")}
    {@render field(t.eq.gainField, "gainDb", "w-[68px]")}
    {@render field(t.eq.qField, "q", "w-[64px]")}
    <div class="flex flex-col items-start gap-1">
      <span class="text-[11.5px] text-ink-3" aria-hidden="true">{t.eq.enabled}</span>
      <div class="flex h-8 items-center">
        <Switch
          checked={band.on}
          label={t.eq.enabled}
          onchange={(on) => {
            store.commit();
            store.edit((s) => setField(s, index, "on", on));
          }}
        />
      </div>
    </div>
    <button
      type="button"
      aria-label={t.eq.delete}
      data-tip={t.eq.delete}
      data-eq-delete
      class="grid size-8 place-items-center rounded-md text-ink-2 transition-colors hover:bg-fill-2 hover:text-danger"
      onclick={() => store.removeBand(index)}
    >
      <IconDelete class="size-[17px]" />
    </button>
  {/if}
  <!-- A wrapper, so the tooltip still answers over the disabled button. -->
  <span class="ml-auto" data-tip={full ? t.eq.full : t.eq.add}>
    <button
      type="button"
      aria-label={t.eq.add}
      data-eq-add
      disabled={full}
      class="grid size-8 place-items-center rounded-full bg-fill-2 text-ink transition duration-200 hover:bg-fill-3 disabled:opacity-35 disabled:hover:bg-fill-2"
      onclick={() => store.addBand()}
    >
      <IconAdd class="size-[18px]" />
    </button>
  </span>
</div>
