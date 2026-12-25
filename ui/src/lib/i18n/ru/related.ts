import { slavic } from "../plural";
import type { related as en } from "../en/related";

export const related: typeof en = {
  related: {
    open: "О треке",
    title: "О треке",
    tabs: { label: "Рядом с плеером", lyrics: "Текст", about: "О треке" },
    similar: "Вам также может понравиться",
    playlists: "Рекомендуемые плейлисты",
    versions: "Другие исполнения",
    artists: "Похожие исполнители",
    moreFrom: "Ещё с канала",
    details: "Информация о композиции",
    about: "Об исполнителе",
    more: "Ещё",
    less: "Свернуть",
    explicit: "Нецензурно",
    playlist: "Плейлист",
    albumKind: { album: "Альбом", ep: "EP", single: "Сингл" },
    views: (n: number, num: string) => `${num} ${slavic(n, "просмотр", "просмотра", "просмотров")}`,
    tracks: (n: number, num: string) => `${num} ${slavic(n, "трек", "трека", "треков")}`,
    subscribers: (n: number, num: string) => `${num} ${slavic(n, "подписчик", "подписчика", "подписчиков")}`,
    plays: (n: number, num: string) => `${num} ${slavic(n, "прослушивание", "прослушивания", "прослушиваний")}`,
    videoViews: (n: number, num: string) => `${num} ${slavic(n, "просмотр", "просмотра", "просмотров")}`,
    detailsPlays: (n: number, num: string) => `${num} ${slavic(n, "воспроизведение", "воспроизведения", "воспроизведений")}`,
    likes: (n: number, num: string) => `Понравилось ${num} ${slavic(n, "пользователю", "пользователям", "пользователям")}`,
    badge: { live: "ЖИВОЕ ИСПОЛНЕНИЕ", cover: "КАВЕР-ВЕРСИЯ", remix: "РЕМИКС" },
    offline: "Нет соединения",
    empty: "YouTube Music пока ничего не знает об этом треке",
    local: "У YouTube Music нет информации об этом файле",
  },
};
