import { afterEach, describe, expect, it } from "vitest";
import { render } from "svelte/server";
import EqPanel from "./EqPanel.svelte";
import EqBandFields from "./EqBandFields.svelte";
import EqImport from "./EqImport.svelte";
import HeadphonePicker from "./HeadphonePicker.svelte";
import { eqUi, signedDb } from "./panel.svelte";
import { Picker } from "./picker.svelte";
import { band, five, loadedStore, output, view, fakeCore } from "$lib/eq/fixtures";
import { createEqStore, type EqStore } from "$lib/stores/eq.svelte";
import type { EqSettings } from "$lib/ipc/bindings/EqSettings";
import { t } from "$lib/i18n";
import { locale } from "$lib/i18n/locale.svelte";

// The repo's component tests render on the server (no DOM).
afterEach(() => (eqUi.page = "main"));
/** As the server writes text into the page. */
const esc = (s: string) => s.replace(/&/g, "&amp;").replace(/</g, "&lt;");

const panel = (store: EqStore) => render(EqPanel, { props: { store } }).body;
const make = async (extra: Partial<EqSettings> = {}, out = output() as ReturnType<typeof output> | null) =>
  (await loadedStore(view(extra, out))).store;
const show = async (extra: Partial<EqSettings> = {}, out = output() as ReturnType<typeof output> | null) =>
  panel(await make(extra, out));
/** The opening tag that carries `marker`. */
const tag = (html: string, marker: string) => {
  const at = html.indexOf(marker);
  expect(at, marker).toBeGreaterThan(-1);
  return html.slice(html.lastIndexOf("<", at), html.indexOf(">", at) + 1);
};
const linked = (extra: Partial<EqSettings> = {}) => ({
  outputs: [
    {
      device: "DAC",
      on: true,
      strength: 0.5,
      profile: { modelId: "m", model: "Truthear Zero Red", author: "oratory1990", details: "Harman" },
      bands: [band(1000, -3)],
    },
  ],
  ...extra,
});

describe("the panel", () => {
  it("is a dialog named by its title, not a modal one", async () => {
    const out = await show();
    const dialog = tag(out, 'role="dialog"');
    const id = dialog.match(/aria-labelledby="([^"]+)"/)![1];
    expect(out).toContain(`<h2 id="${id}"`);
    expect(out).toContain(`>${t.eq.title}</h2>`);
    expect(dialog).not.toContain("aria-modal");
  });

  it("fills the content area in the island and floats elsewhere", async () => {
    const store = await make({});
    const open = (fill: boolean) => tag(render(EqPanel, { props: { store, fill } }).body, "data-eq-panel");
    expect(open(true)).toContain("inset-0");
    expect(open(true)).not.toContain("above-bar");
    expect(open(false)).toContain("above-bar");
    expect(open(false)).not.toContain("inset-0");
  });

  it("says how much the whole sound is lowered, and why", async () => {
    const out = await show({ curve: five([4.5, 0, 0, 0, 0]) });
    const headroom = out.slice(out.indexOf("data-eq-headroom"), out.indexOf("data-eq-copy"));
    expect([-4.3, -4.4, -4.5, -4.6].map((db) => t.eq.headroom(signedDb(db, locale.tag)))).toContain(
      headroom.match(/>([^<]+)</)![1],
    );
    expect(out).toContain(esc(t.eq.headroomHint));
    expect(await show()).toContain(t.eq.headroom("0"));
  });

  it("has no band fields in the simple view and has them in the expert one", async () => {
    expect(await show()).not.toContain("data-eq-fields");
    const expert = await show({ expert: true });
    expect(expert).toContain("data-eq-fields");
    expect(expert).toContain(t.eq.freqField);
  });

  it("shows the switch off and the numbers dimmed while the equalizer is off", async () => {
    const off = await show({ on: false });
    expect(tag(off, `aria-label="${t.eq.turnOn}"`)).toContain('aria-checked="false"');
    expect(off).toMatch(/opacity-60[^>]*"[^>]*>\s*<div[^>]*data-eq-headroom/);
    const on = await show();
    expect(tag(on, `aria-label="${t.eq.turnOn}"`)).toContain('aria-checked="true"');
    expect(on).not.toMatch(/opacity-60[^>]*"[^>]*>\s*<div[^>]*data-eq-headroom/);
  });

  it("marks the chosen preset, and «Custom» with «Save» when there is none", async () => {
    const chosen = await show({ preset: "bassUp" });
    expect(tag(chosen, 'data-preset="bassUp"')).toContain('aria-pressed="true"');
    expect(tag(chosen, 'data-preset="flat"')).toContain('aria-pressed="false"');
    expect(chosen).toContain(t.eq.presetNames.bassUp);
    expect(chosen).not.toContain("data-eq-custom");
    expect(chosen).not.toContain("data-eq-save");
    const custom = await show({ preset: null, ownPresets: [{ id: "own:1", name: "Evening", bands: five() }] });
    expect(custom).toContain("data-eq-custom");
    expect(custom).toContain("data-eq-save");
    expect(custom).toContain("Evening");
  });

  it("has «Reset» greyed on flat only", async () => {
    expect(tag(await show(), "data-eq-reset")).toContain(' disabled=""');
    expect(tag(await show({ preset: "bassUp" }), "data-eq-reset")).not.toContain(" disabled=");
  });

  it("has undo and redo greyed with nothing to undo", async () => {
    const out = await show();
    expect(tag(out, "data-eq-undo")).toContain("disabled");
    expect(tag(out, "data-eq-redo")).toContain("disabled");
    const store = await make();
    store.pickPreset("bassUp");
    expect(tag(panel(store), "data-eq-undo")).not.toContain(" disabled=");
  });

  it("shows a skeleton until the settings are read, and a retry when they cannot be", async () => {
    const store = createEqStore(fakeCore().deps);
    const loading = panel(store);
    expect(loading).toContain("data-eq-loading");
    expect(loading).not.toContain("data-eq-curve");
    store.loadFailed = true;
    const failed = panel(store);
    expect(failed).toContain("data-eq-load-failed");
    expect(failed).toContain(t.common.retry);
  });

  it("shows another page in place of the curve", async () => {
    eqUi.page = "picker";
    const picker = await show();
    expect(picker).toContain("data-eq-picker");
    expect(picker).not.toContain("data-eq-curve");
    eqUi.page = "import";
    expect(await show()).toContain("data-eq-import");
  });
});

describe("the headphones row", () => {
  it("says there is no output, and still lets a text be pasted", async () => {
    const out = await show({}, null);
    expect(out).toContain(t.eq.noOutput);
    expect(out).toContain("data-eq-paste");
    expect(out).not.toContain("data-eq-choose");
  });

  it("offers to choose headphones for the output", async () => {
    const out = await show();
    expect(out).toContain(t.eq.forOutput("DAC"));
    expect(out).toContain("data-eq-choose");
    expect(out).not.toContain("data-eq-strength");
  });

  it("shows a linked profile with its author, strength and removal", async () => {
    const out = await show(linked());
    expect(out).toContain("Truthear Zero Red");
    expect(out).toContain(` · ${t.eq.by("oratory1990")}`);
    expect(out).toContain("50%");
    expect(out).toContain("data-eq-unlink");
    expect(tag(out, `aria-label="${t.eq.correctionOn}"`)).toContain('aria-checked="true"');
  });

  it("gives no empty «by» for a pasted profile", async () => {
    const s = linked();
    s.outputs[0].profile.author = "";
    expect(await show(s)).not.toContain(t.eq.by(""));
  });
});

describe("the band fields", () => {
  const fields = async (curve = five([1.5, 0, 0, 0, 0]), selected: number | null = null) => {
    const store = await make({ expert: true, curve });
    store.selected = selected;
    return render(EqBandFields, { props: { store } }).body;
  };

  it("show the first band until a dot is chosen, then that one", async () => {
    const first = await fields();
    expect(tag(first, 'data-field="hz"')).toContain('value="80"');
    expect(tag(first, 'data-field="gainDb"')).toContain(`value="${(1.5).toLocaleString(locale.tag)}"`);
    const third = await fields(undefined, 2);
    expect(tag(third, 'data-field="hz"')).toContain('value="1000"');
  });

  it("are labelled", async () => {
    const out = await fields();
    for (const label of [t.eq.type, t.eq.freqField, t.eq.gainField, t.eq.qField, t.eq.enabled, t.eq.delete, t.eq.add])
      expect(out).toContain(label);
  });

  it("refuse a 13th band and say why", async () => {
    const twelve = Array.from({ length: 12 }, (_, i) => band(100 + i, 0));
    const full = await fields(twelve);
    expect(tag(full, "data-eq-add")).toContain("disabled");
    expect(full).toContain(`data-tip="${t.eq.full}"`);
    const eleven = await fields(twelve.slice(1));
    expect(tag(eleven, "data-eq-add")).not.toContain(" disabled=");
    expect(eleven).not.toContain(t.eq.full);
  });

  it("keep only «Add» when the curve is empty", async () => {
    const out = await fields([]);
    expect(out).toContain("data-eq-add");
    expect(out).not.toContain("data-field");
  });
});

describe("the headphone picker", () => {
  const shown = async (set: (p: Picker) => void) => {
    const picker = new Picker();
    set(picker);
    return render(HeadphonePicker, { props: { picker, store: await make() } }).body;
  };
  const model = { id: "m", vendor: "Truthear", name: "Zero Red", form: "in_ear", profiles: 5 };
  const profile = { id: "p", author: "oratory1990", details: "Harman", link: "https://example.org/x", bands: [] };

  it("credits OPRA with its logo, a sentence and both links in every state", async () => {
    const out = await shown(() => {});
    expect(out).toContain('alt="OPRA"');
    expect(out).toContain("invert");
    expect(out).toContain(t.eq.opra);
    expect(out).toContain(t.eq.opraLink);
    expect(out).toContain(t.eq.licence);
  });

  it("hints what to type before anything is asked", async () => {
    expect(await shown(() => {})).toContain("data-eq-hint");
  });

  it("shows rows while it waits", async () => {
    expect(await shown((p) => (p.phase = "loading"))).toContain("data-eq-loading");
  });

  it("lists the models found with their number of profiles", async () => {
    const out = await shown((p) => {
      p.phase = "results";
      p.models = [model];
    });
    expect(out).toContain("Truthear Zero Red");
    expect(out).toContain(t.eq.profiles(5));
  });

  it("says nothing was found and offers to paste one", async () => {
    const out = await shown((p) => (p.phase = "none"));
    expect(out).toContain(t.eq.nothing);
    expect(out).toContain(t.eq.paste);
    expect(await shown((p) => (p.phase = "error"))).toContain(esc(t.eq.searchFailed));
  });

  it("names the author larger than the OPRA line and before it, with a way to his link", async () => {
    const out = await shown((p) => {
      p.model = model;
      p.profiles = [profile];
    });
    const size = (marker: string) => Number(tag(out, marker).match(/text-\[([\d.]+)px\]/)![1]);
    const author = out.slice(out.lastIndexOf("<span", out.indexOf(">oratory1990")), out.indexOf(">oratory1990"));
    const authorSize = Number(author.match(/text-\[([\d.]+)px\]/)![1]);
    expect(authorSize).toBeGreaterThan(size(">" + t.eq.opra.slice(0, 20)));
    expect(out.indexOf("oratory1990")).toBeLessThan(out.indexOf(t.eq.opra));
    expect(out).toContain("example.org");
    expect(out).toContain("data-eq-link");
    expect(out).toContain(t.eq.variesHint);
  });

  it("has no link button for a profile without one", async () => {
    const out = await shown((p) => {
      p.model = model;
      p.profiles = [{ ...profile, link: null }];
    });
    expect(out).not.toContain("data-eq-link");
  });

  it("shows rows while the profiles are on the way", async () => {
    expect(await shown((p) => (p.model = model))).toContain("data-eq-loading");
  });
});

describe("the import page", () => {
  const page = async (props: Partial<{ text: string; result: unknown }> = {}, out = output() as ReturnType<typeof output> | null) =>
    render(EqImport, { props: { store: await make({}, out), ...(props as object) } }).body;

  it("greys both targets until there is text", async () => {
    const empty = await page();
    expect(tag(empty, "data-eq-as-curve")).toContain("disabled");
    expect(tag(empty, "data-eq-as-correction")).toContain("disabled");
    const filled = await page({ text: "Filter 1: ON PK Fc 100 Hz Gain 1 dB Q 1" });
    expect(tag(filled, "data-eq-as-curve")).not.toContain(" disabled=");
    expect(tag(filled, "data-eq-as-correction")).not.toContain(" disabled=");
  });

  it("keeps the correction greyed without an output and says why", async () => {
    const out = await page({ text: "x" }, null);
    expect(tag(out, "data-eq-as-correction")).toContain("disabled");
    expect(tag(out, "data-eq-as-curve")).not.toContain(" disabled=");
    expect(out).toContain(t.eq.noOutput);
  });

  it("says which lines were not understood, that the curve was cut, or that nothing was found", async () => {
    const done = await page({ result: { kind: "done", skipped: [2, 5], cut: true } });
    expect(done).toContain(t.eq.skipped("2, 5"));
    expect(done).toContain(t.eq.full);
    expect(done).toContain(t.common.ok);
    expect(await page({ result: { kind: "bad" } })).toContain(t.eq.badText);
    expect(await page({ result: { kind: "error", message: "Too long" } })).toContain("Too long");
  });
});
