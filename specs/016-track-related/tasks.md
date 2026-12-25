# Tasks: A track's «Related» page (data layer)

**Input**: [spec.md](spec.md), [plan.md](plan.md)

**Tests**: required for every behaviour, edge cases included (owner's rule). Offline only: the fixtures in
`crates/yt/tests/fixtures/related_*.json` and rows built with `json!`; nothing opens windows or plays sound.

**Agent**: one implementer (Rust, `crates/yt` only), T002–T011 in order. It runs only `cargo check -p mixtape-yt`,
`cargo test -p mixtape-yt`, `cargo clippy -p mixtape-yt --all-targets -- -D warnings`; no workspace build.

Already in the working tree from planning (uncommitted): `crates/yt/examples/related_probe.rs` and the nine
`crates/yt/tests/fixtures/related_*.json`. With them `plays::tests::every_count_string_in_the_saved_responses_parses`
fails (37 of 315 strings) until T002.

## Phase 1: Setup (orchestrator)

- [X] T001 Branch `016-track-related` from `main` (the 014 worktree is unrelated: no shared file except possibly
  `crates/yt/src/lib.rs` module list); implementer worktree off it, with the probe and fixtures copied in

## Phase 2: Counts (US1)

- [X] T002 [US1] `crates/yt/src/plays.rs` sweep test: walk with the parent key; skip strings under `label` and
  `subtitleA11yLabel`; split each string on « • » and check every segment containing a play/view word with
  `play_count`. Test the test: the sweep sees > 300 segments and passes on all fixtures (the 37 strings of today pass
  as segments: «Плейлист • Артем Алексеев • 775 просмотров» → segment «775 просмотров»)
- [X] T003 [US1] `plays.rs`: stem `відтворен` in `is_count_word`; refactor to `count_with(s, is_word)`; add
  `subscriber_count`, `like_count` (plan). Tests: `play_count` «10 млн відтворень» 10 000 000, «1 відтворення» 1;
  every existing case still passes; `subscriber_count` «39,1 тыс. подписчиков» 39 100, «39,1 тис. підписників» 39 100,
  «39.1K subscribers» 39 100, «1 subscriber» 1, «154 тыс. подписчиков» 154 000, «2,1 млн подписчиков» 2 100 000; `None`
  for «39,1 тыс. просмотров», «подписчиков», «», «Альбом • 2023»; `like_count` «Отметок "Нравится": 7,7 тыс.» 7 700,
  «Сподобалося 7,7 тис. користувачам» 7 700, «3.1M likes» 3 100 000, «1 like» 1, «Отметок "Нравится": 15 тыс.» 15 000;
  `None` for «7,7 тыс.» (no word), «Нравится» (no number), «likes 1 and 2» (two numbers), «unlikely 5» (not a whole
  word), overflow. Sweep (T002) extended: every `songDetailModel.data.footer` in the fixtures → `like_count` `Some`,
  every artist-grid subtitle → `subscriber_count` `Some`

## Phase 3: Second client (US2)

- [X] T004 [US2] `crates/yt/src/innertube.rs`: `ClientInfo`, `WEB_REMIX`, `ANDROID_MUSIC`, `client_context`,
  `call_as`; `call` delegates (plan). Tests: `client_context(&WEB_REMIX, "ru", "RU")` equals today's context JSON
  exactly; `ANDROID_MUSIC` context has `clientName` `ANDROID_MUSIC`, `clientVersion` `7.27.52`, `hl`/`gl` passed through,
  `androidSdkVersion`, `osName`, `osVersion`; a pure `request_headers(&ClientInfo, cookies: Option<&Cookies>, now)`
  (extract it from `call_as`) gives no `Cookie`/`Authorization`/`X-Goog-AuthUser` for `ANDROID_MUSIC` even with cookies
  set, and the same headers as today for `WEB_REMIX` with and without cookies; `X-Youtube-Client-Name` 67 vs 21; every
  existing `innertube` test still passes

## Phase 4: Parsing (US1)

- [X] T005 [US1] `crates/yt/src/related.rs` (new, `pub mod related` in `lib.rs`): the types (plan) and
  `related_browse_id`. Tests: `related_next_kish_ru.json` → `MPTRt_SfiqnH6ZikL-5`; `related_next_live_ru.json` →
  `MPTRt_3yzg95jWoxd`; tabs without an `MPTRt_` browse id → `None`; no `tabs` → `None`; `{}` → `None`
- [X] T006 [US1] `parse_android`: the seven sections and the field rules (plan). Tests on `related_android_kish_ru.json`
  with the exact values of spec US1 scenario 1 (counts, ids, years, first items, badge kinds of `versions`: Live ×2
  «ВЫСТУПЛЕНИЕ», Cover, Remix, plain ×3; `explicit` false on all; `more_from` avatar and 17 albums, 2023 first, all
  `AlbumType::Album`; `about.source` two runs with URLs, the Wikipedia URL without the trailing «)»; `about.text` has no
  «Источник»); `related_android_kish_uk.json` the uk numbers (scenario 2); `related_android_levitating_en.json`:
  `details.plays` 2 700 000 000, `year` 2020, `likes` 3 100 000, album «Future Nostalgia» `MPREb_iWdtzQKst5b`, `versions`
  8 with Live/Remix badges, a «18M views» row → 18 000 000 and artist «Dj Smooth», all `more_from` albums explicit, an
  EP («Live Acoustic» → `AlbumType::Ep`)
- [X] T007 [US1] Edge cases of `parse_android` (hand-made `json!` pieces and the live fixture):
  `related_android_live_ru.json` → only `versions` (7) and `details` (album `None`, year `None`, plays 2 400 000, likes
  15 000), `about` `None`, the rest empty; an unknown model (`fooModel`) between sections is skipped and the others
  still parse; a section whose items have no id is dropped; a song list with only the current id → dropped; the current
  id inside `similar` and `versions` removed; a duplicate id kept once; versions recognised by title in ru/uk/en and by
  a badge when the title is unknown; a single unknown-titled list without badges → `similar`; two unknown lists →
  similar then versions; badge «LIVE»/«НАЖИВО»/«ВЫСТУПЛЕНИЕ» → Live, «КАВЕР-ВЕРСІЯ» → Cover, «РЕМІКС» → Remix,
  «ACOUSTIC» → Other with the text kept; the downloaded inline badge is not `explicit`; a subtitle without a count →
  `plays None`, artist = whole subtitle; «Би-2 и Prague Metropolitan Symphonic Orchestra» stays one artist; playlist
  «… • 629 треков» → `track_count 629`, `views None`; playlist with only «Плейлист • author» → both `None`; details with
  a footer that does not parse → `likes None`, `footer` kept; description without links → all `text`, empty `source`;
  a URL with balanced parentheses (`…/wiki/Foo_(band)`) kept whole; thumbnails pick the largest source; no
  thumbnail → `None`
- [X] T008 [US1] `parse_web` (fallback, `source = Web`), reusing `home::item` for cards and rows, the playlist
  views/track-count rule, `subscriber_count`, the description rules, the same list recognition. Tests:
  `related_web_kish_ru.json` → similar 20 with artist ids and albums, playlists with `views` (not `track_count`),
  versions 7 without badges, artists with subscribers, `more_from` with its header avatar and artist id, `details` `None`,
  `about` like the Android one; `related_web_levitating_en.json` the en counts; `related_web_live_ru.json` → versions
  only

## Phase 5: The method (US2)

- [X] T009 [US2] `InnerTube::related` and the pure `choose` (plan). Tests of `choose`: Android `Ok` with a section →
  it, the web closure never called (assert with a flag); Android `Ok(empty)` → web `Ok` with sections → web; Android
  `Err(Network)` → web `Ok` → web; both fail → the Android error kind; Android empty and web empty → `Ok(empty)` with
  `source Android`. `related` itself has no network test (no seam); its steps are the tested pure functions
- [X] T010 `crates/yt/examples/related_probe.rs`: after saving the raw answers, print the parsed `TrackRelated` summary
  (section sizes, details line, counts, badge kinds) from `InnerTube::related`; keep the capture mode (it is how the
  fixtures were made: `RELATED_CLIENT=ANDROID_MUSIC:7.27.52:21`). `cargo build -p mixtape-yt --examples`
- [X] T011 `cargo test -p mixtape-yt`, `cargo clippy -p mixtape-yt --all-targets -- -D warnings`; commit (English
  message) on the branch

## Phase 6: After merge (orchestrator, once)

- [X] T012 Merge to `main`; workspace `cargo test`, `cargo clippy --workspace --all-targets -- -D warnings`; mutation
  check (skill `mutation-check`) of `plays.rs` (new functions), `related.rs` (`parse_android`, `choose`,
  `related_browse_id`), `innertube::request_headers`; live probe once (`cargo run -p mixtape-yt --example related_probe
  -- <tmp> ru MwYV8KayfoQ`, network) — all seven sections print
- [X] T013 Tag `v0.11.0-android.20` on the merge commit and push the tag (no PC version bump: no PC-visible change);
  `specs/001-mixtape-mvp/STATUS.md` notes 016 and the PC follow-up; skill `clean-cache` (dry run first)

## Later: the PC

- [ ] T014 PC page «О треке»: where and how to show it is designed with the owner first, nothing is built without him

## Dependencies

T001 → T002 → T003 → T004 → T005 → T006 → T007 → T008 → T009 → T010 → T011 → T012 → T013. T004 only needs T001
and may go before T002 if convenient. The phone (mixtape-android 027 T001) waits for T013's tag.
