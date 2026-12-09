<script lang="ts">
  // «Custom…» of the sleep timer: a minutes field (1–720, digits only), Enter starts. Mounted
  // once at the app's root (a dialog inside the player bar would be clipped by its container).
  import { layout } from "$lib/stores/layout.svelte";
  import { player } from "$lib/stores/player.svelte";
  import { parseMinutes } from "$lib/stores/sleepTimer";
  import { t } from "$lib/i18n";
  import { startSleep } from "./sleepActions";
  import Modal from "./Modal.svelte";

  let text = $state("");
  let touched = $state(false);
  let input = $state<HTMLInputElement>();
  const minutes = $derived(parseMinutes(text));

  // Opens with the running length, if there is one.
  $effect(() => {
    if (!layout.sleepCustom) return;
    const running = player.sleep;
    text = running?.kind === "after" && running.minutes ? String(running.minutes) : "";
    touched = false;
    queueMicrotask(() => input?.select());
  });

  function submit() {
    touched = true;
    if (minutes === null) return;
    layout.sleepCustom = false;
    void startSleep({ kind: "after", minutes });
  }
</script>

<Modal
  open={layout.sleepCustom}
  title={t.sleep.customTitle}
  onclose={() => (layout.sleepCustom = false)}
  width={340}
>
  <form
    onsubmit={(e) => {
      e.preventDefault();
      submit();
    }}
  >
    <label class="mb-1.5 block text-[13px] text-ink-2" for="sleep-minutes"
      >{t.sleep.customLabel}</label
    >
    <input
      id="sleep-minutes"
      bind:this={input}
      bind:value={text}
      inputmode="numeric"
      autocomplete="off"
      aria-invalid={touched && minutes === null}
      class="h-10 w-full rounded-md bg-fill-2 px-3 text-[14px] ring-1 ring-line outline-none focus:ring-white/40"
      oninput={() => (touched = true)}
    />
    {#if touched && minutes === null}
      <p class="mt-1.5 text-[12px] text-danger" role="alert">{t.sleep.customInvalid}</p>
    {/if}
    <div class="mt-5 flex justify-end gap-2">
      <button
        type="button"
        class="h-9 rounded-full px-4 text-[13px] text-ink-2 hover:bg-fill-2"
        onclick={() => (layout.sleepCustom = false)}
      >
        {t.common.cancel}
      </button>
      <button
        type="submit"
        disabled={minutes === null}
        class="h-9 rounded-full bg-ink px-5 text-[13px] font-semibold text-black disabled:opacity-40"
      >
        {t.sleep.start}
      </button>
    </div>
  </form>
</Modal>
