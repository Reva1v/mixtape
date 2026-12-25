// The «⋯» menu of the player bar (owner, 2026-12-23): what is needed now and then. Which actions
// are here and which in the bar is the listener's choice (barActions.ts); the last item makes it.

import { t } from "$lib/i18n";
import type { MenuItem } from "$lib/stores/overlay.svelte";
import { barEditor } from "./barEdit.svelte";
import { barActions, splitBar } from "./barActions";
import IconEdit from "~icons/solar/pen-new-square-linear";

export function playerMoreMenu(barWidth = 0): MenuItem[] {
  const { more } = splitBar(barActions(), barWidth);
  const items: MenuItem[] = more.map((a) => ({
    label: a.label,
    icon: a.icon,
    keys: a.keys,
    disabled: a.disabled,
    hint: a.hint,
    // The bar shows by its light what is on.
    checked: a.active && (a.id === "shuffle" || a.id === "repeat" || a.id === "eq"),
    action: a.run,
  }));
  if (items.length) items.push("separator");
  return [...items, { label: t.bar.edit, icon: IconEdit, action: () => (barEditor.open = true) }];
}
