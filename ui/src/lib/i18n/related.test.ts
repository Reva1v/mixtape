import { describe, expect, it } from "vitest";
import { related as en } from "./en/related";
import { related as uk } from "./uk/related";
import { related as ru } from "./ru/related";
import { en as dictEn } from "./en";
import { uk as dictUk } from "./uk";
import { ru as dictRu } from "./ru";

/** Every leaf's path with its kind, so a missing or differently shaped key shows. */
const shape = (v: unknown, at = ""): string[] =>
  v && typeof v === "object"
    ? Object.entries(v).flatMap(([k, x]) => shape(x, `${at}.${k}`))
    : [`${at}:${typeof v}`];

const leaves = (v: unknown): unknown[] => (v && typeof v === "object" ? Object.values(v).flatMap(leaves) : [v]);

describe("the texts of «About the track»", () => {
  it("have the same keys in the three languages, none empty", () => {
    expect(shape(uk).sort()).toEqual(shape(en).sort());
    expect(shape(ru).sort()).toEqual(shape(en).sort());
    for (const dict of [en, uk, ru])
      for (const v of leaves(dict)) {
        const text = typeof v === "function" ? (v as (n: number, num: string) => string)(2, "2") : v;
        expect(String(text).trim()).not.toBe("");
      }
  });

  it("are part of each language's dictionary", () => {
    expect(dictEn.related).toBe(en.related);
    expect(dictUk.related).toBe(uk.related);
    expect(dictRu.related).toBe(ru.related);
  });

  it("name the switch and the page as planned", () => {
    expect([en, uk, ru].map((d) => d.related.title)).toEqual(["About the track", "Про трек", "О треке"]);
    expect([en, uk, ru].map((d) => d.related.tabs.about)).toEqual(["About", "Про трек", "О треке"]);
    expect([en, uk, ru].map((d) => d.related.tabs.lyrics)).toEqual(["Lyrics", "Текст", "Текст"]);
  });

  // 1000 stands for a short number («1,2 тыс.»): the form is then chosen by the thousand.
  const forms = (f: (n: number, num: string) => string) => [1, 2, 5, 11, 21, 1000].map((n) => f(n, String(n)));

  it("count in Russian by the language's rules", () => {
    expect(forms(ru.related.views)).toEqual(["1 просмотр", "2 просмотра", "5 просмотров", "11 просмотров", "21 просмотр", "1000 просмотров"]);
    expect(forms(ru.related.tracks)).toEqual(["1 трек", "2 трека", "5 треков", "11 треков", "21 трек", "1000 треков"]);
    expect(forms(ru.related.subscribers)[1]).toBe("2 подписчика");
    expect(forms(ru.related.plays)[4]).toBe("21 прослушивание");
    expect(forms(ru.related.detailsPlays)[2]).toBe("5 воспроизведений");
    expect(forms(ru.related.likes)).toEqual([
      "Понравилось 1 пользователю",
      "Понравилось 2 пользователям",
      "Понравилось 5 пользователям",
      "Понравилось 11 пользователям",
      "Понравилось 21 пользователю",
      "Понравилось 1000 пользователям",
    ]);
  });

  it("count in Ukrainian by the language's rules", () => {
    expect(forms(uk.related.views)).toEqual(["1 перегляд", "2 перегляди", "5 переглядів", "11 переглядів", "21 перегляд", "1000 переглядів"]);
    expect(forms(uk.related.videoViews)).toEqual(forms(uk.related.views));
    expect(forms(uk.related.tracks)).toEqual(["1 трек", "2 треки", "5 треків", "11 треків", "21 трек", "1000 треків"]);
    expect(forms(uk.related.subscribers)).toEqual(["1 підписник", "2 підписники", "5 підписників", "11 підписників", "21 підписник", "1000 підписників"]);
    expect(forms(uk.related.likes)[4]).toBe("Сподобалося 21 користувачу");
  });

  it("count in English with one and many", () => {
    expect(forms(en.related.likes)).toEqual(["1 like", "2 likes", "5 likes", "11 likes", "21 likes", "1000 likes"]);
    expect(en.related.subscribers(1, "1")).toBe("1 subscriber");
  });
});
