// Selecting several tracks and starting a mix from them (specs/011-multi-seed-mix).
import { english } from "../plural";

export const selection = {
  selection: {
    /** The bar above the player. */
    count: (n: number) => `Selected: ${n}`,
    barLabel: "Selected tracks",
    mix: "Mix from selected",
    play: "Play",
    playNext: "Play next",
    addToQueue: "Add to queue",
    addToPlaylist: "Add to playlist",
    clear: "Clear selection",
    resolving: "Loading the selected tracks…",
    /** Tooltip of the disabled mix button. */
    needAccount: "Connect a YouTube Music account to start a mix",

    /** Toasts of the actions themselves. */
    playsNext: (n: number) => `${n} ${english(n, "track")} will play next`,
    queued: (n: number) => `${n} ${english(n, "track")} added to the queue`,
    tooMany: (limit: number) => `Too many tracks selected: ${limit} at most`,
    rowMissing: "The list has changed. Select the tracks again",
    failed: "Couldn't do that. The selection is kept",

    /** Toasts from how the mix started (`MixStartReport`). */
    mixToast: {
      spread: (seeds: number, selected: number) =>
        `Mix built from ${seeds} of ${selected} selected tracks`,
      failed: (n: number) => `${n} ${english(n, "track")} got no similar songs`,
      offline: "No connection to YouTube Music. Only the selected tracks play",
      noAccount: "A mix needs a YouTube Music account. Only the selected tracks play",
      noRadio: "Couldn't build the mix. Only the selected tracks play",
      localOnly: "The selected tracks are local files, which can't seed a mix. Only they play",
    },

    /** The queue header while a mix of several tracks runs. */
    queueHeader: (n: number) => `Mix of ${n} tracks`,

    /** Rows of the shortcuts help. */
    keys: {
      group: "Selecting tracks",
      click: (key: string) => `${key} + click`,
      toggle: "Add or remove a track",
      range: "Select a range of tracks",
      all: "Select the whole list",
      clear: "Clear the selection",
    },
  },
};
