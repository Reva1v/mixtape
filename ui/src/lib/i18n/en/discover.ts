// «Discover new music»: the swipe-card game (specs/012-discovery-game).
import { english } from "../plural";

export const discover = {
  discover: {
    title: "Discover new music",
    /** Home card and the start card. */
    tagline: "New songs picked for your taste",
    needInternet: "Internet needed",
    roundSize: "Tracks in a round",
    start: "Start",
    cancel: "Cancel",
    loading: "Picking tracks…",
    /** The start screen's three steps. */
    how: {
      listen: "A fragment of each new song plays",
      find: "Like it: → or swipe right, it goes to “Finds”",
      skip: "Not yours: ← or swipe left, it won't come back",
    },
    findsCount: (n: number) => `In “Finds”: ${n}`,
    emptyHistory: "Not much history yet, so these are popular tracks",
    shortNote: (n: number) => `Only ${n} new ${english(n, "track")} found`,

    reason: {
      likeArtist: (artist: string) => `Like ${artist}`,
      newRelease: "New release",
      chart: (rank: number) => `On the charts: #${rank}`,
      forYou: "For you",
      popular: "Popular",
    },

    progress: (position: number, total: number) => `${position} / ${total}`,
    finds: (n: number) => `Finds: ${n}`,

    skip: "Skip",
    find: "Add to finds",
    undo: "Undo",
    like: "Like",
    unlike: "Remove like",
    likeGuest: "Sign in to like tracks",
    end: "Finish",
    replay: "Once more",
    full: "Listen to the whole track",
    /** Labels on the card while it is dragged. */
    stampFind: "To finds",
    stampSkip: "Skip",

    fragmentLoading: "Loading the fragment…",
    fragmentEnded: "The fragment is over",
    fragmentFailed: "Couldn't load this track",
    fragmentOffline: "No connection",
    retry: "Retry",

    replaced: "Track unavailable. Replaced it",
    shorter: "The round got shorter: some tracks are unavailable",
    carryRefused: "Not available during the game",

    summary: {
      found: (k: number, m: number) => `Finds: ${k} of ${m}`,
      none: "Nothing caught your ear. It happens",
      short: "The round was shorter: some tracks were unavailable",
      loadingList: "Gathering your finds…",
      playAll: "Play all",
      mix: "Mix from finds",
      openFinds: "Open “Finds”",
      again: "Another round",
      home: "Back to Home",
    },

    empty: {
      title: "No new tracks for now",
      hint: "Everything found has already been heard or rated",
      later: "Try later",
    },
    offline: {
      title: "Internet needed",
      hint: "The game looks for new songs on YouTube Music. Connect and try again",
      retry: "Retry",
    },
    failed: {
      title: "Couldn't pick tracks",
      retry: "Retry",
    },

    /** Group and lines of the shortcuts dialog. */
    keys: {
      group: "Game",
      find: "Add to finds",
      skip: "Skip",
      undo: "Undo the last verdict",
      end: "Finish the round",
      like: "Like on YouTube Music",
      space: "Pause / play the fragment again",
    },
  },
};
