// Sleep timer (player bar, full-screen player, «Z»).

export const sleep = {
  sleep: {
    title: "Sleep timer",
    /** Tooltip while a timer runs: the time left. */
    left: (time: string) => `Sleep timer: ${time} left`,
    fading: "Fading out…",
    minutes: (n: number) => `${n} min`,
    custom: "Custom…",
    endOfTrack: "Until end of track",
    liveNoEnd: "A live broadcast has no end",
    endOfTrackShort: "End of track",
    off: "Turn off timer",
    customTitle: "Sleep timer",
    customLabel: "Minutes (1–720)",
    customInvalid: "Enter a whole number from 1 to 720",
    start: "Start",
    setAfter: (n: number) => `Music will pause in ${n} min`,
    setEnd: "Music will stop when this track ends",
    cleared: "Sleep timer is off",
    failed: "Couldn't set the sleep timer",
  },
};
