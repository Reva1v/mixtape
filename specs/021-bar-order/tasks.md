# Tasks: The order of the player bar's buttons

**Input**: [spec.md](spec.md), [plan.md](plan.md). Tests for every behaviour; headless only.

- [X] T001 [US1] Preference `bar_order` in `crates/session/src/commands/settings.rs`
- [X] T002 [US1] `barOrder()`, `moveInBar()` and tests in `ui/src/lib/ui/barActions.ts`, `barActions.test.ts`
- [X] T003 [US1] Drag and arrow keys in `ui/src/lib/ui/BarEditor.svelte`, `barEdit.svelte.ts`
- [X] T004 [US2] One list with the space inside each button in `ui/src/lib/ui/MiniPlayer.svelte`, `PlayerMore.svelte`
- [X] T005 [US2] Frames of hiding a button in a headless browser: no jump at the end
- [X] T006 Skill `island-fit`
- [X] T007 [US3] The island's bar is the same list in `ui/src/lib/ui/MiniPlayer.svelte`, `barActions.ts`, `BarEditor.svelte`; tests, both homes shot
- [X] T008 [US3] The full-screen player: no phone button, the timer before «О треке» in `ui/src/screens/FullscreenPlayer.svelte`, `ui/src/lib/ui/trackMenu.ts`
- [X] T009 [US4] Dragging in the bar: `ui/src/lib/ui/barDrag.svelte.ts` with tests, `MiniPlayer.svelte`, `Volume.svelte`, `BarEditor.svelte`; frames of a drag in a browser, both homes shot
