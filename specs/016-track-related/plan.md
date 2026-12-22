# Plan: A track's «Related» page (data layer)

Spec: [spec.md](spec.md). Phone: `../mixtape-android/specs/027-track-related`.

## Shape of the change

One new module `crates/yt/src/related.rs` (types, two pure parsers, one async method), a second InnerTube client
context in `innertube.rs`, two count functions in `plays.rs`. Nothing outside `crates/yt` changes; no database, no
`core` type, no PC UI. The phone pins a tag and maps `TrackRelated` into its own view types.

## Decisions (planner, owner asleep)

- **D1 — source: `ANDROID_MUSIC` browse, `WEB_REMIX` as fallback.** Only the Android client sends the version badges
  and «Информация о композиции» (spec, «What the endpoints give»), and the screenshots are that client's page. The
  `MPTRt_` id comes from the `WEB_REMIX` `next` the crate already makes (Android's own `next` is 3 MB). If the Android
  call fails (HTTP error, parse error) or parses to no section, the `WEB_REMIX` browse is parsed with the existing card
  parsers (`home::item`): same lists, no badges, no details, `source = Web`. Both failing → the Android error.
- **D2 — signed out.** The Android request never carries cookies or `Authorization` (an `ANDROID_MUSIC` request signed
  with the web `SAPISIDHASH` is a mismatch YouTube may flag on the account; the page is not personal anyway).
- **D3 — section recognition without titles where possible.** Model kind + the items' `pageType` decide: grid of
  `MUSIC_PAGE_TYPE_PLAYLIST` → playlists; grid of `MUSIC_PAGE_TYPE_ARTIST` → similar artists; grid with a header
  `onTap` to an artist and album items → «more from»; `songDetailModel` → details; `musicDescriptionShelfRenderer` →
  about. Only the two song lists need words (spec edge cases): versions = known title or any badged item, else by order.
- **D4 — UI titles are the app's own** (i18n on the phone), not YouTube's header text: «Другое» (ru) vs «Інші виступи»
  (uk) would read inconsistently. YouTube's header strings are not kept in the domain type, except the «more from»
  strapline (shown in caps as YouTube does, but the phone uses its own string too).
- **D5 — the `ANDROID_MUSIC` client version** is a constant (`7.27.52`, what the capture used). If YouTube refuses it,
  the fallback keeps the page alive; bumping it is a one-line fix in this crate (constitution IV).

## Interfaces

### `crates/yt/src/innertube.rs`

```rust
/// An InnerTube client identity: what goes into `context.client` and the `X-Youtube-Client-*` headers.
pub struct ClientInfo { pub name: &'static str, pub version: &'static str, pub id: &'static str,
                        pub user_agent: Option<&'static str>, pub signed_in: bool, pub extra: &'static [(&'static str, &'static str)] }
pub const WEB_REMIX: ClientInfo;      // today's CLIENT_NAME/CLIENT_VERSION/"67", signed_in: true
pub const ANDROID_MUSIC: ClientInfo;  // "ANDROID_MUSIC", "7.27.52", "21",
                                      // UA "com.google.android.apps.youtube.music/7.27.52 (Linux; U; Android 14) gzip",
                                      // extra: androidSdkVersion 34, osName Android, osVersion 14; signed_in: false
pub fn client_context(client: &ClientInfo, hl: &str, gl: &str) -> Value; // pure, tested
impl InnerTube {
    pub async fn call_as(&self, client: &ClientInfo, endpoint: &str, body: Value) -> Result<Value>;
    pub async fn call(&self, endpoint: &str, body: Value) -> Result<Value> { self.call_as(&WEB_REMIX, endpoint, body).await }
}
```

`call_as` is today's `call` with the client taken from the argument: cookies, `Authorization`, `X-Goog-AuthUser`,
`Origin`/`Referer` and `absorb_answer` (cookie rotation, `generation`) only when `client.signed_in`; the reach hook,
status mapping (401/403 → `Auth`, 429 → `RateLimited`), `read_limited(MAX_JSON_BYTES)` for every client. `call`'s
behaviour is byte-for-byte the same for `WEB_REMIX` (existing tests keep passing).

### `crates/yt/src/plays.rs`

- `is_count_word` learns the uk stem `відтворен` («10 млн відтворень»).
- `pub fn subscriber_count(s: &str) -> Option<u64>` — the same number + multiplier grammar, then a subscriber word: en
  `subscriber(s)`, ru `подписчик*`, uk `підписник*`. «39,1 тыс. подписчиков» → 39 100; «39.1K subscribers» → 39 100.
- `pub fn like_count(s: &str) -> Option<u64>` — the text must contain a like word (en `like`/`likes` as a whole word,
  ru `нравится`, uk `сподобал*`, case-insensitive) and exactly one number (+ multiplier) anywhere in it; that number is
  the count. «Отметок "Нравится": 7,7 тыс.» → 7 700; «Сподобалося 7,7 тис. користувачам» → 7 700; «3.1M likes» →
  3 100 000; «1 like» → 1; two numbers, no number, no like word → `None`.
- Internals: split today's `play_count` into `count_with(s, is_word: fn(&str) -> bool)` (number at the start) and a
  number scanner for `like_count`; one implementation of the number/multiplier grammar.
- The fixture sweep test (`every_count_string_in_the_saved_responses_parses`) must change with the new fixtures (they
  make it fail today: 37 of 315 strings): it checks each « • »-separated segment that contains a count word, and skips
  strings under keys `label`, `subtitleA11yLabel` (spelled-out accessibility text, «10 миллионов просмотров»). The
  sweep also checks `підписник|подписчик|subscriber` segments with `subscriber_count` and `songDetailModel` footers with
  `like_count`.

### `crates/yt/src/related.rs` (new, `pub mod related`)

```rust
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TrackRelated {
    pub similar: Vec<RelatedTrack>,      // «Вам также может понравиться»
    pub playlists: Vec<RelatedPlaylist>, // «Рекомендуемые плейлисты»
    pub versions: Vec<RelatedTrack>,     // «Другие исполнения»
    pub artists: Vec<RelatedArtist>,     // «Похожие исполнители»
    pub more_from: Option<MoreFrom>,     // «Ещё с канала <artist>»
    pub details: Option<SongDetails>,    // «Информация о композиции»
    pub about: Option<AboutArtist>,      // «Об исполнителе»
    pub source: RelatedSource,           // Android (default) | Web
}
pub struct RelatedTrack { pub track: YtTrack, pub subtitle: String, pub badge: Option<VersionBadge>, pub explicit: bool }
pub struct VersionBadge { pub kind: VersionKind, pub text: String }
pub enum VersionKind { Live, Cover, Remix, Other }
pub struct RelatedPlaylist { pub card: YtPlaylistCard, pub subtitle: String, pub views: Option<u64> }
pub struct RelatedArtist { pub card: YtArtistCard, pub subtitle: String, pub subscribers: Option<u64> }
pub struct RelatedAlbum { pub card: YtAlbumCard, pub subtitle: String, pub explicit: bool }
pub struct MoreFrom { pub artist: YtArtistCard, pub albums: Vec<RelatedAlbum> }
pub struct SongDetails {
    pub album: Option<AlbumRef>,     // primaryTitle + thumbnail.onTap browseId; None when either is missing
    pub thumbnail: Option<String>,
    pub line: String,                // secondaryTitle as sent: «Король и Шут – Танец злобного гения»
    pub plays: Option<u64>, pub year: Option<u16>, pub likes: Option<u64>,
    pub subtitle: String, pub footer: String, // raw, for a UI fallback
}
pub struct AboutArtist { pub text: String, pub source: Vec<TextRun> }
pub struct TextRun { pub text: String, pub url: Option<String> }

pub fn related_browse_id(next: &Value) -> Option<String>;          // the MPTRt_ tab
pub fn parse_android(resp: &Value, current: &TrackId) -> TrackRelated;
pub fn parse_web(resp: &Value, current: &TrackId) -> TrackRelated; // source = Web
impl InnerTube { pub async fn related(&self, id: &TrackId) -> Result<TrackRelated>; }
/// The D1 choice, pure: Android if it parsed to something, else Web if it did, else the Android error.
pub fn choose(android: Result<TrackRelated>, web: impl FnOnce() -> Option<Result<TrackRelated>>) -> Result<TrackRelated>;
```

Field rules (Android):

- Song list item: `onTap.innertubeCommand.watchEndpoint.videoId` (fallback `nowPlayingItem.videoId`) → `TrackId`;
  `title`; `subtitle` split on « • »: segments that `play_count` accepts → `plays` (first), the rest joined back → one
  `ArtistRef { id: None, name }` (not split on «,»/«и»/«&»: names like «Би-2 и Prague … Orchestra» stay whole);
  `musicVideoType` → `VideoKind` via the existing `parse::video_kind` mapping (ATV → Audio, OMV/UGC/OFFICIAL_SOURCE_MUSIC
  → Video); `thumbnail.image.sources` → largest URL; `duration_ms: 0` (unknown), `album: None`, `track_no: None`;
  `subcategoryBadge.textContent` → `VersionBadge`; `musicInlineBadges[].iconName` containing `explicit` → `explicit`.
- Grid item: `onTap…browseEndpoint.browseId` + `pageType`; `title`; `subtitle`; thumbnail largest source. Playlist:
  subtitle « • » segments after the first (the kind word «Плейлист»/«Список відтворення»/«Playlist») → `author` = the
  first segment without a digit; the last segment: `play_count` accepts → `views`, `track_count: None`; else
  `parse::leading_number` → `track_count` («629 треков», the owner's screenshot) and `views: None`. The same rule
  overrides `two_row_playlist`'s `track_count` in the web fallback (that parser would read «775 просмотров» as 775
  tracks). Artist: `subscriber_count(subtitle)`. Album: `parse::album_type` on the first segment, `parse::year` on the
  last.
- «More from» header: `title` → artist name, `onTap…browseId` → `ArtistId`, `thumbnail` → avatar.
- Details: `songDetailModel.data` fields as above; `subtitle` « • » segments → `plays` (`play_count`) and `year`
  (`parse::year`); `footer` → `like_count`.
- About: `musicDescriptionShelfRenderer.description.runs`; a run's URL from `navigationEndpoint.urlEndpoint.url` or
  `…webviewEndpoint.url` (trailing «)» trimmed when the URL has no «(»); `text` = the runs before the first linked run,
  cut at the last «\n\n» (what follows that cut, plus all later runs, is `source`); no linked run → all text, no source.

`related(id)`: `call("next", {videoId, isAudioOnly: true})` → `related_browse_id` → `None` → `Ok(default)`; else
`call_as(&ANDROID_MUSIC, "browse", {browseId})` → `parse_android`; `choose(…)` with the web closure doing
`browse(browse_id)` → `parse_web`. Two requests normally, three on fallback. The method does not cache (the phone
caches per session).

## Constitution

- I (performance): one page ≈ 3–8 MB JSON from the Android client (gzip on the wire, `MAX_JSON_BYTES` 20 MB holds); it
  is parsed once and dropped; the phone caches the small domain value.
- III (local-first): online-only page by nature; nothing stored.
- IV (YouTube boundary): all of it in `crates/yt`; the phone sees `TrackRelated`.
- V (simplicity): no dependency; reuses `parse::*`, `home::item`, `plays`.

## Risks

- R1: `ANDROID_MUSIC` is a second client identity. YouTube may stop answering this version or change the Litho models
  (`…Model` names). Mitigation: fallback to `WEB_REMIX` (US1 scenario 4), the probe for a live check, the version is
  one constant.
- R2: the fixtures make the current `plays` sweep test fail until T002 lands; commit them together.
- R3: song lists are recognised partly by title words (D3); a new YouTube wording falls back to order, which is right
  whenever both lists are present.
- R4: track rows from Android have no artist ids and no duration; a consumer that stores them must not overwrite a
  richer stored row (the phone stores nothing, see 027).

## Tests

All offline, on the fixtures or `json!` rows: listed per task in [tasks.md](tasks.md).
