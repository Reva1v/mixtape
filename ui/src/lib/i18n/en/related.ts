import { english } from "../plural";

/**
 * «About the track» (specs/016): the panel beside the full-screen player and the page of a song.
 * The count forms take the number the form is chosen by and the short text to write (`n`, `num`):
 * a number past a thousand is written short («7.7K»), and then the «many» form is meant.
 */
export const related = {
  related: {
    /** The title in the player, for a screen reader. */
    open: "About this track",
    /** The menu item, the page's caption and the panel's label. */
    title: "About the track",
    /** The switch beside the full-screen player. */
    tabs: { label: "Beside the player", lyrics: "Lyrics", about: "About" },
    similar: "You might also like",
    playlists: "Recommended playlists",
    versions: "Other performances",
    artists: "Similar artists",
    /** Small, over the artist's name. */
    moreFrom: "More from this channel",
    details: "Song details",
    about: "About the artist",
    more: "More",
    less: "Less",
    explicit: "Explicit",
    playlist: "Playlist",
    albumKind: { album: "Album", ep: "EP", single: "Single" },
    views: (n: number, num: string) => `${num} ${english(n, "view")}`,
    tracks: (n: number, num: string) => `${num} ${english(n, "track")}`,
    subscribers: (n: number, num: string) => `${num} ${english(n, "subscriber")}`,
    /** A song's plays. */
    plays: (n: number, num: string) => `${num} ${english(n, "play")}`,
    /** A video's views. */
    videoViews: (n: number, num: string) => `${num} ${english(n, "view")}`,
    /** In «Song details»: «10M plays • 2010». */
    detailsPlays: (n: number, num: string) => `${num} ${english(n, "play")}`,
    likes: (n: number, num: string) => `${num} ${english(n, "like")}`,
    badge: { live: "LIVE", cover: "COVER", remix: "REMIX" },
    offline: "No connection",
    empty: "YouTube Music knows nothing about this track yet",
    local: "YouTube Music has no information about this file",
  },
};
