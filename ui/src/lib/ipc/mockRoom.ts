// The rooms' part of the dev mock (`mock.ts`): a made-up room that walks through the states.
// `room=` picks where it starts; from there the panel's buttons move it as the core would.

import type { RoomMember, RoomView } from "./room";
import type { Lang } from "./bindings/Lang";

export type RoomScene =
  | "idle"
  | "join"
  | "notice"
  | "opening"
  | "hosting"
  | "requests"
  | "badge"
  | "connecting"
  | "waiting"
  | "following"
  | "guest"
  | "reconnecting"
  | "unavailable"
  | "ended"
  | "long"
  | "off"
  | "missing";

/** Scenes that start with the panel open. */
export const roomPanelOpen = (scene: RoomScene | null) => !!scene && scene !== "badge" && scene !== "off" && scene !== "missing";

export const DEMO_INVITE_CODE = "AbC123-demo_invite_code_0000000000000000000000000000000000000000000000000000";

/** A made-up code for the preview, shaped like the core's SVG; no scanner reads it. */
export const DEMO_QR_SVG = demoQr();

function demoQr(): string {
  const n = 55;
  const quiet = 4;
  let d = "";
  const dot = (x: number, y: number) => (d += `M${x + quiet} ${y + quiet}h1v1h-1z`);
  const corners = [
    [0, 0],
    [n - 7, 0],
    [0, n - 7],
  ];
  for (let y = 0; y < n; y++)
    for (let x = 0; x < n; x++) {
      const c = corners.find(([cx, cy]) => x >= cx - 1 && x <= cx + 7 && y >= cy - 1 && y <= cy + 7);
      if (!c) {
        if ((x * 7 + y * 13 + ((x * y) % 11)) % 5 < 2) dot(x, y);
        continue;
      }
      // Distance from the finder's middle: the eye, a light ring, a dark ring, light around.
      const r = Math.max(Math.abs(x - c[0] - 3), Math.abs(y - c[1] - 3));
      if (r <= 1 || r === 3) dot(x, y);
    }
  const size = n + 2 * quiet;
  return `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 ${size} ${size}" shape-rendering="crispEdges"><rect width="${size}" height="${size}" fill="#ffffff"/><path fill="#000000" d="${d}"/></svg>`;
}

type Words = { sasha: string; anya: string; max: string; damaged: string; closed: string; long: string };

const WORDS: Record<Lang, Words> = {
  en: {
    sasha: "Sasha",
    anya: "Anya",
    max: "Max",
    damaged: "The invitation is damaged, copy the whole message",
    closed: "The room is closed",
    long: "Bartholomew Maximilian the Third of the Northern Lights and Beyond",
  },
  ru: {
    sasha: "Саша",
    anya: "Аня",
    max: "Макс",
    damaged: "Приглашение повреждено, скопируйте его целиком",
    closed: "Комната закрыта",
    long: "Константин Константинопольский Младший из Северного Сияния и дальше",
  },
  uk: {
    sasha: "Саша",
    anya: "Аня",
    max: "Макс",
    damaged: "Запрошення пошкоджене, скопіюйте його повністю",
    closed: "Кімнату закрито",
    long: "Костянтин Костянтинопольський Молодший із Північного Сяйва та далі",
  },
};

const inviteText = () => `https://reva1v.github.io/mixtape/#room=${DEMO_INVITE_CODE}`;

export function createRoomMock(
  scene: RoomScene | null,
  lang: Lang,
  send: (v: RoomView) => void,
  { qrFails = false }: { qrFails?: boolean } = {},
) {
  const w = WORDS[lang];
  const member = (id: number, name: string, more: Partial<RoomMember> = {}): RoomMember => ({
    id,
    name,
    host: false,
    me: false,
    state: "listening",
    relay: false,
    ...more,
  });
  const none: RoomView = {
    phase: "none",
    members: [],
    requests: [],
    hostOnly: false,
    askFirst: false,
    canControl: true,
    unsynced: false,
    unavailable: false,
    held: false,
    addedBy: {},
  };
  const hosting = (): RoomView => ({
    ...none,
    phase: "hosting",
    hostName: w.sasha,
    invite: inviteText(),
    members: [member(1, w.sasha, { host: true, me: true })],
  });
  const full = (): RoomView => ({
    ...hosting(),
    members: [member(1, w.sasha, { host: true, me: true }), member(2, w.anya, { relay: true }), member(3, w.max, { state: "loading", relay: true })],
    addedBy: { "1": w.anya, "3": w.max },
  });
  const following = (): RoomView => ({
    ...none,
    phase: "following",
    hostName: w.sasha,
    members: [member(1, w.sasha, { host: true }), member(2, w.anya, { me: true }), member(3, w.max, { state: "paused" })],
    addedBy: { "1": w.anya, "3": w.max },
  });

  const starts: Partial<Record<RoomScene, () => RoomView>> = {
    opening: () => ({ ...none, phase: "opening" }),
    hosting: full,
    requests: () => ({ ...full(), askFirst: true, requests: [{ id: 7, name: w.max }] }),
    badge: () => ({ ...full(), askFirst: true, requests: [{ id: 7, name: w.max }] }),
    connecting: () => ({ ...none, phase: "connecting", hostName: w.sasha }),
    waiting: () => ({ ...none, phase: "waiting", hostName: w.sasha }),
    following,
    guest: () => ({ ...following(), hostOnly: true, canControl: false }),
    reconnecting: () => ({ ...following(), phase: "reconnecting", canControl: false }),
    unavailable: () => ({ ...following(), unavailable: true, unsynced: true }),
    ended: () => ({ ...none, ended: w.closed }),
    long: () => ({
      ...full(),
      members: [member(1, w.sasha, { host: true, me: true }), member(2, w.long, { state: "unavailable", relay: true }), member(3, w.anya, { state: "offline" })],
      askFirst: true,
      requests: [{ id: 7, name: w.long }],
      addedBy: { "1": w.long, "3": w.anya },
    }),
  };
  let view: RoomView = (scene && starts[scene]?.()) || none;
  let timers: ReturnType<typeof setTimeout>[] = [];

  const set = (v: RoomView) => {
    view = v;
    send(v);
    // «Once»: the reason is not repeated by a later status.
    view = { ...v, ended: undefined };
  };
  const later = (ms: number, step: () => void) => timers.push(setTimeout(step, ms));
  const stop = () => {
    for (const t of timers) clearTimeout(t);
    timers = [];
  };

  return (cmd: string, args: Record<string, unknown>): { value: unknown } | undefined => {
    if (!cmd.startsWith("room_")) return undefined;
    const answer = (value: unknown = null) => ({ value });
    switch (cmd) {
      case "room_status": {
        const value = view;
        view = { ...view, ended: undefined };
        return answer(value);
      }
      case "room_open":
        stop();
        later(900, () => set({ ...hosting(), members: [member(1, String(args.name), { host: true, me: true })] }));
        later(4000, () => set(view.askFirst ? { ...view, requests: [{ id: 7, name: w.max }] } : { ...view, members: [...view.members, member(7, w.max)] }));
        view = { ...none, phase: "opening" };
        send(view);
        return answer(view);
      case "room_qr":
        if (qrFails) throw { kind: "internal", message: "no code" };
        return answer(view.phase === "hosting" ? DEMO_QR_SVG : null);
      case "room_check": {
        const text = String(args.text);
        if (!/mixtape\/?#room=[\w-]{8,}/i.test(text)) throw { kind: "invalid", message: w.damaged };
        return answer({ hostName: w.sasha, hidden: true, current: view.phase !== "none" });
      }
      case "room_join": {
        stop();
        const closed = String(args.text).includes("closed");
        later(1000, () => set({ ...none, phase: "waiting", hostName: w.sasha }));
        later(2500, () => set(closed ? { ...none, ended: w.closed } : following()));
        view = { ...none, phase: "connecting", hostName: w.sasha };
        send(view);
        return answer(view);
      }
      case "room_leave":
        stop();
        set(none);
        return answer();
      case "room_admit": {
        const asked = view.requests.find((r) => r.id === args.id);
        set({
          ...view,
          requests: view.requests.filter((r) => r.id !== args.id),
          members: asked && args.allow ? [...view.members, member(asked.id, asked.name, { state: "loading" })] : view.members,
        });
        return answer();
      }
      case "room_remove":
        set({ ...view, members: view.members.filter((m) => m.id !== args.id) });
        return answer();
      case "room_rights":
        set({ ...view, hostOnly: !!args.hostOnly });
        return answer();
      case "room_ask": {
        const on = !!args.on;
        const waiting = on ? [] : view.requests.map((r) => member(r.id, r.name, { state: "loading" }));
        set({ ...view, askFirst: on, requests: on ? view.requests : [], members: [...view.members, ...waiting] });
        return answer();
      }
    }
    return undefined;
  };
}
