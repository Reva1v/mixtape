import { describe, expect, it } from "vitest";
import type { RelatedPage } from "$lib/ipc/bindings/RelatedPage";
import type { RelatedRow } from "$lib/ipc/bindings/RelatedRow";
import type { PlaylistCardView } from "$lib/ipc/bindings/PlaylistCardView";
import type { ArtistCardView } from "$lib/ipc/bindings/ArtistCardView";
import type { AlbumCardView } from "$lib/ipc/bindings/AlbumCardView";
import type { DetailsView } from "$lib/ipc/bindings/DetailsView";
import { related as en } from "$lib/i18n/en/related";
import { related as uk } from "$lib/i18n/uk/related";
import { related as ru } from "$lib/i18n/ru/related";
import { albumLine, artistLine, badgeText, detailsLines, playlistLine, rowLine, sections, stateFor } from "./related";

const TR = { ru: ru.related, uk: uk.related, en: en.related };
const TAG = { ru: "ru-RU", uk: "uk-UA", en: "en-US" };
const LANGS = ["ru", "uk", "en"] as const;

/** Intl may put a no-break space inside «39,1 тыс.»; the tests do not care which kind of space it is. */
const sp = (s: string) => s.replace(/[\u00a0\u202f]/g, " ");

const row = (o: Partial<RelatedRow> = {}): RelatedRow => ({ id: "aaaaaaaaaaa", title: "T", artist: "Король и Шут", explicit: false, video: false, ...o });
const playlist = (o: Partial<PlaylistCardView> = {}): PlaylistCardView => ({ id: "VLx", title: "P", subtitle: "", ...o });
const artist = (o: Partial<ArtistCardView> = {}): ArtistCardView => ({ id: "UCx", name: "A", subtitle: "", ...o });
const album = (o: Partial<AlbumCardView> = {}): AlbumCardView => ({ id: "MPREx", title: "Al", explicit: false, subtitle: "", ...o });
const details = (o: Partial<DetailsView> = {}): DetailsView => ({ line: "Король и Шут – Танец злобного гения", subtitle: "", footer: "", ...o });
const empty = (): RelatedPage => ({ similar: [], playlists: [], versions: [], artists: [] });
const full = (): RelatedPage => ({
  similar: [row()],
  playlists: [playlist()],
  versions: [row({ id: "bbbbbbbbbbb" })],
  artists: [artist()],
  moreFrom: { artistId: "UCk", name: "K", albums: [album()] },
  details: details(),
  about: { text: "Рок-группа", source: [] },
});

describe("sections", () => {
  it("keeps YouTube Music's order", () => {
    expect(sections(full())).toEqual(["similar", "playlists", "versions", "artists", "moreFrom", "details", "about"]);
  });

  it("leaves empty sections out", () => {
    expect(sections(empty())).toEqual([]);
    expect(sections({ ...full(), similar: [], versions: [], details: undefined })).toEqual(["playlists", "artists", "moreFrom", "about"]);
  });

  it("drops «more from» without albums and a blank «about»", () => {
    const page = { ...empty(), moreFrom: { artistId: "UCk", name: "K", albums: [] }, about: { text: "  \n ", source: [] } };
    expect(sections(page)).toEqual([]);
  });
});

describe("playlistLine", () => {
  it("has the author and the views", () => {
    const c = playlist({ author: "Илья Петров", views: 775, trackCount: 20 });
    expect(playlistLine(c, TR.ru, TAG.ru)).toBe("Плейлист • Илья Петров • 775 просмотров");
    expect(playlistLine(c, TR.en, TAG.en)).toBe("Playlist • Илья Петров • 775 views");
  });

  it("falls to the track count, then to the author alone", () => {
    expect(playlistLine(playlist({ author: "A", trackCount: 629 }), TR.ru, TAG.ru)).toBe("Плейлист • A • 629 треков");
    expect(playlistLine(playlist({ author: "A" }), TR.uk, TAG.uk)).toBe("Плейлист • A");
    expect(playlistLine(playlist({ views: 0 }), TR.en, TAG.en)).toBe("Playlist • 0 views");
  });

  it("uses YouTube's line when nothing parsed, and never an empty one", () => {
    expect(playlistLine(playlist({ subtitle: "Плейлист • YouTube Music" }), TR.ru, TAG.ru)).toBe("Плейлист • YouTube Music");
    expect(playlistLine(playlist({ author: "  " }), TR.ru, TAG.ru)).toBe("Плейлист");
  });
});

describe("artistLine", () => {
  it("counts subscribers in three languages", () => {
    const a = artist({ subscribers: 39100, subtitle: "39,1 тыс." });
    expect(LANGS.map((l) => sp(artistLine(a, TR[l], TAG[l])))).toEqual(["39,1 тыс. подписчиков", "39,1 тис. підписників", "39.1K subscribers"]);
    expect(artistLine(artist({ subscribers: 1 }), TR.ru, TAG.ru)).toBe("1 подписчик");
    expect(artistLine(artist({ subscribers: 2 }), TR.uk, TAG.uk)).toBe("2 підписники");
  });

  it("falls back to YouTube's line for an unparsed number", () => {
    expect(artistLine(artist({ subtitle: "много подписчиков" }), TR.ru, TAG.ru)).toBe("много подписчиков");
  });
});

describe("albumLine", () => {
  it("names the type and the year", () => {
    expect(albumLine(album({ albumType: "album", year: 2023 }), TR.ru)).toBe("Альбом • 2023");
    expect(albumLine(album({ albumType: "ep", year: 2017 }), TR.uk)).toBe("EP • 2017");
    expect(albumLine(album({ albumType: "single" }), TR.en)).toBe("Single");
    expect(albumLine(album({ year: 2001 }), TR.en)).toBe("2001");
  });

  it("uses YouTube's line with neither", () => {
    expect(albumLine(album({ subtitle: "Мини-альбом" }), TR.ru)).toBe("Мини-альбом");
  });
});

describe("rowLine", () => {
  it("has the artist and the plays, views for a video", () => {
    expect(sp(rowLine(row({ plays: 10_000_000 }), TR.ru, TAG.ru))).toBe("Король и Шут • 10 млн прослушиваний");
    expect(sp(rowLine(row({ plays: 251, video: true }), TR.ru, TAG.ru))).toBe("Король и Шут • 251 просмотр");
    expect(sp(rowLine(row({ plays: 1 }), TR.ru, TAG.ru))).toBe("Король и Шут • 1 прослушивание");
    expect(sp(rowLine(row({ plays: 2000, video: true }), TR.en, TAG.en))).toBe("Король и Шут • 2K views");
  });

  it("leaves out a missing or zero number and an empty artist", () => {
    expect(rowLine(row(), TR.ru, TAG.ru)).toBe("Король и Шут");
    expect(rowLine(row({ plays: 0 }), TR.ru, TAG.ru)).toBe("Король и Шут");
    expect(rowLine(row({ artist: "  " }), TR.ru, TAG.ru)).toBe("");
    expect(rowLine(row({ artist: "", plays: 5 }), TR.en, TAG.en)).toBe("5 plays");
  });
});

describe("badgeText", () => {
  it("writes the known kinds in the app's words", () => {
    expect(badgeText({ kind: "live", text: "live" }, TR.uk)).toBe("НАЖИВО");
    expect(badgeText({ kind: "cover", text: "x" }, TR.ru)).toBe("КАВЕР-ВЕРСИЯ");
    expect(badgeText({ kind: "remix", text: "x" }, TR.en)).toBe("REMIX");
  });

  it("keeps YouTube's text for an unknown badge", () => {
    expect(badgeText({ kind: "other", text: "АКУСТИКА" }, TR.ru)).toBe("АКУСТИКА");
  });
});

describe("detailsLines", () => {
  it("writes plays with the year, and likes", () => {
    const d = details({ plays: 10_000_000, year: 2010, likes: 7700 });
    const out = detailsLines(d, TR.ru, TAG.ru);
    expect(sp(out.plays)).toBe("10 млн воспроизведений • 2010");
    expect(sp(out.likes)).toBe("Понравилось 7,7 тыс. пользователям");
  });

  it("falls back to YouTube's lines for unparsed numbers", () => {
    const d = details({ subtitle: "мало прослушиваний • 2010", footer: "Отметок «Нравится»: мало" });
    expect(detailsLines(d, TR.ru, TAG.ru)).toEqual({ plays: "мало прослушиваний • 2010", likes: "Отметок «Нравится»: мало" });
    expect(detailsLines(details({ year: 2010, subtitle: "x" }), TR.en, TAG.en).plays).toBe("2010");
    expect(detailsLines(details(), TR.en, TAG.en)).toEqual({ plays: "", likes: "" });
  });
});

describe("stateFor", () => {
  const id = "aaaaaaaaaaa";

  it("is ready with a section and empty without", () => {
    expect(stateFor(id, { page: full() })).toBe("ready");
    expect(stateFor(id, { page: empty() })).toBe("empty");
  });

  it("says offline for a network error and error for the rest", () => {
    expect(stateFor(id, { error: { kind: "network", message: "x" } })).toBe("offline");
    expect(stateFor(id, { error: { kind: "internal", message: "x" } })).toBe("error");
    expect(stateFor(id, { error: null })).toBe("error");
  });

  it("is local for every id that is not YouTube's", () => {
    for (const other of ["local0000000001", "sc0123456789abcdef", "bc0123456789abcdef", ""])
      expect(stateFor(other, { page: full() })).toBe("local");
    // Eleven characters are a YouTube id, whatever they start with.
    expect(stateFor("localABCDEF", { page: full() })).toBe("ready");
  });
});
