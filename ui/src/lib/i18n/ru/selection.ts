// Выбор нескольких треков и микс из них (specs/011-multi-seed-mix).
import type { selection as en } from "../en/selection";
import { slavic } from "../plural";

export const selection: typeof en = {
  selection: {
    count: (n: number) => `Выбрано: ${n}`,
    barLabel: "Выбранные треки",
    mix: "Микс из выбранных",
    play: "Играть",
    playNext: "Играть далее",
    addToQueue: "В очередь",
    addToPlaylist: "В плейлист",
    clear: "Снять выбор",
    resolving: "Загружаем выбранные треки…",
    needAccount: "Подключите аккаунт YouTube Music, чтобы запустить микс",

    playsNext: (n: number) =>
      `${n} ${slavic(n, "трек сыграет", "трека сыграют", "треков сыграют")} следующими`,
    queued: (n: number) => `Добавлено в очередь: ${n}`,
    tooMany: (limit: number) => `Выбрано слишком много треков: не больше ${limit}`,
    rowMissing: "Список изменился. Выберите треки заново",
    failed: "Не получилось. Выбор сохранён",

    mixToast: {
      spread: (seeds: number, selected: number) =>
        `Микс собран по ${seeds} из ${selected} выбранных треков`,
      failed: (n: number) =>
        `Для ${n} ${slavic(n, "трека", "треков", "треков")} не нашлось похожих песен`,
      offline: "Нет связи с YouTube Music. Играют только выбранные треки",
      noAccount: "Для микса нужен аккаунт YouTube Music. Играют только выбранные треки",
      noRadio: "Не удалось собрать микс. Играют только выбранные треки",
      localOnly: "Выбранные треки — локальные файлы, из них нельзя собрать микс. Играют только они",
    },

    queueHeader: (n: number) => `Микс из ${n} ${slavic(n, "трека", "треков", "треков")}`,

    keys: {
      group: "Выбор треков",
      click: (key: string) => `${key} + клик`,
      toggle: "Добавить или убрать трек",
      range: "Выбрать диапазон треков",
      all: "Выбрать весь список",
      clear: "Снять выбор",
    },
  },
};
