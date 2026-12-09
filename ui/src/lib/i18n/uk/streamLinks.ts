// Stream links setting (Settings → Playback): direct YouTube links first, or yt-dlp only.
import type { streamLinks as en } from "../en/streamLinks";

export const streamLinks: typeof en = {
  streamLinks: {
    title: "Посилання на потоки",
    hint: "Звідки береться посилання на звук треку. «Автоматично» питає YouTube напряму і за невдачі бере yt-dlp, тому треки стартують швидше.",
    auto: "Автоматично",
    ytdlpOnly: "Лише yt-dlp",
    none: "Поки що не грав жоден трек.",
    direct: (client: string) => `Останній трек: пряме посилання (${client}).`,
    ytdlpSigned: "Останній трек: yt-dlp з вашим акаунтом.",
    ytdlpAnonymous: "Останній трек: yt-dlp без акаунта.",
    paused: "Прямі посилання на кілька хвилин вимкнено після повторних збоїв.",
  },
};
