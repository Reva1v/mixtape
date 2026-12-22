import { describe, expect, it } from "vitest";
import { render } from "svelte/server";
import EqCurve from "./EqCurve.svelte";
import { band, five, loadedStore, output, texts, view, fakeCore } from "$lib/eq/fixtures";
import { createEqStore, type EqStore } from "$lib/stores/eq.svelte";
import type { EqSettings } from "$lib/ipc/bindings/EqSettings";

// The repo's component tests render on the server (no DOM): what the graph shows for a state.
// The gestures are tested in `$lib/eq/controls.test.ts`.
const html = (store: EqStore, lang: keyof typeof texts = "en") =>
  render(EqCurve, { props: { store, texts: texts[lang] } }).body;

const show = async (extra: Partial<EqSettings> = {}, rate = 48000, lang?: keyof typeof texts) =>
  html((await loadedStore(view(extra, output(rate)))).store, lang);

/** The opening tags of the dots. */
const dots = (out: string): string[] => [...(out.match(/<g data-eq-dot="\d+"[^>]*>/g) ?? [])];
const attr = (tag = "", name: string) => tag.match(new RegExp(` ${name}="([^"]*)"`))?.[1];

describe("the dots of the graph", () => {
  it("are sliders that move up and down, one per band, saying what they are", async () => {
    const out = await show({ curve: five([4.5, 0, -3, 0, 0]) });
    const all = dots(out);
    expect(all).toHaveLength(5);
    for (const tag of all) {
      expect(attr(tag, "role")).toBe("slider");
      expect(attr(tag, "tabindex")).toBe("0");
      expect(attr(tag, "aria-orientation")).toBe("vertical");
      expect(attr(tag, "aria-valuemin")).toBe("-12");
      expect(attr(tag, "aria-valuemax")).toBe("12");
    }
    expect(attr(all[0], "aria-label")).toBe("Bass");
    expect(attr(all[0], "aria-valuenow")).toBe("4.5");
    expect(attr(all[0], "aria-valuetext")).toBe("Bass, 80 hertz, plus 4.5 decibels");
    expect(attr(all[2], "aria-valuetext")).toBe("Mids, 1000 hertz, minus 3 decibels");
  });

  it("speak the language they are given", async () => {
    const out = await show({ curve: five([4.5, 0, 0, 0, 0]) }, 48000, "ru");
    expect(attr(dots(out)[0], "aria-valuetext")).toBe("Басы, 80 герц, плюс 4,5 децибела");
    expect(out).toContain('aria-label="Эквалайзер"');
  });

  it("reach to ±24 when one is past 12", async () => {
    const out = await show({ curve: five([18, 0, 0, 0, 0]) });
    expect(attr(dots(out)[1], "aria-valuemin")).toBe("-24");
    expect(attr(dots(out)[1], "aria-valuemax")).toBe("24");
    expect(out).toContain("+24");
    expect(out).not.toContain("+6");
    const small = await show();
    expect(small).toContain("+6");
    expect(small).not.toContain("+24");
  });

  it("are hollow above what the output can play, and say so", async () => {
    const curve = [band(1000, 3), band(10000, 3)];
    const out = await show({ curve }, 16000);
    expect(out.match(/data-eq-hollow/g)).toHaveLength(1);
    expect(attr(dots(out)[1], "aria-valuetext")).toContain("Not audible on this output");
    expect(attr(dots(out)[0], "aria-valuetext")).not.toContain("Not audible");
    expect(await show({ curve }, 48000)).not.toContain("data-eq-hollow");
  });

  it("are dimmed when switched off, and say so", async () => {
    const out = await show({ curve: [band(1000, 3, 1, "peak", false), band(2000, 3)] });
    expect(out.match(/data-eq-off/g)).toHaveLength(1);
    expect(attr(dots(out)[0], "aria-valuetext")).toContain("Off");
    expect(out).not.toContain("data-eq-hollow");
  });

  it("are not there until the settings are read", () => {
    const out = html(createEqStore(fakeCore().deps));
    expect(dots(out)).toHaveLength(0);
    expect(out).toContain("data-eq-line");
  });
});

describe("the lines of the graph", () => {
  const correction = {
    device: "DAC",
    on: true,
    strength: 1,
    profile: { modelId: null, model: "HD 600", author: "a", details: "d" },
    bands: [band(100, 6)],
  };

  it("draws the correction of this output as a dashed line, only when it is on", async () => {
    const out = await show({ outputs: [correction] });
    expect(out).toContain("data-eq-correction");
    expect(out).toContain("stroke-dasharray");
    expect(await show({ outputs: [{ ...correction, on: false }] })).not.toContain(
      "data-eq-correction",
    );
    expect(await show({ outputs: [{ ...correction, device: "Other" }] })).not.toContain(
      "data-eq-correction",
    );
  });

  it("dims his curve while the equalizer does nothing", async () => {
    const line = (out: string) => out.match(/<path[^>]*data-eq-line[^>]*>/)![0];
    expect(line(await show({ on: true }))).not.toContain("opacity-40");
    expect(line(await show({ on: false }))).toContain("opacity-40");
    const { store } = await loadedStore();
    store.comparing = true;
    expect(line(html(store))).toContain("opacity-40");
  });

  it("has a canvas for the spectrum behind, hidden from screen readers", async () => {
    const out = await show();
    expect(out).toMatch(/<canvas[^>]*aria-hidden="true"[^>]*data-eq-spectrum/);
  });
});
