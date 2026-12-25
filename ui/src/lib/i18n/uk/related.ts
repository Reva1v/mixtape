import { slavic } from "../plural";
import type { related as en } from "../en/related";

export const related: typeof en = {
  related: {
    open: "Про трек",
    title: "Про трек",
    tabs: { label: "Поруч із плеєром", lyrics: "Текст", about: "Про трек" },
    similar: "Вам також може сподобатися",
    playlists: "Рекомендовані списки відтворення",
    versions: "Інші виступи",
    artists: "Схожі виконавці",
    moreFrom: "Більше з каналу",
    details: "Інформація про композицію",
    about: "Про виконавця",
    more: "Ще",
    less: "Згорнути",
    explicit: "Нецензурно",
    playlist: "Плейлист",
    albumKind: { album: "Альбом", ep: "EP", single: "Сингл" },
    views: (n: number, num: string) => `${num} ${slavic(n, "перегляд", "перегляди", "переглядів")}`,
    tracks: (n: number, num: string) => `${num} ${slavic(n, "трек", "треки", "треків")}`,
    subscribers: (n: number, num: string) => `${num} ${slavic(n, "підписник", "підписники", "підписників")}`,
    plays: (n: number, num: string) => `${num} ${slavic(n, "прослуховування", "прослуховування", "прослуховувань")}`,
    videoViews: (n: number, num: string) => `${num} ${slavic(n, "перегляд", "перегляди", "переглядів")}`,
    detailsPlays: (n: number, num: string) => `${num} ${slavic(n, "відтворення", "відтворення", "відтворень")}`,
    likes: (n: number, num: string) => `Сподобалося ${num} ${slavic(n, "користувачу", "користувачам", "користувачам")}`,
    badge: { live: "НАЖИВО", cover: "КАВЕР-ВЕРСІЯ", remix: "РЕМІКС" },
    offline: "Немає з'єднання",
    empty: "YouTube Music поки нічого не знає про цей трек",
    local: "YouTube Music не має інформації про цей файл",
  },
};
