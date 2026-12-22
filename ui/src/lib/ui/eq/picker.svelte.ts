// The headphone search (spec 018, US6): waits for a pause in typing, and an answer to an older
// question never replaces a newer one.

import type { HeadphoneModel } from "$lib/ipc/bindings/HeadphoneModel";
import type { HeadphoneProfile } from "$lib/ipc/bindings/HeadphoneProfile";
import { headphonesProfiles, headphonesSearch } from "$lib/ipc/eq";

export const SEARCH_AFTER_MS = 150;

export type SearchPhase = "idle" | "loading" | "results" | "none" | "error";

export interface PickerDeps {
  search: (query: string) => Promise<HeadphoneModel[]>;
  profiles: (modelId: string) => Promise<HeadphoneProfile[]>;
}

/** «Truthear Zero Red»; a name that starts with its maker is not given it twice. */
export function modelTitle(m: Pick<HeadphoneModel, "vendor" | "name">): string {
  return m.name.toLowerCase().startsWith(m.vendor.toLowerCase()) ? m.name : `${m.vendor} ${m.name}`;
}

export class Picker {
  query = $state("");
  phase = $state<SearchPhase>("idle");
  models = $state.raw<HeadphoneModel[]>([]);
  /** The model whose profiles are shown. */
  model = $state.raw<HeadphoneModel | null>(null);
  /** `null` while they are on the way. */
  profiles = $state.raw<HeadphoneProfile[] | null>(null);
  profilesFailed = $state(false);

  #deps: PickerDeps;
  #timer: ReturnType<typeof setTimeout> | null = null;
  #asked = 0;
  #opened = 0;

  constructor(deps: PickerDeps = { search: headphonesSearch, profiles: headphonesProfiles }) {
    this.#deps = deps;
  }

  /** The field changed. `now` skips the wait (Enter, a query already there). */
  type(query: string, now = false) {
    this.query = query;
    this.model = null;
    this.#stop();
    const text = query.trim();
    if (!text) {
      this.phase = "idle";
      this.models = [];
      return;
    }
    this.phase = "loading";
    if (now) void this.#search(text);
    else this.#timer = setTimeout(() => void this.#search(text), SEARCH_AFTER_MS);
  }

  async open(model: HeadphoneModel) {
    const mine = ++this.#opened;
    this.model = model;
    this.profiles = null;
    this.profilesFailed = false;
    try {
      const profiles = await this.#deps.profiles(model.id);
      if (mine === this.#opened) this.profiles = profiles;
    } catch {
      if (mine !== this.#opened) return;
      this.profiles = [];
      this.profilesFailed = true;
    }
  }

  back() {
    this.#opened++;
    this.model = null;
  }

  destroy() {
    this.#stop();
    this.#opened++;
  }

  /** Nothing asked earlier is waited for any more. */
  #stop() {
    if (this.#timer !== null) clearTimeout(this.#timer);
    this.#timer = null;
    this.#asked++;
  }

  async #search(text: string) {
    const mine = ++this.#asked;
    try {
      const models = await this.#deps.search(text);
      if (mine !== this.#asked) return;
      this.models = models;
      this.phase = models.length ? "results" : "none";
    } catch {
      if (mine !== this.#asked) return;
      this.models = [];
      this.phase = "error";
    }
  }
}

/** The site of an author's link, for the row; `null` for anything that is not a web address. */
export function linkHost(link: string | null): string | null {
  if (!link) return null;
  try {
    const url = new URL(link);
    return url.protocol === "https:" || url.protocol === "http:" ? url.hostname.replace(/^www\./, "") : null;
  } catch {
    return null;
  }
}
