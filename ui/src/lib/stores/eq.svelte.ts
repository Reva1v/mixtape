// The equalizer on the page (spec 018, plan «ui/»): the settings as one document, edited here
// and sent to the core. While dragging only the engine hears it (`eq_apply`, at most every
// 33 ms, the last state always sent); a finished gesture is one undo step and is saved. Saves
// run one after another, and only the newest waiting one is kept.

import type { EqBand } from "$lib/ipc/bindings/EqBand";
import type { EqOutput } from "$lib/ipc/bindings/EqOutput";
import type { EqPreset } from "$lib/ipc/bindings/EqPreset";
import type { EqSettings } from "$lib/ipc/bindings/EqSettings";
import type { EqView } from "$lib/ipc/bindings/EqView";
import type { HeadphoneProfile } from "$lib/ipc/bindings/HeadphoneProfile";
import type { OutputCorrection } from "$lib/ipc/bindings/OutputCorrection";
import type { ProfileRef } from "$lib/ipc/bindings/ProfileRef";
import { eqApply, eqCompare, eqGet, eqSave, eqSpectrumStop, onEqOutput } from "$lib/ipc/eq";
import { DEFAULT_RATE, headroom, scaled } from "$lib/eq/curve";
import {
  addBand,
  applyPreset,
  changeCorrection,
  deletePreset,
  freeSpot,
  History,
  removeBand,
  removeCorrection,
  renamePreset,
  sameSnapshot,
  savePreset,
  setCorrection,
  setCurve,
  snapshot,
  soundKey,
  type Snapshot,
} from "$lib/eq/edit";
import { t } from "$lib/i18n";
import { toasts } from "./overlay.svelte";

/** `eq_apply` goes out at most this often while dragging. */
export const APPLY_EVERY_MS = 33;

export interface EqDeps {
  get: () => Promise<EqView>;
  apply: (s: EqSettings) => Promise<unknown>;
  save: (s: EqSettings) => Promise<EqSettings>;
  compare: (on: boolean) => Promise<unknown>;
  stopSpectrum: () => Promise<unknown>;
  onOutput: (h: (o: EqOutput) => void) => Promise<unknown>;
  /** A save did not reach the disk. */
  failed: (e: unknown) => void;
  /** Where «the window lost focus» is heard. */
  window: Pick<Window, "addEventListener" | "removeEventListener"> | undefined;
  /** Windows' «reduce motion». */
  motion: Pick<MediaQueryList, "matches" | "addEventListener"> | undefined;
}

// The panel's dictionary (`i18n/*/eq.ts`) is read loosely: the store must not depend on it.
const saveFailedText = () =>
  (t as unknown as { eq?: { saveFailed?: string } }).eq?.saveFailed ??
  "Couldn't save the equalizer";

const defaults = (): EqDeps => ({
  get: eqGet,
  apply: eqApply,
  save: eqSave,
  compare: eqCompare,
  stopSpectrum: eqSpectrumStop,
  onOutput: onEqOutput,
  failed: () => toasts.push(saveFailedText(), "error"),
  window: typeof window === "undefined" ? undefined : window,
  motion:
    typeof matchMedia === "undefined" ? undefined : matchMedia("(prefers-reduced-motion: reduce)"),
});

/** What is shown until the settings have been read; never edited or saved. */
const EMPTY: EqSettings = {
  version: 1,
  on: false,
  preset: "flat",
  curve: [],
  ownPresets: [],
  outputs: [],
  expert: false,
  spectrum: null,
};

/** A change of the curve, or a correction that was linked or altered, turns the equalizer on;
 * switching off, removing and everything else leaves the switch alone. */
function turnedOn(before: EqSettings, after: EqSettings): EqSettings {
  if (before.on || after.on) return after;
  const heard =
    JSON.stringify(after.curve) !== JSON.stringify(before.curve) ||
    after.outputs.some((o) => o.on && !before.outputs.includes(o));
  return heard ? { ...after, on: true } : after;
}

export class EqStore {
  /** `null` until the settings are read; nothing can be edited before that. */
  view = $state.raw<EqView | null>(null);
  /** The dot the band fields show. */
  selected = $state<number | null>(null);
  comparing = $state(false);
  /** The settings could not be read. */
  loadFailed = $state(false);
  reducedMotion = $state(false);
  /** Goes up when the curve is replaced under the pointer's feet (undo, preset, removal,
   * reload): a drag that started before is over. */
  epoch = $state(0);
  canUndo = $state(false);
  canRedo = $state(false);

  #deps: EqDeps;
  #open = $state(false);
  #history = new History<Snapshot>();
  /** The state the unfinished gesture started from. */
  #gesture: Snapshot | null = null;
  /** Counts local changes, so a late answer from the core never overwrites a newer one. */
  #edits = 0;
  #loads = 0;
  #listening = false;
  #outputEvents = 0;
  #lastOutput: EqOutput | null = null;

  /** The engine has not heard the latest sound yet. */
  #unsent = false;
  #appliedAt = -Infinity;
  #applyTimer: ReturnType<typeof setTimeout> | null = null;

  #toSave: EqSettings | null = null;
  #saving: Promise<void> | null = null;
  /** The last save failed: the sound has it, the disk does not. */
  #unsaved = false;

  constructor(deps: EqDeps) {
    this.#deps = deps;
    const motion = deps.motion;
    if (motion) {
      this.reducedMotion = motion.matches;
      motion.addEventListener("change", () => (this.reducedMotion = motion.matches));
    }
  }

  get open() {
    return this.#open;
  }
  /** Opening re-reads the settings (the island may have saved since); closing ends the
   * gesture and «Compare». */
  set open(v: boolean) {
    if (v === this.#open) return;
    this.#open = v;
    if (v) void this.load();
    else {
      this.compare(false);
      this.commit();
    }
  }

  get ready() {
    return this.view !== null;
  }
  get settings(): EqSettings {
    return this.view?.settings ?? EMPTY;
  }
  /** `null` also for a device whose name cannot be read: nothing can be linked to it. */
  get output(): EqOutput | null {
    return this.view?.output?.key ? this.view.output : null;
  }
  get builtin(): EqPreset[] {
    return this.view?.builtin ?? [];
  }
  get rate(): number {
    return this.view?.output?.rate || DEFAULT_RATE;
  }
  get spectrumOn(): boolean {
    return this.settings.spectrum ?? !this.reducedMotion;
  }

  /** The correction linked to the output that plays, switched on or not. */
  correction = $derived.by((): OutputCorrection | null => {
    const key = this.view?.output?.key;
    return (key && this.view?.settings.outputs.find((o) => o.device === key)) || null;
  });
  /** What the correction adds to the sound, at its strength; empty when off or not linked. */
  correctionBands = $derived.by((): EqBand[] => {
    const c = this.correction;
    return c?.on ? scaled(c.bands, c.strength) : [];
  });
  /** How much the whole sound is lowered while the equalizer is on, dB (≤ 0). */
  headroom = $derived.by(() =>
    headroom([...this.settings.curve, ...this.correctionBands], this.rate),
  );

  /** A page that starts anew: what the one before it left on in the engine goes off (a reload,
   * or the island taking its frame away, runs no clean-up). */
  start(): Promise<void> {
    void this.#deps.compare(false).catch(() => {});
    void this.#deps.stopSpectrum().catch(() => {});
    return this.load();
  }

  async load(): Promise<void> {
    this.#listen();
    const mine = ++this.#loads;
    await this.idle();
    const edits = this.#edits;
    const events = this.#outputEvents;
    let view: EqView;
    try {
      view = await this.#deps.get();
    } catch {
      if (mine === this.#loads) this.loadFailed = true;
      return;
    }
    if (mine !== this.#loads) return;
    this.loadFailed = false;
    // An output announced while we were asking is newer than the answer.
    const output = events === this.#outputEvents ? view.output : this.#lastOutput;
    const old = this.view?.settings;
    if (old && (edits !== this.#edits || this.#unsaved)) {
      this.view = { ...view, settings: old, output };
      if (this.#unsaved) this.#save(old);
    } else {
      if (old && !sameSnapshot(old, view.settings)) {
        this.#history.clear();
        this.#gesture = null;
        this.selected = null;
        this.epoch++;
        this.#stepsChanged();
      }
      this.view = { ...view, output };
    }
  }

  /** Resolves when every save has been answered. */
  idle(): Promise<void> {
    return this.#saving ?? Promise.resolve();
  }

  /** A change. `commit: false` is a gesture still going on (a drag, a held key); `commit: true`
   * makes it, with whatever was going on, one undo step and saves it. */
  edit(fn: (s: EqSettings) => EqSettings, { commit = true }: { commit?: boolean } = {}) {
    if (!this.view) return;
    const before = this.view.settings;
    let after = fn(before);
    if (after !== before) {
      after = turnedOn(before, after);
      this.#gesture ??= snapshot(before);
      const heard = soundKey(before) !== soundKey(after);
      this.#set(after);
      if (heard) this.#queueApply();
    }
    if (commit) this.commit();
  }

  /** Ends the gesture: one history step, the last state to the engine, then to the disk. */
  commit() {
    const before = this.#gesture;
    if (!before) return;
    this.#gesture = null;
    const now = this.settings;
    if (!sameSnapshot(before, now)) {
      this.#history.record(before);
      this.#stepsChanged();
    }
    this.#flushApply();
    this.#save(now);
  }

  undo() {
    this.#step("undo");
  }
  redo() {
    this.#step("redo");
  }

  setOn(on: boolean) {
    this.commit();
    this.edit((s) => (s.on === on ? s : { ...s, on }));
  }
  setExpert(expert: boolean) {
    this.commit();
    this.edit((s) => (s.expert === expert ? s : { ...s, expert }));
  }
  setSpectrum(spectrum: boolean) {
    this.commit();
    this.edit((s) => (s.spectrum === spectrum ? s : { ...s, spectrum }));
  }

  /** A built-in or own preset by id; turns the equalizer on. */
  pickPreset(id: string) {
    const preset = [...this.builtin, ...this.settings.ownPresets].find((p) => p.id === id);
    if (!preset) return;
    this.commit();
    this.selected = null;
    this.epoch++;
    this.edit((s) => applyPreset(s, preset));
  }
  /** Back to «Flat». */
  reset() {
    this.pickPreset("flat");
  }
  /** `false`: the name is empty or too long, or there are 50 already. */
  savePreset(name: string): boolean {
    return this.#tryEdit((s) => savePreset(s, name));
  }
  renamePreset(id: string, name: string): boolean {
    return this.#tryEdit((s) => renamePreset(s, id, name));
  }
  deletePreset(id: string) {
    this.commit();
    const before = this.settings;
    this.edit((s) => deletePreset(s, id), { commit: false });
    if (this.settings === before) return;
    // The curve only lost its name: there is nothing an undo could show.
    this.#gesture = null;
    this.#save(this.settings);
  }
  /** A new peak, selected; without a place, in the widest gap. `false` when there are 12. */
  addBand(hz?: number, gainDb = 0): boolean {
    if (!this.view) return false;
    this.commit();
    const added = addBand(this.settings, hz ?? freeSpot(this.settings.curve), gainDb);
    if (!added) return false;
    this.edit(() => added.settings);
    this.selected = added.index;
    return true;
  }
  /** Deletes band `i`; the dot that takes its place is selected. */
  removeBand(i: number) {
    if (!this.view) return;
    this.commit();
    const { settings, selected } = removeBand(this.settings, i);
    if (settings === this.settings) return;
    this.epoch++;
    this.selected = selected;
    this.edit(() => settings);
  }
  /** A pasted profile as his own curve (the first 12 bands). */
  setCurve(bands: readonly EqBand[]) {
    this.commit();
    this.selected = null;
    this.epoch++;
    this.edit((s) => setCurve(s, bands));
  }

  // ---- The correction of the output that plays ----

  /** Links bands to the open output; the strength chosen for it before stays. `false` when no
   * output is known. */
  setCorrection(profile: ProfileRef, bands: readonly EqBand[]): boolean {
    const device = this.output?.key;
    if (!device) return false;
    this.commit();
    const strength = this.correction?.strength ?? 1;
    this.edit((s) =>
      setCorrection(s, {
        device,
        on: true,
        strength,
        profile,
        bands: bands.map((b) => ({ ...b })),
      }),
    );
    return true;
  }
  /** A profile of the headphone database for the open output. */
  link(model: { id: string | null; name: string }, p: HeadphoneProfile): boolean {
    const ref = { modelId: model.id, model: model.name, author: p.author, details: p.details };
    return this.setCorrection(ref, p.bands);
  }
  /** 0…1; `commit: false` while the slider moves. */
  setStrength(strength: number, options: { commit?: boolean } = {}) {
    const device = this.output?.key;
    if (device) this.edit((s) => changeCorrection(s, device, { strength }), options);
  }
  setCorrectionOn(on: boolean) {
    const device = this.output?.key;
    if (!device) return;
    this.commit();
    this.edit((s) => changeCorrection(s, device, { on }));
  }
  unlink() {
    const device = this.output?.key;
    if (!device) return;
    this.commit();
    this.edit((s) => removeCorrection(s, device));
  }

  /** «Compare»: the flat sound at the curve's loudness while held. Never saved. */
  compare = (on: boolean) => {
    if (on === this.comparing) return;
    this.comparing = on;
    // A button held while the window loses focus never hears its release.
    if (on) this.#deps.window?.addEventListener("blur", this.#release);
    else this.#deps.window?.removeEventListener("blur", this.#release);
    void this.#deps.compare(on).catch(() => {});
  };

  #release = () => this.compare(false);

  #tryEdit(fn: (s: EqSettings) => EqSettings | null): boolean {
    if (!this.view) return false;
    this.commit();
    const next = fn(this.settings);
    if (next) this.edit(() => next);
    return next !== null;
  }

  #step(way: "undo" | "redo") {
    if (!this.view) return;
    this.commit();
    const current = this.view.settings;
    const to = this.#history[way](snapshot(current));
    if (!to) return;
    // A preset deleted since is no longer a name the curve can have.
    const known = [...this.view.builtin, ...current.ownPresets].some((p) => p.id === to.preset);
    const next = { ...current, ...to, preset: known ? to.preset : null };
    this.#set(next);
    if (this.selected !== null && this.selected >= next.curve.length) this.selected = null;
    this.epoch++;
    this.#stepsChanged();
    if (soundKey(current) !== soundKey(next)) this.#unsent = true;
    this.#flushApply();
    this.#save(next);
  }

  #stepsChanged() {
    this.canUndo = this.#history.canUndo;
    this.canRedo = this.#history.canRedo;
  }

  #set(settings: EqSettings) {
    if (!this.view) return;
    this.#edits++;
    this.view = { ...this.view, settings };
  }

  #listen() {
    if (this.#listening) return;
    this.#listening = true;
    void this.#deps
      .onOutput((output) => {
        this.#outputEvents++;
        this.#lastOutput = output;
        if (this.view) this.view = { ...this.view, output };
      })
      .catch(() => (this.#listening = false));
  }

  #applyNow() {
    if (!this.#unsent) return;
    this.#unsent = false;
    this.#appliedAt = Date.now();
    // Without an engine there is nothing to apply to; the next start reads the saved settings.
    void this.#deps.apply(this.settings).catch(() => {});
  }

  #queueApply() {
    this.#unsent = true;
    if (this.#applyTimer !== null) return;
    const wait = Math.min(APPLY_EVERY_MS, this.#appliedAt + APPLY_EVERY_MS - Date.now());
    if (wait <= 0) return this.#applyNow();
    this.#applyTimer = setTimeout(() => {
      this.#applyTimer = null;
      this.#applyNow();
    }, wait);
  }

  /** The gesture is over: what has not been sent goes now. */
  #flushApply() {
    if (this.#applyTimer !== null) clearTimeout(this.#applyTimer);
    this.#applyTimer = null;
    this.#applyNow();
  }

  #save(settings: EqSettings) {
    this.#toSave = settings;
    this.#saving ??= this.#drain();
  }

  async #drain() {
    while (this.#toSave) {
      const settings = this.#toSave;
      this.#toSave = null;
      const edits = this.#edits;
      try {
        const stored = await this.#deps.save(settings);
        this.#unsaved = false;
        // What was stored may be trimmed or clamped: show that, unless he has moved on.
        if (stored && edits === this.#edits && this.view)
          this.view = { ...this.view, settings: stored };
      } catch (e) {
        this.#unsaved = true;
        this.#deps.failed(e);
      }
    }
    this.#saving = null;
  }
}

export function createEqStore(deps: Partial<EqDeps> = {}): EqStore {
  return new EqStore({ ...defaults(), ...deps });
}

export const eq = createEqStore();
