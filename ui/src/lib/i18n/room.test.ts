import { describe, expect, it } from "vitest";
import { room as en } from "./en/room";
import { room as uk } from "./uk/room";
import { room as ru } from "./ru/room";

/** Every leaf's path with its kind, so a missing or differently shaped key shows. */
const shape = (v: unknown, at = ""): string[] =>
  v && typeof v === "object"
    ? Object.entries(v).flatMap(([k, x]) => shape(x, `${at}.${k}`))
    : [`${at}:${typeof v}`];

describe("the rooms' texts", () => {
  it("have the same keys in the three languages, none empty", () => {
    expect(shape(uk).sort()).toEqual(shape(en).sort());
    expect(shape(ru).sort()).toEqual(shape(en).sort());
    for (const dict of [en, uk, ru])
      for (const v of Object.values(dict.room)) if (typeof v === "string") expect(v).not.toBe("");
  });

  it("use plain words", () => {
    for (const dict of [en, uk, ru]) expect(JSON.stringify(dict)).not.toMatch(/P2P|relay server|NAT/);
  });

  // crates/session/src/room/text.rs: the same words make one toast, not two.
  it("announce a request in the core's words", () => {
    expect(en.room.knock("Max")).toBe("Max wants to join the room");
    expect(uk.room.knock("Макс")).toBe("Макс хоче увійти до кімнати");
    expect(ru.room.knock("Макс")).toBe("Макс хочет войти в комнату");
  });

  it("count people by each language's rules", () => {
    const all = (d: typeof en) => [1, 2, 5, 21].map((n) => d.room.indicator(n));
    expect(all(ru)).toEqual(["Слушаете вместе: 1 человек", "Слушаете вместе: 2 человека", "Слушаете вместе: 5 человек", "Слушаете вместе: 21 человек"]);
    expect(all(uk)[2]).toBe("Слухаєте разом: 5 людей");
    expect(all(en)[0]).toBe("Listening together: 1 person");
    expect(en.room.indicator(0)).toBe("Listening together");
  });
});
