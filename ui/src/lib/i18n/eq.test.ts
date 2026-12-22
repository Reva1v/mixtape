import { describe, expect, it } from "vitest";
import { eq as en } from "./en/eq";
import { eq as uk } from "./uk/eq";
import { eq as ru } from "./ru/eq";
import { en as whole } from "./en";

/** Every leaf's path with its kind, so a missing or differently shaped key shows. */
const shape = (v: unknown, at = ""): string[] =>
  v && typeof v === "object"
    ? Object.entries(v).flatMap(([k, x]) => shape(x, `${at}.${k}`))
    : [`${at}:${typeof v}`];

describe("the equalizer's texts", () => {
  it("have the same keys in the three languages, none empty", () => {
    expect(shape(uk).sort()).toEqual(shape(en).sort());
    expect(shape(ru).sort()).toEqual(shape(en).sort());
    for (const dict of [en, uk, ru])
      for (const v of Object.values(dict.eq)) if (typeof v === "string") expect(v).not.toBe("");
  });

  it("are part of the dictionary", () => {
    expect(whole.eq).toBe(en.eq);
  });

  it("count profiles by each language's rules", () => {
    const all = (d: typeof en) => [1, 2, 5, 11, 21].map((n) => d.eq.profiles(n));
    expect(all(en)).toEqual(["1 profile", "2 profiles", "5 profiles", "11 profiles", "21 profiles"]);
    expect(all(uk)).toEqual(["1 профіль", "2 профілі", "5 профілів", "11 профілів", "21 профіль"]);
    expect(all(ru)).toEqual(["1 профиль", "2 профиля", "5 профилей", "11 профилей", "21 профиль"]);
  });

  it("name every built-in preset", () => {
    const ids = ["flat", "bassUp", "bassDown", "trebleUp", "trebleDown", "vocal", "warm", "quiet"];
    for (const dict of [en, uk, ru]) expect(Object.keys(dict.eq.presetNames)).toEqual(ids);
  });
});
