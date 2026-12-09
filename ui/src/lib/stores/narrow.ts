// The content area is narrow when the queue panel takes its side (inside Droplet Island, or a small
// window): pages then stack rows and drop secondary columns. `<main>` carries `data-narrow` and
// Tailwind's `narrow:` variant (app.css) styles against it.

/** Below this content width (px) pages switch to their narrow layout. */
export const NARROW_MAX = 600;

/** `width` 0 means not measured yet: keep the wide layout. */
export function isNarrow(width: number): boolean {
  return width > 0 && width < NARROW_MAX;
}
