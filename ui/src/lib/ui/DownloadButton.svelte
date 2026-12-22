<script lang="ts">
  // «Скачать альбом» / «Скачать плейлист» / «Скачать дискографию» for catalog collections.
  import { invoke } from "$lib/ipc";
  import type { DownloadKind } from "$lib/ipc/bindings/DownloadKind";
  import { toasts } from "$lib/stores/overlay.svelte";
  import { t } from "$lib/i18n";
  import type { Track } from "$lib/ipc/bindings/Track";
  import { unplayableOf } from "$lib/stores/unplayable.svelte";
  import IconDownload from "~icons/solar/download-minimalistic-linear";

  /** `track`: the button is for one track; one YouTube will not play has nothing to download (spec 017). */
  let { kind, id, label, track }: { kind: DownloadKind; id: string; label: string; track?: Track } = $props();
  let busy = $state(false);
  const grey = $derived(track ? unplayableOf(track) : undefined);

  async function download() {
    busy = true;
    try {
      await invoke("catalog_download", { kind, id });
      toasts.push(kind === "artist" ? t.downloadButton.discography : t.downloadButton.adding);
    } catch (e) {
      toasts.push(e instanceof Error ? e.message : t.trackMenu.failed, "error");
    } finally {
      busy = false;
    }
  }
</script>

<button
  type="button"
  disabled={busy || !!grey}
  title={grey ? t.unplayable[grey.kind] : undefined}
  class="flex h-10 items-center gap-2 rounded-full bg-fill-2 px-4 text-[13px] font-medium backdrop-blur hover:bg-fill-3 disabled:opacity-50"
  onclick={download}
>
  <IconDownload class="size-4" />{label}
</button>
