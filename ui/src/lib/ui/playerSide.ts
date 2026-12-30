// What stands beside the full-screen player: the lyrics, «About the track» (`layout.side`) or the
// equalizer. The equalizer keeps its own `eq.open`, which also opens it outside the player, and
// takes the place while it is open; closing it brings back what stood there before.

import { eq } from "$lib/stores/eq.svelte";
import { layout, type Side } from "$lib/stores/layout.svelte";

export type PlayerSide = Side | "eq";

export const playerSide = {
  get current(): PlayerSide | null {
    return eq.open ? "eq" : layout.side;
  },
  /** One of the switch's tabs. */
  pick(kind: PlayerSide) {
    if (kind === "eq") {
      eq.open = true;
      return;
    }
    layout.side = kind;
    eq.open = false;
  },
  /** A button or a key: the same panel closes, another takes its place, and outside the player
   * it opens the player with that panel. */
  toggle(kind: Side) {
    if (layout.fullscreen && eq.open) return playerSide.pick(kind);
    eq.open = false;
    layout.toggleSide(kind);
  },
};
