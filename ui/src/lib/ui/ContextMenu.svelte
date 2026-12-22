<script lang="ts">
  import { menu } from "$lib/stores/overlay.svelte";
  import { embedded } from "$lib/ipc/embed";
  import { rise } from "$lib/motion";
  import { escapeLayer } from "$lib/stores/escape";
  import IconCheck from "~icons/solar/unread-linear";

  let el = $state<HTMLDivElement>();
  let pos = $state({ x: 0, y: 0 });

  // Keep the menu inside the window.
  $effect(() => {
    if (!menu.open || menu.docked || !el) return;
    const r = el.getBoundingClientRect();
    pos = {
      x: Math.min(menu.x, window.innerWidth - r.width - 8),
      y: menu.y + r.height > window.innerHeight - 8 ? Math.max(8, menu.y - r.height) : menu.y,
    };
  });

  // Esc closes only the menu, not the layer it was opened over.
  $effect(() => {
    if (menu.open) return escapeLayer(() => menu.close());
  });
</script>

<svelte:window onblur={() => menu.close()} />

{#if menu.open}
  <div
    class="fixed inset-0 z-50"
    role="presentation"
    onpointerdown={() => menu.close()}
    oncontextmenu={(e) => {
      e.preventDefault();
      menu.close();
    }}
  ></div>
  <!-- A menu opened from a menu item takes its place with the same movement. -->
  {#key menu.items}
    <!-- Opaque and unscaled on purpose: a fading backdrop-filter or a scale animation
         makes WebView2 draw the menu soft until the transition ends. -->
    <div
      bind:this={el}
      role="menu"
      tabindex="-1"
      class="fixed z-50 min-w-56 bg-raised p-1.5 shadow-pop
        {menu.docked ? 'above-bar right-(--gap) rounded-xl ring-1 ring-line' : 'rounded-lg'} {embedded ? 'embedded' : ''}"
      style:left={menu.docked ? undefined : `${pos.x}px`}
      style:top={menu.docked ? undefined : `${pos.y}px`}
      transition:rise|global={{ y: menu.docked ? 12 : -6 }}
    >
      {#each menu.items as item, i (i)}
        {#if item === "separator"}
          <div class="mx-2 my-1 h-px bg-line"></div>
        {:else}
          <button
            type="button"
            role="menuitem"
            disabled={item.disabled}
            class="flex w-full items-center gap-3 rounded-md px-2.5 py-2 text-left text-[13px] transition-colors
              hover:bg-fill-2 disabled:pointer-events-none disabled:opacity-40
              {item.danger ? 'text-danger' : 'text-ink'}"
            onclick={() => {
              menu.close();
              item.action();
            }}
          >
            {#if item.icon}
              <item.icon class="size-4 shrink-0 text-ink-2" />
            {/if}
            <span class="flex-1">
              {item.label}
              {#if item.hint}<span class="block text-[11.5px] text-ink-3">{item.hint}</span>{/if}
            </span>
            {#if item.keys}
              <kbd class="shrink-0 pl-4 font-sans text-[11.5px] text-ink-3">{item.keys}</kbd>
            {/if}
            {#if item.checked}
              <IconCheck class="size-4 shrink-0 text-ink" />
            {/if}
          </button>
        {/if}
      {/each}
    </div>
  {/key}
{/if}
