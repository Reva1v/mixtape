// The «⋯» menu of the player bar (owner, 2026-12-23): what is needed now and then and used to
// be a button each. A running sleep timer still shows in the bar itself.

import { t } from "$lib/i18n";
import { layout } from "$lib/stores/layout.svelte";
import { mini } from "$lib/stores/mini";
import type { MenuItem } from "$lib/stores/overlay.svelte";
import { player } from "$lib/stores/player.svelte";
import { room } from "$lib/stores/room.svelte";
import IconMoon from "~icons/solar/moon-sleep-linear";
import IconExpand from "~icons/solar/maximize-square-3-linear";
import IconMini from "~icons/solar/to-pip-linear";
import IconRoom from "~icons/solar/users-group-rounded-linear";

export function playerMoreMenu(openSleep: () => void): MenuItem[] {
  const rooms: MenuItem[] = room.visible
    ? [{ label: t.room.title, icon: IconRoom, action: () => (room.open = true) }]
    : [];
  return [
    ...rooms,
    { label: t.sleep.title, icon: IconMoon, keys: "Z", action: openSleep },
    {
      label: t.player.fullscreen,
      icon: IconExpand,
      keys: "F",
      disabled: !player.track,
      action: () => (layout.fullscreen = true),
    },
    { label: t.tray.miniPlayer, icon: IconMini, keys: "Ctrl + M", action: () => void mini.set(true) },
  ];
}
