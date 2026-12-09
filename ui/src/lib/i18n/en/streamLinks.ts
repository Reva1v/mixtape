// Stream links setting (Settings → Playback): direct YouTube links first, or yt-dlp only.

export const streamLinks = {
  streamLinks: {
    title: "Stream links",
    hint: "Where a track's audio link comes from. Automatic asks YouTube directly and falls back to yt-dlp, so tracks start sooner.",
    auto: "Automatic",
    ytdlpOnly: "yt-dlp only",
    none: "No track has been played yet.",
    direct: (client: string) => `Last track: direct link (${client}).`,
    ytdlpSigned: "Last track: yt-dlp with your account.",
    ytdlpAnonymous: "Last track: yt-dlp without your account.",
    paused: "Direct links are paused for a few minutes after repeated failures.",
  },
};
