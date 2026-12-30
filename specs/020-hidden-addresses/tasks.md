# Tasks: Rooms hide addresses, an invitation is one link

**Input**: [spec.md](spec.md), [plan.md](plan.md). Tests for every behaviour; headless only.

- [X] T001 [US1] `Invite.hidden`, format version 2 and tests in `crates/room/src/invite.rs`, `crates/room/tests/properties.rs`
- [X] T002 [US1] A hidden endpoint has no address: test in `crates/room-link/src/lib.rs`
- [X] T003 [US1] `Shell::direct()` and who hides, with tests, in `crates/room-app/src/lib.rs`, `shell_tests.rs`
- [X] T004 [US1] Preference `rooms_direct` in `crates/session/src/commands/settings.rs`, `crates/session/src/room.rs`
- [X] T005 [US1] Notices and the setting in `ui/src/lib/ui/room/`, `ui/src/screens/Settings.svelte`, three languages
- [X] T006 [US2] The invitation is the link alone in `crates/room-app/src/lib.rs`, `text.rs`
- [X] T007 [US2] Room links open the panel: `crates/session/src/commands/link.rs`, `src-tauri/src/links.rs`, `ui/src/App.svelte`, `ui/src/lib/ui/room/panel.svelte.ts`
- [X] T008 [US2] The page `docs/index.html`, checked in a headless browser (good link, cut link, no link)
- [X] T009 [US1] Live room over the service: no address leaks, delay written into `plan.md`
- [X] T010 README in three languages, constitution 2.1.0
- [ ] T011 Skill `island-fit`; clippy and tests of the workspace
- [ ] T012 GitHub Pages on, the page checked live
