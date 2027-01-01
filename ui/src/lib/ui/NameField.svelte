<script lang="ts">
  // The name others see (specs/025): a line with «Change», and a field in the same box once it is
  // pressed or while there is no name at all. Nothing moves between the two.
  import { tick } from "svelte";
  import { t } from "$lib/i18n";
  import { clampName } from "$lib/stores/room.svelte";

  let {
    name,
    placeholder,
    onname,
    autofocus = false,
  }: { name: string; placeholder: string; onname: (name: string) => void; autofocus?: boolean } = $props();

  const id = $props.id();
  // svelte-ignore state_referenced_locally
  let editing = $state(name === "");
  let draft = $state("");
  let field = $state<HTMLInputElement>();

  async function edit() {
    draft = name;
    editing = true;
    await tick();
    field?.focus({ preventScroll: true });
    field?.select();
  }
  const done = () => (editing = name === "");
</script>

<label class="block text-[12px] font-medium text-ink-3" for={editing ? `${id}-name` : undefined}>{t.room.name}</label>
{#if editing}
  <input
    bind:this={field}
    id="{id}-name"
    type="text"
    autocomplete="off"
    spellcheck="false"
    data-room-name
    data-room-autofocus={autofocus && !name ? "" : undefined}
    class="mt-1 block h-9 w-full rounded-lg bg-fill-1 px-3 text-[13px] text-ink ring-1 ring-line outline-none placeholder:text-ink-3 focus:ring-white/25"
    {placeholder}
    bind:value={draft}
    oninput={() => {
      draft = clampName(draft);
      onname(draft);
    }}
    onblur={done}
    onkeydown={(e) => {
      if (e.key !== "Enter" && e.key !== "Escape") return;
      e.stopPropagation();
      done();
    }}
  />
{:else}
  <div class="mt-1 flex h-9 items-center gap-2 rounded-lg bg-fill-1 pr-1 pl-3 ring-1 ring-line" data-room-name>
    <span class="min-w-0 flex-1 truncate text-[13px] text-ink">{name}</span>
    <button type="button" class="h-7 shrink-0 rounded-md px-2.5 text-[12.5px] font-medium text-ink-2 transition-colors hover:bg-fill-2 hover:text-ink" data-name-edit onclick={edit}>
      {t.room.rename}
    </button>
  </div>
{/if}
