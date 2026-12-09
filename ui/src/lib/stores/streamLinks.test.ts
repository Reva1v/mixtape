import { afterEach, describe, expect, it, vi } from "vitest";
import type { StreamLinksStatus } from "$lib/ipc/bindings/StreamLinksStatus";
import { t } from "$lib/i18n";

const invoke = vi.fn(async (_cmd: string, _args?: unknown): Promise<unknown> => null);
vi.mock("$lib/ipc", () => ({ invoke: (cmd: string, args?: unknown) => invoke(cmd, args) }));
vi.stubGlobal("document", { documentElement: { classList: { toggle() {} } } });

const { lastLinkLine, streamLinksHint } = await import("./streamLinks");
const { prefs } = await import("./prefs.svelte");

const status = (
  last: StreamLinksStatus["last"],
  over: Partial<StreamLinksStatus> = {},
): StreamLinksStatus => ({
  mode: "auto",
  directPaused: false,
  last,
  ...over,
});
const served = (way: NonNullable<StreamLinksStatus["last"]>["way"]) => ({
  trackId: "aaaaaaaaaaa",
  way,
  atMs: 1,
});

afterEach(() => invoke.mockClear());

describe("the last-link line", () => {
  it("names the client of a direct link", () => {
    const line = lastLinkLine(status(served({ kind: "direct", client: "Android VR 1.61" })));
    expect(line).toBe(t.streamLinks.direct("Android VR 1.61"));
    expect(line).toContain("Android VR 1.61");
  });

  it("tells yt-dlp with the account from yt-dlp without it", () => {
    expect(lastLinkLine(status(served({ kind: "ytdlpSigned" })))).toBe(t.streamLinks.ytdlpSigned);
    expect(lastLinkLine(status(served({ kind: "ytdlpAnonymous" })))).toBe(
      t.streamLinks.ytdlpAnonymous,
    );
    expect(t.streamLinks.ytdlpSigned).not.toBe(t.streamLinks.ytdlpAnonymous);
  });

  it("says nothing was played yet before the first track, or before the status arrives", () => {
    expect(lastLinkLine(status(undefined))).toBe(t.streamLinks.none);
    expect(lastLinkLine(null)).toBe(t.streamLinks.none);
  });
});

describe("the row's hint", () => {
  it("starts with what the setting does and ends with the last link", () => {
    const hint = streamLinksHint(status(served({ kind: "ytdlpSigned" })));
    expect(hint.startsWith(t.streamLinks.hint)).toBe(true);
    expect(hint.endsWith(t.streamLinks.ytdlpSigned)).toBe(true);
  });

  it("adds the pause note only in automatic mode", () => {
    expect(streamLinksHint(status(undefined, { directPaused: true }))).toContain(
      t.streamLinks.paused,
    );
    expect(
      streamLinksHint(status(undefined, { directPaused: true, mode: "ytdlpOnly" })),
    ).not.toContain(t.streamLinks.paused);
    expect(streamLinksHint(status(undefined))).not.toContain(t.streamLinks.paused);
  });
});

describe("the select", () => {
  it("sends streamLinks through prefs_set and keeps the other prefs", async () => {
    await prefs.update({ streamLinks: "ytdlpOnly" });
    expect(invoke).toHaveBeenCalledTimes(1);
    const [cmd, args] = invoke.mock.calls[0] as [string, { prefs: Record<string, unknown> }];
    expect(cmd).toBe("prefs_set");
    expect(args.prefs.streamLinks).toBe("ytdlpOnly");
    expect(args.prefs.crossfadeSec).toBe(6);
    expect(prefs.value.streamLinks).toBe("ytdlpOnly");

    await prefs.update({ streamLinks: "auto" });
    expect((invoke.mock.calls[1][1] as { prefs: { streamLinks: string } }).prefs.streamLinks).toBe(
      "auto",
    );
  });
});
