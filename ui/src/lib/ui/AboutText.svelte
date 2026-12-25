<script lang="ts">
  // «About the artist»: the first lines, the last one fading, «More» opens the rest. The box's height
  // moves on a spring; it is the last section, so only the source line under it moves with it.
  import { t } from "$lib/i18n";
  import { fadeSpring, pressable } from "$lib/motion";
  import IconDown from "~icons/solar/alt-arrow-down-linear";
  import IconUp from "~icons/solar/alt-arrow-up-linear";

  let { text, lines = 5 }: { text: string; /** Shown before «More». */ lines?: number } = $props();
  const tr = $derived(t.related);

  /** A line is 21 px. */
  const SHUT = $derived(lines * 21);
  let open = $state(false);
  /** The height of the whole text, 0 until measured. */
  let full = $state(0);
  /** It does not fit. */
  const cut = $derived(full > SHUT + 1);

  // A fade at the foot and not a line clamp: a clamp's «…» lands alone on an empty line when the
  // last line is the gap between two paragraphs.
  const measure = (p: HTMLElement) => {
    const read = () => (full = p.offsetHeight);
    read();
    const ro = new ResizeObserver(read);
    ro.observe(p);
    return () => ro.disconnect();
  };
</script>

<div class="box overflow-hidden" class:shut={cut && !open} style:height={cut ? `${open ? full : SHUT}px` : undefined}>
  <p {@attach measure} class="text-[13.5px] leading-[21px] whitespace-pre-line text-ink-2 select-text">{text}</p>
</div>
{#if cut}
  <button
    type="button"
    aria-expanded={open}
    class="mt-2 flex h-8 items-center gap-1 rounded-md text-[13px] font-semibold text-ink hover:underline"
    {@attach pressable(0.95)}
    onclick={() => (open = !open)}
    transition:fadeSpring
  >
    {open ? tr.less : tr.more}
    {#if open}<IconUp class="size-4" />{:else}<IconDown class="size-4" />{/if}
  </button>
{/if}

<style>
  /* Registered, so the fade can go with the height. */
  @property --foot-fade {
    syntax: "<length>";
    inherits: false;
    initial-value: 0px;
  }
  .box {
    --foot-fade: 0px;
    mask-image: linear-gradient(180deg, #000 calc(100% - var(--foot-fade)), transparent 100%);
    transition:
      height var(--spring-smooth-ms) var(--ease-out-soft),
      --foot-fade var(--spring-smooth-ms) var(--ease-out-soft);
  }
  .box.shut {
    --foot-fade: 42px;
  }
  @media (prefers-reduced-motion: reduce) {
    .box {
      transition: none;
    }
  }
</style>
