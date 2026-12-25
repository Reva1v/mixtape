<script lang="ts">
  // «About the artist»: five lines, «More» opens the rest. The text's height moves on a spring;
  // it is the last section, so only the source line under it moves with it.
  import { tick } from "svelte";
  import { t } from "$lib/i18n";
  import { fadeSpring, pressable, springCss, springs } from "$lib/motion";
  import IconDown from "~icons/solar/alt-arrow-down-linear";
  import IconUp from "~icons/solar/alt-arrow-up-linear";

  let { text }: { text: string } = $props();
  const tr = $derived(t.related);

  /** Five lines of 21 px. */
  const SHUT = 105;
  let open = $state(false);
  /** While the box moves the text is whole, and clipped by the box. */
  let moving = $state(false);
  /** The text does not fit five lines. */
  let cut = $state(false);
  let box = $state<HTMLElement>();
  let anim: Animation | null = null;

  const measure = (p: HTMLElement) => {
    // Read `text` here so a new text is measured again.
    void text;
    const read = () => {
      if (!open && !moving) cut = p.scrollHeight > p.clientHeight + 1;
    };
    read();
    const ro = new ResizeObserver(read);
    ro.observe(p);
    return () => ro.disconnect();
  };

  async function toggle() {
    const el = box;
    const from = el?.offsetHeight ?? 0;
    anim?.cancel();
    anim = null;
    open = !open;
    if (!el || matchMedia("(prefers-reduced-motion: reduce)").matches) {
      moving = false;
      return;
    }
    moving = true;
    await tick();
    const to = open ? el.scrollHeight : SHUT;
    const spring = springCss(springs.smooth);
    const run = el.animate([{ height: `${from}px` }, { height: `${to}px` }], {
      duration: parseFloat(spring.ms),
      easing: spring.ease,
      fill: "forwards",
    });
    anim = run;
    run.onfinish = async () => {
      if (anim !== run) return;
      moving = false;
      // The clamp is back before the held height is let go, so nothing flashes.
      await tick();
      run.cancel();
      if (anim === run) anim = null;
    };
  }
</script>

<div bind:this={box} class="overflow-hidden">
  <p {@attach measure} class="text-[13.5px] leading-[21px] whitespace-pre-line text-ink-2 select-text" class:clamped={!open && !moving}>
    {text}
  </p>
</div>
{#if cut || open}
  <button
    type="button"
    aria-expanded={open}
    class="mt-2 flex h-8 items-center gap-1 rounded-md text-[13px] font-semibold text-ink hover:underline"
    {@attach pressable(0.95)}
    onclick={toggle}
    transition:fadeSpring
  >
    {open ? tr.less : tr.more}
    {#if open}<IconUp class="size-4" />{:else}<IconDown class="size-4" />{/if}
  </button>
{/if}

<style>
  .clamped {
    display: -webkit-box;
    -webkit-box-orient: vertical;
    -webkit-line-clamp: 5;
    line-clamp: 5;
    overflow: hidden;
  }
</style>
