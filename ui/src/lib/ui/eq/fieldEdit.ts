// A number typed into the band fields belongs to the band it was typed for (spec 018, US5.3):
// pressing another dot selects that one first, and only then the field says it changed.

import { setField } from "$lib/eq/edit";
import type { EqStore } from "$lib/stores/eq.svelte";

export type NumberField = "hz" | "gainDb" | "q";

export function fieldEdit(store: Pick<EqStore, "commit" | "edit">, selected: () => number) {
  /** The band of the unfinished text. */
  let typing: number | null = null;
  return {
    /** The field was entered with nothing unfinished in it: text typed and put back before
     * leaving never said it changed, so its band is still remembered. */
    focus() {
      typing = null;
    },
    /** Every keystroke. */
    input() {
      typing ??= selected();
    },
    /** The text is finished; rubbish keeps the old value. */
    change(field: NumberField, text: string) {
      const i = typing ?? selected();
      typing = null;
      store.commit();
      store.edit((s) => setField(s, i, field, text));
    },
  };
}
