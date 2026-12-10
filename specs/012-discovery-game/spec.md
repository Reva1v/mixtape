# Feature Specification: «Поиск новых интересов» (discovery game)

**Feature Branch**: `012-discovery-game`

**Created**: 2026-12-10

**Status**: Draft

**Input**: Owner: «игра … на основе того, что я слушаю, где будет представлен список новых популярных песен, которые я никогда ещё не слушал, но предположительно они могут мне понравиться». Owner decision (settled, not to be re-asked): swipe cards — one song at a time, a fragment plays (from a good point of the track, through the existing player), swipe right = find (added to a «Находки» playlist), left = skip; on the PC buttons and the arrow keys. A round of 10–20 tracks, a score of finds, a round summary with the finds (play all / open as a mix). Entry point on Home on both platforms.

**Scope across repos**: candidate gathering, filtering, ranking, the preview window, the verdict store and its PC ↔ phone sync live in this repo's shared crates (`mixtape-library`, `mixtape-sync`, `mixtape-player`) and are used by the PC app (`crates/session`, `ui/`). The phone builds its swipe screen and wiring in `../mixtape-android` (`specs/024-discovery-game`) against a core tag. Droplet Island embeds `mixtape-session`: it gets the new commands with the new core but shows no game; the player's preview mode must not disturb its music module.

## Clarifications

### Session 2026-12-10

No owner was available beyond the decision above; each question was settled with the default below and is repeated under Assumptions.

- Q: How long is a fragment and where does it start? → A: 30 s. Start at 30 % of the track, rounded down to a whole second and clamped to [25 s, length − 40 s]; tracks under 75 s start at 0 and play whole. Most pop structures reach the first chorus around a quarter to a third in; the rule is pure and replaceable (plan D3) if YouTube's «most replayed» marker turns out to be readable cheaply.
- Q: What happens when the fragment ends without a decision? → A: The preview pauses on the card; nothing is decided for the owner. «Ещё раз» replays the fragment, «Слушать целиком» plays the track from 0:00 to its end, still inside the game.
- Q: Does a find also like the track on YouTube Music? → A: No, a find goes to «Находки» only (a like changes the account's likes and recommendations; the owner asked for a playlist). The card has a heart that likes as usual (key `L`) for when he wants both. Decided by the owner (2026-12-10): swipe right goes only into the local «Находки»; the separate ♥ button likes on YouTube Music.
- Q: Where does «Находки» live? → A: A local playlist on each device, created with the first find. Finds sync PC ↔ phone (see next), so both playlists hold the same tracks. Pushing it to YouTube Music is out of scope. Decided by the owner (2026-12-10): «Находки» is the local playlist, synced PC ↔ phone.
- Q: Do finds and skips sync between the PC and the phone? → A: Yes, over the existing stats-sync link as peer revision 3. Plays already merge across devices, so "never played" is global; if verdicts did not, a song skipped on the phone would come back on the PC and «Находки» would differ per device. Cost: one small message in the 15-minute exchange, gated by revision like recent searches (rev 1); old builds are untouched.
- Q: Do previews count as plays? → A: No. Nothing heard inside the game is logged to `play_events`, counted in `play_stats`, scrobbled or carried to the other device: a 30 s fragment would otherwise pass the 30 s play threshold and pollute stats. The verdict, not a play, is what keeps the song out of later rounds.
- Q: What happens to the music that was playing when the game starts? → A: It pauses; the game borrows the player. Leaving the game restores the previous queue and position, paused (decided by the owner, 2026-12-10). «Слушать все» / «Микс» from the summary replace it instead.
- Q: Round size? → A: 10, 15 or 20, picked on the start card; default 15, remembered.
- Q: How long do skips keep a song out? → A: 180 days; finds forever. Tastes change, and a pool that only shrinks dries up.

## User Scenarios & Testing *(mandatory)*

### User Story 1 - Play a round (Priority: P1)

On Home the owner sees a card «Поиск новых интересов». He opens it, picks 15 and presses «Начать». After a short «Подбираем треки…» the first card appears: big cover, title, artist, a reason chip («Похоже на Arctic Monkeys» / «Новый релиз» / «В чартах: #12») and a progress line «3 / 15 · Находок: 1». The fragment starts by itself from a good point of the song. He drags the card right (or presses →, or the ♥-folder button): the card flies off, «Находки +1», the next card plays. Left (or ←, or ✕): skipped. After the last card the summary opens.

**Why this priority**: this is the feature as the owner described it.

**Independent Test**: with an account and some play history, start a 10-track round, swipe 3 right and 7 left with keys and mouse: every card played a fragment, the counter reached «Находок: 3», the summary lists exactly those 3, and «Находки» holds them in swipe order.

**Acceptance Scenarios**:

1. **Given** the PC is online, **When** the owner starts a round of N, **Then** within 6 s (pool not cached) or 1 s (cached) the first card shows and its fragment starts at the preview point (±1 s); the round has N cards, or fewer if fewer candidates passed the filters (US4).
2. **Given** a card is shown, **When** the owner swipes right (drag past 30 % of the card width or a fling), presses → or clicks «В находки», **Then** the verdict «find» is stored, the track is appended to «Находки» (created if missing), the counter grows and the next card's fragment starts.
3. **Given** a card is shown, **When** the owner swipes left, presses ← or clicks «Пропустить», **Then** the verdict «skip» is stored and the next card plays.
4. **Given** a fragment ended, **When** the owner has not decided, **Then** the card stays, playback pauses, «Ещё раз» and «Слушать целиком» are offered; Space replays the fragment.
5. **Given** a card is shown, **When** the owner presses Backspace or «Отменить», **Then** the previous card returns with its verdict removed (and the track taken out of «Находки» if it was a find added in this round); only the cards of this round can be undone.
6. **Given** a round is in progress, **When** the owner presses Esc or «Завершить», **Then** the summary opens with the cards judged so far; undecided cards get no verdict.
7. **Given** a card is shown, **When** the owner presses `L` or the heart, **Then** the track is liked as anywhere else in the app; the card is not decided by it.

---

### User Story 2 - Round summary (Priority: P1)

The summary shows «Находок: 4 из 15» and the finds as a track list (cover, title, artist), with «Слушать все», «Микс из находок», «Открыть «Находки»» and «Ещё раунд».

**Why this priority**: the owner asked for the score and for playing the finds.

**Independent Test**: after a round with 4 finds, «Слушать все» plays the 4 in order with the queue context «Находки»; «Микс из находок» starts a mix seeded by them; «Ещё раунд» shows no song from the last round.

**Acceptance Scenarios**:

1. **Given** a round ended with K ≥ 1 finds, **When** the summary shows, **Then** it reads «Находок: K из M» (M = cards judged) and lists the K finds in swipe order.
2. **Given** the summary, **When** the owner presses «Слушать все», **Then** the queue becomes the K finds (context: the «Находки» playlist) and the first plays; the stashed previous queue is dropped.
3. **Given** the summary, **When** the owner presses «Микс из находок», **Then** a mix starts from the finds (up to 5 seeds, through the multi-seed entry point of `specs/011`; with only the single-seed mix available, from the first find).
4. **Given** K = 0, **When** the summary shows, **Then** it reads «Ничего не зацепило — бывает» with «Ещё раунд» and «На главную»; no play buttons.
5. **Given** the summary, **When** the owner presses «Ещё раунд», **Then** a new round starts from the same pool minus everything judged; no track of the previous rounds appears.
6. **Given** the summary or the game is closed without playing finds, **When** the owner returns to the app, **Then** the queue that played before the game is back, paused at its position.

---

### User Story 3 - Candidates are new to the owner (Priority: P1)

Every card is a song the owner has never played on either device, has not liked, has not judged in an earlier round, and is by an artist he doesn't already listen to a lot. Songs that are new or popular come first; the mix leans on what he listens to.

**Why this priority**: «которые я никогда ещё не слушал, но предположительно они могут мне понравиться» — without this the game is just a feed.

**Independent Test**: with a library where artist A has 30 plays, song S was played once on the phone (synced), song V is the music video of a played audio track, song L is liked and song K was skipped last week: build a pool from fixtures containing A's songs, S, V, L, K and 20 new songs: no card is A, S, V, L or K.

**Acceptance Scenarios**:

1. **Given** a candidate whose id, audio-version id or «same song» key (title + first artist, video marks dropped, `twins::same_song`) matches any track with a play on any device, **When** the round is built, **Then** it is left out.
2. **Given** a candidate that is liked (or a twin of a liked track), **When** the round is built, **Then** it is left out.
3. **Given** a candidate with a find verdict, or a skip verdict younger than 180 days, on any synced device (by id or song key), **When** the round is built, **Then** it is left out.
4. **Given** a candidate whose primary artist has ≥ 8 logged plays or ≥ 3 liked tracks, **When** the round is built, **Then** it is left out; an artist with 1–7 plays is allowed with a lower score.
5. **Given** the pool, **When** it is ranked, **Then** tracks from several sources and from artists close to the owner's top artists rank above single-source ones, chart and new-release tracks rank above plain radio filler of equal affinity, and no primary artist appears twice in one round (twice only when the pool is too short to fill the round otherwise).
6. **Given** two versions of one song in the pool (clip and audio), **When** the round is built, **Then** only one card shows, the audio version when known.

---

### User Story 4 - The game never dead-ends (Priority: P2)

New installs, a library where everything was heard, no network: the game says what is going on and what to do instead of spinning or showing an empty deck.

**Why this priority**: edge states the owner will meet (fresh phone, offline on the go); secondary to the round itself.

**Independent Test**: on an empty database the game builds a round from charts, new releases and home; with the network off the Home card is disabled with a reason.

**Acceptance Scenarios**:

1. **Given** no play history and no likes, **When** a round starts, **Then** candidates come from home, charts and new releases only, ranked by popularity, and the start card says «Истории пока мало — показываю популярное».
2. **Given** fewer passing candidates than the round size but at least 5, **When** a round starts, **Then** the game first widens the search once (more artist radios, mood feeds, relaxed «heard a lot» threshold of 16 plays) and then plays the round with what it has, saying «Нашлось только K новых треков».
3. **Given** fewer than 5 candidates after widening (everything filtered), **When** a round starts, **Then** an empty state reads «Новых треков пока нет: всё найденное вы уже слышали или оценили» with «Попробовать позже»; no round starts.
4. **Given** the PC is offline, **When** Home shows, **Then** the game card is disabled with «Нужен интернет»; going offline during a round turns the next unresolvable card into «Нет сети» with «Повторить» and «Завершить», verdicts already given stay stored.
5. **Given** a card's stream can't be resolved or fails mid-fragment (removed, region, age gate), **When** that happens, **Then** the card is replaced by the next reserve candidate with a short toast «Трек недоступен — заменили», no verdict is stored for it, and the round keeps its size while the reserve lasts.
6. **Given** a card is still loading its fragment, **When** the owner swipes or presses an arrow, **Then** the verdict is accepted, the load is dropped and the next card plays; the stale load never plays over the next card.
7. **Given** a swipe is animating, **When** another key or swipe arrives before the next card is shown, **Then** it is ignored; one verdict per card.
8. **Given** the YouTube Music session is a guest (no account), **When** a round starts, **Then** the game works from the anonymous feeds; likes on cards are disabled as elsewhere for guests.

---

### User Story 5 - Finds and skips follow the owner across devices (Priority: P2)

He plays a round on the phone on the bus. At home, after the phone syncs with the PC, «Находки» on the PC holds the same new songs, and the PC never offers a song he skipped on the phone.

**Why this priority**: the two apps share the play log already; verdicts complete that picture.

**Independent Test**: two databases, verdicts on each, run the peer exchange over duplex: both end with the union, newer verdict per song wins, «Находки» on both contains every find.

**Acceptance Scenarios**:

1. **Given** both devices are paired and on a build with revision 3, **When** they run the usual exchange, **Then** each sends the verdicts changed since the last exchange with that peer and merges the other's: per track the newer verdict wins.
2. **Given** a find arrives from the peer, **When** it is merged, **Then** the track is stored as a stub (if unknown) and appended to the local «Находки» if it is not in it.
3. **Given** the peer runs an older build (revision ≤ 2), **When** they exchange, **Then** plays, recent searches and the live connection work as before and no verdict frame is sent.
4. **Given** the owner removed a track from «Находки» by hand, **When** a later sync brings the same find again, **Then** it is not re-added (the verdict didn't change, only newer verdicts touch the playlist).

### Edge Cases

- **Empty history** → US4-1. **Too few candidates** → US4-2. **All filtered** → US4-3. **Offline** → US4-4. **Unplayable mid-round** → US4-5. **Swipe during loading** → US4-6/7.
- **Reserve exhausted after replacements**: the round ends early with what was judged; the summary says «Раунд короче: часть треков недоступна».
- **«Находки» deleted by the owner**: the next find creates a new one (setting `discover_finds_playlist` points to a missing playlist → recreate). Renaming it keeps it as the target.
- **The same song judged on both devices offline with different verdicts**: newer `at` wins on merge; a find that lost to a later skip stays in «Находки» (playlists are not edited by merges except by adding finds).
- **Clip of a found song shows up later**: filtered by the song key of the verdict (US3-3).
- **Pool age**: the pool is cached 30 min (like home shelves) and rebuilt on «Ещё раунд» after that; a rebuild during a round never touches the round in progress.
- **Media keys, SMTC or tray during the game**: play/pause toggles the fragment; next/previous are ignored (a verdict needs an explicit choice). Starting something else from the tray or another screen ends the game: the round goes to the summary and the stash is dropped (the owner chose new music).
- **App closed or crashed during a round**: the previous queue is restored on restart (preview mode never saves the queue snapshot); verdicts given so far stay.
- **Sleep timer fires during the game**: the fragment pauses as any playback; the round stays on its card.
- **«Continue on phone» (specs 010) during a round**: disabled with «Недоступно во время игры»; the phone is told the stashed queue's state, not the preview.
- **A candidate that is a local file**: impossible; candidates are YouTube Music ids only.
- **Very long track (> 20 min, a DJ set)**: allowed; preview rule clamps; ranked down (score × 0.5) since it rarely fits «a song».

## Requirements *(mandatory)*

### Functional Requirements

- **FR-001**: Home MUST show a «Поиск новых интересов» card on both apps; disabled with a reason when offline.
- **FR-002**: A round MUST hold the chosen 10 / 15 / 20 cards (fewer only per US4-2), one card at a time, with cover, title, artists, a reason chip and progress «i / N · Находок: K».
- **FR-003**: Each card MUST play a fragment through the app's player: 30 s from `preview_window(duration)` (start 30 %, clamped [25 s, length − 40 s], whole track under 75 s); at its end playback pauses on the card.
- **FR-004**: Right (drag/fling, →, «В находки») MUST store a find and append the track to «Находки»; left (drag/fling, ←, «Пропустить») MUST store a skip; Backspace / «Отменить» MUST undo the last verdict of the round; Esc / «Завершить» MUST end the round; Space MUST pause/replay the fragment; `L` MUST like.
- **FR-005**: Previews MUST NOT log listens, change play counts, scrobble, update Discord or carry state, or overwrite the saved queue snapshot; leaving the game MUST restore the pre-game queue and position paused unless the summary started finds.
- **FR-006**: Candidates MUST come from: radios of tracks by the owner's top artists (all devices, last 90 days), radios of random liked tracks, the YouTube Music home feed, new releases and charts; widened once with mood feeds and more radios when short. At most 14 InnerTube calls per pool, ≤ 2 in flight through the existing pacer.
- **FR-007**: The filter MUST drop: any track played on any device (by id, audio-version id or song key), liked tracks and liked twins, tracks with a find or a skip younger than 180 days (by id or song key), primary artists with ≥ 8 plays or ≥ 3 likes (≥ 16 plays when widened), duplicates by song key (prefer audio versions), non-YouTube ids.
- **FR-008**: Ranking MUST be a pure function in `mixtape-library` (no I/O), deterministic for a given seed, favouring affinity (several sources, radios of top artists, home recommendations), popularity (chart rank) and freshness (new releases), penalising lightly-known artists, with at most one card per primary artist per round (two when short).
- **FR-009**: An unplayable candidate MUST be replaced from the round's reserve (≥ 5 extra ranked candidates) without a verdict.
- **FR-010**: Verdicts MUST persist locally with the song key (title, first artist, duration) and survive restarts; skips filter for 180 days, finds forever.
- **FR-011**: Verdicts MUST sync PC ↔ phone in the stats-sync exchange under peer revision 3, newer-wins per track, adding merged finds to the local «Находки»; older peers MUST be unaffected.
- **FR-012**: The summary MUST show «Находок: K из M», the finds, and «Слушать все», «Микс из находок», «Открыть «Находки»», «Ещё раунд».
- **FR-013**: While the game screen is open, its keys (←, →, Space, Backspace, Esc, L) MUST win over the global hotkeys (← / → seek, Space play) and be listed in the shortcuts dialog under the game.
- **FR-014**: All new texts MUST exist in ru, uk and en on both apps.

### Key Entities

- **Candidate**: a YouTube Music track with the sources that surfaced it (kind, rank in that source, seed artist), its kind (audio / video) and duration.
- **Taste**: what the owner already knows: played ids and song keys (all devices), liked ids and keys, verdicts, plays and likes per artist, top artists.
- **Verdict**: find or skip for a track, with when (Unix ms, device clock), the device, and the song key; one row per track.
- **Pool**: ranked candidates cached for 30 min; a **round** takes N plus a reserve from it.
- **«Находки»**: the local playlist that collects finds.

## Success Criteria *(mandatory)*

### Measurable Outcomes

- **SC-001**: First card playing ≤ 6 s after «Начать» with no cached pool on home Wi-Fi, ≤ 1 s with a cached pool (95th percentile over 10 tries).
- **SC-002**: Next card's fragment audible ≤ 1.5 s after a verdict when the stream was prefetched (the next card's stream is resolved while the current one plays).
- **SC-003**: 0 cards in 10 rounds that break the filter of FR-007 (checked by a test over a fixture library and by the owner's spot check of one week).
- **SC-004**: 0 plays logged, 0 scrobbles and an unchanged saved queue after a 20-card round (test with a fake engine).
- **SC-005**: Stats sync against the previous release of the other app: 0 regressions (both directions of version mismatch).
- **SC-006**: The owner keeps at least 1 find in 3 rounds out of 5 over his first week (owner's judgement; tunes the ranking constants).

## Assumptions

- Decided by the owner (2026-12-10): a find is not a like (swipe right = only the local «Находки», synced PC ↔ phone; the separate ♥ button likes on YouTube Music); YouTube Music playlist push is out of scope.
- Decided by the owner (2026-12-10): after leaving the game the previous queue is restored, paused.
- Other defaults (180-day skips, previews not in stats, thresholds 8/3, round 15) stay defaults.
- Previews are not plays; listening to a whole track inside the game is not logged either. A find is played normally from the summary or the playlist.
- The previous queue is restored paused, not resumed (owner, 2026-12-10).
- Skips expire after 180 days; finds never. «Heard a lot» = ≥ 8 plays or ≥ 3 likes of the primary artist; widened = 16 plays.
- Charts and new releases are the account's region (InnerTube `hl`/`gl` as the app already sends).
- Pool cached 30 minutes in memory, not on disk; a cold start rebuilds it.
- Guest sessions play the game from anonymous feeds.
- Media keys during the game: play/pause only; next/previous ignored.
- `specs/011` (multi-seed mix) gives «Микс из находок» several seeds; without it the mix seeds from the first find.
