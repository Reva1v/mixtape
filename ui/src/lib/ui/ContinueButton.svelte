<script lang="ts">
  // «Continue on <phone>»: hands the queue to the paired phone. Shown only while paired. When it
  // can't work it stays focusable (aria-disabled) so the tooltip says why; a spinner shows while
  // the handoff is on its way. It stands in the player bar only
  // (owner, 2026-12-30); «C» works in the full-screen player too.
  import { carry } from "$lib/stores/carry.svelte";
  import { pressable } from "$lib/motion";
  import IconPhone from "~icons/solar/smartphone-linear";
  import IconLoader from "~icons/lucide/loader-circle";

  /** `icon`: the glyph's size classes, so it matches the buttons beside it. */
  let { class: cls = "", icon = "size-[19px]" }: { class?: string; icon?: string } = $props();

  const v = $derived(carry.view);
</script>

{#if v.visible}
  <button
    type="button"
    aria-label={v.label}
    aria-disabled={v.disabled}
    aria-busy={v.sending}
    data-continue
    data-tip={v.disabled && v.reason ? v.reason : v.label}
    {@attach pressable(0.86)}
    class="grid size-8 place-items-center rounded-md transition-colors {v.disabled
      ? 'cursor-default text-[#8a8a8e]/50'
      : 'text-[#8a8a8e] hover:text-ink'} {cls}"
    onclick={() => void carry.send()}
  >
    {#if v.sending}<IconLoader class="{icon} animate-spin" />{:else}<IconPhone class={icon} />{/if}
  </button>
{/if}
