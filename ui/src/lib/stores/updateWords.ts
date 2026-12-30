// Which words the app-update row and toast use: inside Droplet Island Mixtape is an extension
// that updates by itself while the island keeps running; standalone the app restarts. Apart from
// the store so the choice can be tested.

export type UpdateWords = {
  available: (v: string) => string;
  install: string;
  restartHint: string;
};

type Dictionary = UpdateWords & { island: UpdateWords };

/** The island's wording when `embedded`, else Mixtape's own. */
export function updateWords(embedded: boolean, u: Dictionary): UpdateWords {
  const w = embedded ? u.island : u;
  return { available: w.available, install: w.install, restartHint: w.restartHint };
}
