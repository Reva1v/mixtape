// Stream links setting (Settings → Playback): direct YouTube links first, or yt-dlp only.
import type { streamLinks as en } from "../en/streamLinks";

export const streamLinks: typeof en = {
  streamLinks: {
    title: "Ссылки на потоки",
    hint: "Откуда берётся ссылка на звук трека. «Автоматически» спрашивает YouTube напрямую и при неудаче берёт yt-dlp, поэтому треки стартуют быстрее.",
    auto: "Автоматически",
    ytdlpOnly: "Только yt-dlp",
    none: "Пока не играл ни один трек.",
    direct: (client: string) => `Последний трек: прямая ссылка (${client}).`,
    ytdlpSigned: "Последний трек: yt-dlp с вашим аккаунтом.",
    ytdlpAnonymous: "Последний трек: yt-dlp без аккаунта.",
    paused: "Прямые ссылки на несколько минут отключены после повторных сбоев.",
  },
};
