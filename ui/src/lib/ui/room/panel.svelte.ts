// What the room panel shows before there is a room, and the reading of a pasted invitation.
// A file of its own so that the dev mock can fill it and the order of answers can be tested.

import { roomCheck, type RoomInvite } from "$lib/ipc/room";
import { t } from "$lib/i18n";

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
