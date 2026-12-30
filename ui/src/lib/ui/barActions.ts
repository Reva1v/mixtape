// The buttons of the player bar and what is behind its «⋯» (owner, 2026-12-26): the listener
// chooses which of these stand in the bar, the rest are in the menu. The volume and «⋯» itself
// always stay. The choice is stored as differences from the defaults, so a new action or a new
// default needs no migration.

import type { Component } from "svelte";
import { t } from "$lib/i18n";
import { carry } from "$lib/stores/carry.svelte";
import { eq } from "$lib/stores/eq.svelte";
import { layout } from "$lib/stores/layout.svelte";
import { mini } from "$lib/stores/mini";
import { player } from "$lib/stores/player.svelte";
import { prefs } from "$lib/stores/prefs.svelte";
import { room } from "$lib/stores/room.svelte";
import { playerSide } from "./playerSide";
import { openSleepMenu } from "./sleepActions";
import IconEq from "~icons/solar/tuning-linear";
import IconExpand from "~icons/solar/maximize-square-3-linear";
import IconLyrics from "~icons/solar/microphone-2-linear";
import IconMini from "~icons/solar/to-pip-linear";
import IconMoon from "~icons/solar/moon-sleep-linear";
import IconPhone from "~icons/solar/smartphone-linear";
import IconQueue from "~icons/solar/panel-right-linear";
import IconRepeat from "~icons/solar/repeat-linear";
import IconRepeatOne from "~icons/solar/repeat-one-linear";
import IconRoom from "~icons/solar/users-group-rounded-linear";
import IconShuffle from "~icons/solar/shuffle-linear";

/** In the order they stand in the bar and in the menu. */
export const BAR_IDS = ["shuffle", "repeat", "eq", "lyrics", "phone", "queue", "room", "sleep", "fullscreen", "mini"] as const;
export type BarId = (typeof BAR_IDS)[number];

/** In the bar until chosen otherwise. */
const DEFAULT = new Set<BarId>(["shuffle", "repeat", "lyrics", "phone", "queue"]);
/** Who goes to the menu first when the bar has no room for everything chosen. */
const LAST_TO_STAY: readonly BarId[] = ["queue", "lyrics", "shuffle", "repeat", "phone", "eq", "sleep", "room", "fullscreen", "mini"];

export interface BarAction {
  id: BarId;
  label: string;
  icon: Component;
  keys?: string;
  /** Lit: it is on, or its panel is open. */
  active: boolean;
  disabled: boolean;
  /** Why it is disabled, when that is not plain. */
  hint?: string;
  run: () => void;
}

/** What there is now: rooms may be off or missing, the phone not paired. */
export function barActions(): BarAction[] {
  const guest = room.guest;
  const phone = carry.view;
  const one = player.state.repeat === "one";
  const all: (BarAction | false)[] = [
    { id: "shuffle", label: t.player.shuffle, icon: IconShuffle, active: player.state.shuffle && !guest, disabled: guest, run: () => void player.toggleShuffle() },
    { id: "repeat", label: one ? t.player.repeatOne : t.player.repeat, icon: one ? IconRepeatOne : IconRepeat, active: player.state.repeat !== "off" && !guest, disabled: guest, run: () => void player.cycleRepeat() },
    { id: "eq", label: t.eq.title, icon: IconEq, keys: "E", active: eq.settings.on, disabled: false, run: () => (eq.open = !eq.open) },
    { id: "lyrics", label: t.player.lyrics, icon: IconLyrics, keys: "T", active: false, disabled: !player.track, run: () => playerSide.toggle("lyrics") },
    phone.visible && { id: "phone", label: phone.label, icon: IconPhone, keys: "C", active: false, disabled: phone.disabled, hint: phone.disabled ? phone.reason || undefined : undefined, run: () => void carry.send() },
    { id: "queue", label: t.player.queue, icon: IconQueue, keys: "Q", active: layout.drawer === "queue", disabled: false, run: () => layout.toggleDrawer("queue") },
    room.visible && { id: "room", label: t.room.title, icon: IconRoom, active: room.active, disabled: false, run: () => (room.open = true) },
    { id: "sleep", label: t.sleep.title, icon: IconMoon, keys: "Z", active: !!player.sleep, disabled: false, run: () => openSleepMenu() },
    { id: "fullscreen", label: t.player.fullscreen, icon: IconExpand, keys: "F", active: false, disabled: !player.track, run: () => (layout.fullscreen = true) },
    { id: "mini", label: t.tray.miniPlayer, icon: IconMini, keys: "Ctrl + M", active: false, disabled: false, run: () => void mini.set(true) },
  ];
  return all.filter((a): a is BarAction => !!a);
}

/** The listener wants it in the bar. */
export function isQuick(id: BarId): boolean {
  return prefs.value.bar?.[id] ?? DEFAULT.has(id);
}

export function setQuick(id: BarId, on: boolean) {
  const bar = { ...prefs.value.bar };
  if (on === DEFAULT.has(id)) delete bar[id];
  else bar[id] = on;
  void prefs.update({ bar });
}

export const isDefaultBar = () => Object.keys(prefs.value.bar ?? {}).length === 0;
export const resetBar = () => void prefs.update({ bar: {} });

/** How many chosen buttons fit between the centred transport and the bar's end, with the volume
 * and «⋯» there too. 0 is not measured yet: all of them. */
export function barRoom(barWidth: number): number {
  return barWidth > 0 ? Math.max(3, Math.floor((barWidth / 2 - 90) / 32) - 2) : BAR_IDS.length;
}

/** The actions in the bar and those left to «⋯»; what does not fit goes to the menu too. */
export function splitBar(actions: BarAction[], barWidth: number): { quick: BarAction[]; more: BarAction[] } {
  const stay = new Set(
    LAST_TO_STAY.filter((id) => isQuick(id) && actions.some((a) => a.id === id)).slice(0, barRoom(barWidth)),
  );
  return { quick: actions.filter((a) => stay.has(a.id)), more: actions.filter((a) => !stay.has(a.id)) };
}
