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
  import { pressable, enter, pop, rise } from "$lib/motion";
  import type { Reason } from "$lib/ipc/discover";
  import type { Track } from "$lib/ipc/bindings/Track";
  import Cover from "$lib/ui/Cover.svelte";
  import EmptyState from "$lib/ui/EmptyState.svelte";
  import IconButton from "$lib/ui/IconButton.svelte";
  import Skeleton from "$lib/ui/Skeleton.svelte";
  import SwipeCard from "$lib/ui/SwipeCard.svelte";
  import FragmentRing from "$lib/ui/FragmentRing.svelte";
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

  /** The last ghost card fades instead of vanishing when the deck runs out. */
  const fadeOut = (_node: Element) => ({ duration: 160, css: (t: number) => `opacity:${t}` });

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
  <div class="page-head px-8 pt-10 pb-6 short:pt-5 short:pb-3">
    <h1 class="text-[28px] font-bold tracking-tight">{t.discover.title}</h1>
  </div>

  {#if deck.phase === "idle"}
    <!-- The start screen: one centred column that fills the page, no box around it. The deck
         says «game», the three steps say how to play, the controls sit right under them. In a
         short window (the island's panel) the deck moves to the left of the rest. -->
    <div class="stagger flex min-h-[calc(100vh-260px)] flex-col items-center justify-center gap-9 px-8 text-center short:min-h-[calc(100vh-200px)] short:flex-row short:gap-12 short:py-2 short:text-left" in:enter>
      <div class="deck idle relative h-[168px] w-[136px] flex-none short:h-[132px] short:w-[108px]" style="--i:0" aria-hidden="true">
        <div class="card absolute inset-0 -rotate-[11deg] rounded-2xl bg-fill-2 ring-1 ring-line"></div>
        <div class="card absolute inset-0 rotate-[8deg] rounded-2xl bg-fill-3 ring-1 ring-line"></div>
        <div class="card top absolute inset-0 grid place-items-center rounded-2xl ring-1 ring-line">
          <IconCompass class="size-11 text-ink short:size-9" />
        </div>
      </div>

      <div class="stagger flex flex-col items-center gap-9 short:items-start short:gap-5" style="--i:1">
        <h2 class="text-[30px] leading-tight font-bold tracking-tight short:text-[22px]" style="--i:0">{t.discover.tagline}</h2>

        <ol class="grid max-w-[760px] grid-cols-3 gap-4 narrow:grid-cols-1 short:max-w-[420px] short:grid-cols-1 short:gap-2.5" style="--i:1">
          {#each [{ Icon: IconPlay, line: t.discover.how.listen }, { Icon: IconFind, line: t.discover.how.find }, { Icon: IconSkip, line: t.discover.how.skip }] as { Icon, line }, i (i)}
            <li class="flex flex-col items-center gap-2.5 px-2 text-[13.5px] leading-snug text-ink-2 short:flex-row short:gap-3 short:px-0 short:text-[13px]">
              <span class="grid size-10 flex-none place-items-center rounded-full bg-fill-2 text-ink short:size-8"><Icon class="size-5 short:size-4" /></span>
              {line}
            </li>
          {/each}
        </ol>

        <div class="flex flex-col items-center gap-4 short:flex-row short:flex-wrap short:gap-x-5 short:gap-y-2" style="--i:2">
          <div class="flex items-center gap-3">
            <span class="text-[13px] text-ink-3">{t.discover.roundSize}</span>
            <div class="sizes relative flex rounded-full bg-fill-2 p-1" role="radiogroup" aria-label={t.discover.roundSize}>
              <!-- The white thumb slides to the chosen size instead of jumping. -->
              <span class="thumb absolute top-1 bottom-1 left-1 w-11 rounded-full bg-ink" style:transform="translateX({(ROUND_SIZES as readonly number[]).indexOf(discover.size) * 100}%)" aria-hidden="true"></span>
              {#each ROUND_SIZES as n (n)}
                <button
                  type="button"
                  role="radio"
                  aria-checked={discover.size === n}
                  class="relative h-8 w-11 rounded-full text-[13.5px] font-semibold tnum transition-colors duration-200 {discover.size === n
                    ? 'text-black'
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

          <button
            type="button"
            class="h-12 rounded-full bg-ink px-12 text-[15px] font-semibold text-black transition-opacity hover:opacity-90 disabled:pointer-events-none disabled:opacity-40 short:h-10 short:px-8 short:text-[14px]"
            disabled={!discover.online}
            onclick={() => discover.begin()}
            {@attach pressable()}
          >
            {discover.online ? t.discover.start : t.discover.needInternet}
          </button>
          {#if discover.status && discover.status.finds > 0}
            <span class="text-[13px] text-ink-3">{t.discover.findsCount(discover.status.finds)}</span>
          {/if}
        </div>
      </div>
    </div>
  {:else if deck.phase === "loading"}
    <div class="flex min-h-[calc(100vh-260px)] flex-col items-center justify-center gap-7 px-8" in:enter>
      <!-- A deck being shuffled while the tracks are picked. -->
      <div class="deck shuffle relative h-[168px] w-[136px]" aria-hidden="true">
        <div class="card s1 absolute inset-0 rounded-2xl bg-fill-2 ring-1 ring-line"></div>
        <div class="card s2 absolute inset-0 rounded-2xl bg-fill-3 ring-1 ring-line"></div>
        <div class="card top s3 absolute inset-0 grid place-items-center rounded-2xl ring-1 ring-line">
          <IconCompass class="size-11 text-ink" />
        </div>
      </div>
      <p class="text-[14px] text-ink-2" role="status">
        <span class="shimmer">{t.discover.loading}</span>
      </p>
      <button type="button" class={pill} onclick={() => discover.act("end")} {@attach pressable()}
        >{t.discover.cancel}</button
      >
    </div>
  {:else if deck.phase === "card" && card}
    <!-- A short window (the island's panel) has no height for a column: the card stands on the
         left and the progress, the fragment's status and the buttons sit to its right. -->
    <div class="mx-auto max-w-[420px] px-8 short:grid short:max-w-[680px] short:grid-cols-[250px_minmax(0,1fr)] short:content-center short:gap-x-10" in:enter>
      <div class="mb-2 flex items-center justify-between gap-3 short:col-start-2">
        <div class="min-w-0 text-[14px] text-ink-2 tnum">
          <span class="font-semibold text-ink"
            >{t.discover.progress(progress.position, progress.total)}</span
          >
          <span class="mx-1.5 text-ink-3" aria-hidden="true">·</span>
          {#key progress.finds}<span class="inline-block" in:pop={{ scale: 0.7 }}>{t.discover.finds(progress.finds)}</span>{/key}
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

      <!-- Round progress: a thin line that eases forward with every answer. -->
      <div class="mb-4 h-[3px] overflow-hidden rounded-full bg-fill-2 short:col-start-2" aria-hidden="true">
        <div class="bar h-full rounded-full bg-ink" style:width="{(progress.total ? (progress.position - (exiting ? 0 : 1)) / progress.total : 0) * 100}%"></div>
      </div>

      {#if deck.emptyHistory}
        <p class="mb-3 text-[12.5px] text-ink-3 short:col-start-2">{t.discover.emptyHistory}</p>
      {:else if deck.short}
        <p class="mb-3 text-[12.5px] text-ink-3 short:col-start-2">{t.discover.shortNote(progress.total)}</p>
      {/if}

      <!-- The cards still to come peek out under the current one; the next card rises out of the
           first of them (SwipeCard's fromStack), so they stay put themselves. -->
      <div class="relative short:col-start-1 short:row-span-6 short:row-start-1 short:self-center">
      {#each [2, 1] as depth (depth)}
        {#if progress.total - progress.position >= depth}
          <div
            class="ghost absolute inset-x-0 top-0 bottom-0 origin-bottom rounded-xl bg-raised ring-1 ring-line"
            style:transform="translateY({depth * 10}px) scale({1 - depth * 0.045})"
            style:opacity={1 - depth * 0.35}
            aria-hidden="true"
            out:fadeOut
          ></div>
        {/if}
      {/each}
      {#key card.track.id}
        <SwipeCard
          exit={exiting}
          disabled={busy}
          onswipe={(v) => discover.act(v)}
          onexited={() => discover.exitDone()}
        >
          <div class="overflow-hidden rounded-xl bg-raised p-4 shadow-pop short:p-3">
            <div class="aspect-square w-full">
              <Cover
                coverKey={card.track.coverKey}
                size={360}
                rounded="lg"
                class="size-full! aspect-square"
              />
            </div>
            <div class="mt-4 flex items-start gap-3 short:mt-3">
            <div class="min-w-0 flex-1">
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
            <FragmentRing
              trackId={card.track.id}
              durationMs={card.track.durationMs}
              state={preview}
              ontoggle={() => discover.act(preview === "ended" ? "replay" : "toggle")}
            />
            </div>
          </div>
        </SwipeCard>
      {/key}
      </div>

      <!-- What the fragment is doing; the two buttons appear when it is over. -->
      <div
        class="mt-4 flex min-h-[3.25rem] flex-col items-center short:col-start-2 short:mt-2 justify-center gap-2 text-center"
        role="status"
      >
        {#key preview}
        <div class="flex flex-col items-center gap-2" in:rise={{ y: 6 }}>
        {#if preview === "loading"}
          <p class="text-[13px] text-ink-3"><span class="shimmer">{t.discover.fragmentLoading}</span></p>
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
        {/key}
      </div>

      <div class="mt-3 flex items-center justify-center gap-4 short:col-start-2">
        <IconButton
          label="{t.discover.skip} (←)"
          size="lg"
          class="bg-fill-2 {exiting === 'skip' ? 'hit' : ''}"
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
          {#key isLiked(deck, card)}
            <span class="grid place-items-center" in:pop={{ scale: 0.4, spring: { stiffness: 600, damping: 14 } }}>
              {#if isLiked(deck, card)}<IconHeart />{:else}<IconHeartOff />{/if}
            </span>
          {/key}
        </IconButton>
        <IconButton
          label="{t.discover.find} (→)"
          size="lg"
          class="bg-ink text-black! hover:bg-ink {exiting === 'find' ? 'hit' : ''}"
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
    <div class="stagger mx-auto max-w-2xl px-8" in:enter>
      <div class="mb-6 text-center" style="--i:0">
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
        <div class="finds mb-6 -mx-8" style="--i:1">
          <TrackList rows={finds} onplay={() => discover.playFinds()} />
        </div>
        <div class="flex flex-wrap justify-center gap-2" style="--i:2">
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
        <div class="flex flex-wrap justify-center gap-2" style="--i:1">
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
  .deck .card {
    box-shadow: 0 24px 48px -12px rgb(0 0 0 / 0.6);
  }
  .deck .top {
    background: linear-gradient(160deg, rgb(255 255 255 / 0.16), rgb(255 255 255 / 0.05));
    backdrop-filter: blur(6px);
  }

  /* Children of a .stagger block rise in one after another (--i is the order). */
  .stagger > :global(*) {
    animation: rise-in 520ms cubic-bezier(0.22, 1, 0.36, 1) both;
    animation-delay: calc(var(--i, 0) * 70ms);
  }
  @keyframes rise-in {
    from {
      opacity: 0;
      transform: translateY(12px);
    }
  }

  /* The start screen's deck breathes, and fans out under the pointer. */
  .deck.idle {
    animation: rise-in 520ms cubic-bezier(0.22, 1, 0.36, 1) both, float 4.5s ease-in-out 600ms infinite;
  }
  .deck.idle .card {
    transition: transform 420ms cubic-bezier(0.34, 1.56, 0.64, 1);
  }
  .deck.idle:hover .card:nth-child(1) {
    transform: rotate(-18deg) translateX(-18px);
  }
  .deck.idle:hover .card:nth-child(2) {
    transform: rotate(15deg) translateX(18px);
  }
  .deck.idle:hover .top {
    transform: translateY(-6px);
  }
  @keyframes float {
    50% {
      transform: translateY(-8px);
    }
  }

  /* Loading: the top card is pulled out and slipped back, the two below swap sides. */
  .shuffle .s1 {
    animation: fan-l 1.4s cubic-bezier(0.65, 0, 0.35, 1) infinite;
  }
  .shuffle .s2 {
    animation: fan-r 1.4s cubic-bezier(0.65, 0, 0.35, 1) infinite;
  }
  .shuffle .s3 {
    animation: pull 1.4s cubic-bezier(0.65, 0, 0.35, 1) infinite;
  }
  @keyframes fan-l {
    0%, 100% { transform: rotate(-11deg); }
    50% { transform: rotate(-4deg) translateX(-34px); }
  }
  @keyframes fan-r {
    0%, 100% { transform: rotate(8deg); }
    50% { transform: rotate(4deg) translateX(34px); }
  }
  @keyframes pull {
    0%, 100% { transform: none; }
    45% { transform: translateY(-22px) rotate(-3deg); }
    60% { transform: translateY(-22px) rotate(2deg); }
  }

  /* A light that sweeps across a waiting line of text. */
  .shimmer {
    background: linear-gradient(90deg, currentColor 35%, rgb(255 255 255) 50%, currentColor 65%) 0 0 / 250% 100%;
    -webkit-background-clip: text;
    background-clip: text;
    color: inherit;
    -webkit-text-fill-color: transparent;
    animation: shimmer 1.6s linear infinite;
  }
  @keyframes shimmer {
    from { background-position: 100% 0; }
    to { background-position: -150% 0; }
  }

  .thumb {
    transition: transform 380ms cubic-bezier(0.34, 1.56, 0.64, 1);
  }
  .bar {
    transition: width 420ms cubic-bezier(0.22, 1, 0.36, 1);
  }
  .ghost {
    transition: transform 360ms cubic-bezier(0.22, 1, 0.36, 1), opacity 360ms ease;
  }

  /* The button of the verdict just given pulses, whichever way it was given. */
  :global(.hit) {
    animation: hit 360ms cubic-bezier(0.34, 1.56, 0.64, 1);
  }
  @keyframes hit {
    40% { transform: scale(1.18); }
  }

  /* Rows of the finds list cascade in after the heading. */
  .finds :global([role="row"]) {
    animation: rise-in 460ms cubic-bezier(0.22, 1, 0.36, 1) both;
  }
  .finds :global([role="row"]:nth-child(1)) { animation-delay: 120ms; }
  .finds :global([role="row"]:nth-child(2)) { animation-delay: 160ms; }
  .finds :global([role="row"]:nth-child(3)) { animation-delay: 200ms; }
  .finds :global([role="row"]:nth-child(4)) { animation-delay: 240ms; }
  .finds :global([role="row"]:nth-child(5)) { animation-delay: 280ms; }
  .finds :global([role="row"]:nth-child(n + 6)) { animation-delay: 320ms; }

  @media (prefers-reduced-motion: reduce) {
    .stagger > :global(*),
    .deck,
    .deck .card,
    .shimmer,
    .finds :global([role="row"]),
    :global(.hit) {
      animation: none !important;
    }
  }
</style>
