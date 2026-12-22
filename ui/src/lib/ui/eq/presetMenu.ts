// The menu of an own preset; built-in ones have none.

import { t } from "$lib/i18n";
import { prompt, toasts, type MenuItem } from "$lib/stores/overlay.svelte";
import type { EqStore } from "$lib/stores/eq.svelte";
import type { EqPreset } from "$lib/ipc/bindings/EqPreset";
import IconRename from "~icons/solar/pen-2-linear";
import IconDelete from "~icons/solar/trash-bin-minimalistic-linear";

export function presetMenu(store: Pick<EqStore, "renamePreset" | "deletePreset">, preset: EqPreset): MenuItem[] | null {
  if (!preset.id.startsWith("own:")) return null;
  return [
    {
      label: t.eq.rename,
      icon: IconRename,
      action: async () => {
        const name = await prompt.ask(t.eq.name, preset.name);
        if (name !== null && !store.renamePreset(preset.id, name)) toasts.push(t.eq.badName, "error");
      },
    },
    { label: t.eq.delete, icon: IconDelete, danger: true, action: () => store.deletePreset(preset.id) },
  ];
}
