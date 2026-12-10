// Вибір кількох треків і мікс із них (specs/011-multi-seed-mix).
import type { selection as en } from "../en/selection";
import { slavic } from "../plural";

export const selection: typeof en = {
  selection: {
    count: (n: number) => `Вибрано: ${n}`,
    barLabel: "Вибрані треки",
    mix: "Мікс із вибраних",
    play: "Грати",
    playNext: "Грати далі",
    addToQueue: "У чергу",
    addToPlaylist: "У плейлист",
    clear: "Зняти вибір",
    resolving: "Завантажуємо вибрані треки…",
    needAccount: "Підключіть акаунт YouTube Music, щоб запустити мікс",

    playsNext: (n: number) =>
      `${n} ${slavic(n, "трек зіграє", "треки зіграють", "треків зіграють")} наступними`,
    queued: (n: number) => `Додано в чергу: ${n}`,
    tooMany: (limit: number) => `Вибрано забагато треків: не більше ${limit}`,
    rowMissing: "Список змінився. Виберіть треки заново",
    failed: "Не вдалося. Вибір збережено",

    mixToast: {
      spread: (seeds: number, selected: number) =>
        `Мікс зібрано за ${seeds} із ${selected} вибраних треків`,
      failed: (n: number) =>
        `Для ${n} ${slavic(n, "треку", "треків", "треків")} не знайшлося схожих пісень`,
      offline: "Немає зв'язку з YouTube Music. Грають лише вибрані треки",
      noAccount: "Для мікса потрібен акаунт YouTube Music. Грають лише вибрані треки",
      noRadio: "Не вдалося зібрати мікс. Грають лише вибрані треки",
      localOnly: "Вибрані треки — локальні файли, з них не можна зібрати мікс. Грають лише вони",
    },

    queueHeader: (n: number) => `Мікс із ${n} ${slavic(n, "треку", "треків", "треків")}`,

    keys: {
      group: "Вибір треків",
      click: (key: string) => `${key} + клік`,
      toggle: "Додати або прибрати трек",
      range: "Вибрати діапазон треків",
      all: "Вибрати весь список",
      clear: "Зняти вибір",
    },
  },
};
