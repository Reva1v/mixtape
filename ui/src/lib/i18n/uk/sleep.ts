// Sleep timer (player bar, full-screen player, «Z»).
import type { sleep as en } from "../en/sleep";

export const sleep: typeof en = {
  sleep: {
    title: "Таймер сну",
    left: (time: string) => `Таймер сну: залишилось ${time}`,
    fading: "Звук затихає…",
    minutes: (n: number) => `${n} хв`,
    custom: "Свій час…",
    endOfTrack: "До кінця треку",
    liveNoEnd: "Ефір не має кінця",
    endOfTrackShort: "Кінець треку",
    off: "Вимкнути таймер",
    customTitle: "Таймер сну",
    customLabel: "Хвилини (1–720)",
    customInvalid: "Введіть ціле число від 1 до 720",
    start: "Запустити",
    setAfter: (n: number) => `Музика стане на паузу через ${n} хв`,
    setEnd: "Музика зупиниться, коли закінчиться цей трек",
    cleared: "Таймер сну вимкнено",
    failed: "Не вдалося ввімкнути таймер сну",
  },
};
