<script lang="ts">
  // Hold to hear the music without the equalizer, at the same loudness (spec 018, US3).
  import { onDestroy } from "svelte";
  import { t } from "$lib/i18n";
  import { eq, type EqStore } from "$lib/stores/eq.svelte";
  import { createCompare } from "./compare";

  let { store = eq }: { store?: EqStore } = $props();

  const compare = createCompare({ set: (on) => store.compare(on), get: () => store.comparing });
  onDestroy(() => store.compare(false));
</script>

<button
  type="button"
  aria-pressed={store.comparing}
  data-tip={t.eq.compareHint}
  data-eq-compare
  class="h-9 shrink-0 touch-none rounded-full px-4 text-[13px] font-semibold select-none transition-colors
    {store.comparing ? 'bg-ink text-black' : 'bg-fill-2 text-ink hover:bg-fill-3'}"
  onpointerdown={compare.pointerDown}
  onpointerup={compare.pointerUp}
  onpointercancel={compare.pointerCancel}
  onlostpointercapture={compare.lostCapture}
  onkeydown={compare.keyDown}
  onkeyup={compare.keyUp}
  onblur={compare.blur}
  onclick={compare.click}
  oncontextmenu={(e) => e.preventDefault()}
>
  {t.eq.compare}
</button>
