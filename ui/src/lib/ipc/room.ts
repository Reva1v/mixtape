// Listening rooms (feature 019, specs/019-listening-rooms/plan.md «Contract with the
// interface»). The types are the core's. Every
// command fails with an `AppError` whose message is already translated; the whole state comes
// back on every change as `room:changed`. Ordinary player and queue commands stay the same
// in a room: the core sends them to the host.

import { invoke, on } from "./index";

import type { RoomInvite } from "./bindings/RoomInvite";
import type { RoomView } from "./bindings/RoomView";

export type { RoomInvite, RoomView };
export type { RoomMember } from "./bindings/RoomMember";
export type { RoomMemberState } from "./bindings/RoomMemberState";
export type { RoomPhase } from "./bindings/RoomPhase";
export type { RoomRequest } from "./bindings/RoomRequest";

/** The invitation as a QR code (SVG, black on white with its quiet zone); the host only. */
export const roomQr = () => invoke<string | null>("room_qr");
export const roomStatus = () => invoke<RoomView>("room_status");
export const roomOpen = (name: string) => invoke<RoomView>("room_open", { name });
/** Reads an invitation out of pasted text; connects to nothing. */
export const roomCheck = (text: string) => invoke<RoomInvite>("room_check", { text });
export const roomJoin = (text: string, name: string) => invoke<RoomView>("room_join", { text, name });
export const roomLeave = () => invoke<void>("room_leave");
export const roomAdmit = (id: number, allow: boolean) => invoke<void>("room_admit", { id, allow });
export const roomRemove = (id: number) => invoke<void>("room_remove", { id });
export const roomRights = (hostOnly: boolean) => invoke<void>("room_rights", { hostOnly });
/** Whether new people wait for the host; the core keeps it for his next rooms. */
export const roomAsk = (on: boolean) => invoke<void>("room_ask", { on });
export const onRoomChanged = (h: (v: RoomView) => void) => on<RoomView>("room:changed", h);
