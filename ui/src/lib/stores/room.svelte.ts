// Listening rooms on the page (feature 019): the core's `RoomView`, plus what only the page
// keeps — whether the panel is open, the name this person goes by, the «don't show again» of
// the notice and the reason a room ended (the core says it once). Without the feature
// (`host_caps`) or with the preference off, `phase` stays «none» and nothing of rooms shows.

import { hostHas } from "$lib/ipc";
import {
  onRoomChanged,
  roomAdmit,
  roomJoin,
  roomLeave,
  roomOpen,
  roomRemove,
  roomRights,
  roomAsk,
  roomStatus,
  type RoomView,
} from "$lib/ipc/room";
import { t } from "$lib/i18n";
import { toasts, type ToastAction } from "./overlay.svelte";
import { profile } from "./profile.svelte";
import { prefs } from "./prefs.svelte";

/** The core takes no longer names (crates/room `MAX_NAME_CHARS`). */
export const NAME_MAX = 32;
const NAME_KEY = "mixtape.room.name";
const NOTICE_KEY = "mixtape.room.noNotice";
/** A request or the end of a room stays up longer than an ordinary toast. */
const TOAST_MS = 12_000;

export const NO_ROOM: RoomView = {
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

/** A stranger's name cut to what a line, a toast or a tooltip can take. */
export function shortName(name: string, max = NAME_MAX): string {
  const chars = [...name];
  return chars.length > max ? `${chars.slice(0, max - 1).join("")}…` : name;
}

/** The name field's limit, counted in characters rather than UTF-16 units. */
export const clampName = (name: string) => [...name].slice(0, NAME_MAX).join("");


export interface RoomDeps {
  has: () => Promise<boolean>;
  status: () => Promise<RoomView>;
  onChange: (h: (v: RoomView) => void) => Promise<unknown>;
  open: (name: string) => Promise<RoomView>;
  join: (text: string, name: string) => Promise<RoomView>;
  leave: () => Promise<void>;
  admit: (id: number, allow: boolean) => Promise<void>;
  remove: (id: number) => Promise<void>;
  rights: (hostOnly: boolean) => Promise<void>;
  ask: (on: boolean) => Promise<void>;
  /** The «Rooms» preference; on until turned off. */
  enabled: () => boolean;
  /** The preference «Direct connection»: members may see each other's IP address. */
  direct: () => boolean;
  saveEnabled: (on: boolean) => Promise<void>;
  notify: (text: string, level?: "info" | "error", action?: ToastAction) => void;
  storage: () => Pick<Storage, "getItem" | "setItem">;
  /** The nickname of the profile or the account's name; empty without both. */
  profileName: () => string;
  saveName: (name: string) => void;
}

function defaults(): RoomDeps {
  return {
    has: () => hostHas("rooms"),
    status: roomStatus,
    onChange: onRoomChanged,
    open: roomOpen,
    join: roomJoin,
    leave: roomLeave,
    admit: roomAdmit,
    remove: roomRemove,
    rights: roomRights,
    ask: roomAsk,
    enabled: () => prefs.value.rooms !== false,
    direct: () => prefs.value.roomsDirect === true,
    saveEnabled: (rooms) => prefs.update({ rooms }),
    notify: (text, level = "info", action) => toasts.push(text, level, TOAST_MS, action),
    storage: () => localStorage,
    profileName: () => profile.name,
    saveName: (name) => void profile.setName(name),
  };
}

const message = (e: unknown) => (e instanceof Error && e.message ? e.message : t.room.failed);

export class RoomStore {
  /** The core has rooms (asked once). */
  available = $state(false);
  view = $state.raw<RoomView>(NO_ROOM);
  /** Why the last room ended, until it is read. */
  ended = $state<string | null>(null);
  /** Typed for rooms; the last resort, with neither a nickname nor an account. */
  #typed = $state("");
  noticeHidden = $state(false);
  /** A command that opens a room is on its way. */
  busy = $state<"open" | "join" | null>(null);
  /** Why opening or joining failed. */
  error = $state<string | null>(null);

  #deps: RoomDeps;
  #open = $state(false);
  #started: Promise<void> | null = null;
  /** Events heard: a command's answer older than an event is dropped. */
  #events = 0;
  /** Bumped by every open, join and leave: what an earlier one says no longer matters. */
  #turn = 0;
  #asked = new Set<number>();

  constructor(deps: RoomDeps) {
    this.#deps = deps;
    this.#typed = clampName(this.#read(NAME_KEY) ?? "");
    this.noticeHidden = this.#read(NOTICE_KEY) === "1";
  }

  /** Whether anything of rooms is on screen at all. */
  get visible() {
    return this.available && this.#deps.enabled();
  }
  /** This side allows direct connections, so its address may be seen (spec 020). */
  get direct() {
    return this.#deps.direct();
  }
  get phase() {
    return this.visible ? this.view.phase : "none";
  }
  get active() {
    return this.phase !== "none";
  }
  /** Listening in somebody else's room: the room decides what plays. */
  get guest() {
    return this.phase === "following" || this.phase === "reconnecting";
  }
  /** A guest without the right to seek, skip or change the queue. */
  get locked() {
    return this.guest && !this.view.canControl;
  }

  get open() {
    return this.visible && this.#open;
  }
  set open(v: boolean) {
    if (v && !this.visible) return;
    this.#open = v;
    if (!v) this.error = null;
  }

  /** Who added a queue item, while a room is open. */
  addedBy(uid: number): string | undefined {
    const name = this.active ? this.view.addedBy[String(uid)] : undefined;
    return name ? shortName(name) : undefined;
  }

  /** Resolves once it is known whether there are rooms; asked once. */
  init(): Promise<void> {
    return (this.#started ??= this.#init());
  }

  async #init() {
    if (!(await this.#deps.has())) return;
    try {
      await this.#deps.onChange((v) => this.apply(v));
      const seen = this.#events;
      const view = await this.#deps.status();
      this.available = true;
      if (seen === this.#events) this.#take(view);
    } catch {
      // A core without rooms: nothing of them shows.
    }
  }

  /** An event from the core. */
  apply(view: RoomView) {
    this.#events++;
    this.available = true;
    this.#take(view);
  }

  #take(view: RoomView) {
    this.view = view;
    if (view.phase !== "none") {
      this.ended = null;
      this.error = null;
    }
    const loud = this.#deps.enabled();
    if (view.ended) {
      this.ended = view.ended;
      if (loud && !this.open) this.#deps.notify(view.ended);
    }
    const fresh = view.requests.filter((r) => !this.#asked.has(r.id));
    this.#asked = new Set(view.requests.map((r) => r.id));
    if (!loud || this.open) return;
    for (const r of fresh)
      this.#deps.notify(t.room.knock(shortName(r.name)), "info", {
        label: t.room.show,
        run: () => (this.open = true),
      });
  }

  /** Who this person is to a room: the profile's name. */
  get name(): string {
    return clampName(this.#deps.profileName()).trim() || this.#typed;
  }
  setName(name: string) {
    this.#typed = clampName(name);
    this.#write(NAME_KEY, this.#typed);
    this.#deps.saveName(this.#typed);
  }

  hideNotice() {
    this.noticeHidden = true;
    this.#write(NOTICE_KEY, "1");
  }

  /** Read: a join that failed with the same news does not say it again. */
  dismissEnded() {
    this.ended = null;
    this.error = null;
  }

  create() {
    return this.#begin("open", (name) => this.#deps.open(name));
  }

  join(text: string) {
    return this.#begin("join", (name) => this.#deps.join(text, name));
  }

  async #begin(kind: "open" | "join", call: (name: string) => Promise<RoomView>) {
    const name = this.name.trim();
    if (!this.visible || this.busy || !name) return;
    const turn = ++this.#turn;
    const seen = this.#events;
    this.busy = kind;
    this.error = null;
    this.ended = null;
    try {
      const view = await call(name);
      if (turn === this.#turn && seen === this.#events) this.#take(view);
    } catch (e) {
      if (turn === this.#turn) this.error = message(e);
    } finally {
      if (turn === this.#turn) this.busy = null;
    }
  }

  /** Closes the room (host) or leaves it (guest), also while still connecting. */
  async leave() {
    const turn = ++this.#turn;
    const seen = this.#events;
    this.busy = null;
    try {
      await this.#deps.leave();
      if (turn === this.#turn && seen === this.#events) this.#take(NO_ROOM);
    } catch (e) {
      this.#deps.notify(message(e), "error");
    }
  }

  admit(id: number, allow: boolean) {
    return this.#host(() => this.#deps.admit(id, allow));
  }
  remove(id: number) {
    return this.#host(() => this.#deps.remove(id));
  }
  /** Whether new people wait for the host, or the invitation is enough. */
  setAskFirst(on: boolean) {
    if (on === this.view.askFirst) return Promise.resolve();
    return this.#host(() => this.#deps.ask(on));
  }
  setHostOnly(hostOnly: boolean) {
    if (hostOnly === this.view.hostOnly) return Promise.resolve();
    return this.#host(() => this.#deps.rights(hostOnly));
  }

  async #host(call: () => Promise<void>) {
    try {
      await call();
    } catch (e) {
      this.#deps.notify(message(e), "error");
    }
  }

  /** The «Rooms» switch in Settings: off closes the panel and ends an open room. */
  async setEnabled(on: boolean) {
    const live = this.view.phase !== "none";
    if (!on) {
      this.#open = false;
      this.ended = null;
    }
    await this.#deps.saveEnabled(on);
    // The core ends the room itself; asked too, so no room outlives the switch.
    if (!on && live) await this.#deps.leave().catch(() => {});
  }

  #read(key: string): string | null {
    try {
      return this.#deps.storage().getItem(key);
    } catch {
      return null;
    }
  }
  #write(key: string, value: string) {
    try {
      this.#deps.storage().setItem(key, value);
    } catch {
      // No storage: asked again next time.
    }
  }
}

export function createRoomStore(deps: Partial<RoomDeps> = {}): RoomStore {
  return new RoomStore({ ...defaults(), ...deps });
}

export const room = createRoomStore();
