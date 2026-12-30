# Implementation Plan: The order of the player bar's buttons

**Spec**: [spec.md](spec.md) | No constitution violations, no new dependency.

- Preference `bar_order: Vec<String>` (`crates/session`), empty = the usual order.
- `ui/src/lib/ui/barActions.ts`: `barOrder()`, `moveInBar()` (pure); `barEdit.svelte.ts`: `dragTo`, `stepAside`.
- `BarEditor.svelte`: pointer drag and arrow keys; `MiniPlayer.svelte`: one keyed list with `animate:flip`.
- The jerk: the container's `gap` (4 px) was not part of the slide and vanished in one frame; the space is now inside
  each button's own box.
