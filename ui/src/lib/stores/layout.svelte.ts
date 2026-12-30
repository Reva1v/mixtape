// Shared layout state: the main scroll container (virtual lists measure against it),
// side panels, and requests to focus the search field.

import { isNarrow } from "./narrow";

/** What stands beside the full-screen player: one place, one of the two. */
export type Side = "lyrics" | "about";

class Layout {
  scrollEl = $state<HTMLElement | undefined>();
  drawer = $state<"queue" | null>(null);
  /** The panel beside the full-screen player: lyrics (US5) or «About the track» (specs/016);
   * closed whenever the player opens. */
  side = $state<Side | null>(null);
  #fullscreen = $state(false);
  /** Bumped to ask the search screen to focus its input. */
  searchFocus = $state(0);
  shortcutsOpen = $state(false);
  /** Bumped by the «Z» hotkey: the sleep timer button that is on screen opens its menu. */
  sleepMenu = $state(0);
  /** The «Custom…» minutes dialog of the sleep timer is open. */
  sleepCustom = $state(false);
  /** The window is the compact mini player (set by the core's `window:mini`, see mini.ts). */
  mini = $state(false);
  /** Header tint of the current page (an artist's picture); `null` follows the track. */
  pageGlow = $state<string | null>(null);
  /** Width of the content area (`<main>`), 0 until measured. */
  mainWidth = $state(0);

  /** The content area is narrow (the queue is open in the island or a small window). */
  get narrow() {
    return isNarrow(this.mainWidth);
  }

  get fullscreen() {
    return this.#fullscreen;
  }
  set fullscreen(v: boolean) {
    if (v && !this.#fullscreen) this.side = null;
    this.#fullscreen = v;
  }

  toggleDrawer(panel: "queue") {
    this.drawer = this.drawer === panel ? null : panel;
  }

  /** Opens the full-screen player with that panel; when it is open, the same panel closes and
   * the other one takes its place. */
  toggleSide(kind: Side) {
    if (!this.fullscreen) {
      this.fullscreen = true;
      this.side = kind;
    } else this.side = this.side === kind ? null : kind;
  }

  toggleLyrics() {
    this.toggleSide("lyrics");
  }
}

export const layout = new Layout();
