// Words of Settings → Playback → «Stream links»: where the last track's link came from.

import type { StreamLinksStatus } from "$lib/ipc/bindings/StreamLinksStatus";
import { t } from "$lib/i18n";

/** «Last track: direct link (Android VR 1.61).» and the like; the first line before any track. */
export function lastLinkLine(status: StreamLinksStatus | null): string {
  const w = status?.last?.way;
  if (!w) return t.streamLinks.none;
  switch (w.kind) {
    case "direct":
      return t.streamLinks.direct(w.client);
    case "ytdlpSigned":
      return t.streamLinks.ytdlpSigned;
    case "ytdlpAnonymous":
      return t.streamLinks.ytdlpAnonymous;
  }
}

/** The row's hint: what the setting does, the last link, and a note while direct links rest. */
export function streamLinksHint(status: StreamLinksStatus | null): string {
  const parts: string[] = [t.streamLinks.hint, lastLinkLine(status)];
  if (status?.directPaused && status.mode === "auto") parts.push(t.streamLinks.paused);
  return parts.join(" ");
}
