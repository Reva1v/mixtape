// The equalizer and the headphone database (crates/session/src/commands/{eq,headphones}.rs,
// spec 018). The settings are one document: `eqApply` feeds the engine (used while
// dragging), `eqSave` writes them to disk (on release). The open output comes as `eq:output`.

import { Channel, invoke, on } from "./index";

import type { EqBand } from "./bindings/EqBand";
import type { EqCredit } from "./bindings/EqCredit";
import type { EqOutput } from "./bindings/EqOutput";
import type { EqSettings } from "./bindings/EqSettings";
import type { EqView } from "./bindings/EqView";
import type { HeadphoneModel } from "./bindings/HeadphoneModel";
import type { HeadphoneProfile } from "./bindings/HeadphoneProfile";
import type { Parsed } from "./bindings/Parsed";
import type { SpectrumFrames } from "./bindings/SpectrumFrames";
export type { BandKind } from "./bindings/BandKind";
export type { EqBand } from "./bindings/EqBand";
export type { EqCredit } from "./bindings/EqCredit";
export type { EqOutput } from "./bindings/EqOutput";
export type { EqPreset } from "./bindings/EqPreset";
export type { EqSettings } from "./bindings/EqSettings";
export type { EqView } from "./bindings/EqView";
export type { HeadphoneModel } from "./bindings/HeadphoneModel";
export type { HeadphoneProfile } from "./bindings/HeadphoneProfile";
export type { OutputCorrection } from "./bindings/OutputCorrection";
export type { Parsed } from "./bindings/Parsed";
export type { ProfileRef } from "./bindings/ProfileRef";
export type { SpectrumFrames } from "./bindings/SpectrumFrames";

export const eqGet = () => invoke<EqView>("eq_get");
/** To the engine only, in order; nothing is written. */
export const eqApply = (settings: EqSettings) => invoke<void>("eq_apply", { settings });
/** To disk only; answers what was stored after sanitising. */
export const eqSave = (settings: EqSettings) => invoke<EqSettings>("eq_save", { settings });
export const eqCompare = (on: boolean) => invoke<void>("eq_compare", { on });

/** Starts the spectrum; a new subscription replaces the old one. */
export function eqSpectrum(onFrames: (f: SpectrumFrames) => void): Promise<void> {
  const channel = new Channel<SpectrumFrames>(onFrames);
  return invoke<void>("eq_spectrum", { channel });
}
export const eqSpectrumStop = () => invoke<void>("eq_spectrum_stop");

export const eqTextParse = (text: string) => invoke<Parsed>("eq_text_parse", { text });
export const eqTextFormat = (bands: EqBand[]) => invoke<string>("eq_text_format", { bands });
/** Opens one of two fixed pages in the browser. */
export const eqCreditOpen = (what: EqCredit) => invoke<void>("eq_credit_open", { what });

export const headphonesSearch = (query: string) =>
  invoke<HeadphoneModel[]>("headphones_search", { query });
export const headphonesProfiles = (modelId: string) =>
  invoke<HeadphoneProfile[]>("headphones_profiles", { modelId });

export const onEqOutput = (h: (o: EqOutput) => void) => on<EqOutput>("eq:output", h);
