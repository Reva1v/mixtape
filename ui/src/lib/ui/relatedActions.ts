// What a song of «About the track» can do (specs/016). Such a song may be missing from the
// library, so every action first reads it in (`link_track`) and then calls the player.

import { invoke } from "$lib/ipc";
import { t } from "$lib/i18n";
import type { MixStartReport } from "$lib/ipc/bindings/MixStartReport";
import type { RelatedRow } from "$lib/ipc/bindings/RelatedRow";
import type { Track } from "$lib/ipc/bindings/Track";
import { downloads } from "$lib/stores/downloads.svelte";
import { mixNotice } from "$lib/stores/mixSeeds";
import { toasts, type MenuItem } from "$lib/stores/overlay.svelte";
import { player } from "$lib/stores/player.svelte";
import { playlistPicker } from "$lib/stores/playlistPicker.svelte";
import { room } from "$lib/stores/room.svelte";
import { router, type Route } from "$lib/stores/router.svelte";
import { share } from "./share";
import IconMix from "~icons/solar/radio-minimalistic-linear";
import IconNext from "~icons/solar/list-arrow-up-linear";
import IconQueue from "~icons/solar/list-arrow-down-linear";
import IconPlaylist from "~icons/solar/playlist-linear";
import IconAbout from "~icons/solar/info-circle-linear";
import IconShare from "~icons/solar/share-linear";

/** What is known of a song before it is read: a row of the page, or the page's own header. */
export type Song = Pick<RelatedRow, "id" | "title" | "artist" | "coverKey">;

export const aboutRoute = ({ id, title, artist, coverKey }: Song): Route => ({ name: "about", id, title, artist, coverKey });

/** Reads the song into the library, then runs `run`; either failing says so in a toast. */
export async function withTrack(id: string, run: (track: Track) => unknown): Promise<void> {
  try {
    await run(await invoke<Track>("link_track", { id }));
  } catch (e) {
    toasts.push(e instanceof Error && e.message ? e.message : t.trackMenu.failed, "error");
  }
}

/** Every «play this now» takes a number: reading a song can be slow, and an earlier pick must
 * not start over a later one. */
let picks = 0;

async function startSong(id: string) {
  // A guest's click is a request to the room, never a mix.
  if (room.guest) return player.play({ kind: "tracks", trackIds: [id] });
  // The song starts at once and its mix follows; with no mix to be had it plays alone.
  if (downloads.account.connected) return player.mixSeeds([id]);
  // Signed out the song simply plays. «Connect the account» on every row would nag, so the
  // core is asked directly, without the toasts a mix comes with.
  const notice = mixNotice(await invoke<MixStartReport>("mix_start_seeds", { trackIds: [id] }));
  if (notice && !notice.connect) toasts.push(notice.text, notice.level, 6000);
}

/** A click on a song: it plays and its mix follows. The playing one pauses and resumes. */
export async function playRow(id: string): Promise<void> {
  const mine = ++picks;
  if (player.currentId === id) return void (await player.toggle());
  await withTrack(id, () => mine === picks && startSong(id));
}

/** «Start mix» from a song. */
export function mixRow(id: string) {
  const mine = ++picks;
  return withTrack(id, () => mine === picks && player.mix(id));
}

export function queueRow(id: string, position: "next" | "end" = "end") {
  return withTrack(id, () =>
    player.queueAdd([id], position).then(() => toasts.push(position === "next" ? t.trackMenu.playsNext : t.trackMenu.queued)),
  );
}

/** Right-click on a song of the page. «Start mix» is first, as in every song's menu. */
export function relatedMenu(song: Song): MenuItem[] {
  const { id } = song;
  return [
    { label: t.track.mix, icon: IconMix, action: () => void mixRow(id) },
    "separator",
    { label: t.track.playNext, icon: IconNext, action: () => void queueRow(id, "next") },
    { label: t.track.addToQueue, icon: IconQueue, action: () => void queueRow(id) },
    { label: t.track.addToPlaylist, icon: IconPlaylist, action: () => void withTrack(id, () => playlistPicker.open([id])) },
    "separator",
    { label: t.related.title, icon: IconAbout, action: () => router.go(aboutRoute(song)) },
    { label: t.share.track, icon: IconShare, action: () => void share("track", id) },
  ];
}
