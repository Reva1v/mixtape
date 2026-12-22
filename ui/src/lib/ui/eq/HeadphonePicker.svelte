<script lang="ts">
  // Search the bundled OPRA database and take a profile (spec 018, US6). Every profile names its
  // author above everything else; OPRA is credited below (CC BY-SA 4.0).
  import { onDestroy, onMount, untrack } from "svelte";
  import { t } from "$lib/i18n";
  import { toasts } from "$lib/stores/overlay.svelte";
  import { fadeSpring } from "$lib/motion";
  import { eq, type EqStore } from "$lib/stores/eq.svelte";
  import { eqCreditOpen } from "$lib/ipc/eq";
  import opra from "../../../assets/opra.png";
  import { linkHost, modelTitle, Picker } from "./picker.svelte";
  import { eqUi } from "./panel.svelte";
  import IconSearch from "~icons/solar/magnifier-linear";
  import IconBack from "~icons/solar/alt-arrow-left-linear";
  import IconNext from "~icons/solar/alt-arrow-right-linear";
  import IconLink from "~icons/solar/link-linear";
  import IconPaste from "~icons/solar/clipboard-text-linear";

  let { store = eq, picker = new Picker() }: { store?: EqStore; picker?: Picker } = $props();

  /** The field or the back button of the view just drawn takes the focus its predecessor lost. */
  const focus = (el: HTMLElement) => el.focus({ preventScroll: true });

  onMount(() => {
    if (eqUi.query) untrack(() => picker.type(eqUi.query, true));
  });
  onDestroy(() => picker.destroy());

  function take(i: number) {
    const profile = picker.profiles?.[i];
    if (!picker.model || !profile) return;
    if (!store.link({ id: picker.model.id, name: modelTitle(picker.model) }, profile)) return;
    eqUi.page = "main";
  }

  async function copyLink(link: string) {
    try {
      await navigator.clipboard.writeText(link);
      toasts.push(t.eq.copied);
    } catch {
      toasts.push(t.share.copyFailed, "error");
    }
  }

  const credit = (what: "opra" | "license") => void eqCreditOpen(what).catch(() => {});
  const rowClass =
    "flex w-full items-center gap-3 rounded-md px-2.5 py-2 text-left transition-colors hover:bg-fill-2";
</script>

<div data-eq-picker class="flex h-full min-h-0 flex-col gap-2.5">
  {#if picker.model}
    <div in:fadeSpring class="flex items-center gap-2">
      <button
        type="button"
        aria-label={t.nav.back}
        data-tip={t.nav.back}
        data-eq-picker-back
        class="grid size-8 shrink-0 place-items-center rounded-full text-ink-2 transition-colors hover:bg-fill-2 hover:text-ink"
        onclick={() => picker.back()}
        {@attach focus}
      >
        <IconBack class="size-[18px]" />
      </button>
      <div class="min-w-0 flex-1 truncate text-[14px] font-semibold text-ink">{modelTitle(picker.model)}</div>
    </div>
    <p in:fadeSpring class="text-[12px] leading-snug text-ink-3">{t.eq.variesHint}</p>
  {:else}
    <div in:fadeSpring class="flex items-center gap-2">
      <button
        type="button"
        aria-label={t.nav.back}
        data-tip={t.nav.back}
        data-eq-picker-back
        class="grid size-8 shrink-0 place-items-center rounded-full text-ink-2 transition-colors hover:bg-fill-2 hover:text-ink"
        onclick={() => (eqUi.page = "main")}
      >
        <IconBack class="size-[18px]" />
      </button>
      <label class="flex h-9 flex-1 items-center gap-2 rounded-md bg-fill-1 px-2.5 ring-1 ring-line transition-colors focus-within:bg-fill-2 focus-within:ring-white/25">
        <IconSearch class="size-4 shrink-0 text-ink-3" />
        <input
          {@attach focus}
          type="search"
          aria-label={t.eq.headphones}
          placeholder={t.eq.search}
          autocomplete="off"
          spellcheck="false"
          class="min-w-0 flex-1 bg-transparent text-[13px] text-ink outline-none placeholder:text-ink-3 [&::-webkit-search-cancel-button]:hidden"
          value={picker.query}
          oninput={(e) => picker.type(e.currentTarget.value)}
          onkeydown={(e) => {
            if (e.key === "Enter") picker.type(e.currentTarget.value, true);
          }}
        />
      </label>
      <button
        type="button"
        aria-label={t.eq.paste}
        data-tip={t.eq.paste}
        data-eq-paste
        class="grid size-9 shrink-0 place-items-center rounded-md text-ink-2 transition-colors hover:bg-fill-2 hover:text-ink"
        onclick={() => (eqUi.page = "import")}
      >
        <IconPaste class="size-[17px]" />
      </button>
    </div>
  {/if}

  <div class="-mx-1 min-h-0 flex-1 overflow-y-auto px-1" data-eq-results aria-live="polite">
    {#if picker.model}
      {#if picker.profiles === null}
        {#each [0, 1, 2] as i (i)}
          <div class="animate-pulse mb-1.5 h-12 rounded-md bg-fill-1" data-eq-loading></div>
        {/each}
      {:else if picker.profilesFailed}
        <div in:fadeSpring class="py-6 text-center text-[13px] text-ink-2" data-eq-failed>{t.eq.searchFailed}</div>
      {:else}
        {#each picker.profiles as p, i (p.id)}
          {@const host = linkHost(p.link)}
          <div in:fadeSpring class="group flex items-center gap-1">
            <button type="button" data-eq-profile class="{rowClass} min-w-0 flex-1" onclick={() => take(i)}>
              <span class="min-w-0 flex-1">
                <span class="block truncate text-[14.5px] leading-tight font-semibold text-ink">{p.author}</span>
                <span class="mt-0.5 block truncate text-[12px] text-ink-3">
                  {p.details}{p.details && host ? " · " : ""}{host ?? ""}
                </span>
              </span>
              <IconNext class="size-4 shrink-0 text-ink-3" />
            </button>
            {#if host && p.link}
              {@const link = p.link}
              <button
                type="button"
                aria-label={t.eq.copyLink}
                data-tip={t.eq.copyLink}
                data-eq-link
                class="grid size-8 shrink-0 place-items-center rounded-md text-ink-3 transition-colors hover:bg-fill-2 hover:text-ink"
                onclick={() => copyLink(link)}
              >
                <IconLink class="size-4" />
              </button>
            {:else}
              <span class="size-8 shrink-0"></span>
            {/if}
          </div>
        {/each}
      {/if}
    {:else if picker.phase === "idle"}
      <div in:fadeSpring class="grid h-full place-items-center px-6 text-center text-[13px] text-ink-3" data-eq-hint>{t.eq.search}</div>
    {:else if picker.phase === "loading" && !picker.models.length}
      {#each [0, 1, 2, 3] as i (i)}
        <div class="animate-pulse mb-1.5 h-11 rounded-md bg-fill-1" data-eq-loading></div>
      {/each}
    {:else if picker.phase === "none" || picker.phase === "error"}
      <div in:fadeSpring class="flex h-full flex-col items-center justify-center gap-3 px-6 text-center" data-eq-nothing>
        <div class="text-[13px] text-ink-2">{picker.phase === "none" ? t.eq.nothing : t.eq.searchFailed}</div>
        <button
          type="button"
          class="h-8 rounded-full bg-fill-2 px-3.5 text-[12.5px] font-medium text-ink transition-colors hover:bg-fill-3"
          onclick={() => (eqUi.page = "import")}
        >
          {t.eq.paste}
        </button>
      </div>
    {:else}
      {#each picker.models as m (m.id)}
        <button in:fadeSpring type="button" data-eq-model class={rowClass} onclick={() => picker.open(m)}>
          <span class="min-w-0 flex-1 truncate text-[13.5px] font-medium text-ink">{modelTitle(m)}</span>
          <span class="shrink-0 text-[12px] text-ink-3">{t.eq.profiles(m.profiles)}</span>
          <IconNext class="size-4 shrink-0 text-ink-3" />
        </button>
      {/each}
    {/if}
  </div>

  <footer data-eq-credit class="flex items-center gap-3 border-t border-line pt-2.5">
    <!-- Black artwork on a transparent ground; the app is dark, so it is turned white. -->
    <img src={opra} alt="OPRA" class="h-6 w-auto shrink-0 opacity-90 invert" />
    <p class="min-w-0 flex-1 text-[11.5px] leading-snug text-ink-3">{t.eq.opra}</p>
    <div class="flex shrink-0 flex-col items-end text-[11.5px]">
      <button type="button" data-eq-opra class="text-ink-2 underline-offset-2 hover:text-ink hover:underline" onclick={() => credit("opra")}>
        {t.eq.opraLink}
      </button>
      <button type="button" data-eq-licence class="text-ink-2 underline-offset-2 hover:text-ink hover:underline" onclick={() => credit("license")}>
        {t.eq.licence}
      </button>
    </div>
  </footer>
</div>
