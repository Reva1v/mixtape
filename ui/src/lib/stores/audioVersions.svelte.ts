// Which tracks have an audio version, and which of the two they use (spec 008). Loaded once and
// again on `audio:versions` (the background check found one, or a choice was made). Only tracks
// with an audio version are in the map: for any other track the menu offers no switch.

import { SvelteMap } from "svelte/reactivity";
import type { AudioVersion } from "$lib/ipc/bindings/AudioVersion";
import { invoke, on } from "$lib/ipc";

/** What the menu offers: the other version of a track, or nothing without an audio version. */
export function otherVersion(current: AudioVersion | undefined): AudioVersion | null {
  if (current === "audio") return "clip";
  if (current === "clip") return "audio";
  return null;
}

class AudioVersions {
  #map = new SvelteMap<string, AudioVersion>();
  #started = false;

  /** The version in use; `undefined` for a track with no audio version. */
  of(id: string): AudioVersion | undefined {
    return this.#map.get(id);
  }

  /** Replaces the map with the core's answer. */
  set(rows: [string, AudioVersion][]) {
    const next = new Map(rows);
    for (const id of [...this.#map.keys()]) if (!next.has(id)) this.#map.delete(id);
    for (const [id, v] of next) if (this.#map.get(id) !== v) this.#map.set(id, v);
  }

  async load() {
    try {
      this.set(await invoke<[string, AudioVersion][]>("audio_versions"));
    } catch (e) {
      console.warn("audio_versions unavailable", e);
    }
  }

  /** Loads once and follows `audio:versions`. */
  async init() {
    if (this.#started) return;
    this.#started = true;
    await this.load();
    await on("audio:versions", () => void this.load()).catch(() => {});
  }
}

export const audioVersions = new AudioVersions();
