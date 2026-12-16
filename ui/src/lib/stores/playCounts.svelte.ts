// The owner's play counts as they grow while a list is open. A list loads `Track.myPlays`
// once; every play counted afterwards arrives as `plays:changed` and lands here, so the
// rows already on screen show it without reloading. One map for the whole app: a row only
// reads its own key, so a play wakes the rows of that track and no other.

import { SvelteMap } from "svelte/reactivity";
import type { PlaysChanged } from "$lib/ipc/bindings/PlaysChanged";
import type { Track } from "$lib/ipc/bindings/Track";

export function createPlayCounts() {
  const live = new SvelteMap<string, number>();

  return {
    /** `plays:changed`. Never lowers a number already shown (an event can trail a reload). */
    apply(e: PlaysChanged) {
      if (e.myPlays > (live.get(e.trackId) ?? 0)) live.set(e.trackId, e.myPlays);
    },

    /** What to show: a list reloaded with a newer number wins, so does a play counted after the load. */
    myPlays: (track: Pick<Track, "id" | "myPlays">): number => Math.max(track.myPlays, live.get(track.id) ?? 0),
  };
}

export const playCounts = createPlayCounts();
