<script lang="ts">
  // Track list that scrolls with the page (scrollRef = main area), so headers above it
  // scroll away naturally. Short lists render every row; long ones are virtualized and
  // told where they start inside the scroll container, so the visible range is right
  // even when the list sits halfway down a page.
  import { untrack } from "svelte";
  import { Virtualizer } from "virtua/svelte";
  import type { Track } from "$lib/ipc/bindings/Track";
  import type { RowSource } from "$lib/stores/paged.svelte";
  import { layout } from "$lib/stores/layout.svelte";
  import { selection } from "$lib/stores/selection.svelte";
  import TrackRow from "./TrackRow.svelte";

  interface Props {
    rows: RowSource<Track>;
    onplay: (index: number) => void;
    showCover?: boolean;
    showAlbum?: boolean;
    /** Use track numbers (album page). */
    numbered?: boolean;
    /** Play counts on the rows' second line (default on). */
    counts?: boolean;
    /** A note shown instead of the album, e.g. the play count. */
    note?: (index: number) => string | undefined;
  }

  let { rows, onplay, showCover = true, showAlbum = true, numbered = false, counts = true, note }: Props = $props();

  /** Below this many rows the DOM cost is negligible and plain rendering never flickers. */
  const VIRTUAL_FROM = 150;

  const indices = $derived(Array.from({ length: rows.count }, (_, i) => i));
  const virtual = $derived(rows.count > VIRTUAL_FROM);

  let host = $state<HTMLDivElement>();

  // The selection is kept by row index in the store, not by the rows rendered here, so it
  // survives rows leaving the virtual window. This object tells lists apart.
  const owner = {};
  $effect(() => selection.attach(owner, () => rows, () => host));
  // Reloaded rows (a new source, `Paged.reset`, new `Fixed.items`) mean the indices moved on.
  $effect(() => {
    void rows.epoch;
    untrack(() => selection.validate(owner, rows));
  });

  function select(i: number, intent: "toggle" | "extend" | "clear") {
    if (intent === "toggle") selection.toggle(owner, rows, i);
    else if (intent === "extend") selection.extend(owner, rows, i);
    else selection.clear();
  }

  let startMargin = $state(0);

  // Offset of the list from the top of the scroll content; re-measured when the
  // content above it changes size.
  $effect(() => {
    const scroller = layout.scrollEl;
    if (!virtual || !host || !scroller) return;
    const measure = () => {
      startMargin = Math.round(
        host!.getBoundingClientRect().top - scroller.getBoundingClientRect().top + scroller.scrollTop,
      );
    };
    measure();
    const ro = new ResizeObserver(measure);
    ro.observe(scroller.firstElementChild ?? scroller);
    return () => ro.disconnect();
  });
</script>

{#snippet row(i: number)}
  {@const track = rows.get(i)}
  <TrackRow
    {track}
    index={i}
    number={numbered ? (track?.trackNo ?? null) : null}
    {showCover}
    {showAlbum}
    {counts}
    note={note?.(i)}
    selected={selection.has(owner, i)}
    onselect={(intent) => select(i, intent)}
    onplay={() => {
      selection.clear();
      onplay(i);
    }}
  />
{/snippet}

<div role="table" class="px-4" bind:this={host}>
  {#if !virtual}
    {#each indices as i (i)}
      {@render row(i)}
    {/each}
  {:else if layout.scrollEl}
    <Virtualizer data={indices} scrollRef={layout.scrollEl} itemSize={52} {startMargin} getKey={(i) => i}>
      {#snippet children(i: number)}
        {@render row(i)}
      {/snippet}
    </Virtualizer>
  {/if}
</div>
