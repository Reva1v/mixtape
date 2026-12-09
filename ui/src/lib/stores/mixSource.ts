import type { ShelfItem } from "$lib/ipc/bindings/ShelfItem";

/** Is this shelf item the mix card whose playlist started the running mix? */
export function isCurrentMix(item: ShelfItem, mixSource: string | null | undefined): boolean {
  return item.kind === "mix" && !!mixSource && item.playlistId === mixSource;
}
