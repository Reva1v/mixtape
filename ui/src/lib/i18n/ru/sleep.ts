// Sleep timer (player bar, full-screen player, «Z»).
import type { sleep as en } from "../en/sleep";

export const sleep: typeof en = {
  sleep: {
    title: "Таймер сна",
    left: (time: string) => `Таймер сна: осталось ${time}`,
    fading: "Звук затихает…",
    minutes: (n: number) => `${n} мин`,
    custom: "Своё время…",
    endOfTrack: "До конца трека",
    liveNoEnd: "У эфира нет конца",
    endOfTrackShort: "Конец трека",
    off: "Выключить таймер",
    customTitle: "Таймер сна",
    customLabel: "Минуты (1–720)",
    customInvalid: "Введите целое число от 1 до 720",
    start: "Запустить",
    setAfter: (n: number) => `Музыка встанет на паузу через ${n} мин`,
    setEnd: "Музыка остановится, когда закончится этот трек",
    cleared: "Таймер сна выключен",
    failed: "Не удалось включить таймер сна",
  },
};
