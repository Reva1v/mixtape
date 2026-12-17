# Feature Specification: A track's «Related» page (data layer)

**Feature Branch**: `016-track-related`
**Created**: 2026-12-17
**Status**: Draft
**Input**: owner 2026-12-17, with four screenshots of YouTube Music's Android app (the «Похожие» tab of the
now-playing screen, Ukrainian UI): «по нажатию на название трека в полноэкранном плеере должна открываться вот такая
информация. Всё, что на скриншотах, должно быть и у нас в приложении. Это нужно для телефонов. Для компьютера тоже
запиши, но сделаем потом.» The owner was asleep while this was planned: every open question below was decided by the
planner and is marked **Decision**.

This feature is the shared-crate half: `crates/yt` reads the page into a domain type. The phone's page is
`../mixtape-android/specs/027-track-related`; the PC's interface is a follow-up (last section).

## What YouTube Music shows (screenshots, top to bottom)

1. «Вам также может понравиться» — song rows (cover, title, artist), an «add to queue» button on the right; rows come
   in columns of four that swipe sideways.
2. «Рекомендуемые плейлисты» — square cards (YouTube's 2×2 mosaic cover), title, «Плейлист • author • N …».
3. «Другие исполнения» — song rows with a badge before the channel (НАЖИВО, КАВЕР-ВЕРСИЯ, РЕМИКС), the channel, the
   view count, the queue button.
4. «Похожие исполнители» — round pictures, name, subscriber count.
5. «Ещё с канала <artist>» — header with the artist's round avatar and a caps strapline; album cards «Альбом • 2023».
6. «Информация о композиции» — album cover, album title, «artist – title», «10 млн воспроизведений • 2010»,
   «Понравилось 7,7 тыс. пользователям».
7. «Об исполнителе» — description text, then «Источник: Wikipedia (url), лицензия CC-BY-SA 3.0 (url)»; collapsible.

## What the endpoints give (captured 2026-12-17, signed out, `crates/yt/examples/related_probe.rs`)

- `next` (`WEB_REMIX`, `{videoId, isAudioOnly: true}`, the call `track_info` already makes) has a tab whose
  `endpoint.browseEndpoint.browseId` starts with `MPTRt_` (e.g. `MPTRt_SfiqnH6ZikL-5`). It is the same id for every
  client.
- `browse` of that id as **`WEB_REMIX`**: six sections — four `musicCarouselShelfRenderer` (tracks, playlists, tracks,
  artists, «more from» with a strapline and avatar) and a `musicDescriptionShelfRenderer`. **No version badges and no
  «Информация о композиции».** Track rows carry artist ids and albums.
- `browse` of the same id as **`ANDROID_MUSIC`** (client id 21, version `7.27.52`, no cookies): every section of the
  screenshots, as `itemSectionRenderer → elementRenderer.newElement.type.componentType.model` objects:
  `musicListItemCarouselModel` (song lists; versions carry `subcategoryBadge.textContent` = «НАЖИВО», «КАВЕР-ВЕРСИЯ»,
  «РЕМИКС», «ВЫСТУПЛЕНИЕ», «LIVE», «REMIX»), `musicGridItemCarouselModel` (playlists, artists, «more from» with
  `header.strapline`, `header.thumbnail`, `header.onTap` → the artist), `songDetailModel.data` (`header`,
  `primaryTitle` = album, `secondaryTitle` = «artist – title», `subtitle` = «10 млн прослушиваний • 2010», `footer` =
  «Отметок "Нравится": 7,7 тыс.», `thumbnail.onTap` → the album), and the same `musicDescriptionShelfRenderer`.
  Text fields are plain strings (`title`, `subtitle`), artists have names only (no ids). The raw answer is ~8 MB of
  pretty JSON (mostly client config the parser never reads).
- **So «Информация о композиции» comes from `ANDROID_MUSIC` only.** Nothing in `WEB_REMIX` `next`/`browse` has the like
  count; plays/year/album could be pieced together, but the Android model has them in one place.

Fixtures (`crates/yt/tests/fixtures/`, real answers with only noise keys removed — `context`, `menuCommand`,
`onLongPress`, `loggingDirectives`, `contentOverlay`, `watchEndpointSupportedOnesieConfig`, `trackingParams`,
`clickTrackingParams`, `menu`, `responseContext`, `frameworkUpdates`, `experiments`, `extraActionButtons`,
`overlay`, `*EntityKey`, `loggingContext`; minified):

| File | What |
| --- | --- |
| `related_next_kish_ru.json` | `next` tabs of «Танец злобного гения» (Король и Шут, `MwYV8KayfoQ`), `WEB_REMIX`, ru |
| `related_next_live_ru.json` | `next` tabs of a fan-filmed live video (`iUCo7n3L8xg`, UGC) |
| `related_android_kish_ru.json` | `ANDROID_MUSIC` browse, ru: all 7 sections |
| `related_android_kish_uk.json` | the same in uk (the screenshots' language: «Інші виступи», «Сподобалося … користувачам») |
| `related_android_levitating_en.json` | «Levitating» (Dua Lipa, `OsfAnsMY21M`), en: «2.7B plays • 2020», «3.1M likes», LIVE/REMIX badges, explicit albums |
| `related_android_live_ru.json` | the UGC video: only «Другое» and song details without album, year or thumbnail tap; no description |
| `related_web_kish_ru.json`, `related_web_levitating_en.json`, `related_web_live_ru.json` | the same three as `WEB_REMIX` (fallback) |

## User Scenarios & Testing *(mandatory)*

### User Story 1 - Everything YouTube Music knows about a track, as data (Priority: P1)

Given a video id, the core returns every section of the «Related» page in domain types: what to play, what to open,
the counts as numbers, the badges as kinds, the description and its source links.

**Independent Test**: parser tests on the saved fixtures; no network.

**Acceptance Scenarios**:

1. **Given** `related_android_kish_ru.json`, **When** parsed, **Then** `similar` has 20 tracks (first «Олений Пенис» /
   ЭЛЕКТРОСЛАБОСТЬ, `HaWyS7l-TF0`), `playlists` 10 (first `VLPLJosBj2327-MZVgFZL5wBGXCpYJDsXvuh`, author «Артем
   Алексеев», `views == Some(775)`), `versions` 7 with badges Cover, Remix, Live («ВЫСТУПЛЕНИЕ»), `artists` 10 (КняZz,
   `subscribers == Some(39_100)`), `more_from` = Король и Шут (`UCGGItzfUQlHDyQGiglHVahQ`) with 17 albums (first year
   2023, type Album), `details` = album «Театръ демона» (`MPREb_SfiqnH6ZikL`), line «Король и Шут – Танец злобного
   гения», `plays == Some(10_000_000)`, `year == Some(2010)`, `likes == Some(7_700)`, `about` text starting
   ««Король и Шут» — советская» with two source links (Wikipedia, CC-BY-SA).
2. **Given** the uk and en fixtures, **Then** the same shape: uk «10 млн відтворень • 2010» → 10 000 000 / 2010,
   «Сподобалося 7,7 тис. користувачам» → 7 700, «39,1 тис. підписників» → 39 100; en «2.7B plays • 2020» →
   2 700 000 000 / 2020, «3.1M likes» → 3 100 000, «18M views» → 18 000 000, badges LIVE → Live, REMIX → Remix.
3. **Given** the live UGC fixture, **Then** only `versions` (7) and `details` (album `None`, year `None`,
   `plays == Some(2_400_000)`, `likes == Some(15_000)`) are filled; the rest is empty/`None`.
4. **Given** the `ANDROID_MUSIC` call fails or yields no known section, **Then** the `WEB_REMIX` page is parsed instead
   (`source == Web`): the same lists without badges, `details == None`.

### User Story 2 - The phone can build its page from it (Priority: P1)

The phone (mixtape-android 027) calls one method, `InnerTube::related(&TrackId)`, and gets the whole page.

**Acceptance Scenarios**:

1. **Given** a track whose `next` has no `MPTRt_` tab, **Then** `related` returns an empty `TrackRelated` without a
   second request.
2. **Given** no network, **Then** `YtError::Network` (the phone shows its offline state).

### Edge Cases

- A section model the parser does not know (`musicCarouselShelfRenderer` inside the Android answer, a future model) is
  skipped; the rest still parse. A section with no usable item is dropped (no empty list with a title).
- Two song lists: the versions list is recognised by its title (ru «Другое», «Другие исполнения»; uk «Інші виступи»,
  «Інші версії»; en «Other performances», «Other versions») or by any item with a badge; otherwise the first song list
  is `similar`, the second `versions`. The UGC fixture has a single list titled «Другое» without the similar list.
- Badge text → kind: Live («LIVE», «НАЖИВО», «ВЫСТУПЛЕНИЕ», «ЖИВОЕ ИСПОЛНЕНИЕ», «ВИСТУП»), Cover («COVER», «КАВЕР-ВЕРСИЯ»,
  «КАВЕР-ВЕРСІЯ», «КАВЕР»), Remix («REMIX», «РЕМИКС», «РЕМІКС»), anything else → Other with the text kept (the UI shows
  YouTube's text either way, it is already in the app language).
- Counts: `subtitle` «Король и Шут • 10 млн просмотров» → artist «Король и Шут», `plays == Some(10_000_000)`; a
  subtitle without a count → `plays == None` and the whole subtitle is the artist; spelled-out accessibility labels
  («10 миллионов просмотров») are never read. Playlist subtitle «Плейлист • author • 629 треков» → `track_count`,
  «… • 775 просмотров» → `views`; neither → both `None`, author kept.
- `songDetailModel` with empty `primaryTitle` → no album; subtitle without « • year» → `year == None`; footer the
  parser cannot read → `likes == None` (the raw strings are kept for the UI).
- Description without links → `about.source` empty, the whole text in `about.text`. A link URL that ends in an
  unbalanced «)» (YouTube's own quirk: `…/wiki/Король_и_Шут)`) loses that «)».
- `about` present without `details` and the other way round (both happen).
- The requested track itself in `similar` or `versions` is dropped (**Decision**: a row that plays what is already
  playing is noise); the fixtures do not have it, a hand-made row tests it. The same id twice in one list → kept once.
- Thumbnails: the largest source is kept (`sources` is ordered small → large); a missing thumbnail → `None`.
- Explicit marker (`iconName` containing `explicit`) → `explicit: true`; the «downloaded» inline badge
  (`downloadStatusPredicate`) is ignored.

## Requirements *(mandatory)*

- **FR-001**: `crates/yt` gets `related.rs` with `TrackRelated` and its parts (plan «Interfaces»), public.
- **FR-002**: `InnerTube::related(&TrackId) -> Result<TrackRelated>`: `next` (`WEB_REMIX`) → `MPTRt_` id → `browse` as
  `ANDROID_MUSIC` (signed out, the session's `hl`/`gl`) → parse; on Android failure or nothing parsed, `browse` as
  `WEB_REMIX` → parse (`source = Web`).
- **FR-003**: Every count goes through `plays.rs`: plays/views (`play_count`, which learns the uk word «відтворень»),
  subscribers (`subscriber_count`, new), likes (`like_count`, new). No other file knows a count word (constitution IV).
- **FR-004**: Everything tappable carries its id: tracks `TrackId`, playlists `PlaylistId` (`VL…`), artists
  `ArtistId` (`UC…`), albums `AlbumId` (`MPRE…`), the «more from» artist and the details album.
- **FR-005**: Raw display strings are kept next to every parsed number (`subtitle`, `footer`) so a UI can fall back to
  YouTube's text when a number does not parse.
- **FR-006**: No cookies, no account: the page is the same for everyone; the `ANDROID_MUSIC` request never carries the
  account's cookies or `Authorization`.
- **FR-007**: No PC interface in this feature (owner: «сделаем потом»).

## Success Criteria

- **SC-001**: All 9 fixtures parse with the counts in US1; `cargo test -p mixtape-yt` green, no network.
- **SC-002**: The live probe (`related_probe`) prints all 7 sections for «Танец злобного гения» in ru/uk/en.
- **SC-003**: The phone's 027 builds on tag `v0.11.0-android.20` without its own YouTube parsing.

## Follow-up: the PC (not in this feature)

Owner: «для компьютера тоже запиши, но сделаем потом… придумаем, как это правильно реализовать и где это показывать».
Planner's proposal, to be decided with the owner:

- **Where**: the PC's now-playing area has no full-screen title to tap. Two candidates: (a) a third tab «О треке» next
  to «Текст» and «Очередь» in the right-hand panel (the panel is narrow: sections become one column, carousels become
  2-row grids with a «Ещё» link); (b) a click on the title in the player bar opens a full page in the main area, like an
  album page, with the same seven sections laid out as the home feed's shelves. (b) reuses the home shelf components
  and has room for the carousels; (a) keeps the music visible. Recommendation: (b), plus «О треке» in the track context
  menu of every list.
- **What**: the same `InnerTube::related`; a `session` command with a per-session cache keyed by video id; the queue
  button = «Добавить в очередь»; links open in the default browser.
- **Not now**: no code, no tasks; a new spec when the owner picks the place.
