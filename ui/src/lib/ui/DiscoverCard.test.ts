import { afterEach, describe, expect, it } from "vitest";
import { render } from "svelte/server";
import { t } from "$lib/i18n";
import { net } from "$lib/stores/net.svelte";
import DiscoverCard from "./DiscoverCard.svelte";

// The `disabled` attribute, not the `disabled:` variants in the class list.
const DISABLED = /\sdisabled(\s|=|>)/;
const html = () => render(DiscoverCard).body;
const tag = (out: string) => out.match(/<button[^>]*data-discover-card[^>]*>/)?.[0] ?? "";

afterEach(() => (net.online = true));

describe("Home's discovery card", () => {
  it("names the game and shows its short line", () => {
    const out = html();
    expect(out).toContain(t.discover.title);
    expect(out).toContain(t.discover.tagline);
    expect(out).not.toContain(t.discover.needInternet);
    expect(tag(out)).not.toMatch(DISABLED);
  });

  it("is disabled offline, and says an internet connection is needed", () => {
    net.online = false;
    const out = html();
    expect(tag(out)).toMatch(DISABLED);
    expect(out).toContain(t.discover.needInternet);
    expect(out).not.toContain(t.discover.tagline);
  });
});
