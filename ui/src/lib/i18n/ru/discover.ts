// «Поиск новых интересов»: игра со свайп-карточками (specs/012-discovery-game).
import type { discover as en } from "../en/discover";
import { slavic } from "../plural";

export const discover: typeof en = {
  discover: {
    title: "Поиск новых интересов",
    tagline: "Новые песни под ваш вкус",
    needInternet: "Нужен интернет",
    roundSize: "Треков в раунде",
    start: "Начать",
    cancel: "Отмена",
    loading: "Подбираем треки…",
    /** The start screen's three steps. */
    how: {
      listen: "Играет фрагмент каждой новой песни",
      find: "Нравится — → или свайп вправо, трек уходит в «Находки»",
      skip: "Не ваше — ← или свайп влево, больше не попадётся",
    },
    findsCount: (n: number) => `В «Находках»: ${n}`,
    emptyHistory: "Истории пока мало — показываю популярное",
    shortNote: (n: number) =>
      `Нашлось только ${n} ${slavic(n, "новый трек", "новых трека", "новых треков")}`,

    reason: {
      likeArtist: (artist: string) => `Похоже на ${artist}`,
      newRelease: "Новый релиз",
      chart: (rank: number) => `В чартах: #${rank}`,
      forYou: "Для вас",
      popular: "Популярное",
    },

    progress: (position: number, total: number) => `${position} / ${total}`,
    finds: (n: number) => `Находок: ${n}`,

    skip: "Пропустить",
    find: "В находки",
    undo: "Отменить",
    like: "Нравится",
    unlike: "Убрать лайк",
    likeGuest: "Войдите в аккаунт, чтобы ставить лайки",
    end: "Завершить",
    replay: "Ещё раз",
    full: "Слушать целиком",
    stampFind: "В находки",
    stampSkip: "Пропустить",

    fragmentLoading: "Загружаем фрагмент…",
    fragmentEnded: "Фрагмент закончился",
    fragmentFailed: "Не удалось загрузить трек",
    fragmentOffline: "Нет сети",
    retry: "Повторить",

    replaced: "Трек недоступен — заменили",
    shorter: "Раунд стал короче: часть треков недоступна",
    carryRefused: "Недоступно во время игры",

    summary: {
      found: (k: number, m: number) => `Находок: ${k} из ${m}`,
      none: "Ничего не зацепило — бывает",
      short: "Раунд короче: часть треков недоступна",
      loadingList: "Собираем находки…",
      playAll: "Слушать все",
      mix: "Микс из находок",
      openFinds: "Открыть «Находки»",
      again: "Ещё раунд",
      home: "На главную",
    },

    empty: {
      title: "Новых треков пока нет",
      hint: "Всё найденное вы уже слышали или оценили",
      later: "Попробовать позже",
    },
    offline: {
      title: "Нужен интернет",
      hint: "Игра ищет новые песни в YouTube Music. Подключитесь к сети и попробуйте снова",
      retry: "Повторить",
    },
    failed: {
      title: "Не удалось подобрать треки",
      retry: "Повторить",
    },

    keys: {
      group: "Игра",
      find: "В находки",
      skip: "Пропустить",
      undo: "Отменить последнюю оценку",
      end: "Завершить раунд",
      like: "Лайк в YouTube Music",
      space: "Пауза / фрагмент ещё раз",
    },
  },
};
