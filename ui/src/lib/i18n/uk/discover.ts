// «Пошук нових інтересів»: гра зі свайп-картками (specs/012-discovery-game).
import type { discover as en } from "../en/discover";
import { slavic } from "../plural";

export const discover: typeof en = {
  discover: {
    title: "Пошук нових інтересів",
    tagline: "Нові пісні під ваш смак",
    needInternet: "Потрібен інтернет",
    roundSize: "Треків у раунді",
    start: "Почати",
    cancel: "Скасувати",
    loading: "Добираємо треки…",
    /** The start screen's three steps. */
    how: {
      listen: "Грає фрагмент кожної нової пісні",
      find: "Подобається — → або свайп праворуч, трек іде в «Знахідки»",
      skip: "Не ваше — ← або свайп ліворуч, більше не трапиться",
    },
    findsCount: (n: number) => `У «Знахідках»: ${n}`,
    emptyHistory: "Історії поки що мало — показую популярне",
    shortNote: (n: number) =>
      `Знайшлося лише ${n} ${slavic(n, "новий трек", "нові треки", "нових треків")}`,

    reason: {
      likeArtist: (artist: string) => `Схоже на ${artist}`,
      newRelease: "Новий реліз",
      chart: (rank: number) => `У чартах: #${rank}`,
      forYou: "Для вас",
      popular: "Популярне",
    },

    progress: (position: number, total: number) => `${position} / ${total}`,
    finds: (n: number) => `Знахідок: ${n}`,

    skip: "Пропустити",
    find: "У знахідки",
    undo: "Скасувати",
    like: "Подобається",
    unlike: "Прибрати вподобайку",
    likeGuest: "Увійдіть в акаунт, щоб ставити вподобайки",
    end: "Завершити",
    replay: "Ще раз",
    full: "Слухати повністю",
    stampFind: "У знахідки",
    stampSkip: "Пропустити",

    fragmentLoading: "Завантажуємо фрагмент…",
    fragmentEnded: "Фрагмент закінчився",
    fragmentFailed: "Не вдалося завантажити трек",
    fragmentOffline: "Немає мережі",
    retry: "Повторити",

    replaced: "Трек недоступний — замінили",
    shorter: "Раунд став коротшим: частина треків недоступна",
    carryRefused: "Недоступно під час гри",

    summary: {
      found: (k: number, m: number) => `Знахідок: ${k} з ${m}`,
      none: "Нічого не зачепило — буває",
      short: "Раунд коротший: частина треків була недоступна",
      loadingList: "Збираємо знахідки…",
      playAll: "Слухати всі",
      mix: "Мікс зі знахідок",
      openFinds: "Відкрити «Знахідки»",
      again: "Ще раунд",
      home: "На головну",
    },

    empty: {
      title: "Нових треків поки що немає",
      hint: "Усе знайдене ви вже чули або оцінили",
      later: "Спробувати пізніше",
    },
    offline: {
      title: "Потрібен інтернет",
      hint: "Гра шукає нові пісні в YouTube Music. Підключіться до мережі й спробуйте знову",
      retry: "Повторити",
    },
    failed: {
      title: "Не вдалося підібрати треки",
      retry: "Повторити",
    },

    keys: {
      group: "Гра",
      find: "У знахідки",
      skip: "Пропустити",
      undo: "Скасувати останню оцінку",
      end: "Завершити раунд",
      like: "Вподобайка в YouTube Music",
      space: "Пауза / фрагмент ще раз",
    },
  },
};
