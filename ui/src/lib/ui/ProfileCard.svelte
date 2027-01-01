<script lang="ts">
  // The nickname and the picture of this device (specs/025), first in Settings.
  import { t } from "$lib/i18n";
  import { squarePicture } from "$lib/picture";
  import { toasts } from "$lib/stores/overlay.svelte";
  import { profile } from "$lib/stores/profile.svelte";
  import NameField from "./NameField.svelte";

  void profile.load();

  let picker = $state<HTMLInputElement>();
  let failed = $state<string>();
  const picture = $derived(profile.picture === failed ? undefined : profile.picture);

  async function pick(e: Event & { currentTarget: HTMLInputElement }) {
    const input = e.currentTarget;
    const file = input.files?.[0];
    // The same file may be picked again.
    input.value = "";
    if (!file) return;
    try {
      await profile.setPicture(await squarePicture(file));
    } catch {
      toasts.push(t.settings.profile.badPicture, "error");
    }
  }

  const button = "h-9 shrink-0 rounded-full px-4 text-[13px] font-medium transition-colors";
</script>

<section class="mb-8" data-profile>
  <h2 class="mb-3 text-[13px] font-semibold tracking-wide text-ink-3 uppercase">{t.settings.profile.title}</h2>
  <div class="flex flex-wrap items-center gap-x-5 gap-y-3 rounded-lg bg-white/[0.04] px-5 py-4">
    <button
      type="button"
      class="grid size-[72px] shrink-0 place-items-center overflow-hidden rounded-full bg-fill-3 text-[26px] font-semibold transition-opacity hover:opacity-80"
      aria-label={t.settings.profile.picture}
      title={t.settings.profile.picture}
      onclick={() => picker?.click()}
    >
      {#if picture}
        <img src={picture} alt="" class="size-full object-cover" draggable="false" onerror={() => (failed = picture)} />
      {:else}
        {(profile.name || "M").slice(0, 1).toUpperCase()}
      {/if}
    </button>
    <div class="min-w-0 flex-1 basis-[240px]">
      <div class="max-w-[320px]"><NameField name={profile.name} placeholder={profile.accountName || t.room.namePlaceholder} onname={(name) => void profile.setName(name)} /></div>
      <div class="mt-1.5 text-[12.5px] leading-snug text-ink-3">{t.settings.profile.hint}</div>
    </div>
    <div class="ml-auto flex shrink-0 items-center gap-2">
      <!-- Its room stays when there is nothing to give back. -->
      <button type="button" class="{button} text-ink-2 hover:bg-fill-2 hover:text-ink" class:invisible={!profile.changed} data-profile-reset onclick={() => profile.reset()}>
        {profile.accountName ? t.settings.profile.reset : t.settings.profile.resetPlain}
      </button>
      <button type="button" class="{button} bg-fill-2 text-ink hover:bg-fill-3" data-profile-picture onclick={() => picker?.click()}>{t.settings.profile.picture}</button>
    </div>
    <input bind:this={picker} type="file" accept="image/*" class="hidden" onchange={pick} />
  </div>
</section>
