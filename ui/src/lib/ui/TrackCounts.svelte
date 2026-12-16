<script lang="ts">
  // The play counts at the end of a track row's second line: «· 1,2 млн · 🎧 15» — YouTube's
  // number (when it gave one), then the owner's own (when above 0). Inline, so it lives in
  // the same truncating line as the artists and a narrow row cuts it first. Nothing at all
  // when there is no count. No subscriptions of its own: it reads one key of the live map,
  // so a long, virtualized list costs nothing extra.
  import type { Track } from "$lib/ipc/bindings/Track";
  import { t, locale } from "$lib/i18n";
  import { playCounts } from "$lib/stores/playCounts.svelte";
  import { compactCount, fullCount } from "./playCounts";
  import IconHeadphones from "~icons/solar/headphones-round-linear";

  interface Props {
    track: Track;
    /** Something is shown before the counts on the line (the artists), so they start with a separator. */
    lead: boolean;
  }

  let { track, lead }: Props = $props();

  const yt = $derived(track.ytPlays && track.ytPlays > 0 ? track.ytPlays : 0);
  const mine = $derived(playCounts.myPlays(track));
</script>

{#if yt > 0}{lead ? "\u00a0·\u00a0" : ""}<span class="tnum" title={t.trackRow.ytPlays(yt, fullCount(yt, locale.tag))}>{compactCount(yt, locale.tag)}</span
  >{/if}{#if mine > 0}{lead || yt > 0 ? "\u00a0·\u00a0" : ""}<span class="tnum" title={t.trackRow.myPlays(mine)}
    ><IconHeadphones class="inline size-3 align-[-2px]" aria-hidden="true" />&nbsp;{mine}</span
  >{/if}
