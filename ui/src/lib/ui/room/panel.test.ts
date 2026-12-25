import { afterEach, describe, expect, it, vi } from "vitest";
import { render } from "svelte/server";
import { createRoomStore, NO_ROOM, room } from "$lib/stores/room.svelte";
import { t } from "$lib/i18n";
import { player } from "$lib/stores/player.svelte";
import { carry } from "$lib/stores/carry.svelte";
import { playerMoreMenu } from "../playerMore";
import PlayerMore from "../PlayerMore.svelte";
import MiniPlayer from "../MiniPlayer.svelte";
import Transport from "../Transport.svelte";
import RoomPanel from "./RoomPanel.svelte";
import RoomButton from "./RoomButton.svelte";
import { InviteCheck, looksLikeInvite, resetRoomUi, roomUi } from "./panel.svelte";
import queue from "../QueuePanel.svelte?raw";
import type { RoomMember, RoomView } from "$lib/ipc/room";

const invoke = vi.hoisted(() => vi.fn(async (..._: unknown[]) => undefined));
vi.mock("$lib/ipc", async (real) => ({ ...(await real<typeof import("$lib/ipc")>()), invoke }));

const member = (id: number, name: string, more: Partial<RoomMember> = {}): RoomMember => ({
  id,
  name,
  host: false,
  me: false,
  state: "listening",
  relay: false,
  ...more,
});
const view = (more: Partial<RoomView> = {}): RoomView => ({ ...NO_ROOM, ...more });

/** The panel on a store of its own in the given state. */
function panel(v: RoomView, set: (s: ReturnType<typeof createRoomStore>) => void = () => {}) {
  const store = createRoomStore({ notify: () => {}, enabled: () => true });
  store.apply(v);
  set(store);
  return render(RoomPanel, { props: { store } }).body;
}

afterEach(() => {
  resetRoomUi();
  room.apply(view());
  room.available = false;
  invoke.mockClear();
});

describe("the room panel", () => {
  it("starts with the name, «Create» and «Join», and no «Enter» before the invitation is read", () => {
    const out = panel(view());
    expect(out).toContain("data-room-name");
    expect(out).toContain(t.room.create);
    expect(out).toContain(t.room.join);
    expect(out).not.toContain("data-room-enter");
    roomUi.join = true;
    roomUi.text = "https://github.com/Reva1v/mixtape#room=abc";
    const joining = panel(view());
    expect(joining).toContain("data-room-invite-field");
    expect(joining).not.toContain("data-room-enter");
  });

  it("shows the notice with the line for hosts before a room is created", () => {
    roomUi.confirm = true;
    const out = panel(view());
    expect(out).toContain(t.room.notice);
    expect(out).toContain(t.room.noticeHost);
    expect(out).toContain(t.room.noticeHide);
  });

  it("can be cancelled while opening, connecting and waiting", () => {
    for (const phase of ["opening", "connecting", "waiting"] as const) {
      const out = panel(view({ phase, hostName: "Sasha" }));
      expect(out).toContain("data-room-cancel");
    }
    expect(panel(view({ phase: "waiting" }))).toContain(t.room.waiting);
  });

  it("gives the host the invitation, the requests and the removal of others only", () => {
    const out = panel(
      view({
        phase: "hosting",
        invite: "Listen? https://github.com/Reva1v/mixtape#room=abc",
        members: [member(1, "Sasha", { host: true, me: true }), member(2, "Anya", { relay: true })],
        requests: [{ id: 7, name: "Max" }],
      }),
    );
    expect(out).toContain("data-room-copy");
    expect(out).toContain(t.room.asks("Max"));
    expect(out).toContain("data-room-admit");
    expect(out).toContain('data-room-remove="2"');
    expect(out).not.toContain('data-room-remove="1"');
    expect(out).toContain(t.room.relay);
    expect(out).toContain(t.room.closeRoom);
    expect(out).not.toContain(t.room.alone);
  });

  it("tells a host who is alone to send the invitation", () => {
    expect(panel(view({ phase: "hosting", members: [member(1, "Sasha", { host: true, me: true })] }))).toContain(t.room.alone);
  });

  it("gives a guest no host's controls, and says who controls", () => {
    const out = panel(
      view({
        phase: "following",
        hostOnly: true,
        canControl: false,
        unsynced: true,
        unavailable: true,
        members: [member(1, "Sasha", { host: true }), member(2, "Anya", { me: true }), member(3, "Max", { relay: true })],
      }),
    );
    expect(out).toContain(t.room.guestHostOnly);
    expect(out).toContain(t.room.unavailable);
    expect(out).toContain(t.room.unsynced);
    expect(out).toContain(t.room.leave);
    expect(out).not.toContain("data-room-remove");
    expect(out).not.toContain("data-room-copy");
    // Only the host's connection means something to a guest.
    expect(out).not.toContain(t.room.relay);
    expect(out).toContain(t.room.direct);
  });

  it("does not claim the host took control just because the link is down", () => {
    const out = panel(view({ phase: "reconnecting", hostOnly: false, canControl: false }));
    expect(out).toContain(t.room.guestEveryone);
    expect(out).not.toContain(t.room.guestHostOnly);
  });

  it("says it is reconnecting, and why a room ended", () => {
    expect(panel(view({ phase: "reconnecting" }))).toContain("data-room-reconnecting");
    const out = panel(view({ ended: "The room is closed" }));
    expect(out).toContain("The room is closed");
    expect(out).toContain("data-room-ok");
  });

  it("renders strangers' names as text, never as markup", () => {
    const name = '<img src=x onerror="alert(1)">';
    const out = panel(view({ phase: "hosting", members: [member(2, name)], requests: [{ id: 7, name }] }));
    expect(out).not.toContain("<img");
    expect(out).toContain("&lt;img");
  });

  it("lets very long names be cut by the line", () => {
    const name = "Bartholomew ".repeat(40);
    const out = panel(view({ phase: "hosting", members: [member(2, name)] }));
    expect(out).toContain('class="truncate text-ink"');
  });
});

describe("the mark in the bar", () => {
  it("counts the people and shows a dot for a request", () => {
    const store = createRoomStore({ notify: () => {}, enabled: () => true });
    store.apply(view({ phase: "hosting", members: [member(1, "Sasha"), member(2, "Anya")] }));
    const calm = render(RoomButton, { props: { store } }).body;
    expect(calm).toMatch(/data-room-count[^>]*>2</);
    expect(calm).not.toContain("data-room-badge");
    store.apply(view({ phase: "hosting", requests: [{ id: 7, name: "Max" }] }));
    const asked = render(RoomButton, { props: { store } }).body;
    expect(asked).toContain("data-room-badge");
    expect(asked).toContain(`aria-label="${t.room.asks("Max")}"`);
  });

  it("is in the bar only while a room is open", () => {
    const html = () => render(PlayerMore, { props: {} }).body;
    expect(html()).not.toContain("data-room-button");
    room.apply(view());
    expect(html()).not.toContain("data-room-button");
    room.apply(view({ phase: "hosting" }));
    expect(html()).toContain("data-room-button");
  });
});

describe("rooms in the «⋯» menu", () => {
  const labels = () => playerMoreMenu(() => {}).flatMap((i) => (i === "separator" ? [] : [i.label]));

  it("is there only where the core has rooms", () => {
    expect(labels()).not.toContain(t.room.title);
    room.apply(view());
    expect(labels()).toContain(t.room.title);
  });
});

describe("the player's controls in a room", () => {
  const sent = () => invoke.mock.calls.map((c) => c[0]);
  const press = async () => {
    await player.next();
    await player.prev();
    await player.seek(1000);
    await player.toggleShuffle();
    await player.cycleRepeat();
    await player.toggle();
    await player.queueAdd(["a"], "end");
  };

  it("leave a guest without control only pause and adding", async () => {
    player.state.live = false;
    player.state.shuffle = false;
    room.apply(view({ phase: "following", canControl: false }));
    await press();
    expect(sent()).toEqual(["player_toggle", "queue_add"]);
    expect(player.state.shuffle).toBe(false);
  });

  it("leave a guest with control the seek and the skips, never shuffle or repeat", async () => {
    room.apply(view({ phase: "following" }));
    await press();
    expect(sent()).toEqual(["player_next", "player_prev", "player_seek", "player_toggle", "queue_add"]);
  });

  it("are all the host's", async () => {
    room.apply(view({ phase: "hosting" }));
    await press();
    expect(sent()).toHaveLength(7);
    player.state.shuffle = false;
  });

  it("are disabled on screen for a guest", () => {
    room.apply(view({ phase: "following", canControl: false }));
    const disabled = (html: string, label: string) =>
      new RegExp(`<button[^>]*aria-label="${label}"[^>]*disabled`).test(html) ||
      new RegExp(`<button[^>]*disabled[^>]*aria-label="${label}"`).test(html);
    for (const variant of ["bar", "full"] as const) {
      const html = render(Transport, { props: { variant } }).body;
      expect(disabled(html, t.player.next)).toBe(true);
      expect(disabled(html, t.player.prev)).toBe(true);
      expect(disabled(html, t.player.play)).toBe(false);
    }
    expect(disabled(render(Transport, { props: { variant: "full" } }).body, t.player.shuffle)).toBe(true);
    const bar = render(MiniPlayer, { props: { compact: false } }).body;
    expect(disabled(bar, t.player.shuffle)).toBe(true);
    // Nothing to drag: the bar is no slider.
    expect(bar).not.toContain(`aria-label="${t.miniPlayer.position}"`);
  });

  it("do not hand the room's queue to the phone", () => {
    carry.status = { paired: true, peerName: "Pixel", reachable: true, sending: false, peerOutdated: false } as never;
    room.apply(view({ phase: "hosting" }));
    expect(carry.view).toMatchObject({ visible: true, disabled: true, reason: t.room.guestOnly });
    carry.status = null;
  });
});

describe("the queue in a room", () => {
  // The panel loads its rows from the core, so its markup is checked in the source.
  it("names who added a row and takes from a guest what he may not do", () => {
    expect(queue).toContain("room.addedBy(e.uid)");
    expect(queue).toContain("t.room.by(by)");
    expect(queue).toContain("if (room.locked || building");
    expect(queue).toContain("{#if isCurrent || room.locked}");
    expect(queue).toContain("disabled={room.locked}");
    expect(queue).toContain("disabled={room.guest}");
  });
});

describe("a pasted invitation", () => {
  it("is recognised in the forms a browser or a messenger leaves", () => {
    expect(looksLikeInvite("Hi https://github.com/Reva1v/mixtape#room=abc")).toBe(true);
    expect(looksLikeInvite("https://github.com/Reva1v/mixtape/#room=abc")).toBe(true);
    expect(looksLikeInvite("MIXTAPE://ROOM#abc")).toBe(true);
    expect(looksLikeInvite("https://example.org/#room=abc")).toBe(false);
    expect(looksLikeInvite("")).toBe(false);
  });

  it("keeps the answer of the newest text only", async () => {
    let first!: (v: { hostName: string }) => void;
    const check = new InviteCheck(
      vi.fn((text: string) =>
        text === "a" ? new Promise<{ hostName: string }>((r) => (first = r)) : Promise.resolve({ hostName: "B" }),
      ),
    );
    const slow = check.read("a");
    await check.read("b");
    first({ hostName: "A" });
    await slow;
    expect(check.invite).toEqual({ hostName: "B" });
  });

  it("shows the core's words for a damaged one and asks nothing about an empty field", async () => {
    const core = vi.fn(async () => Promise.reject(new Error("The invitation is damaged")));
    const check = new InviteCheck(core);
    await check.read("   ");
    expect(core).not.toHaveBeenCalled();
    await check.read("nonsense");
    expect(check.error).toBe("The invitation is damaged");
    expect(check.invite).toBeNull();
    await check.read("");
    expect(check.error).toBeNull();
  });
});
