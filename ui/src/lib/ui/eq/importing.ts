// Bringing a profile as text, and taking the curve out as text (spec 018, US7).

import { MAX_CURVE_BANDS } from "$lib/eq/edit";
import type { EqBand } from "$lib/ipc/bindings/EqBand";
import type { Parsed } from "$lib/ipc/bindings/Parsed";
import type { EqStore } from "$lib/stores/eq.svelte";

export type ImportTarget = "correction" | "curve";

export type ImportResult =
  | { kind: "bad" }
  /** The core refused it and says why (too long). */
  | { kind: "error"; message: string }
  | { kind: "noOutput" }
  /** `cut`: the curve took only its first 12. */
  | { kind: "done"; skipped: number[]; cut: boolean };

export async function importProfile(
  text: string,
  target: ImportTarget,
  o: {
    parse: (text: string) => Promise<Parsed>;
    store: Pick<EqStore, "setCurve" | "setCorrection" | "output">;
    /** What the correction is called, having no model. */
    name: string;
  },
): Promise<ImportResult> {
  let parsed: Parsed;
  try {
    parsed = await o.parse(text);
  } catch (e) {
    const message = e instanceof Error ? e.message : "";
    return message ? { kind: "error", message } : { kind: "bad" };
  }
  if (!parsed.bands.length) return { kind: "bad" };
  if (target === "curve") {
    o.store.setCurve(parsed.bands);
    return { kind: "done", skipped: parsed.skipped, cut: parsed.bands.length > MAX_CURVE_BANDS };
  }
  const profile = { modelId: null, model: o.name, author: "", details: "" };
  if (!o.store.setCorrection(profile, parsed.bands)) return { kind: "noOutput" };
  return { kind: "done", skipped: parsed.skipped, cut: false };
}

/** The curve as text on the clipboard; `false` when it did not get there. */
export async function copyCurve(
  bands: EqBand[],
  o: { format: (bands: EqBand[]) => Promise<string>; write: (text: string) => Promise<void> },
): Promise<boolean> {
  try {
    await o.write(await o.format(bands));
    return true;
  } catch {
    return false;
  }
}
