// Player state mirrored from the Rust core. Updates are applied field by field, so a
// position update only wakes what reads the position; `playing` and `currentId` change
// only when the status or the track does. Position arrives now and then (and on every
// status/track/seek change); progress UI extrapolates it with `livePosition()` and
// redraws through `followProgress()`, a few times a second rather than every frame.

import { untrack } from "svelte";
import { Channel, invoke, on } from "$lib/ipc";
import { toasts } from "./overlay.svelte";
import { room } from "./room.svelte";
import { prefs } from "./prefs.svelte";
import { downloads } from "./downloads.svelte";
import { mixNotice } from "./mixSeeds";
import { layout } from "./layout.svelte";
import { t } from "$lib/i18n";
import type { Track } from "$lib/ipc/bindings/Track";
import type { Repeat } from "$lib/ipc/bindings/Repeat";
import type { PlaybackState } from "$lib/ipc/bindings/PlaybackState";
import type { TrackChanged } from "$lib/ipc/bindings/TrackChanged";
import type { PlaysChanged } from "$lib/ipc/bindings/PlaysChanged";
import type { UnplayableChanged } from "$lib/ipc/bindings/UnplayableChanged";
import { playCounts } from "./playCounts.svelte";
import { unplayable } from "./unplayable.svelte";
import type { QueueView } from "$lib/ipc/bindings/QueueView";
import type { MixStartReport } from "$lib/ipc/bindings/MixStartReport";
import type { PlaySource } from "$lib/ipc/bindings/PlaySource";
import type { SleepRequest } from "$lib/ipc/bindings/SleepRequest";
import type { SleepView } from "$lib/ipc/bindings/SleepView";
import { sameSleep, sleepRemaining } from "./sleepTimer";

/** In a room some controls belong to the host: a press says so instead of doing anything
 * (the buttons are disabled; this is for the keys and the lyrics lines). */
function refused(text: string): Promise<void> {
  toasts.push(text);
  return Promise.resolve();
}

class Player {
  state = $state<PlaybackState>({
    status: "idle",
    positionMs: 0,
    durationMs: 0,
    volume: 0.8,
    repeat: "off",
    shuffle: false,
    timestampMs: 0,
  });
  track = $state.raw<Track | null>(null);
  palette = $state.raw<string[]>([]);
  /** Bumped when the queue changes so panels refetch. */
  queueVersion = $state(0);
  /** Playlist id of the Home mix card that started the running mix, if any. */
  mixSource = $state<string | null>(null);

  playing = $derived(this.state.status === "playing");
  currentId = $derived(this.state.trackId ?? null);

  async init() {
    const channel = new Channel<PlaybackState>();
    channel.onmessage = (s) => {
      this.#receivedAt = performance.now();
      // Only fields whose value changed notify their readers.
      const st = this.state;
      st.trackId = s.trackId;
      st.status = s.status;
      st.positionMs = s.positionMs;
      st.durationMs = s.durationMs;
      st.volume = s.volume;
      st.repeat = s.repeat;
      st.shuffle = s.shuffle;
      st.timestampMs = s.timestampMs;
      // The core leaves the key out unless the current item is a live broadcast.
      st.live = s.live ?? false;
      // Arrives with every state but changes only when the timer does.
      if (!sameSleep(st.sleep, s.sleep)) st.sleep = s.sleep;
    };
    await on<TrackChanged>("track:changed", (e) => {
      this.track = e.track;
      this.palette = e.palette;
      applyAccent(e.palette);
    });
    await on("queue:changed", () => {
      this.queueVersion++;
      void this.#readMixSource();
    });
    void this.#readMixSource();
    // A like, a finished download or «Скачать» changes the playing track's row: refresh
    // the copy the players and menus show (the palette stays).
    await on("library:changed", () => void this.refreshTrack());
    // A counted play raises the number on every open row of that track (no list reload).
    await on<PlaysChanged>("plays:changed", (e) => playCounts.apply(e));
    // A mark set or cleared (spec 017) greys or restores every open row of that track.
    await on<UnplayableChanged>("track:unplayable", (e) => unplayable.apply(e));
    // A broadcast went off air; the core moves on to the next item itself.
    await on<string>("live:ended", () => toasts.push(t.playerToasts.liveEnded));
    // The mix ran out and YouTube Music is out of reach.
    await on("mix:offline", () =>
      toasts.push(t.playerToasts.mixOffline, "error", 12000, {
        label: t.playerToasts.continueLocal,
        run: () => void invoke("mix_continue_local").catch(() => {}),
      }),
    );
    await invoke("player_subscribe", { channel });
  }

  #receivedAt = 0;

  /** Position extrapolated from the last update while playing. */
  livePosition(): number {
    const s = this.state;
    if (s.status !== "playing") return s.positionMs;
    const ms = s.positionMs + (performance.now() - this.#receivedAt);
    return Math.min(ms, s.durationMs || ms);
  }

  /** Whether a track is a live broadcast. For the playing one the player knows best (its
   * source is open); elsewhere the row's own mark (`marked`) is what there is. */
  isLive(trackId: string, marked?: boolean): boolean {
    return this.currentId === trackId ? !!this.state.live : !!marked;
  }

  /** The sleep timer, if one runs. */
  get sleep(): SleepView | undefined {
    return this.state.sleep;
  }

  /** Milliseconds until the sleep timer fires (`now` in unix ms); `null` without a timer. */
  sleepRemaining(now: number): number | null {
    return sleepRemaining(this.state.sleep, now, this.state.durationMs, this.livePosition());
  }

  async setSleep(request: SleepRequest): Promise<SleepView> {
    const view = await invoke<SleepView>("player_sleep_set", { request });
    this.state.sleep = view;
    return view;
  }

  async cancelSleep() {
    await invoke("player_sleep_cancel");
    this.state.sleep = undefined;
  }

  play(source: PlaySource, startIndex = 0) {
    return invoke("play", { source, startIndex });
  }
  toggle() {
    return invoke("player_toggle");
  }
  next() {
    if (room.locked) return refused(t.room.locked);
    return invoke("player_next");
  }
  prev() {
    if (room.locked) return refused(t.room.locked);
    return invoke("player_prev");
  }
  seek(positionMs: number) {
    // A live broadcast has no timeline: every seek (keys, lyrics lines) does nothing.
    if (this.state.live) return Promise.resolve();
    if (room.locked) return refused(t.room.locked);
    this.state.positionMs = positionMs;
    this.#receivedAt = performance.now();
    return invoke("player_seek", { positionMs: Math.round(positionMs) });
  }
  /** A seek picked on a timeline: never past the last second, so dragging to the very end
   * still plays the end instead of moving on to the next track. */
  scrubTo(positionMs: number) {
    const last = Math.max(0, this.state.durationMs - 1000);
    return this.seek(Math.min(Math.max(positionMs, 0), last));
  }
  setVolume(volume: number) {
    this.state.volume = volume;
    return invoke("player_set_volume", { volume });
  }
  setRepeat(repeat: Repeat) {
    if (room.guest) return refused(t.room.guestOnly);
    this.state.repeat = repeat;
    return invoke("player_set_repeat", { repeat });
  }
  cycleRepeat() {
    const order: Repeat[] = ["off", "all", "one"];
    return this.setRepeat(order[(order.indexOf(this.state.repeat) + 1) % order.length]);
  }
  toggleShuffle() {
    if (room.guest) return refused(t.room.guestOnly);
    this.state.shuffle = !this.state.shuffle;
    return invoke("player_set_shuffle", { on: this.state.shuffle });
  }
  queueAdd(trackIds: string[], position: "next" | "end") {
    return invoke("queue_add", { trackIds, position });
  }
  async refreshTrack() {
    const id = this.track?.id;
    if (!id) return;
    const fresh = await invoke<Track | null>("track_get", { id }).catch(() => null);
    if (fresh && this.track?.id === id) this.track = fresh;
  }

  async #readMixSource() {
    const q = await invoke<QueueView>("queue_get").catch(() => null);
    if (q) this.mixSource = q.mixSource ?? null;
  }

  /** Replaces the queue with a mix built from this track (US3). */
  mix(trackId: string) {
    return this.startMix(() => invoke("mix_start", { trackId }));
  }

  /**
   * «Микс из выбранных»: the core plays the selected tracks at once and swaps in the blend when it
   * is ready (spec 011). Resolves with the report, or `null` when the start failed (the error is
   * already on screen; the caller keeps the selection). A mix that only plays the seeds is not a
   * failure: the toast says why.
   */
  async mixSeeds(trackIds: string[]): Promise<MixStartReport | null> {
    const got: { report: MixStartReport | null } = { report: null };
    await this.startMix(async () => {
      got.report = await invoke<MixStartReport>("mix_start_seeds", { trackIds });
    });
    const notice = got.report && mixNotice(got.report);
    if (notice)
      toasts.push(
        notice.text,
        notice.level,
        notice.connect ? 12000 : 6000,
        notice.connect ? { label: t.connect.connect, run: () => (downloads.connectOpen = true) } : undefined,
      );
    return got.report;
  }

  /** Every way of starting a mix goes through here. With «Включать полноэкранный режим»
   * on, the full-screen player opens at once, not after the mix is fetched; if the mix
   * fails, it closes again (only if it was opened here). */
  async startMix(start: () => Promise<unknown>) {
    toasts.push(t.queue.building);
    const opened = prefs.value.mixFullscreen && !layout.fullscreen;
    if (opened) layout.fullscreen = true;
    try {
      await this.#building(start);
    } catch (e) {
      if (opened) layout.fullscreen = false;
      toasts.push(e instanceof Error && e.message ? e.message : t.playerToasts.mixFailed, "error");
    }
  }

  /** Switches the mix to another chip; the queue shows the building state meanwhile. */
  selectChip(chipId: string) {
    return this.#building(() => invoke("mix_select_chip", { chipId })).catch(() => {});
  }

  /** A mix is being built (started or switched to another chip): the queue shows the
   * playing track and placeholder rows until the new tracks arrive. */
  mixPending = $state(false);
  #pendingCount = 0;

  async #building<T>(run: () => Promise<T>): Promise<T> {
    this.#pendingCount++;
    this.mixPending = true;
    try {
      return await run();
    } finally {
      if (--this.#pendingCount === 0) this.mixPending = false;
    }
  }
}

/** Sets `--glow`, the artwork tint behind headers and the full-screen player. */
function applyAccent(palette: string[]) {
  document.documentElement.style.setProperty("--glow", glowOf(palette));
}

/** Picks the most saturated cover colour and darkens it into a background tint. */
export function glowOf(palette: string[]): string {
  let best = { hex: "", score: -1 };
  for (const hex of palette) {
    const n = parseInt(hex.slice(1), 16);
    const r = (n >> 16) / 255, g = ((n >> 8) & 255) / 255, b = (n & 255) / 255;
    const max = Math.max(r, g, b), min = Math.min(r, g, b);
    const l = (max + min) / 2;
    const s = max === min ? 0 : (max - min) / (1 - Math.abs(2 * l - 1));
    const score = s * (l > 0.12 && l < 0.9 ? 1 : 0.2);
    if (score > best.score) best = { hex, score };
  }
  if (!best.hex || best.score < 0.12) return "#2a2a2e";
  const n = parseInt(best.hex.slice(1), 16);
  const k = 0.45;
  const c = (v: number) => Math.round(v * k).toString(16).padStart(2, "0");
  return `#${c(n >> 16)}${c((n >> 8) & 255)}${c(n & 255)}`;
}

export const player = new Player();

/**
 * Keeps a progress display current without a per-frame loop. Call it inside `$effect`
 * and return its result: `draw` gets the live position now and, while playing and
 * `live`, again whenever the position has moved about one device pixel along a bar
 * `widthPx` wide (at most every 50 ms, at least every `maxStepMs`). That looks as smooth
 * as redrawing every frame, but wakes the page a few times a second instead of 60+.
 * Re-runs (and redraws at once) when the position, status or duration changes.
 */
export function followProgress(widthPx: number, draw: (ms: number) => void, live = true, maxStepMs = 1000): () => void {
  const { status, durationMs } = player.state;
  void player.state.positionMs;
  untrack(() => draw(player.livePosition()));
  if (status !== "playing" || !live || durationMs <= 0) return () => {};
  const px = Math.max(1, widthPx * (window.devicePixelRatio || 1));
  const step = Math.min(maxStepMs, Math.max(50, durationMs / px));
  let id = 0;
  const tick = () => {
    draw(player.livePosition());
    id = window.setTimeout(tick, step);
  };
  id = window.setTimeout(tick, step);
  return () => clearTimeout(id);
}

export function formatTime(ms: number): string {
  const total = Math.max(0, Math.floor(ms / 1000));
  const h = Math.floor(total / 3600);
  const m = Math.floor((total % 3600) / 60);
  const s = String(total % 60).padStart(2, "0");
  return h > 0 ? `${h}:${String(m).padStart(2, "0")}:${s}` : `${m}:${s}`;
}
