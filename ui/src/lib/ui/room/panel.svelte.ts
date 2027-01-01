// What the room panel shows before there is a room, and the reading of a pasted invitation.
// A file of its own so that the dev mock can fill it and the order of answers can be tested.

import { roomCheck, roomQr, type RoomInvite } from "$lib/ipc/room";
import { t } from "$lib/i18n";
import { toasts } from "$lib/stores/overlay.svelte";
import type { RoomStore } from "$lib/stores/room.svelte";

/** Outside the component so that the mock can turn to a step and Esc can go back. */
export const roomUi = $state<{ confirm: boolean; join: boolean; text: string }>({
  /** The notice before «Create a room». */
  confirm: false,
  /** The paste field is open. */
  join: false,
  text: "",
});

export function resetRoomUi() {
  roomUi.confirm = false;
  roomUi.join = false;
  roomUi.text = "";
}

/** A message with an invitation link in it (crates/room/src/invite.rs `MARKERS`). */
export const looksLikeInvite = (text: string) => /mixtape\/?#room=|mixtape:\/\/room#/i.test(text);

/**
 * An invitation opened from outside (`mixtape://room#…`): the panel with its «Join», which stays
 * the person's own press. In a room already, the panel shows that room; a word says why, unless it
 * is the room of this very invitation.
 */
export async function openInvite(store: RoomStore, text: string, check: (text: string) => Promise<RoomInvite> = roomCheck) {
  await store.init();
  if (!store.visible) return;
  if (store.active) {
    const here = await check(text).then(
      (i) => i.current,
      () => false,
    );
    if (!here) toasts.push(t.room.leaveFirst);
  } else {
    store.dismissEnded();
    roomUi.confirm = false;
    roomUi.join = true;
    roomUi.text = text;
  }
  store.open = true;
}

/** Asks the core what the pasted text is; only the newest text's answer counts. */
export class InviteCheck {
  invite = $state.raw<RoomInvite | null>(null);
  error = $state<string | null>(null);
  /** The text `invite` was read from. */
  text = $state("");
  #turn = 0;

  constructor(private check: (text: string) => Promise<RoomInvite> = roomCheck) {}

  async read(text: string) {
    const turn = ++this.#turn;
    this.invite = null;
    this.error = null;
    this.text = text;
    if (!text.trim()) return;
    try {
      const invite = await this.check(text);
      if (turn === this.#turn) this.invite = invite;
    } catch (e) {
      if (turn === this.#turn) this.error = e instanceof Error && e.message ? e.message : t.room.failed;
    }
  }
}

/** The invitation's QR code: asked for when first shown, kept while the invitation lasts. */
export class InviteQr {
  /** The code is unfolded. */
  shown = $state(false);
  svg = $state<string | null>(null);
  failed = $state(false);
  #invite: string | undefined;
  /** Bumped by every new invitation: an answer about an earlier one says nothing. */
  #turn = 0;
  #asking = false;

  constructor(private ask: () => Promise<string | null> = roomQr) {}

  /** The room's invitation now; a different one drops the old code and folds it. */
  follow(invite: string | undefined) {
    if (invite === this.#invite) return;
    this.#invite = invite;
    this.#turn++;
    this.#asking = false;
    this.shown = false;
    this.svg = null;
    this.failed = false;
  }

  async toggle() {
    this.shown = !this.shown;
    if (!this.shown || !this.#invite || this.svg || this.#asking) return;
    const turn = this.#turn;
    this.#asking = true;
    this.failed = false;
    let svg: string | null = null;
    try {
      svg = await this.ask();
    } catch {
      // Said below.
    }
    if (turn !== this.#turn) return;
    this.#asking = false;
    this.svg = svg;
    this.failed = !svg;
  }
}

/** Outside the component: opening the panel again does not ask again. */
export const inviteQr = new InviteQr();
