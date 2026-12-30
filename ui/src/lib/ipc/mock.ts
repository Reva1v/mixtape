// Dev-only fake core for looking at screens in a plain browser: open the Vite page with
// `?mock` (never bundled into the app, see main.ts). It answers with a made-up catalogue
// (invented artists, covers drawn on a canvas), so screenshots never show anyone's
// library. Commands it doesn't know fail the way a missing core does.
//
// URL switches: `lang=en|uk|ru` (interface language), `mock=off` (no account),
// `scene=home|album|library|stats|fullscreen|queue|autoplay|mini|discover` (open that screen with a track playing),
// `live` (with a scene: what plays is a 24/7 broadcast, first in the queue),
// `scene=about` (the full-screen player with «About the track» beside it) and `scene=aboutpage` (a
// song's own page); `about=few|empty|offline|error|slow|local|long` with either (mockRelated.ts),
// `scene=eq` (the equalizer open over a playing track) or `eq=` with any scene (e.g. `scene=fullscreen&eq=simple`):
// `eq=simple|expert|picker|profiles|empty|import|off|loading|nooutput|failed` (what the panel shows; `empty` is a search
// that finds nothing; a K11 with a linked correction is the output, except with `nooutput`).
// `signin=idle|waiting|refused|expired|failed|nocap|lost` (the account dialog, with no account: at its start, waiting for
// the browser with a code, the three ways that can end, a host without the browser sign-in; `lost` is a signed-in
// account whose session ends, for the notice and its button).
// `peer=paired|firewall` (Settings → «Phone» paired, or not paired with the firewall rule missing).
// `room=idle|join|notice|opening|hosting|requests|badge|connecting|waiting|following|guest|reconnecting|unavailable|ended|long|off|missing`
// (listening rooms: where the room starts, its panel open; `badge` is a request with the panel closed, `guest` one without
// control, `long` very long names, `off` the preference turned off, `missing` a core without rooms; add `scene=queue` for names,
// `qrfail` for a QR code that cannot be made).
// `discover=offline|empty|short|guest` (the discovery game: no network, nothing new, a short round, a guest account).
// `mix=offline|noRadio|local|failed` (the mix from selected tracks plays only the seeds: no network, no radio, local files
// only; or one seed of the blend got no radio). Without it a mix of more than 5 tracks is spread to 5, as the core does.

import { mockIPC } from "@tauri-apps/api/mocks";
import { createEqMock, eqSceneQuery, type EqScene } from "./mockEq";
import { createRoomMock, DEMO_INVITE_CODE, roomPanelOpen, type RoomScene } from "./mockRoom";
import { ABOUT_SCENES, createRelatedMock, LOCAL_ID, type AboutScene } from "./mockRelated";
import { room } from "$lib/stores/room.svelte";
import { roomUi } from "$lib/ui/room/panel.svelte";
import { eq } from "$lib/stores/eq.svelte";
import { eqUi } from "$lib/ui/eq/panel.svelte";
import { embedded } from "./embed";
import { APP_COMMANDS, bare } from "./route";
import { emit } from "@tauri-apps/api/event";
import type { Channel } from "@tauri-apps/api/core";
import type { AccountStatus, DownloadsProgress, FailedJob, SyncPreview } from "./sync";
import type { Album } from "./bindings/Album";
import type { AudioVersion } from "./bindings/AudioVersion";
import type { HomePage } from "./bindings/HomePage";
import type { PlaysChanged } from "./bindings/PlaysChanged";
import type { HomeShelf } from "./bindings/HomeShelf";
import type { Lang } from "./bindings/Lang";
import type { ListeningStats } from "./bindings/ListeningStats";
import type { PairStart, PeerStatus } from "./peer";
import type { CarryHint, CarryStatus } from "./carry";
import type { Lyrics } from "./bindings/Lyrics";
import type { PlaybackState } from "./bindings/PlaybackState";
import type { SleepRequest } from "./bindings/SleepRequest";
import type { SleepView } from "./bindings/SleepView";
import type { StreamLinksStatus } from "./bindings/StreamLinksStatus";
import type { QueueView } from "./bindings/QueueView";
import type { MixStartReport } from "./bindings/MixStartReport";
import type { SharedKind } from "./bindings/SharedKind";
import type { Track } from "./bindings/Track";
import type { Card, PreviewEvent, Reason, Round, Summary, Verdict } from "./discover";
import type { ViewKind } from "./bindings/ViewKind";
import { setCoverSource } from "./index";
import { router } from "$lib/stores/router.svelte";
import { downloads } from "$lib/stores/downloads.svelte";
import { layout } from "$lib/stores/layout.svelte";
import { added, removed, type RecentItem } from "$lib/stores/recentList";

const params = new URLSearchParams(location.search);
const lang = (["en", "uk", "ru"].includes(params.get("lang") ?? "") ? params.get("lang") : "en") as Lang;
const scene = params.get("scene");
const eqScene = (params.get("eq") ?? (scene === "eq" ? "simple" : null)) as EqScene | null;
const eqMock = createEqMock(eqScene ?? "simple");
const roomScene = params.get("room") as RoomScene | null;
const roomMock = createRoomMock(roomScene, lang, (v) => void emit("room:changed", v), { qrFails: params.has("qrfail") });
const aboutScene: AboutScene = ABOUT_SCENES.find((s) => s === params.get("about")) ?? "full";
const relatedMock = createRelatedMock(aboutScene, lang);

// ---- Covers: abstract art drawn from each album's palette ----

const PALETTES: string[][] = [
  ["#ff6b6b", "#5f27cd", "#feca57", "#1e1e3f", "#ff9ff3"],
  ["#0abde3", "#10ac84", "#c8d6e5", "#0b3d4f", "#48dbfb"],
  ["#f368e0", "#341f97", "#ff9f43", "#130f40", "#ee5253"],
  ["#feca57", "#ff6b6b", "#fff3e0", "#6d214f", "#ff9f43"],
  ["#54a0ff", "#2e86de", "#e0f2ff", "#0c2461", "#82ccdd"],
  ["#1dd1a1", "#576574", "#f5f6fa", "#222f3e", "#c8f7c5"],
  ["#ff7979", "#badc58", "#f6e58d", "#30336b", "#e056fd"],
  ["#e17055", "#2d3436", "#fab1a0", "#130f10", "#fdcb6e"],
  ["#a29bfe", "#6c5ce7", "#ffeaa7", "#1b1464", "#fd79a8"],
  ["#00cec9", "#e84393", "#ffeaa7", "#2d1b3d", "#81ecec"],
];

function hash(s: string): number {
  let h = 2166136261;
  for (const c of s) h = Math.imul(h ^ c.charCodeAt(0), 16777619);
  return h >>> 0;
}

function rng(seed: number) {
  return () => ((seed = Math.imul(seed ^ (seed >>> 15), 2246822507) + 0x9e3779b9) >>> 0) / 2 ** 32;
}

const drawn = new Map<string, string>();

function drawCover(key: string, size: number): string {
  const id = `${key}/${size}`;
  const hit = drawn.get(id);
  if (hit) return hit;
  const h = hash(key);
  const p = PALETTES[h % PALETTES.length];
  const rnd = rng(h);
  const c = document.createElement("canvas");
  c.width = c.height = size;
  const g = c.getContext("2d")!;
  const s = size;
  const bg = g.createLinearGradient(0, 0, s, s);
  bg.addColorStop(0, p[3]);
  bg.addColorStop(1, p[1]);
  g.fillStyle = bg;
  g.fillRect(0, 0, s, s);
  // Soft colour blobs.
  g.filter = `blur(${s * 0.08}px)`;
  for (let i = 0; i < 4; i++) {
    const x = rnd() * s;
    const y = rnd() * s;
    const r = s * (0.25 + rnd() * 0.35);
    const blob = g.createRadialGradient(x, y, 0, x, y, r);
    blob.addColorStop(0, p[[0, 2, 4, 0][i]] + "dd");
    blob.addColorStop(1, p[[0, 2, 4, 0][i]] + "00");
    g.fillStyle = blob;
    g.fillRect(0, 0, s, s);
  }
  g.filter = "none";
  // One shape per cover: a striped sun, rings or a tilted band.
  g.save();
  switch (h % 3) {
    case 0: {
      const cx = s * (0.35 + rnd() * 0.3);
      const cy = s * (0.4 + rnd() * 0.2);
      const r = s * 0.24;
      const sun = g.createLinearGradient(0, cy - r, 0, cy + r);
      sun.addColorStop(0, p[2]);
      sun.addColorStop(1, p[0]);
      g.fillStyle = sun;
      g.beginPath();
      g.arc(cx, cy, r, 0, Math.PI * 2);
      g.fill();
      g.globalCompositeOperation = "destination-out";
      for (let i = 0; i < 5; i++) g.fillRect(0, cy + r * (0.1 + i * 0.2), s, r * (0.03 + i * 0.025));
      break;
    }
    case 1: {
      g.strokeStyle = p[2] + "cc";
      const cx = s * (0.3 + rnd() * 0.4);
      const cy = s * (0.3 + rnd() * 0.4);
      for (let i = 1; i <= 6; i++) {
        g.lineWidth = s * 0.008 * (7 - i) * 0.6;
        g.globalAlpha = 1 - i * 0.13;
        g.beginPath();
        g.arc(cx, cy, s * 0.06 * i, 0, Math.PI * 2);
        g.stroke();
      }
      break;
    }
    default: {
      g.translate(s / 2, s / 2);
      g.rotate(-0.5 + rnd());
      const band = g.createLinearGradient(-s, 0, s, 0);
      band.addColorStop(0, p[0] + "00");
      band.addColorStop(0.5, p[2] + "ee");
      band.addColorStop(1, p[4] + "00");
      g.fillStyle = band;
      g.fillRect(-s, -s * 0.07, s * 2, s * 0.14);
    }
  }
  g.restore();
  // Film grain.
  const img = g.getImageData(0, 0, s, s);
  for (let i = 0; i < img.data.length; i += 4) {
    const n = (rnd() - 0.5) * 18;
    img.data[i] += n;
    img.data[i + 1] += n;
    img.data[i + 2] += n;
  }
  g.putImageData(img, 0, 0);
  const url = c.toDataURL("image/jpeg", 0.9);
  drawn.set(id, url);
  return url;
}

setCoverSource(drawCover);

const paletteOf = (key: string) => PALETTES[hash(key) % PALETTES.length];

// ---- Catalogue ----

const ARTISTS = [
  "Neon Harbor",
  "Juno Vale",
  "Static Bloom",
  "Coastline Radio",
  "Mira Sol",
  "Oslo Nights",
  "Pale Arcade",
  "Marlow Reeves",
  "Halcyon Drift",
  "Kite Theory",
];
const artist = (i: number) => ({ id: `UCdemo${i}`, name: ARTISTS[i] });

const ALBUM_TITLES: [string, number, number, "album" | "ep" | "single"][] = [
  ["Afterglow Avenue", 0, 2024, "album"],
  ["Low Tide Letters", 1, 2023, "album"],
  ["Paper Satellites", 2, 2025, "album"],
  ["Midnight Transit", 3, 2022, "ep"],
  ["Golden Hour Tapes", 4, 2024, "album"],
  ["Northern Static", 5, 2021, "album"],
  ["Soft Machines", 6, 2025, "ep"],
  ["Blue Room Sessions", 7, 2020, "album"],
  ["Wildflower Season", 8, 2023, "album"],
  ["Night Swim", 9, 2025, "single"],
];

const albums: Album[] = ALBUM_TITLES.map(([title, a, year, albumType], i) => ({
  id: `MPREdemo${i}`,
  title,
  artists: [artist(a)],
  year,
  albumType,
  coverKey: `demo-cover-${i}`,
  palette: paletteOf(`demo-cover-${i}`),
  trackCount: 10,
}));

const SONGS = [
  "City Lights Fade",
  "Glass Ocean",
  "Slow Motion Summer",
  "Paper Planes at Dawn",
  "Neon Rain",
  "Weightless",
  "Postcards",
  "Run to the Coast",
  "Velvet Hours",
  "Echoes in Blue",
  "Satellite Heart",
  "Golden Static",
  "Afterimage",
  "Lanterns",
  "Heatwave Radio",
  "Northbound",
  "Small Hours",
  "Driftwood",
  "Falling Upward",
  "Polaroid",
];

/** YouTube's play counts the demo tracks cycle through, from a few hundred to 1.9 billion; `undefined` = unknown. */
const YT_PLAYS = [312, 4_870, 45_000, undefined, 128_400, 1_234_567, 12_000_000, 207_000_000, 1_900_000_000];

/** Demo tracks YouTube will not play (spec 017): album 1 track 3 (region), album 4 track 2 (copyright, also in the queue). */
const UNPLAYABLE: Record<string, NonNullable<Track["unplayable"]>> = {
  "1:3": { kind: "region", reason: "This video is not available in your country" },
  "4:2": { kind: "copyright", reason: "This video is no longer available due to a copyright claim by a third party" },
};

/** Track `n` of album `al`. */
function track(al: number, n: number): Track {
  const album = albums[al];
  const ytPlays = YT_PLAYS[(al * 3 + n) % YT_PLAYS.length];
  return {
    id: `demo${al}t${n}`.padEnd(11, "x"),
    title: SONGS[(al * 7 + n) % SONGS.length],
    artists: album.artists,
    album: { id: album.id, title: album.title },
    trackNo: n + 1,
    durationMs: 150_000 + ((al * 37 + n * 53) % 140) * 1000,
    coverKey: album.coverKey,
    state: (al + n) % 4 ? "downloaded" : "remote",
    liked: (al + n) % 3 === 0,
    ...(ytPlays === undefined ? {} : { ytPlays }),
    // Every fourth track was never played here; the others 3 to 40 times.
    myPlays: (al * 5 + n * 3) % 4 === 0 ? 0 : 3 + ((al * 11 + n * 7) % 38),
    // A marked track has no file here, so it is never downloaded.
    ...(UNPLAYABLE[`${al}:${n}`] ? { state: "remote" as const, unplayable: UNPLAYABLE[`${al}:${n}`] } : {}),
  };
}
const albumTracks = (al: number) => Array.from({ length: albums[al].albumType === "single" ? 1 : 10 }, (_, n) => track(al, n));
const allTracks = albums.flatMap((_, i) => albumTracks(i));

const NOW = track(0, 0);
NOW.liked = true;
NOW.state = "downloaded";

// A 24/7 broadcast: a card on Home, and with `live` in the URL what is playing.
const LIVE: Track = {
  ...track(2, 0),
  id: "demolive001",
  title: "SYNE Radio – 24/7",
  artists: [{ id: "UCdemoradio", name: "SYNE Radio" }],
  album: undefined,
  durationMs: 0,
  state: "remote",
  liked: false,
  // A broadcast never counts as a play.
  myPlays: 0,
  coverKey: "demo-live",
};
const liveNow = params.has("live");
// A file of one's own for `about=local`: YouTube knows nothing of it.
const PLAYING = aboutScene === "local" ? { ...NOW, id: LOCAL_ID } : liveNow ? LIVE : NOW;

// ---- Home ----

const SHELVES: Record<Lang, string[]> = {
  en: ["Quick picks", "Mixed for you", "Listen again", "Albums for you", "Artists and playlists"],
  uk: ["Швидкий вибір", "Мікси для вас", "Слухати знову", "Альбоми для вас", "Виконавці та плейлисти"],
  ru: ["Быстрый выбор", "Миксы для вас", "Послушать ещё раз", "Альбомы для вас", "Исполнители и плейлисты"],
};
const MIXES: Record<Lang, string> = { en: "My Mix", uk: "Мій мікс", ru: "Мой микс" };
const AND_MORE: Record<Lang, string> = { en: "and more", uk: "та інші", ru: "и не только" };

const homePage: HomePage = {
  likedCount: 412,
  picks: [5, 6, 7, 8, 9, 0, 1, 2].map((i) => track(i, (i * 3) % 10)),
  recent: albums.slice(0, 6),
  added: albums.slice(4, 10),
  top: [0, 1, 2, 3, 4].map((i) => track(i, i + 1)),
};

const range = (from: number, n: number) => Array.from({ length: n }, (_, i) => from + i);
const [quick, mixed, again, forYou, more] = SHELVES[lang];
const homeShelves: HomeShelf[] = [
  { title: quick, items: range(0, 16).map((n) => ({ kind: "track", track: track(n % 10, (n * 3 + (n >= 10 ? 1 : 0)) % 10) })) },
  {
    title: mixed,
    items: range(1, 6).map((n) => ({
      kind: "mix",
      playlistId: `RDTMAKdemo${n}`,
      title: `${MIXES[lang]} ${n}`,
      subtitle: `${ARTISTS[n]}, ${ARTISTS[n + 2]} ${AND_MORE[lang]}`,
      coverKey: `demo-mix-${n}`,
    })),
  },
  {
    title: again,
    items: [
      { kind: "track", track: LIVE, live: true },
      ...range(0, 7).map((n) => ({ kind: "track" as const, track: track((n + 3) % 10, n) })),
    ],
  },
  {
    title: forYou,
    items: albums.slice(2, 10).map((a) => ({ kind: "album", id: a.id, title: a.title, artists: a.artists, year: a.year, coverKey: a.coverKey })),
  },
  {
    title: more,
    items: [
      ...range(0, 3).map((n) => ({ kind: "artist" as const, id: artist(n).id, name: artist(n).name, coverKey: `demo-artist-${n}` })),
      ...range(1, 4).map((n) => ({ kind: "playlist" as const, id: `VLPLdemo${n}`, title: SONGS[n + 4], subtitle: "YouTube Music", coverKey: `demo-pl-${n}` })),
    ],
  },
];

// ---- Player ----

const state: PlaybackState = {
  trackId: PLAYING.id,
  status: params.has("paused") ? "paused" : "playing",
  // A broadcast counts this join's listening time and keeps none while paused.
  positionMs: liveNow && params.has("paused") ? 0 : 74_000,
  durationMs: PLAYING.durationMs,
  volume: 0.8,
  repeat: "off",
  shuffle: false,
  timestampMs: Date.now(),
  ...(liveNow ? { live: true } : {}),
};

// What «Stream links» says in Settings (the mock never resolves anything).
let streamMode: StreamLinksStatus["mode"] = "auto";
let playerChannel: Channel<PlaybackState> | null = null;

/** Pushes the mock state to the page, as the core does after a timer change. */
function pushState() {
  playerChannel?.onmessage({ ...state, timestampMs: Date.now() });
}

/** The core's sleep timer in short: validates like `SleepTimer::arm`, answers the view. */
function armSleep(req: SleepRequest): SleepView {
  if (req.kind === "endOfTrack") {
    if (!state.trackId) throw { kind: "invalid", message: "Nothing is playing" };
    if (state.live) throw { kind: "invalid", message: "A live broadcast has no end" };
    return { kind: "endOfTrack", fading: false };
  }
  if (!Number.isInteger(req.minutes) || req.minutes < 1 || req.minutes > 720)
    throw { kind: "invalid", message: "The timer is 1 to 720 minutes" };
  const total = req.minutes * 60_000;
  const deadlineMs = Date.now() + total;
  return { kind: "after", minutes: req.minutes, deadlineMs, fadeStartMs: deadlineMs - Math.min(30_000, total / 2), fading: false };
}

let startedMix: string | undefined;

/** A finished play, as the core counts it: the stored number grows and `plays:changed` tells the open lists. */
function countPlay(id: string | undefined) {
  if (!id) return;
  const rows = [NOW, ...allTracks].filter((t) => t.id === id);
  if (!rows.length) return;
  const myPlays = Math.max(...rows.map((t) => t.myPlays)) + 1;
  for (const t of rows) t.myPlays = myPlays;
  void emit("plays:changed", { trackId: id, myPlays } satisfies PlaysChanged);
}

// Audio versions (spec 008): the first demo tracks are clips that play as their audio version.
const versions = new Map<string, AudioVersion>(allTracks.slice(0, 2).map((t) => [t.id, "audio"]));
// Tracks removed from the library, until the undo window is over.
const trash = new Map<string, Track["state"]>();
// The mix running in the demo: the second "My Mix" card on Home.
const queue: QueueView = {
  mixSource: "RDTMAKdemo2",
  items: [NOW, ...albumTracks(0).slice(1), ...albumTracks(4).slice(0, 4)].map((track, uid) => ({
    uid,
    origin: uid < 10 ? "context" : "mix",
    track,
  })),
  current: 0,
  context: { kind: "mix", id: NOW.id },
  chips: (lang === "en" ? ["All", "Familiar", "Discover", "Popular"] : lang === "uk" ? ["Усе", "Знайоме", "Нове", "Популярне"] : ["Все", "Знакомое", "Новое", "Популярное"]).map((title, i) => ({
    id: `chip${i}`,
    title,
    selected: i === 0,
  })),
};

if (liveNow) {
  queue.items.unshift({ uid: 90, origin: "context", track: LIVE, live: true });
  // A second one further down, to show the pill on a row that is not playing.
  queue.items.splice(3, 0, { uid: 91, origin: "context", track: { ...LIVE, id: "demolive002", title: "Lo-fi Station 24/7" }, live: true });
}

// An album that ended into autoplay's mix (`scene=autoplay`): the album part, then the divider
// «Up next: mix from …» before the mix items, with the mix's chips.
const albumPart = albumTracks(0).slice(0, 6);
const autoplayQueue: QueueView = {
  items: [...albumPart, ...albumTracks(4).slice(0, 5)].map((track, uid) => ({
    uid: 100 + uid,
    origin: uid < albumPart.length ? "context" : "mix",
    track,
  })),
  current: albumPart.length - 1,
  context: { kind: "album", id: albums[0].id },
  autoplaySeed: albumPart[albumPart.length - 1].id,
  chips: queue.chips,
};

const LYRICS = [
  "Streetlights hum a slower song",
  "The avenue is warm and wide",
  "We trace the places we belong",
  "With half the city on our side",
  "",
  "And when the city lights fade",
  "I'll keep the colour of your name",
  "Every corner that we made",
  "Still glowing in the afterglow",
  "",
  "Paper tickets, open sky",
  "A radio that only plays",
  "The summer that we can't untie",
  "The neon of our better days",
  "",
  "And when the city lights fade",
  "I'll keep the colour of your name",
];
const lyrics: Lyrics = {
  synced: true,
  instrumental: false,
  source: "lrclib",
  lines: LYRICS.map((text, i) => ({ ms: 12_000 + i * 6_500, text })),
};

// ---- Sync and downloads (Downloads screen) ----

const signin = params.get("signin");
let account: AccountStatus = { connected: signin ? signin === "lost" : params.get("mock") !== "off" };
const named = (): AccountStatus => ({ connected: true, name: "Demo User", lastSyncAt: Date.now() - 3_600_000, kind: signin === "lost" ? "browser" : "window" });
if (account.connected) account = named();

const preview: SyncPreview = {
  liked: 412,
  albums: 23,
  artists: 9,
  playlists: [
    { id: "PL1", title: "Morning Run", origin: "ytm", trackCount: 48 },
    { id: "PL2", title: "Late Night Drive", origin: "ytm", trackCount: 112 },
    { id: "PL3", title: "A playlist with a very long name to check how the row truncates it", origin: "ytm", trackCount: 7 },
  ],
};

let failed: FailedJob[] = [
  { id: 1, trackId: "aaaaaaaaaaa", title: SONGS[3], artists: ARTISTS[1], error: "Not available in your country", attempts: 3 },
  { id: 2, trackId: "bbbbbbbbbbb", title: SONGS[8], artists: `${ARTISTS[2]}, ${ARTISTS[5]}`, error: "Blocked by the copyright owner", attempts: 3 },
];

const progress: DownloadsProgress = { running: true, paused: false, done: 57, total: 140, failed: failed.length, bytesPerSec: 0 };
let channel: Channel<DownloadsProgress> | null = null;
let bytes = 0;

/** Fake source sync: a few seconds of reading, then covers with a counter. */
let syncTicks = 0;

setInterval(() => {
  if (syncTicks > 0) {
    syncTicks--;
    progress.sync = syncTicks > 20 ? { label: "Reading likes", done: 0, total: 0 } : syncTicks > 0 ? { label: "Downloading covers", done: 20 - syncTicks, total: 20 } : undefined;
    channel?.onmessage({ ...progress, failed: failed.length });
  }
  if (!progress.running || progress.paused) return;
  const total = 5_400_000;
  bytes += 260_000 + Math.random() * 120_000;
  if (bytes >= total) {
    bytes = 0;
    progress.done = Math.min(progress.total, progress.done + 1);
  }
  progress.bytesPerSec = 1_250_000 + Math.random() * 300_000;
  progress.current = { trackId: "ddddddddddd", title: SONGS[progress.done % SONGS.length], bytesDone: bytes, bytesTotal: total };
  channel?.onmessage({ ...progress, failed: failed.length });
}, 250);

// ---- Listening statistics ----

/** A made-up recap; longer periods scale the numbers up. `?stats=empty` shows the empty state. */
/** Devices of the demo log: this PC and a paired phone, with their share of the plays. */
const DEVICES = [
  { device: "demo-pc", thisDevice: true, share: 0.68 },
  { device: "demo-phone", name: "Pixel 8", thisDevice: false, share: 0.32 },
];

function demoStats(period: string, device?: string): ListeningStats {
  const all = demoStatsFor(period, 1);
  const one = DEVICES.find((d) => d.device === device);
  const s = one ? demoStatsFor(period, one.share) : all;
  // The split is over all devices whatever the filter, like the core's.
  const byDevice = all.plays
    ? DEVICES.map(({ share, ...d }) => ({ ...d, listenedMs: Math.round(all.listenedMs * share), plays: Math.round(all.plays * share) }))
    : [];
  return { ...s, byDevice };
}

function demoStatsFor(period: string, share: number): ListeningStats {
  const empty: ListeningStats = { listenedMs: 0, plays: 0, tracks: 0, artists: 0, topTracks: [], topArtists: [], topAlbums: [], byHour: Array(24).fill(0), byWeekday: Array(7).fill(0), byDevice: [] };
  if (params.get("stats") === "empty") return empty;
  const scale = ({ week: 1, month: 4.3, year: 38, all: 52 }[period] ?? 1) * share;
  const n = (x: number) => Math.round(x * scale);
  const MIN = 60_000;
  // An evening listener: a morning commute bump, a quiet afternoon, most after dinner.
  const hourShape = [3, 1, 0, 0, 0, 0, 1, 6, 9, 5, 3, 4, 5, 3, 2, 3, 5, 7, 9, 12, 14, 13, 10, 6];
  const dayShape = [8, 7, 9, 8, 12, 15, 11];
  const topTracks = [0, 4, 2, 7, 1, 8, 3, 5, 9, 6].map((al, i) => {
    const t = track(al, (al * 3 + i) % (albums[al].albumType === "single" ? 1 : 10));
    const plays = n(14 - i) + 1;
    return { track: t, plays, listenedMs: plays * t.durationMs * 0.92 };
  });
  const plays = n(212);
  const listenedMs = n(212 * 3.4 * MIN);
  return {
    listenedMs,
    plays,
    tracks: n(118),
    artists: Math.min(ARTISTS.length * 4, n(31)),
    topTracks,
    topArtists: [0, 4, 2, 7, 1, 8, 3, 5].map((a, i) => ({ id: artist(a).id, name: ARTISTS[a], imageKey: `demo-artist-${a}`, plays: n(40 - i * 4), listenedMs: n((40 - i * 4) * 3.5 * MIN) })),
    topAlbums: [0, 4, 2, 7, 1, 8, 3].map((al, i) => ({ album: albums[al], plays: n(34 - i * 4), listenedMs: n((34 - i * 4) * 3.5 * MIN) })),
    byHour: hourShape.map((x) => (x * listenedMs) / 141),
    byWeekday: dayShape.map((x) => (x * listenedMs) / 70),
    topDay: { dayMs: new Date(2026, 9, 10).getTime(), plays: 31, listenedMs: 196 * MIN },
    byDevice: [],
  };
}

// ---- Phone sync (Settings → «Phone») ----

/** Recent searches (the core keeps them in the database). */
let recent: RecentItem[] = [];

let peer: PeerStatus =
  params.get("peer") === "paired"
    ? { paired: true, peerName: "Pixel 8", pairedAt: Date.now() - 86_400_000 * 3, lastExchange: Date.now() - 1_800_000, listening: true, firewall: "ok" }
    : { paired: false, listening: false, firewall: "unknown" };

/** A QR-looking grid (not a readable code: the mock has no encoder). */
function demoQr(): string {
  const n = 33;
  const r = rng(hash("pair"));
  let d = "";
  for (let y = 0; y < n; y++) for (let x = 0; x < n; x++) if (r() > 0.55) d += `M${x + 4} ${y + 4}h1v1h-1z`;
  const w = n + 8;
  return `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 ${w} ${w}" shape-rendering="crispEdges"><rect width="${w}" height="${w}" fill="#ffffff"/><path fill="#000000" d="${d}"/></svg>`;
}

function setPeer(next: Partial<PeerStatus>): PeerStatus {
  peer = { ...peer, ...next };
  void emit("peer:status", peer);
  return peer;
}

// ---- Continue on phone (carry) ----
// `carry=ready|off|outdated|hint|none`: a paired phone that is reachable / not reachable / outdated,
// ready with the hint «Played on the phone — continue?», or no pairing. Default follows `peer=paired`.

const carryMode = params.get("carry") ?? (params.get("peer") === "paired" ? "ready" : "none");
let carryState: CarryStatus = {
  paired: carryMode !== "none",
  peerName: carryMode === "none" ? null : "Pixel 8",
  reachable: carryMode !== "off" && carryMode !== "none",
  peerOutdated: carryMode === "outdated",
  sending: false,
};
let carryHint: CarryHint | null =
  carryMode === "hint"
    ? { stamp: 1, peerName: "Pixel 8", title: "Neon Harbour", coverKey: "demo-hint", positionMs: 83_000 }
    : null;

function carrySend(): void {
  carryState = { ...carryState, sending: true };
  void emit("carry:status", carryState);
  setTimeout(() => {
    carryState = { ...carryState, sending: false };
    void emit("carry:status", carryState);
    void emit("carry:result", { ok: true });
  }, 1200);
}

// ---- Discovery game (specs/012-discovery-game) ----
// `discover=offline|empty|short|guest`. Cards are made-up tracks the demo library does not hold;
// a fragment "plays" for a few seconds, then reports `ended`, like the core does after 30 s.

const discoverMode = params.get("discover");
const DISCOVER_REASONS: Reason[] = [
  { kind: "likeArtist", artist: ARTISTS[0] },
  { kind: "newRelease" },
  { kind: "chart", rank: 12 },
  { kind: "forYou" },
  { kind: "popular" },
];
let discoverRound: { id: string; cards: Card[]; judged: { track: Track; verdict: Verdict }[]; short: boolean } | null = null;
let discoverSeq = 0;
let discoverFinds = 0;
let discoverTimers: ReturnType<typeof setTimeout>[] = [];

function discoverCards(n: number): Card[] {
  const rnd = rng(hash(`discover${discoverSeq}`));
  const pool = allTracks.filter((t) => !t.liked).sort(() => rnd() - 0.5);
  return pool.slice(0, n).map((track, i) => ({
    track: { ...track, liked: false },
    reason: DISCOVER_REASONS[i % DISCOVER_REASONS.length],
    startMs: Math.floor(track.durationMs * 0.3),
    lenMs: 30_000,
  }));
}

function discoverPlay(trackId: string) {
  for (const t of discoverTimers) clearTimeout(t);
  const say = (state: PreviewEvent["state"]) => void emit("discover:preview", { trackId, state });
  say("loading");
  discoverTimers = [setTimeout(() => say("playing"), 500), setTimeout(() => say("ended"), 6500)];
}

function discoverSummary(): Summary {
  const r = discoverRound;
  return {
    finds: r?.judged.filter((j) => j.verdict === "find").map((j) => j.track) ?? [],
    judged: r?.judged.length ?? 0,
    total: r?.cards.length ?? 0,
    playlistId: "mock-finds",
    short: r?.short ?? false,
  };
}

function discoverStart(size: number): Promise<Round> {
  discoverSeq++;
  return new Promise((resolve, reject) =>
    setTimeout(() => {
      if (discoverMode === "offline") return reject({ kind: "offline", message: "offline", report: [], emptyHistory: false });
      if (discoverMode === "empty") return reject({ kind: "empty", message: "nothing new", report: [], emptyHistory: false });
      const short = discoverMode === "short";
      const cards = discoverCards(short ? Math.min(size, 7) : size);
      discoverRound = { id: `round${discoverSeq}`, cards, judged: [], short };
      resolve({ id: discoverRound.id, cards, short, emptyHistory: false });
    }, 900),
  );
}

// ---- Library views ----

const views = new Map<number, unknown[]>();
function view(kind: ViewKind): unknown[] {
  switch (kind) {
    case "albums":
      return albums;
    case "artists":
      return ARTISTS.map((name, i) => ({ id: artist(i).id, name, imageKey: `demo-artist-${i}`, inLibrary: true, palette: [] }));
    case "liked":
      return allTracks.filter((t) => t.liked);
    case "playlists":
      return [];
    default:
      return allTracks;
  }
}

mockIPC(
  (cmd, args) => {
    const a = (args ?? {}) as Record<string, unknown>;
    const answered = eqMock(bare(cmd), a);
    if (answered) return answered.value;
    const rooms = roomScene === "missing" ? undefined : roomMock(bare(cmd), a);
    if (rooms) return rooms.value;
    const related = relatedMock(bare(cmd), a);
    if (related) return related.value;
    switch (bare(cmd)) {
      case "host_caps": {
        // The island answers only the update row (its `music/host.rs`, CAPS).
        const own = embedded ? ["app_version", "update_check", "update_install"] : [...APP_COMMANDS];
        // The browser sign-in and rooms are the session's caps, in both hosts.
        const session = signin === "nocap" ? own : [...own, "browser_sign_in"];
        return roomScene === "missing" ? session : [...session, "rooms"];
      }
      case "app_ready":
        return null;
      case "prefs_get":
        return { smoothBackground: true, crossfade: false, crossfadeSec: 6, mixFullscreen: false, autoUpdate: true, ytdlpAutoUpdate: true, iconStyle: "outline", language: lang, closeToTray: true, discordPresence: true, normalizeVolume: true, smartTransitions: false, streamLinks: "auto", autoplay: true, rooms: roomScene !== "off", roomsDirect: params.has("roomsdirect"), fullscreenEq: params.has("eqbutton"), bar: {}, barOrder: [] };
      case "prefs_set":
        streamMode = (a.prefs as { streamLinks?: StreamLinksStatus["mode"] } | undefined)?.streamLinks ?? "auto";
        return null;
      case "stream_links_status":
        return { mode: streamMode, last: { trackId: NOW.id, way: { kind: "direct", client: "Android VR 1.61" }, atMs: Date.now() }, directPaused: false } satisfies StreamLinksStatus;
      case "ytdlp_status":
      case "ytdlp_check":
      case "ytdlp_revert":
        return { installed: "2026.10.26", updated: false, newer: false };
      case "autostart_get":
        return "off";
      case "autostart_set":
        return a.mode;
      case "window_is_mini":
        return scene === "mini";
      case "window_set_mini":
        void emit("window:mini", a.on);
        return null;
      case "recognize_start":
        return new Promise((r) =>
          // A long title and a YouTube Music match: the busiest layout of the found sheet.
          setTimeout(() => {
            const t = track(1, 2);
            const title = "Beyond the Clouds, Only Me Downwind Tonight";
            r({ status: "found", song: { title, artist: "Neon Harbor", album: `${title} - Single` }, track: { ...t, title } });
          }, 3000),
        );
      case "recognize_cancel":
        return null;
      case "recognize_level":
        return 0.25 + Math.random() * 0.6;
      case "account_status":
        return account;
      case "account_connect_webview":
        return new Promise((r) => setTimeout(() => r((account = named())), 1200));
      case "account_connect_cookies":
        if (!String(a.cookiesTxt).includes("youtube")) throw { kind: "auth", message: "No youtube.com cookies in the text" };
        return (account = named());
      case "account_connect_browser":
        if (signin === "refused" || signin === "expired" || signin === "failed")
          setTimeout(() => void emit("account:browser", { reason: signin, message: signin === "failed" ? "error sending request for url (https://oauth2.googleapis.com/device/code): operation timed out" : undefined }), 200);
        return { code: "GQVK-JBQR", url: "https://www.google.com/device", expiresAt: Date.now() + 29 * 60_000 + 32_000 };
      case "account_connect_cancel":
        return null;
      case "account_disconnect":
        account = { connected: false };
        return null;
      case "sync_preview":
        return new Promise((r) => setTimeout(() => r(preview), 600));
      case "sync_start":
        syncTicks = 32;
        return null;
      case "downloads_resume":
        progress.running = true;
        progress.paused = false;
        return null;
      case "downloads_pause":
        progress.paused = true;
        channel?.onmessage({ ...progress });
        return null;
      case "import_url":
        return { kind: "album", title: albums[2].title, trackCount: 10 };
      case "downloads_failed":
        return failed;
      case "download_retry":
        failed = a.jobId === "all-failed" ? [] : failed.filter((j) => j.id !== a.jobId);
        return null;
      case "downloads_subscribe":
        channel = a.channel as Channel<DownloadsProgress>;
        return null;
      case "discover_status":
        return { online: discoverMode !== "offline", guest: discoverMode === "guest", roundSize: 15, finds: discoverFinds };
      case "discover_start":
        return discoverStart(a.size as number);
      case "discover_play":
        discoverPlay(a.trackId as string);
        return null;
      case "discover_replay":
      case "discover_full": {
        const id = discoverRound?.cards.find((c) => !discoverRound?.judged.some((j) => j.track.id === c.track.id))?.track.id;
        if (id) discoverPlay(id);
        return null;
      }
      case "discover_judge": {
        const r = discoverRound;
        const card = r?.cards.find((c) => c.track.id === a.trackId);
        if (r && card && !r.judged.some((j) => j.track.id === card.track.id)) {
          r.judged.push({ track: card.track, verdict: a.verdict as Verdict });
          if (a.verdict === "find") discoverFinds++;
        }
        const judged = r?.judged.length ?? 0;
        const total = r?.cards.length ?? 0;
        return { judged, finds: r?.judged.filter((j) => j.verdict === "find").length ?? 0, total, done: judged >= total };
      }
      case "discover_undo": {
        const last = discoverRound?.judged.pop();
        if (!last) return null;
        if (last.verdict === "find") discoverFinds--;
        return discoverRound?.cards.find((c) => c.track.id === last.track.id) ?? null;
      }
      case "discover_end":
        return discoverSummary();
      case "discover_close":
      case "discover_play_finds":
      case "discover_mix_finds":
        for (const t of discoverTimers) clearTimeout(t);
        return null;
      case "home_get":
        return homePage;
      case "home_shelves":
        return new Promise((r) => setTimeout(() => r(account.connected ? homeShelves : []), 300));
      case "net_status":
        return true;
      case "player_subscribe": {
        const ch = a.channel as Channel<PlaybackState>;
        playerChannel = ch;
        if (!scene) return null;
        setTimeout(() => {
          ch.onmessage({ ...state, timestampMs: Date.now() });
          void emit("track:changed", { track: PLAYING, palette: paletteOf(PLAYING.coverKey!) });
        });
        return null;
      }
      case "player_next":
        // The mock never moves on; skipping stands for a track that played to its end.
        countPlay(state.trackId);
        return null;
      case "player_sleep_set": {
        const view = armSleep(a.request as SleepRequest);
        state.sleep = view;
        pushState();
        return view;
      }
      case "player_sleep_cancel":
        delete state.sleep;
        pushState();
        return null;
      case "track_get":
        return allTracks.find((t) => t.id === a.id) ?? null;
      case "audio_versions":
        return [...versions];
      case "track_set_audio_version":
        versions.set(a.id as string, a.version as AudioVersion);
        void emit("audio:versions", null);
        return null;
      case "library_remove": {
        const track = allTracks.find((t) => t.id === a.id);
        if (!track || (track.state !== "downloaded" && track.state !== "broken")) throw { kind: "invalid", message: "mock: cannot remove" };
        trash.set(track.id, track.state);
        track.state = "remote";
        void emit("library:changed", { kinds: ["tracks", "liked", "albums", "artists", "playlists"] });
        return trash.get(track.id) === "downloaded";
      }
      case "library_restore": {
        const track = allTracks.find((t) => t.id === a.id);
        const was = trash.get(a.id as string);
        if (!track || was === undefined) return false;
        trash.delete(track.id);
        track.state = was;
        void emit("library:changed", { kinds: ["tracks", "liked", "albums", "artists", "playlists"] });
        return true;
      }
      case "mix_start_playlist":
        queue.mixSource = startedMix = a.playlistId as string;
        void emit("queue:changed", null);
        return null;
      case "mix_start_seeds": {
        // The core's answer, not its work: the queue shown stays the demo one except for the seed count.
        const selected = (a.trackIds as string[]).length;
        const mode = params.get("mix");
        const seeds = Math.min(selected, 5);
        const base = { seeds, selected, failed: 0, localOnly: false };
        const seedsOnly = (reason: NonNullable<MixStartReport["reason"]>): MixStartReport => ({
          ...base,
          localOnly: reason === "localOnly",
          outcome: "seedsOnly",
          reason,
        });
        if (!account.connected) return seedsOnly("noAccount");
        if (mode === "offline") return seedsOnly("offline");
        if (mode === "noRadio") return seedsOnly("noRadio");
        if (mode === "local") return seedsOnly("localOnly");
        queue.mixSeedCount = seeds;
        void emit("queue:changed", null);
        const report: MixStartReport = { ...base, failed: mode === "failed" ? 1 : 0, outcome: "blend" };
        return new Promise((r) => setTimeout(() => r(report), 600));
      }
      case "queue_get":
        return scene === "autoplay" ? autoplayQueue : scene ? queue : { items: [], context: { kind: "none" }, mixSource: startedMix };
      case "lyrics_get":
        return a.trackId === NOW.id ? lyrics : null;
      case "album_get": {
        const i = albums.findIndex((x) => x.id === a.id);
        if (i < 0) throw { kind: "notFound", message: "mock: no such album" };
        return { album: albums[i], tracks: albumTracks(i) };
      }
      case "library_view": {
        const id = views.size + 1;
        const rows = view(a.kind as ViewKind);
        views.set(id, rows);
        return { viewId: id, count: rows.length };
      }
      case "library_rows": {
        const rows = views.get(a.viewId as number) ?? [];
        const kind = rows === albums ? "albums" : (rows[0] as { imageKey?: string })?.imageKey ? "artists" : "tracks";
        return { kind, items: rows.slice(a.offset as number, (a.offset as number) + (a.limit as number)) };
      }
      case "library_search": {
        const q = String(a.query).toLowerCase();
        const hit = (s: string) => s.toLowerCase().includes(q);
        return {
          tracks: allTracks.filter((t) => hit(t.title) || t.artists.some((x) => hit(x.name))).slice(0, a.limit as number),
          albums: albums.filter((x) => hit(x.title) || x.artists.some((y) => hit(y.name))),
          artists: ARTISTS.map((name, i) => ({ id: artist(i).id, name, imageKey: `demo-artist-${i}`, inLibrary: true, palette: [] })).filter((x) => hit(x.name)),
          playlists: [],
        };
      }
      case "queue_move":
      case "queue_jump":
        return null;
      case "stats_get":
        return demoStats(a.period as string, (a.device as string | null) ?? undefined);
      case "peer_status":
        return peer;
      case "carry_status":
        return carryState;
      case "carry_hint":
        return carryHint;
      case "carry_send":
        carrySend();
        return null;
      case "carry_accept_hint":
      case "carry_dismiss_hint":
        carryHint = null;
        void emit("carry:hint", null);
        return null;
      case "recent_searches":
        return recent;
      case "recent_add":
        return (recent = added(recent, a.item as RecentItem));
      case "recent_remove":
        return (recent = removed(recent, a.item as RecentItem));
      case "recent_clear":
        return (recent = []);
      case "recent_import":
        return (recent = (a.items as RecentItem[]).reduceRight((list, item) => added(list, item), recent));
      case "peer_pair_start": {
        setPeer({ listening: true, firewall: params.get("peer") === "firewall" ? "missing" : "ok" });
        const start: PairStart = { uri: "mixtape://pair?v=1", svg: demoQr(), expiresAt: Date.now() + 300_000 };
        return start;
      }
      case "peer_pair_cancel":
        return setPeer({ listening: peer.paired });
      case "peer_unpair":
        return setPeer({ paired: false, peerName: undefined, pairedAt: undefined, lastExchange: undefined, listening: false });
      case "peer_firewall_add":
        return setPeer({ firewall: "ok" });
      case "integrations_status":
        return { lastfmAvailable: true, lastfmUser: account.connected ? "demo" : undefined, lastfmPending: false, discordAvailable: true };
      case "link_parse": {
        // Just enough of the real parser to try the search card: watch / browse / channel / list URLs.
        const text = String(a.text);
        const rules: [SharedKind, RegExp][] = [
          ["track", /[?&]v=([\w-]{11})/],
          ["track", /youtu\.be\/([\w-]{11})/],
          ["album", /\/browse\/(MPREb_[\w-]+)/],
          ["artist", /\/channel\/(UC[\w-]+)/],
          ["playlist", /[?&]list=([\w-]+)/],
        ];
        for (const [kind, re] of rules) {
          const m = re.exec(text);
          if (m) return { kind, id: m[1] };
        }
        return null;
      }
      case "link_track":
        return { ...allTracks[0], id: a.id };
      case "link_share_url": {
        const id = String(a.id);
        const base = "https://music.youtube.com/";
        if (a.kind === "track") return `${base}watch?v=${id}`;
        if (a.kind === "album") return `${base}browse/${id}`;
        if (a.kind === "artist") return `${base}channel/${id}`;
        return `${base}playlist?list=${id.replace(/^VL/, "")}`;
      }
      case "extension_open_folder":
        return null;
      case "storage_get":
        return { cacheBytes: 1_830_000_000, cacheLimit: 5 * 1024 ** 3, autosavePlays: 3, dataDir: "C:\\Users\\demo\\AppData\\Local\\Mixtape" };
    }
    throw { kind: "internal", message: `mock: no command ${cmd}` };
  },
  { shouldMockEvents: true },
);

// Open the requested screen before the first frame.
switch (scene) {
  case "album":
    router.current = { name: "album", id: albums[0].id };
    break;
  case "library":
    router.current = { name: "library", tab: "albums" };
    break;
  case "stats":
    router.current = { name: "stats" };
    break;
  case "discover":
    router.current = { name: "discover" };
    break;
  case "queue":
  case "autoplay":
    layout.drawer = "queue";
    break;
  case "fullscreen":
    layout.fullscreen = true;
    layout.side = "lyrics";
    break;
  case "about":
    layout.fullscreen = true;
    layout.side = "about";
    break;
  case "aboutpage":
    router.current = { name: "about", id: PLAYING.id, title: PLAYING.title, artist: PLAYING.artists.map((x) => x.name).join(", "), coverKey: PLAYING.coverKey };
    break;
}

// The equalizer's panel, on whatever screen is open. `import` turns to that page.
if (eqScene) {
  eqUi.query = eqSceneQuery[eqScene] ?? "";
  if (eqScene === "picker" || eqScene === "profiles" || eqScene === "empty") eqUi.page = "picker";
  if (eqScene === "import") eqUi.page = "import";
  eq.open = true;
}

// The room panel, on whatever screen is open. `notice` and `join` turn to that step.
if (roomPanelOpen(roomScene)) {
  if (!localStorage.getItem("mixtape.room.name")) room.setName(lang === "en" ? "Sasha" : "Саша");
  if (roomScene === "notice") roomUi.confirm = true;
  if (roomScene === "join") {
    roomUi.join = true;
    roomUi.text = `https://reva1v.github.io/mixtape/#room=${DEMO_INVITE_CODE}`;
  }
  // The store opens only once it knows the core has rooms.
  void room.init().then(() => (room.open = true));
}

// The account dialog (and the end of a session), on whatever screen is open.
if (signin === "lost") {
  setTimeout(() => {
    account = { ...account, connected: false };
    void emit("account:expired", null);
  }, 500);
} else if (signin) {
  // Any state past the start is reached the way the person reaches it.
  if (signin !== "idle" && signin !== "nocap") downloads.connectStart = "browser";
  downloads.connectOpen = true;
}
