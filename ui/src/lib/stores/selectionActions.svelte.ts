// What the selection bar and the selection's right-click menu do with the selected tracks
// (spec 011). Both go through `selectionActions.run`, so the ids, the errors and the toasts are
// the same wherever the action starts.

import { t } from "$lib/i18n";
import { RowMissing, SelectionTooLarge, RESOLVE_LIMIT } from "./selection";
import { RangeStale } from "./paged.svelte";
import { selection } from "./selection.svelte";
import { player } from "./player.svelte";
import { downloads } from "./downloads.svelte";
import { playlistPicker } from "./playlistPicker.svelte";
import { toasts } from "./overlay.svelte";

export type SelectionAction = "mix" | "play" | "next" | "queue" | "playlist";

/** Track ids in list order, or a way to get them (the live selection resolves lazily). */
export type Ids = string[] | (() => Promise<string[]>);

/**
 * The mix needs a YouTube Music account. Offline is not a reason to block it: the mix then just
 * plays the selected tracks and says so. Unknown (the core has not answered yet) does not block.
 */
export const mixBlocked = () => downloads.ready && !downloads.account.connected;

const message = (e: unknown) => (e instanceof Error && e.message ? e.message : t.selection.failed);

class SelectionActions {
  /** The action that is waiting for the ids or the core; the bar shows a spinner and locks. */
  busy = $state<SelectionAction | null>(null);

  /**
   * Resolves the ids and does the action. `true` when it was done; on any failure the selection is
   * kept so the owner can try again, except a list that changed under it (nothing to retry).
   * A list reset while its rows load is not an error: the selection is gone with it, so nothing happens.
   */
  async run(action: SelectionAction, source?: Ids): Promise<boolean> {
    if (this.busy) return false;
    this.busy = action;
    try {
      const ids = Array.isArray(source) ? source : await (source ?? (() => selection.resolve()))();
      if (ids.length === 0) return false;
      const done = await this.#do(action, ids);
      // The playlist picker may still be cancelled, so it keeps the selection.
      if (done && action !== "playlist") selection.clear();
      return done;
    } catch (e) {
      if (e instanceof RangeStale) return false;
      if (e instanceof SelectionTooLarge) toasts.push(t.selection.tooMany(RESOLVE_LIMIT), "error");
      else if (e instanceof RowMissing) {
        toasts.push(t.selection.rowMissing, "error");
        selection.clear();
      } else toasts.push(message(e), "error");
      return false;
    } finally {
      this.busy = null;
    }
  }

  async #do(action: SelectionAction, ids: string[]): Promise<boolean> {
    switch (action) {
      case "mix":
        // Failures and partial results are toasted by the player; `null` is a failed start.
        return (await player.mixSeeds(ids)) !== null;
      case "play":
        await player.play({ kind: "tracks", trackIds: ids }, 0);
        return true;
      case "next":
        await player.queueAdd(ids, "next");
        toasts.push(t.selection.playsNext(ids.length));
        return true;
      case "queue":
        await player.queueAdd(ids, "end");
        toasts.push(t.selection.queued(ids.length));
        return true;
      case "playlist":
        playlistPicker.open(ids);
        return true;
    }
  }
}

export const selectionActions = new SelectionActions();
