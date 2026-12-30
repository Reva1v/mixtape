<script lang="ts">
  // Nothing open yet (019): the name, «Create a room», and «Join a room» with the field for a
  // pasted invitation. «Join» appears only once the core has read the invitation, and nothing
  // connects before it is pressed.
  import { tick, untrack } from "svelte";
  import { slide } from "svelte/transition";
  import { t } from "$lib/i18n";
  import { springCurve, springs } from "$lib/motion";
  import { shortName, type RoomStore } from "$lib/stores/room.svelte";
  import { InviteCheck, looksLikeInvite, roomUi } from "./panel.svelte";
  import IconPaste from "~icons/solar/clipboard-text-linear";
  import IconLoader from "~icons/lucide/loader-circle";

  let { store, check = new InviteCheck() }: { store: RoomStore; check?: InviteCheck } = $props();

  const id = $props.id();
  const smooth = springCurve(springs.smooth);
  const named = $derived(store.name.trim() !== "");
  let field = $state<HTMLTextAreaElement>();
  let hideNext = $state(false);

  $effect(() => {
    const text = roomUi.text;
    untrack(() => {
      if (text !== check.text) void check.read(text);
    });
  });

  /** The clipboard, on the person's own click only; only an invitation is taken from it. */
  async function paste(onlyInvite: boolean) {
    try {
      const text = await navigator.clipboard.readText();
      if (text && (!onlyInvite || (looksLikeInvite(text) && !roomUi.text))) roomUi.text = text;
    } catch {
      // Not allowed: Ctrl+V in the field still works.
      field?.focus();
    }
  }

  async function openJoin() {
    roomUi.join = !roomUi.join;
    if (!roomUi.join) return;
    await tick();
    field?.focus({ preventScroll: true });
    await paste(true);
  }

  function create() {
    if (store.noticeHidden) void store.create();
    else roomUi.confirm = true;
  }

  function join() {
    if (hideNext) store.hideNotice();
    void store.join(roomUi.text);
  }

  const button =
    "flex h-9 w-full items-center justify-center gap-2 rounded-full px-4 text-[13px] transition disabled:pointer-events-none disabled:opacity-40";
</script>

<label class="block text-[12px] font-medium text-ink-3" for="{id}-name">{t.room.name}</label>
<input
  id="{id}-name"
  type="text"
  autocomplete="off"
  spellcheck="false"
  data-room-name
  data-room-autofocus={store.name ? undefined : ""}
  class="mt-1 h-9 w-full rounded-lg bg-fill-1 px-3 text-[13px] text-ink ring-1 ring-line outline-none placeholder:text-ink-3 focus:ring-white/25"
  placeholder={t.room.namePlaceholder}
  value={store.name}
  oninput={(e) => {
    store.setName(e.currentTarget.value);
    if (e.currentTarget.value !== store.name) e.currentTarget.value = store.name;
  }}
/>

{#if store.error}
  <div transition:slide={smooth}>
    <p class="mt-3 text-[12.5px] leading-snug text-danger wrap-anywhere" role="alert" data-room-error>{store.error}</p>
  </div>
{/if}

<button type="button" class="{button} mt-3 bg-ink font-semibold text-black hover:opacity-90" data-room-create disabled={!named || store.busy !== null} onclick={create}>
  {#if store.busy === "open"}<IconLoader class="size-4 animate-spin" />{/if}{t.room.create}
</button>
<button
  type="button"
  class="{button} mt-2 bg-fill-2 font-medium text-ink hover:bg-fill-3"
  aria-expanded={roomUi.join}
  data-room-join-open
  onclick={openJoin}
>
  {t.room.join}
</button>

{#if roomUi.join}
  <div transition:slide={smooth}>
    <div class="pt-3">
      <label class="block text-[12px] font-medium text-ink-3" for="{id}-invite">{t.room.inviteField}</label>
      <div class="relative mt-1">
        <textarea
          bind:this={field}
          bind:value={roomUi.text}
          id="{id}-invite"
          rows="3"
          spellcheck="false"
          data-room-invite-field
          class="block w-full resize-none rounded-lg bg-fill-1 py-2 pr-10 pl-3 text-[12.5px] leading-snug break-all text-ink ring-1 ring-line outline-none placeholder:break-normal placeholder:text-ink-3 focus:ring-white/25"
          placeholder={t.room.inviteHint}
        ></textarea>
        <button
          type="button"
          aria-label={t.room.paste}
          data-tip={t.room.paste}
          class="absolute top-1.5 right-1.5 grid size-7 place-items-center rounded-md text-ink-2 transition-colors hover:bg-fill-2 hover:text-ink"
          onclick={() => paste(false)}
        >
          <IconPaste class="size-4" />
        </button>
      </div>

      {#if check.error}
        <div transition:slide={smooth}>
          <p class="mt-2 text-[12.5px] leading-snug text-danger wrap-anywhere" role="alert" data-room-invite-error>{check.error}</p>
        </div>
      {/if}
      {#if check.invite}
        <div transition:slide={smooth}>
          <div class="pt-3">
            <p class="text-[13.5px] font-medium text-ink wrap-anywhere" data-room-invites>
              {check.invite.hostName ? t.room.invites(shortName(check.invite.hostName)) : t.room.invitesUnknown}
            </p>
            {#if !store.noticeHidden}
              <p class="mt-2 text-[12.5px] leading-relaxed text-ink-2" data-room-notice>{store.direct && !check.invite.hidden ? t.room.noticeDirect : t.room.notice}</p>
              <label class="mt-2 flex cursor-pointer items-center gap-2 text-[12.5px] text-ink-2">
                <input type="checkbox" class="size-4 accent-white" bind:checked={hideNext} />
                {t.room.noticeHide}
              </label>
            {/if}
            <button type="button" class="{button} mt-3 bg-ink font-semibold text-black hover:opacity-90" data-room-enter disabled={!named || store.busy !== null} onclick={join}>
              {#if store.busy === "join"}<IconLoader class="size-4 animate-spin" />{/if}{t.room.enter}
            </button>
          </div>
        </div>
      {/if}
    </div>
  </div>
{/if}
