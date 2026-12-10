import { beforeEach, describe, expect, it } from "vitest";
import { render } from "svelte/server";
import { t } from "$lib/i18n";
import { downloads } from "$lib/stores/downloads.svelte";
import { Fixed } from "$lib/stores/paged.svelte";
import { selection } from "$lib/stores/selection.svelte";
import SelectionBar from "./SelectionBar.svelte";

// The repo's component tests render on the server (no DOM): they show what the bar looks like for
// a given state of the stores. Clicks and the actions behind them are tested in
// `selectionActions.test.ts`.
// The `disabled` attribute, not the `disabled:` variants in the class list.
const DISABLED = /\sdisabled(\s|=|>)/;
const html = () => render(SelectionBar).body;
const owner = {};
const rows = new Fixed<{ id: string }>(Array.from({ length: 10 }, (_, i) => ({ id: `t${i}` })));

/** The opening tag of the button that carries this accessible name. */
const button = (out: string, name: string) =>
  out.match(new RegExp(`<button[^>]*aria-label="${name}"[^>]*>`))?.[0] ?? "";

beforeEach(() => {
  selection.clear();
  downloads.ready = false;
  downloads.account = { connected: true };
});

describe("the selection bar", () => {
  it("is not there with nothing selected", () => {
    const out = html();
    expect(out).not.toContain("data-selection-bar");
    expect(out).not.toContain(t.selection.mix);
  });

  it("shows the count of selected rows", () => {
    selection.toggle(owner, rows, 1);
    selection.extend(owner, rows, 4);
    const out = html();
    expect(out).toContain("data-selection-bar");
    expect(out).toContain(t.selection.count(4));
  });

  it("offers the mix, the plain actions and a way to clear", () => {
    selection.toggle(owner, rows, 0);
    const out = html();
    for (const name of [
      t.selection.mix,
      t.selection.play,
      t.selection.playNext,
      t.selection.addToQueue,
      t.selection.addToPlaylist,
      t.selection.clear,
    ])
      expect(out).toContain(`aria-label="${name}"`);
  });

  it("enables the mix for a signed-in account, and while the account is still unknown", () => {
    selection.toggle(owner, rows, 0);
    expect(button(html(), t.selection.mix)).not.toMatch(DISABLED);
    downloads.account = { connected: false };
    expect(button(html(), t.selection.mix)).not.toMatch(DISABLED);
  });

  it("disables only the mix without an account, and says why", () => {
    selection.toggle(owner, rows, 0);
    downloads.ready = true;
    downloads.account = { connected: false };
    const out = html();
    const mix = button(out, t.selection.mix);
    expect(mix).toMatch(DISABLED);
    expect(mix).toContain(`data-tip="${t.selection.needAccount}"`);
    expect(button(out, t.selection.play)).not.toMatch(DISABLED);
  });
});
