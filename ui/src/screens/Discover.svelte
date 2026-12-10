<script lang="ts">
  // «Поиск новых интересов»: the swipe-card game. The rules live in discoverDeck.ts (a pure
  // state machine) and discover.svelte.ts (talks to the core); this file draws the states and
  // turns clicks and keys into actions.
  import { onMount } from "svelte";
  import { t } from "$lib/i18n";
  import { discover, ROUND_SIZES } from "$lib/stores/discover.svelte";
  import {
    canUndo,
    currentCard,
    isLiked,
    keyAction,
    previewOf,
    progressOf,
    summaryKind,
    summaryOf,
  } from "$lib/stores/discoverDeck";
  import { layout } from "$lib/stores/layout.svelte";
  import { menu } from "$lib/stores/overlay.svelte";
  import { router } from "$lib/stores/router.svelte";
  import { pressable } from "$lib/motion";
  import type { Reason } from "$lib/ipc/discover";
  import type { Track } from "$lib/ipc/bindings/Track";
  import Cover from "$lib/ui/Cover.svelte";
  import EmptyState from "$lib/ui/EmptyState.svelte";
  import IconButton from "$lib/ui/IconButton.svelte";
  import Skeleton from "$lib/ui/Skeleton.svelte";
  import SwipeCard from "$lib/ui/SwipeCard.svelte";
  import TrackList from "$lib/ui/TrackList.svelte";
  import { Fixed } from "$lib/stores/paged.svelte";
  import IconCompass from "~icons/solar/compass-big-linear";
  import IconCloud from "~icons/solar/cloud-cross-linear";
  import IconSkip from "~icons/solar/close-circle-bold";
  import IconUndo from "~icons/solar/undo-left-round-bold";
  import IconHeart from "~icons/solar/heart-bold";
  import IconHeartOff from "~icons/solar/heart-linear";
  import IconFind from "~icons/solar/folder-with-files-bold";
  import IconPlay from "~icons/solar/play-circle-bold";

  const deck = $derived(discover.deck);

  onMount(() => {
    void discover.open();
    return () => discover.leave();
  });

  // ---- Keys ----
  // Captured before the app's hotkeys so that ← / → / Space / Esc belong to the game while a card
  // is shown, and to the app everywhere else (the listener only exists on this screen, and
  // `keyAction` answers only for a shown deck).

  const typing = (e: KeyboardEvent) => {
    const el = e.target as HTMLElement | null;
    return (
      !!el &&
      (el.tagName === "INPUT" ||
        el.tagName === "TEXTAREA" ||
        el.tagName === "SELECT" ||
        el.isContentEditable)
    );
  };
  /** A dialog, the menu, the shortcuts help or the full-screen player is above the deck. */
  const covered = () =>
    layout.fullscreen ||
    layout.shortcutsOpen ||
    menu.open ||
    !!document.querySelector('[role="dialog"][aria-modal="true"]');

  let claimedSpace = false;

  function onKeyDown(e: KeyboardEvent) {
    const action = keyAction(
      {
        code: e.code,
        ctrlKey: e.ctrlKey,
        metaKey: e.metaKey,
        altKey: e.altKey,
        shiftKey: e.shiftKey,
        isComposing: e.isComposing,
        typing: typing(e),
        covered: covered(),
      },
      deck,
    );
    if (!action) return;
    e.preventDefault();
    e.stopImmediatePropagation();
    claimedSpace = e.code === "Space";
    discover.act(action);
  }
  // A focused button would press itself again on Space's key-up.
  function onKeyUp(e: KeyboardEvent) {
    if (e.code === "Space" && claimedSpace) {
      claimedSpace = false;
      e.preventDefault();
    }
  }

  // ---- Wording ----

  function reasonText(r: Reason): string {
    const x = t.discover.reason;
    switch (r.kind) {
      case "likeArtist":
        return x.likeArtist(r.artist);
      case "newRelease":
        return x.newRelease;
      case "chart":
        return x.chart(r.rank);
      case "forYou":
        return x.forYou;
      case "popular":
        return x.popular;
    }
  }

  const card = $derived(currentCard(deck));
  const progress = $derived(progressOf(deck));
  const preview = $derived(previewOf(deck));
  const exiting = $derived(deck.phase === "card" ? deck.exiting : null);
  const busy = $derived(deck.phase === "card" && (!!deck.exiting || deck.undoing));

  const summary = $derived(deck.phase === "summary" ? summaryOf(deck) : null);
  const finds = new Fixed<Track>([]);
  $effect(() => {
    finds.items = summary?.finds ?? [];
  });

  /** A button must not keep the keyboard: Space after a click is the game's, not the button's. */
  const release = (e: Event) => (e.currentTarget as HTMLElement).blur();

  const pill =
    "h-10 rounded-full bg-fill-2 px-5 text-[13.5px] font-medium text-ink-2 transition-colors hover:bg-fill-3 hover:text-ink disabled:pointer-events-none disabled:opacity-40";
  const primary =
    "h-10 rounded-full bg-ink px-6 text-[13.5px] font-semibold text-black transition-opacity hover:opacity-90 disabled:pointer-events-none disabled:opacity-40";
</script>

<svelte:window onkeydowncapture={onKeyDown} onkeyupcapture={onKeyUp} />

<div class="pb-12">
  <div class="page-head px-8 pt-10 pb-6">
    <h1 class="text-[28px] font-bold tracking-tight">{t.discover.title}</h1>
  </div>

  {#if deck.phase === "idle"}
    <!-- The start screen: what the game is and how to play on the left, a fanned deck on the
         right, so the page reads as a game and not as an empty form. -->
    <div class="hero relative mx-8 max-w-[1100px] overflow-hidden rounded-2xl bg-fill-1 ring-1 ring-line">
      <div class="relative grid grid-cols-[1fr_auto] items-center gap-10 px-12 py-12 narrow:grid-cols-1 narrow:px-8">
        <div class="flex min-w-0 flex-col gap-7">
          <!-- The page head already says the game's name; the card says what it gives you. -->
          <h2 class="text-[30px] leading-tight font-bold tracking-tight">{t.discover.tagline}</h2>

          <ol class="flex flex-col gap-3">
            {#each [{ Icon: IconPlay, line: t.discover.how.listen }, { Icon: IconFind, line: t.discover.how.find }, { Icon: IconSkip, line: t.discover.how.skip }] as { Icon, line }, i (i)}
              <li class="flex items-center gap-3.5 text-[14.5px] text-ink-2">
                <span class="grid size-9 shrink-0 place-items-center rounded-full bg-fill-2 text-ink"><Icon class="size-[18px]" /></span>
                {line}
              </li>
            {/each}
          </ol>

          <div class="flex flex-wrap items-center gap-x-6 gap-y-4">
            <div class="flex items-center gap-3">
              <span class="text-[13px] text-ink-3">{t.discover.roundSize}</span>
              <div class="flex rounded-full bg-fill-2 p-1" role="radiogroup" aria-label={t.discover.roundSize}>
                {#each ROUND_SIZES as n (n)}
                  <button
                    type="button"
                    role="radio"
                    aria-checked={discover.size === n}
                    class="h-8 min-w-11 rounded-full px-3 text-[13.5px] font-semibold tnum transition-colors {discover.size === n
                      ? 'bg-ink text-black'
                      : 'text-ink-2 hover:text-ink'}"
                    onclick={(e) => {
                      discover.size = n;
                      release(e);
                    }}
                  >
                    {n}
                  </button>
                {/each}
              </div>
            </div>
            {#if discover.status && discover.status.finds > 0}
              <span class="text-[13px] text-ink-3">{t.discover.findsCount(discover.status.finds)}</span>
            {/if}
          </div>

          <button
            type="button"
            class="h-12 self-start rounded-full bg-ink px-9 text-[15px] font-semibold text-black transition-opacity hover:opacity-90 disabled:pointer-events-none disabled:opacity-40"
            disabled={!discover.online}
            onclick={() => discover.begin()}
            {@attach pressable()}
          >
            {discover.online ? t.discover.start : t.discover.needInternet}
          </button>
        </div>

        <!-- Decorative deck: three tilted cards, the top one with the game's mark. -->
        <div class="deck relative h-[300px] w-[240px] narrow:hidden" aria-hidden="true">
          <div class="card absolute inset-0 -rotate-[10deg] rounded-2xl bg-fill-2 ring-1 ring-line"></div>
          <div class="card absolute inset-0 rotate-[7deg] rounded-2xl bg-fill-3 ring-1 ring-line"></div>
          <div class="card top absolute inset-0 grid place-items-center rounded-2xl ring-1 ring-line">
            <div class="flex flex-col items-center gap-4 text-ink">
              <IconCompass class="size-16" />
              <div class="flex gap-6 text-ink-3">
                <IconSkip class="size-7" />
                <IconFind class="size-7" />
              </div>
            </div>
          </div>
        </div>
      </div>
    </div>
  {:else if deck.phase === "loading"}
    <div class="mx-auto flex max-w-[420px] flex-col items-center gap-5 px-8 pt-2">
      <Skeleton class="aspect-square w-full rounded-xl" />
      <p class="text-[14px] text-ink-2" role="status">{t.discover.loading}</p>
      <button type="button" class={pill} onclick={() => discover.act("end")} {@attach pressable()}
        >{t.discover.cancel}</button
      >
    </div>
  {:else if deck.phase === "card" && card}
    <div class="mx-auto max-w-[420px] px-8">
      <div class="mb-4 flex items-center justify-between gap-3">
        <div class="min-w-0 text-[14px] text-ink-2 tnum">
          <span class="font-semibold text-ink"
            >{t.discover.progress(progress.position, progress.total)}</span
          >
          <span class="mx-1.5 text-ink-3" aria-hidden="true">·</span>
          <span>{t.discover.finds(progress.finds)}</span>
        </div>
        <button
          type="button"
          class="h-8 rounded-full px-3 text-[13px] font-medium text-ink-2 hover:bg-fill-2 hover:text-ink"
          onclick={(e) => {
            discover.act("end");
            release(e);
          }}
          {@attach pressable()}
        >
          {t.discover.end}
        </button>
      </div>

      {#if deck.emptyHistory}
        <p class="mb-3 text-[12.5px] text-ink-3">{t.discover.emptyHistory}</p>
      {:else if deck.short}
        <p class="mb-3 text-[12.5px] text-ink-3">{t.discover.shortNote(progress.total)}</p>
      {/if}

      {#key card.track.id}
        <SwipeCard
          exit={exiting}
          disabled={busy}
          onswipe={(v) => discover.act(v)}
          onexited={() => discover.exitDone()}
        >
          <div class="overflow-hidden rounded-xl bg-raised p-4 shadow-pop">
            <div class="aspect-square w-full">
              <Cover
                coverKey={card.track.coverKey}
                size={360}
                rounded="lg"
                class="size-full! aspect-square"
              />
            </div>
            <div class="mt-4 min-w-0">
              <h2 class="truncate text-[20px] font-bold tracking-tight">{card.track.title}</h2>
              <p class="mt-0.5 truncate text-[14px] text-ink-2">
                {card.track.artists.map((a) => a.name).join(", ")}
              </p>
              <span
                class="mt-3 inline-block max-w-full truncate rounded-full bg-fill-2 px-3 py-1 text-[12.5px] text-ink-2"
              >
                {reasonText(card.reason)}
              </span>
            </div>
          </div>
        </SwipeCard>
      {/key}

      <!-- What the fragment is doing; the two buttons appear when it is over. -->
      <div
        class="mt-4 flex min-h-[3.25rem] flex-col items-center justify-center gap-2 text-center"
        role="status"
      >
        {#if preview === "loading"}
          <p class="text-[13px] text-ink-3">{t.discover.fragmentLoading}</p>
        {:else if preview === "failed"}
          <p class="text-[13px] text-ink-2">
            {discover.online ? t.discover.fragmentFailed : t.discover.fragmentOffline}
          </p>
          <button
            type="button"
            class={pill}
            onclick={(e) => {
              discover.act("retry");
              release(e);
            }}
            {@attach pressable()}
          >
            {t.discover.retry}
          </button>
        {:else if preview === "ended"}
          <p class="text-[13px] text-ink-3">{t.discover.fragmentEnded}</p>
          <div class="flex gap-2">
            <button
              type="button"
              class={pill}
              onclick={(e) => {
                discover.act("replay");
                release(e);
              }}
              {@attach pressable()}>{t.discover.replay}</button
            >
            <button
              type="button"
              class={pill}
              onclick={(e) => {
                discover.act("full");
                release(e);
              }}
              {@attach pressable()}>{t.discover.full}</button
            >
          </div>
        {/if}
      </div>

      <div class="mt-3 flex items-center justify-center gap-4">
        <IconButton
          label="{t.discover.skip} (←)"
          size="lg"
          class="bg-fill-2"
          disabled={busy}
          onclick={(e) => {
            discover.act("skip");
            release(e);
          }}
        >
          <IconSkip />
        </IconButton>
        <IconButton
          label="{t.discover.undo} (Backspace)"
          size="md"
          disabled={!canUndo(deck)}
          onclick={(e) => {
            discover.act("undo");
            release(e);
          }}
        >
          <IconUndo />
        </IconButton>
        <IconButton
          label="{isLiked(deck, card) ? t.discover.unlike : t.discover.like} (L)"
          size="md"
          active={isLiked(deck, card)}
          disabled={discover.guest}
          title={discover.guest ? t.discover.likeGuest : undefined}
          onclick={(e) => {
            discover.act("like");
            release(e);
          }}
        >
          {#if isLiked(deck, card)}<IconHeart />{:else}<IconHeartOff />{/if}
        </IconButton>
        <IconButton
          label="{t.discover.find} (→)"
          size="lg"
          class="bg-ink text-black! hover:bg-ink"
          disabled={busy}
          onclick={(e) => {
            discover.act("find");
            release(e);
          }}
        >
          <IconFind />
        </IconButton>
      </div>
    </div>
  {:else if deck.phase === "summary" && summary}
    {@const kind = summaryKind(summary)}
    <div class="mx-auto max-w-2xl px-8">
      <div class="mb-6 text-center">
        <h2 class="text-[22px] font-bold tracking-tight">
          {kind.kind === "none"
            ? t.discover.summary.none
            : t.discover.summary.found(summary.finds.length, summary.judged)}
        </h2>
        {#if kind.short}
          <p class="mt-1 text-[13px] text-ink-3">{t.discover.summary.short}</p>
        {/if}
      </div>

      {#if kind.kind === "found"}
        <div class="mb-6 -mx-8">
          <TrackList rows={finds} onplay={() => discover.playFinds()} />
        </div>
        <div class="flex flex-wrap justify-center gap-2">
          <button
            type="button"
            class={primary}
            onclick={() => discover.playFinds()}
            {@attach pressable()}>{t.discover.summary.playAll}</button
          >
          <button
            type="button"
            class={pill}
            onclick={() => discover.mixFinds()}
            {@attach pressable()}>{t.discover.summary.mix}</button
          >
          <button
            type="button"
            class={pill}
            disabled={!summary.playlistId}
            onclick={() => discover.openFinds()}
            {@attach pressable()}
          >
            {t.discover.summary.openFinds}
          </button>
          <button
            type="button"
            class={pill}
            disabled={!discover.online}
            onclick={() => discover.begin()}
            {@attach pressable()}>{t.discover.summary.again}</button
          >
        </div>
      {:else}
        <div class="flex flex-wrap justify-center gap-2">
          <button
            type="button"
            class={primary}
            disabled={!discover.online}
            onclick={() => discover.begin()}
            {@attach pressable()}>{t.discover.summary.again}</button
          >
          <button
            type="button"
            class={pill}
            onclick={() => router.go({ name: "home" })}
            {@attach pressable()}>{t.discover.summary.home}</button
          >
        </div>
      {/if}
    </div>
  {:else if deck.phase === "offline"}
    <EmptyState icon={IconCloud} title={t.discover.offline.title} hint={t.discover.offline.hint}>
      <button type="button" class={pill} onclick={() => discover.begin()} {@attach pressable()}
        >{t.discover.offline.retry}</button
      >
    </EmptyState>
  {:else if deck.phase === "empty"}
    <EmptyState icon={IconCompass} title={t.discover.empty.title} hint={t.discover.empty.hint}>
      <button type="button" class={pill} onclick={() => discover.begin()} {@attach pressable()}
        >{t.discover.empty.later}</button
      >
    </EmptyState>
  {:else if deck.phase === "failed"}
    <EmptyState icon={IconCloud} title={t.discover.failed.title} hint={deck.message}>
      <button type="button" class={pill} onclick={() => discover.begin()} {@attach pressable()}
        >{t.discover.failed.retry}</button
      >
    </EmptyState>
  {/if}
</div>

<style>
  /* A soft light from the deck's side, white only: the app's palette has no accent colour. */
  .hero {
    background-image: radial-gradient(120% 140% at 85% 50%, rgb(255 255 255 / 0.07), transparent 60%);
  }
  .deck .card {
    box-shadow: 0 24px 48px -12px rgb(0 0 0 / 0.6);
  }
  .deck .top {
    background: linear-gradient(160deg, rgb(255 255 255 / 0.16), rgb(255 255 255 / 0.05));
    backdrop-filter: blur(6px);
  }
</style>
