import { describe, expect, it } from "vitest";
import queue from "./QueuePanel.svelte?raw";

// The panel loads its rows from the core, so its markup is checked in the source, as embedLayout does.
describe("the queue panel's rows for tracks YouTube will not play (spec 017)", () => {
  it("reads the mark through the shared store", () => {
    expect(queue).toContain('from "$lib/stores/unplayable.svelte"');
    expect(queue).toContain("unplayableOf(e.track)");
  });

  it("dims the cover and the text, and shows the label instead of the counts", () => {
    expect(queue).toContain('class={grey ? "opacity-50" : ""}');
    expect(queue).toContain("class:opacity-50={!!grey}");
    expect(queue).toMatch(/\{#if grey\}[\s\S]*t\.unplayable\[grey\.kind\][\s\S]*\{:else\}<TrackCounts/);
  });

  it("puts the reason in the tooltip and leaves the row draggable", () => {
    expect(queue).toContain("title={grey ? grey.reason || t.unplayable[grey.kind] : undefined}");
    expect(queue).toContain("onpointerdown={(ev) => !isCurrent && down(ev, i, e.uid)}");
  });
});
