import { describe, expect, it } from "vitest";

import app from "../../App.svelte?raw";
// The css plugin rewrites a css ?raw import, so the source file is read from disk (no node types here).
// @ts-expect-error node:fs has no type definitions in this project
const { readFileSync } = (await import("node:fs")) as { readFileSync: (path: URL, enc: string) => string };
const css = readFileSync(new URL("../../app.css", import.meta.url), "utf8");

const rule = (selector: string) => {
  const flat = css.replace(/\s+/g, " ");
  const at = flat.indexOf(`${selector} {`);
  expect(at, selector).toBeGreaterThan(-1);
  return flat.slice(at, flat.indexOf("}", at));
};

describe("the embedded close button's place", () => {
  it("is 32 px, 24 px from the top and 24 px from the content panel's right edge, like the island's phone view", () => {
    expect(app).toContain('class="absolute top-[24px] right-[24px] z-20 flex h-[32px] items-center"');
    expect(app).toContain("grid size-[32px] cursor-pointer place-items-center");
  });

  it("keeps the history arrows just left of it embedded, and the window layout unchanged", () => {
    expect(app).toContain("embedded ? 'top-[24px] right-[56px] h-[32px]' : 'top-1 right-[140px] h-10'");
  });
});

describe("the backing under the corner's buttons", () => {
  // In px on both sides: 1rem is 14px here, so `h-8` is 28 px and the buttons drifted off their backing (0.18.0).
  it("stands out 6 px on every side of the buttons in the island", () => {
    expect(rule("html, body")).toContain("font-size: 14px");
    const pad = 24 - 18;
    expect(app).toContain(`top-[18px] right-[18px] h-[${32 + 2 * pad}px]`);
    expect(app).toContain("(embedded ? 44 : 136) + (router.canBack || router.canForward ? (embedded ? 66 : 76) : 0)");
    expect(44).toBe(32 + 2 * pad); // close alone
    expect(44 + 66).toBe(pad + 32 + 2 + 32 + 32 + pad); // back, gap, forward, close
  });

  it("covers both arrows in the window with 6 px to spare", () => {
    expect(136 + 76).toBe(140 + 32 + 2 + 32 + 6);
    expect(app).toContain("grid size-[32px] place-items-center");
  });
});

describe("the embedded search header", () => {
  it("starts 24 px down, like its left side", () => {
    expect(rule(".in-island-main .search-head")).toContain("padding-top: 24px");
  });

});

describe("the embedded header rows with buttons", () => {
  // Close: 24 px in, 32 px wide; arrows: 56 px in, two 32 px buttons and a 2 px gap; 8 px of air. The rows already
  // have the 24 px side padding, so the margin is the rest.
  const SIDE = 24;
  it("end left of the close button", () => {
    expect(rule(".in-island-main :is(.search-head, div.page-head)")).toContain(`margin-inline-end: ${24 + 32 + 8 - SIDE}px`);
  });

  it("end left of the history arrows when they show", () => {
    expect(rule(".in-island-main[data-history] :is(.search-head, div.page-head)")).toContain(
      `margin-inline-end: ${56 + 66 + 8 - SIDE}px`,
    );
    expect(app).toContain('data-history={embedded && (router.canBack || router.canForward) ? "" : undefined}');
  });

  it("cover every page whose header row has buttons", () => {
    for (const page of ["Library", "Stats", "Downloads"]) {
      const src = readFileSync(new URL(`../../screens/${page}.svelte`, import.meta.url), "utf8");
      expect(src, page).toMatch(/<div class="page-head /);
    }
  });
});

describe("the embedded pages' paddings", () => {
  it("have 24 px sides, scrollers included", () => {
    expect(rule(".in-island-main :is(.px-8, .px-7)")).toContain("padding-inline: 24px");
    expect(rule(".in-island-main .scroll-px-8")).toContain("scroll-padding-inline: 24px");
  });

  it("start the page header 22 px below the panel top, with no leftover shift", () => {
    expect(rule(".in-island-main :is(.pt-9, .pt-10)")).toContain("padding-top: 22px");
    expect(css).not.toContain("margin-top: -4px");
  });

  it("put the header row's middle line at 40 px", () => {
    expect(rule(".in-island-main .page-head")).toContain("min-height: 36px");
    expect(rule(".in-island-main h1.page-head")).toContain("line-height: 36px");
    expect(rule(".in-island-main .search-head")).toContain("padding-top: 24px");
  });

  it("put the queue panel's header on the page header's middle line, with no room for caption buttons", () => {
    const queue = readFileSync(new URL("../ui/QueuePanel.svelte", import.meta.url), "utf8");
    expect(queue).toContain('class="flex h-14 shrink-0 items-center justify-between px-5" data-queue-header');
    // 12 px + half of the 56 px header row = 40 px, the page header's middle line.
    expect(app).toContain("{embedded ? 'pt-3' : 'pt-10'}");
  });

  it("apply only inside the island's main", () => {
    expect(app).toContain("{embedded ? 'in-island-main' : ''}");
  });
});
