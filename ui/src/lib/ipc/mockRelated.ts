// The dev mock of «About the track» (specs/016): `track_related`, `open_url`, the queue button and
// `link_track` for a row of the page. All names are invented. Kept apart from mock.ts so a test can
// load it (no window, no canvas).
//
// `about=few|empty|offline|error|slow|local|long` with `scene=about` or `scene=aboutpage` (default:
// all seven sections). `offline` answers after «Retry»; `local` is a file YouTube knows nothing of.

import type { Lang } from "./bindings/Lang";
import type { RelatedPage } from "./bindings/RelatedPage";
import type { RelatedRow } from "./bindings/RelatedRow";
import type { Track } from "./bindings/Track";

export const ABOUT_SCENES = ["full", "few", "empty", "offline", "error", "slow", "local", "long"] as const;
export type AboutScene = (typeof ABOUT_SCENES)[number];

/** The file `about=local` plays or opens. */
export const LOCAL_ID = "local0000000001";
/** How long `about=slow` makes the page wait. */
export const SLOW_MS = 6000;

const BANDS = ["Juno Vale", "Static Bloom", "Coastline Radio", "Mira Sol", "Oslo Nights", "Pale Arcade", "Marlow Reeves", "Halcyon Drift"];
const TITLES = [
  "Salt on the Windows",
  "Paper Lighthouse",
  "Second Summer",
  "Low Orbit",
  "Harbour Bells",
  "Cinder Road",
  "Night Bus Home",
  "Amber Signals",
  "Snow on the Antenna",
  "Quiet Machinery",
  "Tidewater",
  "Borrowed Daylight",
];

const BADGE_OTHER: Record<Lang, string> = { en: "ACOUSTIC", uk: "АКУСТИКА", ru: "АКУСТИКА" };

const ABOUT: Record<Lang, string> = {
  en: "Neon Harbor is a band from a port town that does not exist. It formed in 2016, when four neighbours began to rehearse in a disused ferry office, and released its first tapes on a label of its own.\n\nTheir records mix slow drum machines with field recordings of the docks. Critics noticed «Low Tide Letters», after which the band toured for two years and built a studio in the old lighthouse.\n\nIn 2023 they returned with «Afterglow Avenue», their most open record so far.",
  uk: "Neon Harbor — гурт із портового міста, якого не існує. Він зібрався 2016 року, коли четверо сусідів почали репетирувати в покинутій конторі порому, і видав перші касети на власному лейблі.\n\nНа їхніх записах повільні драм-машини поєднуються з польовими записами доків. Критики помітили «Low Tide Letters», після чого гурт два роки гастролював і збудував студію у старому маяку.\n\n2023 року вони повернулися з «Afterglow Avenue», поки що найвідкритішою своєю платівкою.",
  ru: "Neon Harbor — группа из портового города, которого не существует. Она собралась в 2016 году, когда четверо соседей начали репетировать в заброшенной конторе парома, и выпустила первые кассеты на собственном лейбле.\n\nНа их записях медленные драм-машины соединяются с полевыми записями доков. Критики заметили «Low Tide Letters», после чего группа два года гастролировала и построила студию в старом маяке.\n\nВ 2023 году они вернулись с «Afterglow Avenue», пока самой открытой своей пластинкой.",
};

const SOURCE: Record<Lang, [string, string]> = {
  en: ["Source: Wikipedia (", "), licence "],
  uk: ["Джерело: Wikipedia (", "), ліцензія "],
  ru: ["Источник: Wikipedia (", "), лицензия "],
};

const emptyPage = (): RelatedPage => ({ similar: [], playlists: [], versions: [], artists: [] });

const id = (kind: string, i: number) => `${kind}${i}`.padEnd(11, "x");

function row(kind: string, i: number, over: Partial<RelatedRow> = {}): RelatedRow {
  return {
    id: id(kind, i),
    title: TITLES[i % TITLES.length],
    artist: BANDS[i % BANDS.length],
    plays: [312, 45_000, 1_234_567, 10_000_000, 207_000_000][i % 5],
    explicit: i % 7 === 3,
    video: false,
    coverKey: `demo-rel-${kind}-${i}`,
    ...over,
  };
}

function source(lang: Lang) {
  const [head, licence] = SOURCE[lang];
  const wiki = "https://en.wikipedia.org/wiki/Harbor";
  return [
    { text: head },
    { text: wiki, url: wiki },
    { text: licence },
    { text: "CC-BY-SA 3.0", url: "http://creativecommons.org/licenses/by-sa/3.0/" },
  ];
}

export function fullPage(lang: Lang): RelatedPage {
  const badges: RelatedRow["badge"][] = [
    { kind: "live", text: "live" },
    { kind: "cover", text: "cover" },
    { kind: "remix", text: "remix" },
    { kind: "other", text: BADGE_OTHER[lang] },
  ];
  return {
    similar: Array.from({ length: 12 }, (_, i) => row("sim", i)),
    playlists: ["Harbour Mornings", "Slow Drum Machines", "Night Ferry", "Rain on Vinyl", "Field Recordings", "Lighthouse Sessions"].map((title, i) => ({
      id: `VLPLrel${i}`,
      title,
      author: i % 3 === 2 ? undefined : "Mira Sol",
      views: i % 2 ? undefined : [775, 12_000, 1_400_000][i % 3],
      trackCount: i % 2 ? [629, 41, 1][i % 3] : undefined,
      subtitle: "YouTube Music",
      coverKey: `demo-rel-pl-${i}`,
    })),
    versions: Array.from({ length: 6 }, (_, i) =>
      row("ver", i, { title: "City Lights Fade", badge: badges[i % 4], video: true, explicit: false }),
    ),
    artists: BANDS.map((name, i) => ({
      id: `UCrel${i}`,
      name,
      subscribers: [39_100, 1, 2, 5_400_000, 812][i % 5],
      subtitle: "",
      coverKey: `demo-artist-rel-${i}`,
    })),
    moreFrom: {
      artistId: "UCdemo0",
      name: "Neon Harbor",
      avatarKey: "demo-artist-0",
      albums: ["Afterglow Avenue", "Low Tide Letters", "Paper Satellites", "Midnight Transit", "Golden Hour Tapes", "Northern Static", "Night Swim"].map(
        (title, i) => ({
          id: `MPREdemo${i}`,
          title,
          albumType: (["album", "album", "album", "ep", "album", "album", "single"] as const)[i],
          year: 2025 - i,
          explicit: false,
          subtitle: "",
          coverKey: `demo-cover-${i}`,
        }),
      ),
    },
    details: {
      albumId: "MPREdemo0",
      albumTitle: "Afterglow Avenue",
      coverKey: "demo-cover-0",
      line: "Neon Harbor – City Lights Fade",
      plays: 10_000_000,
      year: 2024,
      likes: 7700,
      subtitle: "",
      footer: "",
    },
    about: { text: ABOUT[lang], source: source(lang) },
  };
}

function fewPage(lang: Lang): RelatedPage {
  const full = fullPage(lang);
  const { albumId: _, albumTitle: __, ...details } = full.details!;
  return {
    similar: full.similar.slice(0, 2),
    playlists: [],
    versions: [],
    artists: full.artists.slice(0, 1),
    details,
    about: { text: ABOUT[lang].split(". ")[0] + ".", source: [] },
  };
}

function longPage(lang: Lang): RelatedPage {
  const full = fullPage(lang);
  const long = "The Extraordinarily Long Name of a Song That Nobody Could Ever Fit on One Line (Remastered Anniversary Edition)";
  const band = "The Harbour Lights Philharmonic Orchestra and the Choir of the Northern Docks";
  return {
    similar: full.similar.map((r, i) => ({ ...r, title: long, artist: band, badge: i % 2 ? { kind: "live", text: "live" } : undefined, explicit: true })),
    playlists: full.playlists.map((p) => ({ ...p, title: long, author: band })),
    versions: full.versions.map((r) => ({ ...r, title: "Donaudampfschifffahrtsgesellschaftskapitaenswitwe".repeat(2), artist: band })),
    artists: full.artists.map((a) => ({ ...a, name: band })),
    moreFrom: { ...full.moreFrom!, name: band, albums: full.moreFrom!.albums.map((a) => ({ ...a, title: long })) },
    details: { ...full.details!, albumTitle: long, line: `${band} – ${long}` },
    about: {
      text: Array.from({ length: 5 }, () => ABOUT[lang]).join("\n\n"),
      source: [...source(lang), { text: " · " }, { text: `https://example.org/${"a".repeat(120)}`, url: "https://example.org/a" }],
    },
  };
}

export function createRelatedMock(scene: AboutScene, lang: Lang) {
  /** The songs of the answers given, for `link_track`. */
  const rows = new Map<string, RelatedRow>();
  let reads = 0;

  const page = () => {
    const made = scene === "few" ? fewPage(lang) : scene === "long" ? longPage(lang) : scene === "empty" ? emptyPage() : fullPage(lang);
    for (const r of [...made.similar, ...made.versions]) rows.set(r.id, r);
    return made;
  };

  /** `{ value }` when the command is this mock's, `undefined` otherwise. */
  return (cmd: string, args: Record<string, unknown>): { value: unknown } | undefined => {
    switch (cmd) {
      case "track_related": {
        if (!/^[A-Za-z0-9_-]{11}$/.test(String(args.id))) return { value: emptyPage() };
        reads++;
        if (scene === "offline" && reads === 1) throw { kind: "network", message: "mock: no network" };
        if (scene === "error") throw { kind: "internal", message: "mock: YouTube Music answered with something unexpected" };
        if (scene === "slow") return { value: new Promise((r) => setTimeout(() => r(page()), SLOW_MS)) };
        return { value: page() };
      }
      case "open_url":
      case "queue_add":
        return { value: null };
      case "link_track": {
        const r = rows.get(String(args.id));
        if (!r) return undefined;
        const track: Track = {
          id: r.id,
          title: r.title,
          artists: r.artist ? [{ name: r.artist }] : [],
          durationMs: 215_000,
          coverKey: r.coverKey,
          state: "remote",
          liked: false,
          myPlays: 0,
        };
        return { value: track };
      }
    }
    return undefined;
  };
}
