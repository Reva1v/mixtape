<script lang="ts">
  import type { Track } from "$lib/ipc/bindings/Track";
  import { formatTime, player } from "$lib/stores/player.svelte";
  import { menu } from "$lib/stores/overlay.svelte";
  import { t } from "$lib/i18n";
  import { router } from "$lib/stores/router.svelte";
  import ArtistLinks from "./ArtistLinks.svelte";
  import TrackCounts from "./TrackCounts.svelte";
  import { unplayableOf } from "$lib/stores/unplayable.svelte";
  import { trackMenu, selectionMenu, setLiked } from "./trackMenu";
  import { clickIntent, rowClick } from "$lib/stores/selection";
  import { selection } from "$lib/stores/selection.svelte";
  import Cover from "./Cover.svelte";
  import Equalizer from "./Equalizer.svelte";
  import IconPlay from "~icons/solar/play-bold";
  import IconPause from "~icons/solar/pause-bold";
  import IconHeart from "~icons/solar/heart-bold";
  import IconMore from "~icons/solar/menu-dots-bold";
  import IconCloud from "~icons/solar/cloud-linear";
  import IconAlert from "~icons/solar/danger-triangle-linear";
  import IconChecked from "~icons/solar/check-circle-bold";
  import IconSelect from "~icons/solar/checklist-minimalistic-linear";

  interface Props {
    track: Track | undefined;
    index: number;
    /** Show the track number instead of the position (album pages). */
    number?: number | null;
    showCover?: boolean;
    showAlbum?: boolean;
    /** Play counts after the artists on line 2 (YouTube's, then the owner's). */
    counts?: boolean;
    /** Shown instead of the album, e.g. the play count. */
    note?: string;
    /** Part of the list's selection (highlighted, `aria-selected`). */
    selected?: boolean;
    /** Ctrl-click / Shift-click on the row; `clear` is a plain click, which also plays. */
    onselect?: (intent: "toggle" | "extend" | "clear") => void;
    onplay: () => void;
  }

  let { track, index, number, showCover = true, showAlbum = true, counts = true, note, selected = false, onselect, onplay }: Props = $props();

  const current = $derived(!!track && player.currentId === track.id);
  /** YouTube will not play it and no file is here (spec 017): dimmed, the reason instead of the counts; still clickable. */
  const grey = $derived(track ? unplayableOf(track) : undefined);

  /** A selection is open: every selectable row shows its check circle and a plain click
   *  toggles it, so picking several tracks needs no modifier key once it has started. */
  const selecting = $derived(!!onselect && selection.size > 0);

  function click(e: MouseEvent) {
    if ((e.target as HTMLElement).closest("button, a")) return;
    if (selecting && clickIntent(e) === "plain") return onselect!("toggle");
    const action = rowClick(e, !!onselect, current);
    // Even on the playing row, a modified click selects instead of pausing it.
    if (action === "toggle" || action === "extend") return onselect!(action);
    onselect?.("clear");
    if (action === "pause") void player.toggle();
    else onplay();
  }

  // A modified press would start a text selection (Shift drags one across rows) before the click.
  function press(e: MouseEvent) {
    if (onselect && clickIntent(e) !== "plain") e.preventDefault();
  }

  function openMenu(e: MouseEvent) {
    if (!track) return;
    e.preventDefault();
    // Right-click inside a selection of several rows acts on all of them; on any other row it
    // is that track's own menu, and the selection stays as it was.
    const many = selected && selection.size >= 2;
    menu.show(many ? selectionMenu() : withSelect(trackMenu(track)), e.clientX, e.clientY);
  }

  /** «Выбрать» in the track's own menu: the way into a multi-select without knowing Ctrl/Shift. */
  function withSelect(items: ReturnType<typeof trackMenu>): ReturnType<typeof trackMenu> {
    if (!onselect || selected) return items;
    // Right after «Start mix», its neighbour in meaning: both start from this track (owner, 2026-12-10).
    const [first, ...rest] = items;
    return [first, { label: t.trackRow.select, icon: IconSelect, action: () => onselect!("toggle") }, ...rest];
  }
</script>

{#if track}
  <div
    role="row"
    tabindex="-1"
    aria-selected={selected}
    class="row group grid h-[52px] cursor-pointer grid-cols-[36px_minmax(0,1.6fr)_minmax(0,1fr)_32px_56px_32px] items-center gap-3 rounded-md px-3
      transition-colors duration-100 {selected ? 'sel' : current ? 'bg-fill-1 hover:bg-fill-2' : 'hover:bg-fill-2'}"
    class:no-album={!showAlbum}
    class:has-note={!!note}
    onmousedown={press}
    onclick={click}
    onkeydown={(e) => e.key === "Enter" && e.target === e.currentTarget && (current ? player.toggle() : onplay())}
    oncontextmenu={openMenu}
  >
    <div class="grid place-items-center text-[13px] text-ink-3 tnum">
      {#if selecting}
        <!-- In a selection the first column is the row's check box. -->
        <button
          type="button"
          role="checkbox"
          aria-checked={selected}
          aria-label={t.trackRow.select}
          class="grid place-items-center {selected ? 'text-ink' : 'text-ink-3 hover:text-ink'}"
          onclick={() => onselect!("toggle")}
        >
          {#if selected}<IconChecked class="size-5" />{:else}<span class="block size-[17px] rounded-full border-[1.5px] border-current"></span>{/if}
        </button>
      {:else if current}
        <span class="group-hover:hidden"><Equalizer playing={player.playing} /></span>
      {:else}
        <span class="group-hover:hidden">{number ?? index + 1}</span>
      {/if}
      <!-- On the current track the button pauses/resumes instead of restarting it. -->
      <button
        type="button"
        aria-label={current && player.playing ? t.player.pause : t.player.play}
        class="hidden text-ink {selecting ? '' : 'group-hover:block'}"
        onclick={() => (current ? player.toggle() : onplay())}
      >
        {#if current && player.playing}<IconPause class="size-4" />{:else}<IconPlay class="size-4" />{/if}
      </button>
    </div>

    <div class="flex min-w-0 items-center gap-3">
      {#if showCover}
        <div class={grey ? "opacity-50" : ""}><Cover coverKey={track.coverKey} size={40} rounded="sm" /></div>
      {/if}
      <div class="min-w-0" class:opacity-50={!!grey} data-unplayable={grey?.kind} title={grey ? grey.reason || t.unplayable[grey.kind] : undefined}>
        <div class="flex items-center gap-1.5">
          <span class="truncate text-[14px] {current ? 'text-ink' : 'text-ink'}">{track.title}</span>
          {#if track.state === "remote" || track.state === "cached"}
            <IconCloud class="size-3.5 shrink-0 text-ink-3" />
          {:else if track.state === "broken"}
            <IconAlert class="size-3.5 shrink-0 text-danger" />
          {/if}
        </div>
        <div class="truncate text-[12.5px] text-ink-3">
          <ArtistLinks artists={track.artists} />{#if grey}{track.artists.length > 0 ? "\u00a0·\u00a0" : ""}<span data-unplayable-label>{t.unplayable[grey.kind]}</span>{:else if counts}<TrackCounts {track} lead={track.artists.length > 0} />{/if}
        </div>
      </div>
    </div>

    <div class="album min-w-0 truncate text-[13px] text-ink-3">
      {#if note}
        <span class="tnum">{note}</span>
      {:else if showAlbum && track.album}
        <button type="button" class="truncate hover:text-ink hover:underline" onclick={() => router.go({ name: "album", id: track.album!.id })}>
          {track.album.title}
        </button>
      {/if}
    </div>

    <button
      type="button"
      aria-label={track.liked ? t.track.unlike : t.track.like}
      class="grid place-items-center transition-opacity {track.liked ? 'text-ink' : 'text-ink-3 opacity-0 group-hover:opacity-100 hover:text-ink'}"
      onclick={() => setLiked(track!, !track!.liked)}
    >
      <IconHeart class="size-4" />
    </button>

    <div class="text-right text-[13px] text-ink-3 tnum">{formatTime(track.durationMs)}</div>

    <button
      type="button"
      aria-label={t.trackRow.more}
      class="grid place-items-center text-ink-3 opacity-0 group-hover:opacity-100 hover:text-ink"
      onclick={(e) => menu.showAt(withSelect(trackMenu(track!)), e.currentTarget)}
    >
      <IconMore class="size-4" />
    </button>
  </div>
{:else}
  <div class="flex h-[52px] items-center gap-3 px-3">
    <div class="w-9"></div>
    <div class="size-10 animate-pulse rounded-sm bg-fill-2"></div>
    <div class="h-3 w-1/3 animate-pulse rounded bg-fill-2"></div>
  </div>
{/if}

<style>
  /* Selected rows sit back to back: their fill stops 2 px short of each edge, so a run of
     them reads as separate rows (owner, 2026-12-10). The row is its own stacking context, so
     the fill stays under the row's content. */
  .sel {
    position: relative;
    isolation: isolate;
  }
  .sel::before {
    content: "";
    position: absolute;
    inset: 2px 0;
    z-index: -1;
    border-radius: var(--radius-md, 6px);
    background: var(--color-fill-3);
  }
  .no-album,
  /* A narrow content area (the queue beside it) has no room for the album column; a note stays. */
  :global([data-narrow]) .row:not(.has-note) {
    grid-template-columns: 36px minmax(0, 1fr) 0 32px 56px 32px;
  }
  :global([data-narrow]) .row:not(.has-note) .album {
    visibility: hidden;
  }
</style>
