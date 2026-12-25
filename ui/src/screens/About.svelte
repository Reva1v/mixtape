<script lang="ts">
  // «About the track» as a page (specs/016): a song's menu opens it. The route carries the
  // header, so it is there on the first frame; the page stays with its song, whatever plays.
  import { t } from "$lib/i18n";
  import { player } from "$lib/stores/player.svelte";
  import AboutTrack from "$lib/ui/AboutTrack.svelte";
  import CollectionHeader from "$lib/ui/CollectionHeader.svelte";
  import { mixRow, playRow } from "$lib/ui/relatedActions";

  let { id, title, artist, coverKey }: { id: string; title: string; artist: string; coverKey?: string } = $props();
</script>

{#snippet byline()}
  <span class="font-semibold text-ink">{artist}</span>
{/snippet}

<CollectionHeader
  kind={t.related.title}
  {title}
  coverKey={coverKey ?? id}
  meta={artist ? byline : undefined}
  onplay={() => void playRow(id)}
  current={player.currentId === id}
  onmix={() => void mixRow(id)}
/>
<AboutTrack {id} variant="page" />
