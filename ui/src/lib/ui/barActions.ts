// The buttons of the player bar and what is behind its «⋯» (owner, 2026-12-26): the listener
// chooses which of these stand in the bar, the rest are in the menu. The volume and «⋯» itself
// always stay. The choice is stored as differences from the defaults, so a new action or a new
// default needs no migration.

import type { Component } from "svelte";
import { t } from "$lib/i18n";
import { embedded } from "$lib/ipc/embed";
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

export const BAR_IDS = ["shuffle", "repeat", "eq", "lyrics", "phone", "queue", "room", "sleep", "fullscreen", "mini"] as const;
export type BarId = (typeof BAR_IDS)[number];

/** What has a place in the bar: the volume is always there, but it moves with the others. */
export type BarItem = BarId | "volume";
const DEFAULT_ORDER: readonly BarItem[] = ["shuffle", "repeat", "volume", "eq", "lyrics", "phone", "queue", "room", "sleep", "fullscreen", "mini"];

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

/** What there is now, in the listener's order: rooms may be off or missing, the phone not paired. */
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
    // A window of Mixtape's own, which Droplet Island has not.
    !embedded && { id: "mini", label: t.tray.miniPlayer, icon: IconMini, keys: "Ctrl + M", active: false, disabled: false, run: () => void mini.set(true) },
  ];
  const order = barOrder();
  return all.filter((a): a is BarAction => !!a).sort((a, b) => order.indexOf(a.id) - order.indexOf(b.id));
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

/** Every item once: the stored order, and what it does not name (an action of a newer version)
 * after the one it follows by default. */
export function barOrder(): BarItem[] {
  const known = new Set<string>(DEFAULT_ORDER);
  const order = [...new Set(prefs.value.barOrder ?? [])].filter((id): id is BarItem => known.has(id));
  if (!order.length) return [...DEFAULT_ORDER];
  DEFAULT_ORDER.forEach((id, i) => {
    if (!order.includes(id)) order.splice(i ? order.indexOf(DEFAULT_ORDER[i - 1]) + 1 : 0, 0, id);
  });
  return order;
}

/** Moves `id` to the place `to` among `shown`, the items listed now; those not listed (no phone
 * paired) keep their place beside their neighbours. */
export function moveInBar(id: BarItem, to: number, shown: BarItem[]) {
  const from = shown.indexOf(id);
  const at = Math.min(shown.length - 1, Math.max(0, to));
  if (from < 0 || at === from) return;
  const neighbour = shown[at];
  const order = barOrder().filter((x) => x !== id);
  order.splice(order.indexOf(neighbour) + (at > from ? 1 : 0), 0, id);
  const own = order.some((x, i) => x !== DEFAULT_ORDER[i]);
  void prefs.update({ barOrder: own ? order : [] });
}

export const isDefaultBar = () => Object.keys(prefs.value.bar ?? {}).length === 0 && !prefs.value.barOrder?.length;
export const resetBar = () => void prefs.update({ bar: {}, barOrder: [] });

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
