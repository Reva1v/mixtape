# Tasks: Sign in through the normal browser

**Input**: [spec.md](spec.md), [plan.md](plan.md), [research.md](research.md). Tests for every behaviour, edge cases
included; headless only; fixtures are made up.

## Foundation: `crates/yt`

- [X] T001 `GoogleApp`, `SignIn`, `Answer`, `GoogleSession`, exchange, refresh, sealed text in `crates/yt/src/google.rs`
- [X] T002 `Credentials`, `call_tv` with refresh and one repeat after 401 in `crates/yt/src/innertube.rs`
- [X] T003 [P] Readers of tiles, shelves, continuations in `crates/yt/src/tv.rs`
- [X] T004 [P] `queue_tracks` in `crates/yt/src/queue.rs`

## US2 + US3 (P1/P2): the music and Home

- [X] T005 [US2] Account, likes, fingerprint, playlists, albums, artists, playlist, `check_session` in `crates/yt/src/api.rs`
- [X] T006 [US2] Likes, saved playlists, subscriptions, playlist changes in `crates/yt/src/{radio,library_edit,playlist_edit}.rs`
- [X] T007 [US3] Home from `FEtopics_music` in `crates/yt/src/home.rs`
- [X] T008 [US2] `crates/yt/examples/google_probe.rs`: counts only, no titles, no token

## US1 + US4 + US5 (P1): the sign-in on the PC

- [X] T009 [US1] The key from `.secrets/google-desktop.json` or the environment in `crates/session/build.rs`
- [X] T010 [US1] Start, wait, cancel, connect; events; caps in `crates/session/src/browser_login.rs`, `account.rs`, `lib.rs`
- [X] T011 [US5] Both kinds in `restore`, `reload_from_disk`, `status`, `disconnect`; an older jar untouched, `crates/session/src/account.rs`
- [X] T012 [US4] Keep-alive, expiry with a Google session in `crates/session/src/{account,background}.rs`
- [X] T013 [US1] The dialog, the expired notice, the mock, three languages in `ui/src/lib/ui/ConnectAccount.svelte`, `ui/src/lib/ipc`, `ui/src/lib/i18n`
- [X] T014 [US1] Skill `island-fit`; the new commands named for the island

## The phone (`mixtape-android/specs/033-browser-sign-in`)

- [ ] T015 Core tag, key in `src-tauri/build.rs`, account of both kinds, waiting across a return to the front
- [ ] T016 The dialog and the expired notice; emulator

## Finish

- [ ] T017 `google_probe` on the owner's account against SC-002; playlist changes tried after the owner's yes
- [ ] T018 Workspace clippy and tests, UI tests, mutation check of the new code
- [X] T019 README in three languages
- [ ] T020 Before the release: new client secret; the owner decides on publishing the Google app
