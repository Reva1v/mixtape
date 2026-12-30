// Context menu for a track (US1, scenario 3).

import type { Track } from "$lib/ipc/bindings/Track";
import type { AudioVersion } from "$lib/ipc/bindings/AudioVersion";
import { invoke } from "$lib/ipc";
import { t } from "$lib/i18n";
import { player } from "$lib/stores/player.svelte";
import { unplayableOf } from "$lib/stores/unplayable.svelte";
import { router } from "$lib/stores/router.svelte";
import { toasts, type MenuItem } from "$lib/stores/overlay.svelte";
import { playlistPicker } from "$lib/stores/playlistPicker.svelte";
import { audioVersions, otherVersion } from "$lib/stores/audioVersions.svelte";
import { mixBlocked, selectionActions, type Ids, type SelectionAction } from "$lib/stores/selectionActions.svelte";
import { isYtmTrack, share } from "./share";
import { aboutRoute } from "./relatedActions";
import IconMix from "~icons/solar/radio-minimalistic-linear";
import IconNext from "~icons/solar/list-arrow-up-linear";
import IconQueue from "~icons/solar/list-arrow-down-linear";
import IconPlaylist from "~icons/solar/playlist-linear";
import IconPlay from "~icons/solar/play-linear";
import IconHeart from "~icons/solar/heart-linear";
import IconHeartOff from "~icons/solar/heart-unlock-linear";
import IconAlbum from "~icons/solar/vinyl-linear";
import IconArtist from "~icons/solar/microphone-3-linear";
import IconAbout from "~icons/solar/info-circle-linear";
import IconShare from "~icons/solar/share-linear";
import IconDownload from "~icons/solar/download-minimalistic-linear";
import IconTrash from "~icons/solar/trash-bin-minimalistic-linear";
import IconClip from "~icons/solar/videocamera-linear";
import IconAudio from "~icons/solar/music-note-2-linear";

/** Undo of «Remove from library» stays on screen this long (the core keeps the file longer). */
export const UNDO_MS = 8000;

/** «Remove from library» is offered for a track whose audio file is in the library (or is
 * broken), never for a local import: the core refuses those. */
export function canRemove(track: Pick<Track, "id" | "state">): boolean {
  return (track.state === "downloaded" || track.state === "broken") && !track.id.startsWith("local");
}

/** The switch between a clip and its audio version: the version to go to and the label, `null`
 * for a track that has no audio version. */
export function versionSwitch(current: AudioVersion | undefined): { to: AudioVersion; label: string } | null {
  const to = otherVersion(current);
  if (!to) return null;
  return { to, label: to === "clip" ? t.track.useClip : t.track.useAudio };
}

export function setLiked(track: Track, liked: boolean, announce = false) {
  return invoke("track_set_liked", { id: track.id, liked }).then(
    () => announce && toasts.push(liked ? t.trackMenu.liked : t.trackMenu.unliked),
    (e) => toasts.push(e instanceof Error ? e.message : t.trackMenu.likeFailed, "error"),
  );
}

/** Tracks sent to downloads in this session, until their file is in the library. */
const downloading = new Set<string>();

function download(track: Track) {
  downloading.add(track.id);
  void invoke("track_download", { id: track.id }).then(
    () => toasts.push(t.trackMenu.downloadStarted),
    (e) => {
      downloading.delete(track.id);
      toasts.push(e instanceof Error ? e.message : t.trackMenu.downloadFailed, "error");
    },
  );
}

export async function setAudioVersion(track: Pick<Track, "id">, version: AudioVersion) {
  try {
    await invoke("track_set_audio_version", { id: track.id, version });
    toasts.push(version === "clip" ? t.trackMenu.usingClip : t.trackMenu.usingAudio);
  } catch (e) {
    toasts.push(e instanceof Error && e.message ? e.message : t.trackMenu.failed, "error");
  }
}

async function restore(track: Pick<Track, "id">) {
  try {
    const ok = await invoke<boolean>("library_restore", { id: track.id });
    if (!ok) toasts.push(t.trackMenu.restoreExpired, "error");
  } catch (e) {
    toasts.push(e instanceof Error && e.message ? e.message : t.trackMenu.restoreExpired, "error");
  }
}

/** Removes the track from the library; the toast offers «Undo» when a file can come back. */
export async function removeFromLibrary(track: Pick<Track, "id">) {
  try {
    const undoable = await invoke<boolean>("library_remove", { id: track.id });
    toasts.push(
      t.trackMenu.removed,
      "info",
      UNDO_MS,
      undoable ? { label: t.common.undo, run: () => void restore(track) } : undefined,
    );
  } catch (e) {
    toasts.push(e instanceof Error && e.message ? e.message : t.trackMenu.removeFailed, "error");
  }
}

/**
 * Right-click on a row inside a selection of several (spec 011): the actions of the selection bar.
 * Without `ids` it acts on the live selection, loading rows the list has not shown yet when the
 * item is chosen; with ids (list order, duplicates kept) it acts on exactly those.
 */
export function selectionMenu(ids?: Ids): MenuItem[] {
  const run = (action: SelectionAction) => () => void selectionActions.run(action, ids);
  return [
    {
      label: t.selection.mix,
      icon: IconMix,
      // The same reason the bar gives; a menu item has no room for it.
      disabled: mixBlocked(),
      action: run("mix"),
    },
    "separator",
    { label: t.selection.play, icon: IconPlay, action: run("play") },
    { label: t.selection.playNext, icon: IconNext, action: run("next") },
    { label: t.selection.addToQueue, icon: IconQueue, action: run("queue") },
    { label: t.selection.addToPlaylist, icon: IconPlaylist, action: run("playlist") },
  ];
}

/** `live`: the row or card says it is a live broadcast (the playing track is checked against
 * the player, so every menu of it agrees). A broadcast has no file to download. */
export function trackMenu(track: Track, { live = false, beforeAbout = [], extra = [] }: { live?: boolean; beforeAbout?: MenuItem[]; extra?: MenuItem[] } = {}): MenuItem[] {
  const artist = track.artists.find((a) => a.id);
  const owned = track.state === "downloaded" || track.state === "broken";
  if (owned) downloading.delete(track.id);
  const version = versionSwitch(audioVersions.of(track.id));
  const broadcast = player.isLive(track.id, live);
  const items: MenuItem[] = [
    { label: t.track.mix, icon: IconMix, action: () => void player.mix(track.id) },
    "separator",
    {
      label: t.track.playNext,
      icon: IconNext,
      action: () => void player.queueAdd([track.id], "next").then(() => toasts.push(t.trackMenu.playsNext)),
    },
    {
      label: t.track.addToQueue,
      icon: IconQueue,
      action: () => void player.queueAdd([track.id], "end").then(() => toasts.push(t.trackMenu.queued)),
    },
    { label: t.track.addToPlaylist, icon: IconPlaylist, action: () => playlistPicker.open([track.id]) },
    track.liked
      ? { label: t.track.unlike, icon: IconHeartOff, action: () => void setLiked(track, false, true) }
      : { label: t.track.like, icon: IconHeart, action: () => void setLiked(track, true, true) },
    "separator",
    {
      label: t.track.openAlbum,
      icon: IconAlbum,
      disabled: !track.album,
      action: () => track.album && router.go({ name: "album", id: track.album.id }),
    },
    {
      label: t.track.openArtist,
      icon: IconArtist,
      disabled: !artist,
      action: () => artist?.id && router.go({ name: "artist", id: artist.id }),
    },
    ...beforeAbout,
    {
      label: t.related.title,
      icon: IconAbout,
      // Only YouTube knows about a song: a file, SoundCloud or Bandcamp has nothing to show.
      disabled: !isYtmTrack(track.id),
      action: () =>
        router.go(aboutRoute({ id: track.id, title: track.title, artist: track.artists.map((a) => a.name).join(", "), coverKey: track.coverKey })),
    },
    // Local files have no YouTube Music page to link to.
    ...(isYtmTrack(track.id)
      ? [{ label: t.share.track, icon: IconShare, action: () => void share("track", track.id) }]
      : []),
    ...(version
      ? [
          {
            label: version.label,
            icon: version.to === "clip" ? IconClip : IconAudio,
            action: () => void setAudioVersion(track, version.to),
          },
        ]
      : []),
    ...extra,
  ];
  // A broadcast is never a file: no «Download», and no separator left hanging above it.
  if (broadcast && !owned) return items;
  items.push(
    "separator",
    owned
      ? {
          label: t.track.remove,
          icon: IconTrash,
          danger: true,
          disabled: !canRemove(track),
          action: () => void removeFromLibrary(track),
        }
      : downloading.has(track.id)
        ? { label: t.trackMenu.downloading, icon: IconDownload, disabled: true, action: () => {} }
        : {
            label: t.track.download,
            icon: IconDownload,
            // YouTube will not give this track's audio: a download could only fail.
            disabled: unplayableOf(track) !== undefined,
            action: () => download(track),
          },
  );
  return items;
}
