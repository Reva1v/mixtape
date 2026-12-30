<script lang="ts">
  // Home's way into «Поиск новых интересов» (spec 012). Offline it stays on screen but is
  // disabled and says why, so the feature never looks like it vanished.
  import { t } from "$lib/i18n";
  import { net } from "$lib/stores/net.svelte";
  import { router } from "$lib/stores/router.svelte";
  import { pressable } from "$lib/motion";
  import IconCompass from "~icons/solar/compass-big-linear";
  import IconForward from "~icons/solar/alt-arrow-right-linear";

  const online = $derived(net.online);
</script>

<button
  type="button"
  data-discover-card
  disabled={!online}
  class="group flex h-14 w-full min-w-0 items-center gap-3.5 overflow-hidden rounded-[5px] bg-white/[0.055] pr-4 text-left transition-colors
    hover:bg-white/[0.09] disabled:pointer-events-none disabled:opacity-50"
  onclick={() => router.go({ name: "discover" })}
  {@attach pressable(0.985)}
>
  <div class="grid h-14 w-[56px] shrink-0 place-items-center bg-white/[0.06] text-ink-2">
    <IconCompass class="size-6" />
  </div>
  <div class="min-w-0 flex-1">
    <div class="truncate text-[14px] font-medium">{t.discover.title}</div>
    <div class="truncate text-[12.5px] text-ink-3">
      {online ? t.discover.tagline : t.discover.needInternet}
    </div>
  </div>
  <IconForward
    class="size-4 shrink-0 text-ink-3 transition-transform group-hover:translate-x-0.5"
  />
</button>
