<script lang="ts">
  // Connect a YouTube Music account (T064–T065, spec 022). Where the host can, the main way is the
  // person's own browser: Mixtape shows a code and waits. The Google sign-in window is the second
  // way (and the only one without the `browser_sign_in` cap); pasting browser cookies (Netscape
  // cookies.txt or EditThisCookie JSON) stays for when Google refuses the embedded window.
  import { tick, untrack } from "svelte";
  import { downloads } from "$lib/stores/downloads.svelte";
  import { timeLeft } from "$lib/stores/browserSignIn";
  import { toasts } from "$lib/stores/overlay.svelte";
  import { followHeight } from "$lib/motion";
  import { t } from "$lib/i18n";
  import Modal from "./Modal.svelte";
  import IconFile from "~icons/solar/file-text-linear";
  import IconWindow from "~icons/solar/window-frame-linear";
  import IconGoogle from "~icons/ph/google-logo-bold";

  let text = $state("");
  let error = $state("");
  let busy = $state(false);
  let fileInput = $state<HTMLInputElement>();
  let manual = $state(false);
  let body = $state<HTMLElement>();
  let copied = $state<"code" | "link" | null>(null);
  let now = $state(Date.now());
  /** Grows with every opening: a sign-in window of an earlier one may not write here. */
  let attempt = 0;

  // What the waiting and failed states last said, kept while they fade out.
  let waiting = $state.raw({ code: "", url: "", expiresAt: 0 });
  let failMessage = $state("");
  $effect.pre(() => {
    const b = downloads.browser;
    if (b.step === "waiting") waiting = b;
    if (b.step === "failed") failMessage = b.message ?? "";
  });

  const step = $derived(downloads.browser.step);
  const reason = $derived(downloads.browser.step === "failed" ? downloads.browser.reason : null);
  const view = $derived(
    manual ? "manual" : !downloads.hasBrowser ? "legacy" : step === "waiting" ? "wait" : "choose",
  );

  // Start clean every time the dialog opens.
  $effect(() => {
    if (!downloads.connectOpen) return;
    untrack(() => {
      attempt++;
      text = "";
      error = "";
      failMessage = "";
      busy = false;
      manual = false;
      copied = null;
      downloads.browserFlow.reset();
    });
  });

  // The expired notice asks for a way to start at once.
  $effect(() => {
    const way = downloads.connectStart;
    if (!way || !downloads.connectOpen || downloads.hasBrowser === undefined) return;
    untrack(() => {
      downloads.connectStart = null;
      if (!downloads.hasBrowser) return;
      if (way === "window") void signIn();
      else void downloads.browserFlow.start();
    });
  });

  // The clock of the code runs only while it is on screen.
  $effect(() => {
    if (!downloads.connectOpen || step !== "waiting") return;
    const beat = () => {
      now = Date.now();
      downloads.browserFlow.tick();
    };
    untrack(beat);
    const id = setInterval(beat, 1000);
    return () => clearInterval(id);
  });

  $effect(() => {
    if (!copied) return;
    const id = setTimeout(() => (copied = null), 1600);
    return () => clearTimeout(id);
  });

  // Keyboard: each state hands the focus to its main control (the one that had it went away).
  $effect(() => {
    const at = view;
    const ready = !busy && step !== "starting";
    if (!downloads.connectOpen || at === "legacy" || !ready) return;
    void tick().then(() =>
      body?.querySelector<HTMLElement>(`[data-focus="${at}"]`)?.focus({ preventScroll: true }),
    );
  });

  async function signIn() {
    if (busy) return;
    downloads.browserFlow.reset();
    const mine = attempt;
    busy = true;
    error = "";
    try {
      await downloads.signIn();
      downloads.finishConnect();
    } catch (err) {
      if (mine !== attempt) return;
      const msg = err instanceof Error && err.message ? err.message : t.connect.signInFailed;
      if (msg !== t.connect.signInCancelled) error = msg;
    } finally {
      if (mine === attempt) busy = false;
    }
  }

  function browserSignIn() {
    error = "";
    void downloads.browserFlow.start();
  }

  async function copy(what: "code" | "link") {
    try {
      await navigator.clipboard.writeText(what === "code" ? waiting.code : waiting.url);
      copied = what;
    } catch {
      toasts.push(t.connect.copyFailed, "error");
    }
  }

  function showManual(on: boolean) {
    if (on) downloads.browserFlow.reset();
    manual = on;
    error = "";
  }

  async function pickFile(e: Event) {
    const input = e.currentTarget as HTMLInputElement;
    const file = input.files?.[0];
    input.value = "";
    if (!file) return;
    if (file.size > 1024 * 1024) {
      error = t.connect.tooBig;
      return;
    }
    text = await file.text();
    error = "";
  }

  async function submit(e: SubmitEvent) {
    e.preventDefault();
    if (!text.trim() || busy) return;
    busy = true;
    error = "";
    try {
      await downloads.connect(text);
      downloads.finishConnect();
    } catch (err) {
      error = err instanceof Error && err.message ? err.message : t.connect.failed;
    } finally {
      busy = false;
    }
  }

  /** One of the faces stacked in a grid cell: the cell keeps the size of the largest, so nothing
   * moves when they change. A hidden face leaves the tab order with its visibility. */
  const face = (on: boolean) =>
    "col-start-1 row-start-1 " +
    (on
      ? "transition-opacity duration-200"
      : "invisible opacity-0 transition-[opacity,visibility] duration-150");

  const primary =
    "flex h-10 w-full items-center justify-center gap-2 rounded-full bg-ink text-[13.5px] font-semibold text-black " +
    "transition-[background-color,opacity] hover:bg-[#dcdcdc] disabled:opacity-60 disabled:hover:bg-ink";
  const quiet = "h-8 rounded-full px-3 text-[13px] text-ink-2 hover:bg-fill-2";
</script>

{#snippet footerCancel()}
  <button type="button" class={quiet} onclick={() => downloads.closeConnect()}
    >{t.common.cancel}</button
  >
{/snippet}

<Modal
  open={downloads.connectOpen}
  title={t.connect.title}
  onclose={() => downloads.closeConnect()}
  width={440}
>
  <div class="[overflow-clip-margin:6px]" {@attach followHeight()}>
    <div bind:this={body} class="flow-root">
      {#if view === "legacy"}
        <p class="text-[13px] leading-snug text-ink-2">
          {t.connect.intro}
        </p>
        {#if error}
          <p class="mt-3 text-[13px] leading-snug text-danger">{error}</p>
        {/if}
        <button type="button" disabled={busy} class="mt-5 {primary}" onclick={signIn}>
          <IconGoogle class="size-4" />{busy ? t.connect.waiting : t.connect.signIn}
        </button>
        <div class="mt-3 flex items-center justify-between">
          <button
            type="button"
            class="text-[12.5px] text-ink-3 hover:text-ink"
            onclick={() => showManual(true)}
          >
            {t.connect.manual}
          </button>
          {@render footerCancel()}
        </div>
      {:else if view === "manual"}
        <ol
          class="mb-4 list-decimal space-y-1.5 pl-5 text-[13px] leading-snug text-ink-2 marker:text-ink-3"
        >
          <li>
            {t.connect.step1[0]} <span class="text-ink">music.youtube.com</span>{t.connect.step1[1]}
          </li>
          <li>
            {t.connect.step2[0]} <span class="text-ink">{t.connect.step2[1]}</span>
            {t.connect.step2[2]}
            <span class="text-ink">EditThisCookie</span>{t.connect.step2[3]}
          </li>
          <li>{t.connect.step3}</li>
        </ol>
        <form onsubmit={submit}>
          <textarea
            bind:value={text}
            data-focus="manual"
            spellcheck="false"
            placeholder="# Netscape HTTP Cookie File&#10;.youtube.com&#9;TRUE&#9;/&#9;TRUE&#9;…"
            aria-label={t.connect.cookiesField}
            class="h-36 w-full resize-none rounded-md bg-fill-2 px-3 py-2.5 font-mono text-[12px] leading-relaxed text-ink outline-none ring-1 ring-line
              placeholder:text-ink-3 focus:ring-white/40"></textarea>
          <input
            bind:this={fileInput}
            type="file"
            accept=".txt,.json,text/plain,application/json"
            class="hidden"
            onchange={pickFile}
          />

          {#if error}
            <p class="mt-2 text-[13px] leading-snug text-danger">{error}</p>
          {/if}
          <p class="mt-2 text-[12px] leading-snug text-ink-3">{t.connect.stored}</p>

          <div class="mt-5 flex items-center gap-2">
            <button
              type="button"
              class="flex h-9 items-center gap-2 rounded-full bg-fill-2 px-4 text-[13px] font-medium text-ink transition-colors hover:bg-fill-3"
              onclick={() => fileInput?.click()}
            >
              <IconFile class="size-4" />{t.connect.chooseFile}
            </button>
            <div class="flex-1"></div>
            <button
              type="button"
              class="h-9 rounded-full px-4 text-[13px] text-ink-2 hover:bg-fill-2"
              onclick={() => showManual(false)}
            >
              {t.nav.back}
            </button>
            <button
              type="submit"
              disabled={!text.trim() || busy}
              class="h-9 rounded-full bg-ink px-5 text-[13px] font-semibold text-black transition-[background-color,opacity] hover:bg-[#dcdcdc] disabled:opacity-40 disabled:hover:bg-ink"
            >
              {busy ? t.connect.checking : t.connect.connect}
            </button>
          </div>
        </form>
      {:else}
        <!-- Both states share one cell, so the dialog keeps its height and «Отмена» its place. -->
        <div class="grid">
          <div class="flex flex-col {face(view === 'choose')}" data-state="choose">
            <!-- Room for a sentence and two lines of the core's message, so a failure does not grow the dialog. -->
            <div
              class="grid min-h-[3.75rem] content-start text-[13px] leading-snug text-ink-2"
              aria-live="polite"
            >
              <p class={face(!reason)}>{t.connect.browserIntro}</p>
              <p class={face(reason === "refused")}>{t.connect.refused}</p>
              <p class={face(reason === "expired")}>{t.connect.codeExpired}</p>
              <div class={face(reason === "failed")}>
                <p>{t.connect.browserFailed}</p>
                {#if failMessage}
                  <p
                    class="mt-1.5 line-clamp-2 text-[12px] break-words text-ink-3 select-text"
                    title={failMessage}
                  >
                    {failMessage}
                  </p>
                {/if}
              </div>
            </div>
            {#if error}
              <p class="mt-3 text-[13px] leading-snug text-danger" role="alert">{error}</p>
            {/if}
            <div class="mt-auto pt-4">
              <button
                type="button"
                data-focus="choose"
                data-browser-sign-in
                disabled={busy || step === "starting"}
                class={primary}
                onclick={browserSignIn}
              >
                <span class="grid">
                  <span
                    class="flex items-center justify-center gap-2 {face(
                      !reason && step !== 'starting',
                    )}"
                  >
                    <IconGoogle class="size-4" />{t.connect.browserSignIn}
                  </span>
                  <span class="flex items-center justify-center gap-2 {face(step === 'starting')}">
                    <IconGoogle class="size-4" />{t.connect.browserOpening}
                  </span>
                  <span class="flex items-center justify-center gap-2 {face(!!reason)}">
                    <IconGoogle class="size-4" />{t.connect.retry}
                  </span>
                </span>
              </button>
              <button
                type="button"
                data-window-sign-in
                disabled={busy || step === "starting"}
                class="mt-2.5 flex w-full items-center gap-3 rounded-lg px-3.5 py-2.5 text-left ring-1 ring-line transition-[background-color,opacity]
                  hover:bg-fill-2 disabled:opacity-60 disabled:hover:bg-transparent"
                onclick={signIn}
              >
                <IconWindow class="size-5 shrink-0 text-ink-2" />
                <span class="min-w-0 flex-1">
                  <span class="grid text-[13px] font-medium text-ink">
                    <span class={face(!busy)}>{t.connect.windowWay}</span>
                    <span class={face(busy)}>{t.connect.waiting}</span>
                  </span>
                  <span class="mt-0.5 block text-[12px] leading-snug text-ink-3"
                    >{t.connect.windowWayHint}</span
                  >
                </span>
              </button>
              <div class="mt-3 flex items-center justify-between gap-3">
                <button
                  type="button"
                  data-manual
                  class="text-left text-[12px] text-ink-3 hover:text-ink"
                  onclick={() => showManual(true)}
                >
                  {t.connect.manual}
                </button>
                {@render footerCancel()}
              </div>
            </div>
          </div>

          <div class="flex flex-col {face(view === 'wait')}" data-state="wait">
            <p class="text-[13px] leading-snug text-ink-2" aria-live="polite">
              {t.connect.codeHint}
            </p>
            <div class="mt-4 rounded-lg bg-fill-2 py-3.5 text-center">
              <output
                class="font-mono text-[32px] leading-none font-semibold tracking-[0.12em] text-ink select-all"
                aria-label={t.connect.codeLabel}>{waiting.code || "\u00a0"}</output
              >
            </div>
            <p class="mt-2 text-center text-[12px] leading-snug break-all text-ink-3 select-all">
              {waiting.url || " "}
            </p>
            <div class="mt-3 grid grid-cols-2 gap-2">
              <button
                type="button"
                data-focus="wait"
                class="h-9 rounded-full bg-ink px-3 text-[13px] font-semibold text-black transition-[background-color] hover:bg-[#dcdcdc]"
                onclick={() => copy("code")}
              >
                <span class="grid justify-items-center">
                  <span class={face(copied !== "code")}>{t.connect.copyCode}</span>
                  <span class={face(copied === "code")}>{t.connect.copied}</span>
                </span>
              </button>
              <button
                type="button"
                class="h-9 rounded-full bg-fill-2 px-3 text-[13px] font-medium text-ink transition-colors hover:bg-fill-3"
                onclick={() => copy("link")}
              >
                <span class="grid justify-items-center">
                  <span class={face(copied !== "link")}>{t.connect.copyLink}</span>
                  <span class={face(copied === "link")}>{t.connect.copied}</span>
                </span>
              </button>
            </div>
            <div class="mt-auto flex items-center justify-between gap-3 pt-3">
              <span class="text-[12px] text-ink-3 tabular-nums">
                {waiting.expiresAt ? t.connect.timeLeft(timeLeft(waiting.expiresAt - now)) : ""}
              </span>
              <button
                type="button"
                data-cancel-wait
                class={quiet}
                onclick={() => downloads.browserFlow.reset()}
              >
                {t.common.cancel}
              </button>
            </div>
          </div>
        </div>
      {/if}
    </div>
  </div>
</Modal>
