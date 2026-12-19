// Tracks YouTube will not play (spec 017), as they change while a list is open. A list
// loads `Track.unplayable` once; a mark set or cleared afterwards (the player met a
// refusal, a download failed) arrives as `track:unplayable` and lands here, so the rows on
// screen grey out or come back without a reload. One map for the app: a row reads only its
// own key.

import { SvelteMap } from "svelte/reactivity";
import type { Track } from "$lib/ipc/bindings/Track";
import type { Unplayable } from "$lib/ipc/bindings/Unplayable";
import type { UnplayableChanged } from "$lib/ipc/bindings/UnplayableChanged";

/** A media file on this machine: such a track plays whatever its mark says. */
const hasFile = (track: Pick<Track, "state">) => track.state === "downloaded" || track.state === "cached";

export function createUnplayable() {
  /** `null` = the mark was cleared after the list loaded, so the list's own value is stale. */
  const live = new SvelteMap<string, Unplayable | null>();

  return {
    /** `track:unplayable`. */
    apply(e: UnplayableChanged) {
      live.set(e.trackId, e.unplayable ?? null);
    },

    /** The mark to show, or `undefined`: the live value if one arrived, else the list's; never for a track with a file. */
    of(track: Pick<Track, "id" | "state" | "unplayable">): Unplayable | undefined {
      if (hasFile(track)) return undefined;
      const l = live.get(track.id);
      return (l === undefined ? track.unplayable : l) ?? undefined;
    },
  };
}

export const unplayable = createUnplayable();

/** What a row or player shows for this track: `undefined` for a playable one. */
export const unplayableOf = unplayable.of;
