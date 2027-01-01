<script lang="ts">
  // The room panel (019): floating and non-modal in the equalizer's place above the player bar,
  // with the same movement, also over the full-screen player. One page per state of the room;
  // the old page folds away while the new one unfolds, so the panel's height never jumps.
  import { onMount, tick } from "svelte";
  import { fade, slide } from "svelte/transition";
  import { t } from "$lib/i18n";
  import { rise, springCurve, springs } from "$lib/motion";
  import { escapeLayer } from "$lib/stores/escape";
  import { layout } from "$lib/stores/layout.svelte";
  import { toasts } from "$lib/stores/overlay.svelte";
  import { room, shortName, type RoomStore } from "$lib/stores/room.svelte";
  import { inviteQr, resetRoomUi, roomUi, type InviteQr } from "./panel.svelte";
  import RoomMembers from "./RoomMembers.svelte";
  import RoomStart from "./RoomStart.svelte";
  import IconClose from "~icons/solar/close-circle-linear";
  import IconCopy from "~icons/solar/copy-linear";
  import IconLoader from "~icons/lucide/loader-circle";

  let { store = room, qr = inviteQr }: { store?: RoomStore; qr?: InviteQr } = $props();

  const titleId = $props.id();
  const smooth = springCurve(springs.smooth);
  const view = $derived(store.view);

  const page = $derived.by(() => {
    switch (store.phase) {
      case "hosting":
        return "host";
      case "following":
      case "reconnecting":
        return "guest";
      case "opening":
      case "connecting":
      case "waiting":
        return "pending";
    }
    if (store.ended) return "ended";
    return roomUi.confirm ? "confirm" : "start";
  });
  const hostName = $derived(view.hostName ? shortName(view.hostName) : "");

  let root = $state<HTMLDivElement>();

  // Focus moves into the panel and back to where it came from on close.
  onMount(() => {
    const opener = document.activeElement as HTMLElement | null;
    void tick().then(() => (root?.querySelector<HTMLElement>("[data-room-autofocus]") ?? root)?.focus({ preventScroll: true }));
    return () => {
      const at = document.activeElement;
      if (at === document.body || root?.contains(at)) opener?.focus?.({ preventScroll: true });
      resetRoomUi();
      qr.shown = false;
    };
  });
  // A new room, or none: the old code goes.
  $effect(() => qr.follow(view.invite));
  // Once in a room the pasted invitation is spent; a join that failed keeps it for another try.
  $effect(() => {
    if (page === "host" || page === "guest") resetRoomUi();
  });
  // The page that held the focus folds away: the focus stays in the panel.
  $effect(() => {
    void page;
    void tick().then(() => {
      if (document.activeElement === document.body) root?.focus({ preventScroll: true });
    });
  });

  // On top again when the full-screen player opens under it, so Esc takes the panel first.
  $effect(() => {
    void layout.fullscreen;
    let off: (() => void) | undefined;
    let gone = false;
    queueMicrotask(() => {
      if (!gone)
        off = escapeLayer(() => {
          if (roomUi.confirm) roomUi.confirm = false;
          else store.open = false;
        });
    });
    return () => {
      gone = true;
      off?.();
    };
  });

  async function copyInvite() {
    try {
      await navigator.clipboard.writeText(view.invite ?? "");
      toasts.push(t.room.copied);
    } catch {
      toasts.push(t.room.copyFailed, "error");
    }
  }

  function confirm(hide: boolean) {
    if (hide) store.hideNotice();
    roomUi.confirm = false;
    void store.create();
  }
  let hideNext = $state(false);

  const primary =
    "flex h-9 items-center justify-center gap-2 rounded-full bg-ink px-4 text-[13px] font-semibold text-black transition-opacity hover:opacity-90 disabled:pointer-events-none disabled:opacity-40";
  const secondary =
    "flex h-9 items-center justify-center gap-2 rounded-full bg-fill-2 px-4 text-[13px] font-medium text-ink transition-colors hover:bg-fill-3 disabled:pointer-events-none disabled:opacity-40";
</script>

<!-- One of two, side by side: the first is «off». -->
{#snippet choice(label: string, now: boolean, off: string, on: string, pick: (v: boolean) => void, name: string)}
  <div class="mt-3 flex flex-wrap items-center gap-x-3 gap-y-2" data-room-choice={name}>
    <span class="text-[13px] text-ink-2">{label}</span>
    <div class="ml-auto flex gap-1 rounded-full bg-fill-1 p-1 ring-1 ring-line" role="group" aria-label={label}>
      {#each [false, true] as value (value)}
        <button
          type="button"
          aria-pressed={now === value}
          class="h-7 rounded-full px-3 text-[12.5px] font-medium transition-colors
            {now === value ? 'bg-ink text-black' : 'text-ink-2 hover:bg-fill-2 hover:text-ink'}"
          onclick={() => pick(value)}
        >
          {value ? on : off}
        </button>
      {/each}
    </div>
  </div>
{/snippet}

{#snippet troubles()}
  {#if view.unavailable}
    <div transition:slide={smooth}>
      <p class="mb-3 rounded-lg bg-fill-2 px-3 py-2 text-[12.5px] leading-snug text-ink-2" role="status" data-room-unavailable>
        {t.room.unavailable}
      </p>
    </div>
  {/if}
  {#if view.unsynced}
    <div transition:slide={smooth}>
      <p class="mb-3 rounded-lg bg-fill-2 px-3 py-2 text-[12.5px] leading-snug text-ink-2" role="status" data-room-unsynced>
        {t.room.unsynced}
        <span class="block text-[11.5px] text-ink-3">{t.room.unsyncedHint}</span>
      </p>
    </div>
  {/if}
{/snippet}

<div
  bind:this={root}
  role="dialog"
  aria-labelledby={titleId}
  tabindex="-1"
  data-room-panel
  data-page={page}
  class="above-bar fixed right-(--gap) z-[45] flex w-[360px] max-w-[calc(100vw-2*var(--gap))] flex-col rounded-xl bg-raised shadow-pop ring-1 ring-line outline-none"
  transition:rise={{ y: 12 }}
>
  <header class="flex shrink-0 items-center gap-3 px-4 pt-3 pb-2.5">
    <h2 id={titleId} class="min-w-0 truncate text-[15px] font-semibold text-ink">{t.room.title}</h2>
    <button
      type="button"
      aria-label={t.room.close}
      data-tip={t.room.close}
      data-room-close
      class="ml-auto grid size-8 shrink-0 place-items-center rounded-md text-ink-2 transition duration-200 hover:bg-fill-2 hover:text-ink"
      onclick={() => (store.open = false)}
    >
      <IconClose class="size-[19px]" />
    </button>
  </header>

  <div class="min-h-0 overflow-y-auto">
    {#key page}
      <div transition:slide={smooth}>
        <div class="px-4 pb-4">
          {#if page === "start"}
            <RoomStart {store} />
          {:else if page === "confirm"}
            <p class="text-[13px] leading-relaxed text-ink-2" data-room-notice>{store.direct ? t.room.noticeDirect : t.room.notice}</p>
            <p class="mt-2 text-[13px] leading-relaxed text-ink">{t.room.noticeHost}</p>
            <label class="mt-3 flex cursor-pointer items-center gap-2 text-[12.5px] text-ink-2">
              <input type="checkbox" class="size-4 accent-white" bind:checked={hideNext} />
              {t.room.noticeHide}
            </label>
            <div class="mt-4 flex justify-end gap-2">
              <button type="button" class={secondary} onclick={() => (roomUi.confirm = false)}>{t.room.back}</button>
              <button type="button" class={primary} data-room-start disabled={store.busy !== null} onclick={() => confirm(hideNext)}>
                {t.room.start}
              </button>
            </div>
          {:else if page === "pending"}
            <div class="flex flex-col items-center gap-3 py-6 text-center" role="status">
              <IconLoader class="size-6 animate-spin text-ink-2" />
              <div>
                <div class="text-[13.5px] text-ink">
                  {view.phase === "opening" ? t.room.opening : view.phase === "waiting" ? t.room.waiting : t.room.connecting}
                </div>
                {#if hostName && view.phase !== "opening"}
                  <div class="mt-0.5 max-w-[300px] truncate text-[12.5px] text-ink-3">{t.room.roomOf(hostName)}</div>
                {/if}
              </div>
              <button type="button" class={secondary} data-room-cancel onclick={() => store.leave()}>{t.room.cancel}</button>
            </div>
          {:else if page === "host"}
            {#if view.invite}
              <div class="mb-3">
                <div class="mb-1.5 text-[12px] font-medium text-ink-3">{t.room.invitation}</div>
                <div class="rounded-lg bg-fill-1 px-3 py-2 ring-1 ring-line">
                  <div class="line-clamp-3 text-[12px] leading-snug break-all whitespace-pre-line text-ink-2 select-text" data-room-invite>{view.invite}</div>
                </div>
                <button type="button" class="{primary} mt-2 w-full" data-room-copy data-room-autofocus onclick={copyInvite}>
                  <IconCopy class="size-4" />{t.room.copy}
                </button>
                <button type="button" class="{secondary} mt-2 w-full" data-room-qr-toggle aria-expanded={qr.shown} onclick={() => qr.toggle()}>
                  {qr.shown ? t.room.qrHide : t.room.qrShow}
                </button>
                {#if qr.shown}
                  <!-- The card's room is taken at once, so nothing moves when the code arrives. -->
                  <div transition:slide={smooth} onintroend={(e) => e.currentTarget.scrollIntoView({ block: "nearest", behavior: "smooth" })}>
                    <div class="pt-3">
                      <div class="relative mx-auto size-[224px]" data-room-qr>
                        {#if qr.svg}
                          <!-- Black on white with the quiet zone, whatever the theme: phones read it best. -->
                          <div
                            class="absolute inset-0 overflow-hidden rounded-[10px] bg-white [&>svg]:block [&>svg]:size-full"
                            role="img"
                            aria-label={t.room.qrName}
                            in:fade={{ duration: 200 }}
                          >
                            {@html qr.svg}
                          </div>
                        {:else}
                          <div class="absolute inset-0 grid place-items-center rounded-[10px] bg-fill-1 px-5 text-center ring-1 ring-line" role="status">
                            {#if qr.failed}
                              <p class="text-[12.5px] leading-snug text-ink-2" data-room-qr-failed>{t.room.qrFailed}</p>
                            {:else}
                              <IconLoader class="size-6 animate-spin text-ink-2" />
                            {/if}
                          </div>
                        {/if}
                      </div>
                      <!-- Hidden, not removed, when there is no code: its room stays. -->
                      <p class="mt-2 text-center text-[11.5px] leading-snug text-ink-3" class:invisible={qr.failed} data-room-qr-hint>{t.room.qrHint}</p>
                    </div>
                  </div>
                {/if}
                <p class="mt-1.5 text-[11.5px] leading-snug text-ink-3" data-room-entry-hint>{view.askFirst ? t.room.noticeHost : t.room.noticeOpen}</p>
              </div>
            {/if}
            {@render troubles()}
            {#each view.requests as r (r.id)}
              <div transition:slide={smooth}>
                <div class="mb-2 rounded-lg bg-fill-2 px-3 py-2.5 ring-1 ring-line" data-room-request={r.id}>
                  <div class="text-[13px] font-medium text-ink wrap-anywhere">{t.room.asks(shortName(r.name))}</div>
                  <div class="mt-2 flex justify-end gap-2">
                    <button type="button" class={secondary} data-room-decline onclick={() => store.admit(r.id, false)}>{t.room.decline}</button>
                    <button type="button" class={primary} data-room-admit onclick={() => store.admit(r.id, true)}>{t.room.admit}</button>
                  </div>
                </div>
              </div>
            {/each}
            <RoomMembers {store} />
            {@render choice(t.room.control, view.hostOnly, t.room.everyone, t.room.onlyMe, (only) => store.setHostOnly(only), "control")}
            {@render choice(t.room.entry, view.askFirst, t.room.entryOpen, t.room.entryAsk, (ask) => store.setAskFirst(ask), "entry")}
            <button type="button" class="{secondary} mt-3 w-full text-danger!" data-room-leave onclick={() => store.leave()}>
              {t.room.closeRoom}
            </button>
          {:else if page === "guest"}
            {#if view.phase === "reconnecting"}
              <div transition:slide={smooth}>
                <p class="mb-3 flex items-center gap-2 rounded-lg bg-fill-2 px-3 py-2 text-[12.5px] text-ink" role="status" data-room-reconnecting>
                  <IconLoader class="size-3.5 shrink-0 animate-spin" />{t.room.reconnecting}
                </p>
              </div>
            {/if}
            {#if hostName}
              <div class="truncate text-[13.5px] font-medium text-ink">{t.room.roomOf(hostName)}</div>
            {/if}
            <p class="mt-0.5 mb-3 text-[12.5px] leading-snug text-ink-3" data-room-control>
              {view.hostOnly ? t.room.guestHostOnly : t.room.guestEveryone}
            </p>
            {@render troubles()}
            <RoomMembers {store} />
            <button type="button" class="{secondary} mt-3 w-full" data-room-leave onclick={() => store.leave()}>{t.room.leave}</button>
          {:else}
            <div class="py-2 text-center" role="status">
              <!-- The core's sentence says it all: a title above would only repeat it. -->
              <p class="text-[14px] leading-snug font-medium text-ink wrap-anywhere" data-room-ended>{store.ended}</p>
              <button type="button" class="{primary} mx-auto mt-4" data-room-ok onclick={() => store.dismissEnded()}>{t.room.ok}</button>
            </div>
          {/if}
        </div>
      </div>
    {/key}
  </div>
</div>
