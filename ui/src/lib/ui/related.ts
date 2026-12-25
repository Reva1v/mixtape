// «About the track» (specs/016): the page's pure decisions, ported from the phone's `related.ts`.
// Which sections show and in what order, how the cards' second lines read, the badges and the
// page's state after an answer. The words come from `i18n/*/related.ts`; the numbers are
// YouTube's, written short.

import type { AlbumCardView } from "$lib/ipc/bindings/AlbumCardView";
import type { AppError } from "$lib/ipc/bindings/AppError";
import type { ArtistCardView } from "$lib/ipc/bindings/ArtistCardView";
import type { BadgeView } from "$lib/ipc/bindings/BadgeView";
import type { DetailsView } from "$lib/ipc/bindings/DetailsView";
import type { PlaylistCardView } from "$lib/ipc/bindings/PlaylistCardView";
import type { RelatedPage } from "$lib/ipc/bindings/RelatedPage";
import type { RelatedRow } from "$lib/ipc/bindings/RelatedRow";
import type { related } from "$lib/i18n/en/related";
import { compactCount } from "./playCounts";
import { isYtmTrack } from "./share";

/** The page's words (the same shape in en, ru and uk). */
export type RelatedTexts = (typeof related)["related"];

/** The sections in the order of YouTube Music. */
export type SectionKey = "similar" | "playlists" | "versions" | "artists" | "moreFrom" | "details" | "about";

/** What the page is doing: `local` is a file YouTube cannot know (nothing to ask), `empty` an answer with no section. */
export type RelatedState = "idle" | "loading" | "ready" | "offline" | "error" | "empty" | "local";

const DOT = " • ";

/** The sections that have something to show, in YouTube Music's order. */
export function sections(page: RelatedPage): SectionKey[] {
  const out: SectionKey[] = [];
  if (page.similar.length) out.push("similar");
  if (page.playlists.length) out.push("playlists");
  if (page.versions.length) out.push("versions");
  if (page.artists.length) out.push("artists");
  // The artist with no album is a header over nothing.
  if (page.moreFrom && page.moreFrom.albums.length) out.push("moreFrom");
  if (page.details) out.push("details");
  if (page.about && page.about.text.trim()) out.push("about");
  return out;
}

/** What stands beside the lists on a wide page: about the song itself, not a way to more music. */
const ASIDE: readonly SectionKey[] = ["details", "about"];

/** The page's two columns. Without anything on one side the other takes the whole width. */
export function pageColumns(keys: SectionKey[]): { main: SectionKey[]; aside: SectionKey[] } {
  const main = keys.filter((k) => !ASIDE.includes(k));
  const aside = keys.filter((k) => ASIDE.includes(k));
  return main.length ? { main, aside } : { main: aside, aside: [] };
}

/** The number a plural form is chosen by: a short number («7.7K», «1,2 млн») always takes «many». */
const formOf = (n: number) => (n >= 1000 ? 1000 : n);

/** `n` written as a count: «629 треков», «39,1 тыс. подписчиков». */
function counted(n: number, tag: string, form: (n: number, num: string) => string): string {
  return form(formOf(n), compactCount(n, tag));
}

/** «Плейлист • автор • 775 просмотров» (or «• 629 треков»); with neither author nor number, YouTube's own line. */
export function playlistLine(c: PlaylistCardView, tr: RelatedTexts, tag: string): string {
  const number = c.views != null ? counted(c.views, tag, tr.views) : c.trackCount != null ? counted(c.trackCount, tag, tr.tracks) : "";
  const author = c.author?.trim() ?? "";
  if (!author && !number) return c.subtitle || tr.playlist;
  return [tr.playlist, author, number].filter(Boolean).join(DOT);
}

/** «39,1 тыс. подписчиков»; when YouTube's number did not parse, its own line. */
export function artistLine(a: ArtistCardView, tr: RelatedTexts, tag: string): string {
  return a.subscribers != null ? counted(a.subscribers, tag, tr.subscribers) : a.subtitle;
}

/** «Альбом • 2023», «EP • 2017», «Сингл»; with neither the type nor the year, YouTube's own line. */
export function albumLine(a: AlbumCardView, tr: RelatedTexts): string {
  const kind = a.albumType ? tr.albumKind[a.albumType] : "";
  const parts = [kind, a.year != null ? String(a.year) : ""].filter(Boolean);
  return parts.length ? parts.join(DOT) : a.subtitle;
}

/** The second line of a track row: the artist (the channel of a video), then plays or views when there are any. */
export function rowLine(r: RelatedRow, tr: RelatedTexts, tag: string): string {
  const n = r.plays ?? 0;
  const number = n > 0 ? counted(n, tag, r.video ? tr.videoViews : tr.plays) : "";
  return [r.artist.trim(), number].filter(Boolean).join(DOT);
}

/** The badge's text: the app's own word for live, cover and remix, YouTube's for the rest. */
export function badgeText(b: BadgeView, tr: RelatedTexts): string {
  return b.kind === "live" || b.kind === "cover" || b.kind === "remix" ? tr.badge[b.kind] : b.text;
}

/**
 * The two text lines under «Song details»: «10 млн воспроизведений • 2010» and «Понравилось 7,7 тыс.
 * пользователям». A number that did not parse leaves YouTube's own line (`subtitle`, `footer`); no
 * likes line and no footer is an empty text.
 */
export function detailsLines(d: DetailsView, tr: RelatedTexts, tag: string): { plays: string; likes: string } {
  const parts = [d.plays != null ? counted(d.plays, tag, tr.detailsPlays) : "", d.year != null ? String(d.year) : ""].filter(Boolean);
  return {
    plays: parts.length ? parts.join(DOT) : d.subtitle,
    likes: d.likes != null ? counted(d.likes, tag, tr.likes) : d.footer,
  };
}

/** What the page shows after an answer for `id`: `result` is the page or the error of `track_related`.
 * Only YouTube ids are ever asked about: a file, SoundCloud or Bandcamp is `local`. */
export function stateFor(id: string, result: { page: RelatedPage } | { error: unknown }): RelatedState {
  if (!isYtmTrack(id)) return "local";
  if ("error" in result) return (result.error as Partial<AppError> | null)?.kind === "network" ? "offline" : "error";
  return sections(result.page).length ? "ready" : "empty";
}
