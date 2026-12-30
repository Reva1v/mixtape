//! The YouTube Music home page (`browse FEmusic_home`): carousels of tracks, albums,
//! playlists, artists and mixes. The first page holds a few shelves, the rest come through
//! continuations. Shelf titles are localized (hl=ru), so detection relies only on renderer
//! names, endpoints and id prefixes.

use crate::api::{YtAlbumCard, YtArtistCard, YtPlaylistCard, YtTrack};
use crate::innertube::InnerTube;
use crate::parse::{self, at, find_all, find_first, runs, text};
use crate::tv;
use crate::{Result, YtError};
use mixtape_core::{ArtistRef, PlaylistId, TrackId, tr};
use serde_json::{Value, json};
use std::collections::HashSet;

/// Upper bound on continuation pages of the home feed.
const MAX_HOME_PAGES: usize = 20;

#[derive(Debug, Clone, PartialEq)]
pub enum HomeItem {
    /// A song or a music video (any `VideoKind`: the caller decides what to show).
    Track(YtTrack),
    /// A broadcast on air (a 24/7 radio, a live concert): the card carries YouTube's live badge.
    /// A track as far as ids and names go, but it plays as a stream with no length.
    Live(YtTrack),
    Album(YtAlbumCard),
    Playlist(YtPlaylistCard),
    Artist(YtArtistCard),
    /// An endless radio queue (`RD…`), played through `next` rather than browsed.
    Mix {
        playlist_id: String,
        title: String,
        subtitle: Option<String>,
        thumbnail: Option<String>,
        /// The video the mix starts from, when the card names one.
        seed: Option<TrackId>,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct HomeShelf {
    pub title: String,
    pub items: Vec<HomeItem>,
}

/// One page of the home feed: its shelves and the token for the next page.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct HomePage {
    pub shelves: Vec<HomeShelf>,
    pub continuation: Option<String>,
}

/// A filter chip above the home feed («Релакс», «Энергия»): the feed for a mood is the
/// same browse with the chip's params.
#[derive(Debug, Clone, PartialEq)]
pub struct HomeChip {
    pub title: String,
    pub params: String,
    pub selected: bool,
}

/// The home feed with its chips (they come with the first page only).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct HomeFeed {
    pub chips: Vec<HomeChip>,
    pub shelves: Vec<HomeShelf>,
}

/// The chip cloud of a first page; chips without params (none to browse) are skipped.
pub fn chips(resp: &Value) -> Vec<HomeChip> {
    find_all(resp, "chipCloudChipRenderer")
        .into_iter()
        .filter_map(|c| {
            let params = at(c, &["navigationEndpoint", "browseEndpoint", "params"])?.as_str()?;
            let title = text(c.get("text")).trim().to_owned();
            (!title.is_empty() && !params.is_empty()).then(|| HomeChip {
                title,
                params: params.to_owned(),
                selected: c
                    .get("isSelected")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
            })
        })
        .collect()
}

/// A `browse` response (first page or continuation) → shelves. Shelves without a single
/// recognized item are dropped.
pub fn parse_page(resp: &Value) -> HomePage {
    let Some(section) = find_first(resp, "sectionListRenderer")
        .or_else(|| find_first(resp, "sectionListContinuation"))
    else {
        return HomePage::default();
    };
    let shelves = section
        .get("contents")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(shelf)
        .collect();
    let continuation = section
        .get("continuations")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .find_map(|c| {
            c.get("nextContinuationData")
                .or_else(|| c.get("reloadContinuationData"))?
                .get("continuation")?
                .as_str()
        })
        .map(str::to_owned);
    HomePage {
        shelves,
        continuation,
    }
}

/// A carousel section → shelf; `None` for other sections (chips, tastebuilder) and for
/// carousels left empty after parsing.
pub fn shelf(section: &Value) -> Option<HomeShelf> {
    // A plain list shelf (chart rows) has its title on the renderer itself.
    if let Some(list) = section.get("musicShelfRenderer") {
        let items: Vec<HomeItem> = list
            .get("contents")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(item)
            .collect();
        let title = text(list.get("title")).trim().to_owned();
        return (!items.is_empty()).then_some(HomeShelf { title, items });
    }
    let carousel = section
        .get("musicCarouselShelfRenderer")
        .or_else(|| section.get("musicImmersiveCarouselShelfRenderer"))?;
    let header = carousel.get("header");
    let title = header
        .and_then(|h| at(h, &["musicCarouselShelfBasicHeaderRenderer", "title"]))
        .or_else(|| header.and_then(|h| find_first(h, "title")))
        .map(|t| text(Some(t)))
        .unwrap_or_default()
        .trim()
        .to_owned();
    let items: Vec<HomeItem> = carousel
        .get("contents")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(item)
        .collect();
    (!items.is_empty()).then_some(HomeShelf { title, items })
}

/// One carousel entry: a song row or a card.
pub fn item(entry: &Value) -> Option<HomeItem> {
    if let Some(row) = entry.get("musicResponsiveListItemRenderer") {
        // Quick picks put "Artist • 12 млн прослушиваний" in the second column.
        let mut track = parse::list_item_track(row)?;
        let byline = at(
            row,
            &[
                "flexColumns",
                "1",
                "musicResponsiveListItemFlexColumnRenderer",
                "text",
            ],
        );
        track.artists = artist_segment(runs(byline));
        return Some(track_item(track, row));
    }
    let card = entry.get("musicTwoRowItemRenderer")?;
    let nav = card.get("navigationEndpoint")?;
    // A card with a video is a song, even when it plays inside its radio (`RDAMVM…`).
    if let Some(watch) = nav.get("watchEndpoint") {
        let playlist = watch.get("playlistId").and_then(Value::as_str);
        return match (watch.get("videoId").and_then(Value::as_str), playlist) {
            (Some(video), _) => two_row_track(card, video).map(|t| track_item(t, card)),
            (None, Some(pl)) if pl.starts_with("RD") => Some(mix(card, pl, None)),
            _ => None,
        };
    }
    if let Some(pl) = at(nav, &["watchPlaylistEndpoint", "playlistId"]).and_then(Value::as_str) {
        return Some(if pl.starts_with("RD") && !pl.starts_with("RDCLAK") {
            mix(card, pl, None)
        } else {
            HomeItem::Playlist(playlist_card(card, &format!("VL{pl}"))?)
        });
    }
    let id = parse::browse_id(card)?;
    if id.starts_with("MPRE") {
        parse::two_row_album(card).map(HomeItem::Album)
    } else if id.starts_with("UC") {
        parse::two_row_artist(card).map(HomeItem::Artist)
    } else if id.starts_with("VLRD") && !id.starts_with("VLRDCLAK") {
        Some(mix(card, &id[2..], None))
    } else if id.starts_with("VL") {
        parse::two_row_playlist(card).map(HomeItem::Playlist)
    } else if id.starts_with("PL") || id.starts_with("RDCLAK") || id.starts_with("OLAK") {
        playlist_card(card, &format!("VL{id}")).map(HomeItem::Playlist)
    } else {
        None
    }
}

/// A card with a video is a track, or a broadcast when it carries the live badge.
fn track_item(track: YtTrack, card: &Value) -> HomeItem {
    if has_live_badge(card) {
        HomeItem::Live(track)
    } else {
        HomeItem::Track(track)
    }
}

/// Whether a card carries YouTube's live badge: a `liveBadgeRenderer` (search rows and cards),
/// a badge with `style == "BADGE_STYLE_TYPE_LIVE_NOW"` or an icon `LIVE`, anywhere inside it.
/// Looked up by renderer and style names, not by the localized badge text.
pub(crate) fn has_live_badge(v: &Value) -> bool {
    match v {
        Value::Object(o) => o.iter().any(|(k, x)| {
            k == "liveBadgeRenderer"
                || (k == "style" && x.as_str() == Some("BADGE_STYLE_TYPE_LIVE_NOW"))
                || (k == "iconType" && x.as_str() == Some("LIVE"))
                || has_live_badge(x)
        }),
        Value::Array(a) => a.iter().any(has_live_badge),
        _ => false,
    }
}

/// A playlist card whose endpoint lacks the `VL` browse id: parse it as if it had one.
fn playlist_card(card: &Value, browse_id: &str) -> Option<YtPlaylistCard> {
    let mut p = parse::two_row_playlist(card).or_else(|| {
        let mut fake = card.clone();
        fake["navigationEndpoint"] = serde_json::json!({"browseEndpoint": {"browseId": browse_id}});
        if let Some(run) = fake
            .pointer_mut("/title/runs/0")
            .and_then(Value::as_object_mut)
        {
            run.remove("navigationEndpoint");
        }
        parse::two_row_playlist(&fake)
    })?;
    if !p.id.as_str().starts_with("VL") {
        p.id = PlaylistId::new(browse_id);
    }
    Some(p)
}

fn mix(card: &Value, playlist_id: &str, seed: Option<&str>) -> HomeItem {
    let subtitle = text(card.get("subtitle")).trim().to_owned();
    HomeItem::Mix {
        playlist_id: playlist_id.to_owned(),
        title: text(card.get("title")).trim().to_owned(),
        subtitle: (!subtitle.is_empty()).then_some(subtitle),
        thumbnail: card.get("thumbnailRenderer").and_then(parse::thumbnail),
        seed: seed.map(TrackId::new),
    }
}

/// Artists from a byline of " • "-separated parts, in any language: "Композиция • Artist",
/// "Artist и Artist • 53 млн просмотров". The part with a linked artist wins, else the first.
fn artist_segment(byline: &[Value]) -> Vec<ArtistRef> {
    let is_dot = |r: &Value| r.get("text").and_then(Value::as_str).map(str::trim) == Some("•");
    let mut parts = byline.split(|r| is_dot(r)).filter(|p| !p.is_empty());
    let first = parts.clone().next().unwrap_or(&[]);
    let linked = parts.find(|p| {
        p.iter().any(|r| {
            matches!(
                parse::page_type(r),
                Some("MUSIC_PAGE_TYPE_ARTIST" | "MUSIC_PAGE_TYPE_USER_CHANNEL")
            )
        })
    });
    parse::artists_from_runs(linked.unwrap_or(first))
}

/// A song or video card ("Послушать ещё раз", "Видеоклипы для вас").
fn two_row_track(card: &Value, video_id: &str) -> Option<YtTrack> {
    Some(YtTrack {
        id: TrackId::new(video_id),
        title: text(card.get("title")).trim().to_owned(),
        artists: artist_segment(runs(card.get("subtitle"))),
        album: None,
        duration_ms: 0,
        thumbnail: card.get("thumbnailRenderer").and_then(parse::thumbnail),
        kind: parse::video_kind(card.get("navigationEndpoint")?),
        track_no: None,
        plays: None,
    })
}

/// A mood or genre tile of `FEmusic_moods_and_genres`: opens
/// `FEmusic_moods_and_genres_category` with its params.
#[derive(Debug, Clone, PartialEq)]
pub struct Category {
    pub title: String,
    pub params: String,
    /// The tile's accent (`solid.leftStripeColor`, ARGB), the stripe on its left in YouTube Music.
    pub color: Option<u32>,
}

/// A titled group of tiles («Настроения и события», «Жанры»).
#[derive(Debug, Clone, PartialEq)]
pub struct CategoryGroup {
    pub title: String,
    pub items: Vec<Category>,
}

/// The tile grids of the moods-and-genres page; tiles without params are skipped.
pub fn categories(resp: &Value) -> Vec<CategoryGroup> {
    find_all(resp, "gridRenderer")
        .into_iter()
        .filter_map(|grid| {
            let title = grid
                .get("header")
                .and_then(|h| find_first(h, "title"))
                .map(|t| text(Some(t)))
                .unwrap_or_default()
                .trim()
                .to_owned();
            let items: Vec<Category> = grid
                .get("items")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(|i| {
                    let b = i.get("musicNavigationButtonRenderer")?;
                    let params = at(b, &["clickCommand", "browseEndpoint", "params"])?.as_str()?;
                    let title = text(b.get("buttonText")).trim().to_owned();
                    let color = at(b, &["solid", "leftStripeColor"]).and_then(stripe_color);
                    (!title.is_empty()).then(|| Category {
                        title,
                        params: params.to_owned(),
                        color,
                    })
                })
                .collect();
            (!items.is_empty()).then_some(CategoryGroup { title, items })
        })
        .collect()
}

/// An ARGB colour as InnerTube writes it: a number, now and then a numeric string.
fn stripe_color(v: &Value) -> Option<u32> {
    let n = v
        .as_u64()
        .or_else(|| v.as_i64().map(|n| n as u32 as u64))
        .or_else(|| v.as_str()?.parse().ok())?;
    u32::try_from(n).ok()
}

impl InnerTube {
    /// Shelves of any browse page built like the home feed (charts, new releases, a mood
    /// category), following continuations up to `max_shelves`.
    pub async fn browse_shelves(
        &self,
        browse_id: &str,
        params: Option<&str>,
        max_shelves: usize,
    ) -> Result<Vec<HomeShelf>> {
        let first = match params {
            Some(p) => self.browse_params(browse_id, p).await?,
            None => self.browse(browse_id).await?,
        };
        let mut page = parse_page(&first);
        let mut shelves = std::mem::take(&mut page.shelves);
        let mut pages = 1;
        while shelves.len() < max_shelves
            && pages < MAX_HOME_PAGES
            && let Some(token) = page.continuation.take()
        {
            page = parse_page(&self.browse_continuation(&token).await?);
            shelves.append(&mut page.shelves);
            pages += 1;
        }
        shelves.truncate(max_shelves);
        Ok(shelves)
    }

    /// The tiles of `FEmusic_moods_and_genres`.
    pub async fn mood_categories(&self) -> Result<Vec<CategoryGroup>> {
        Ok(categories(&self.browse("FEmusic_moods_and_genres").await?))
    }

    /// The personal shelves of a Google session (`FEtopics_music`, the TV's), with album and
    /// artists filled in. None at all is not an error: the app has shelves of its own.
    async fn tv_home(&self, max_shelves: usize) -> Result<Vec<HomeShelf>> {
        let first = self.browse_signed_in("FEtopics_music").await?;
        let (sections, mut token) =
            tv::first_list(&first, "sectionListRenderer").unwrap_or_default();
        let mut shelves: Vec<HomeShelf> = sections.iter().filter_map(tv::shelf).collect();
        let mut asked = HashSet::new();
        while shelves.len() < max_shelves
            && asked.len() + 1 < MAX_HOME_PAGES
            && let Some(t) = token.take()
            && asked.insert(t.clone())
        {
            let page = self.call_tv("browse", json!({ "continuation": t })).await?;
            let (sections, next) = tv::next_list(&page)
                .ok_or_else(|| YtError::Parse("browse: a continuation without a list".into()))?;
            shelves.extend(sections.iter().filter_map(tv::shelf));
            token = next;
        }
        shelves.truncate(max_shelves);
        self.fill_tracks(shelves).await
    }

    /// [`Self::with_details`] over the songs of every shelf at once.
    async fn fill_tracks(&self, mut shelves: Vec<HomeShelf>) -> Result<Vec<HomeShelf>> {
        fn songs(shelves: &mut [HomeShelf]) -> impl Iterator<Item = &mut YtTrack> {
            shelves
                .iter_mut()
                .flat_map(|s| &mut s.items)
                .filter_map(|i| match i {
                    HomeItem::Track(t) | HomeItem::Live(t) => Some(t),
                    _ => None,
                })
        }
        let rows: Vec<YtTrack> = songs(&mut shelves).map(|t| t.clone()).collect();
        let filled = self.with_details(rows).await?;
        for (song, full) in songs(&mut shelves).zip(filled) {
            *song = full;
        }
        Ok(shelves)
    }

    /// `browse FEmusic_home`, then its continuations until `max_shelves` shelves are
    /// collected or the feed ends.
    pub async fn home(&self, max_shelves: usize) -> Result<Vec<HomeShelf>> {
        Ok(self.home_feed(None, max_shelves).await?.shelves)
    }

    /// The home feed and its chips; with `chip` (a chip's params) the feed for that mood.
    /// A Google session's home is its own shelves and no chips; a mood is catalogue.
    pub async fn home_feed(&self, chip: Option<&str>, max_shelves: usize) -> Result<HomeFeed> {
        if chip.is_none() && self.is_google() {
            let shelves = self.tv_home(max_shelves).await?;
            return Ok(HomeFeed {
                chips: Vec::new(),
                shelves,
            });
        }
        let first = match chip {
            Some(params) => self.browse_params("FEmusic_home", params).await?,
            None => self.browse("FEmusic_home").await?,
        };
        let chips = chips(&first);
        let mut page = parse_page(&first);
        let mut shelves = std::mem::take(&mut page.shelves);
        let mut pages = 1;
        while shelves.len() < max_shelves
            && pages < MAX_HOME_PAGES
            && let Some(token) = page.continuation.take()
        {
            page = parse_page(&self.browse_continuation(&token).await?);
            shelves.append(&mut page.shelves);
            pages += 1;
        }
        shelves.truncate(max_shelves);
        if shelves.is_empty() && max_shelves > 0 {
            return Err(YtError::Parse(
                tr(
                    "the home page has no shelves",
                    "на головній немає жодної добірки",
                    "на главной нет ни одной подборки",
                )
                .into(),
            ));
        }
        Ok(HomeFeed { chips, shelves })
    }
}

#[cfg(test)]
mod google_tests {
    use super::*;
    use crate::google::GoogleSession;
    use crate::queue::made_up as queue;
    use crate::test_server::{Seen, Server, serve};
    use crate::tv::made_up::*;

    async fn account(tv: impl Fn(&Seen) -> Value + Send + Sync + 'static) -> (Server, InnerTube) {
        let server = serve(move |r| {
            let body = if r.path.contains("/music/get_queue") {
                queue::answer(&r.json())
            } else {
                tv(r)
            };
            (200, body.to_string())
        })
        .await;
        let mut yt = InnerTube::new("en", "US").unwrap();
        yt.set_hosts(&server.base);
        yt.set_google(Some(GoogleSession {
            refresh: "r".into(),
            access: "a".into(),
            expires_at: u64::MAX,
        }));
        (server, yt)
    }

    fn feed(r: &Seen) -> Value {
        match r.json()["continuation"].as_str() {
            None => home_page(
                &[shelf_of("First", &[song_tile("a", "A", "x")])],
                Some("p2"),
            ),
            Some("p2") => home_next(&[shelf_of("Empty", &[])], Some("p3")),
            _ => home_next(
                &[shelf_of(
                    "Last",
                    &[song_tile("b", "B", "x"), song_tile("unknown1", "U", "x")],
                )],
                Some("p2"),
            ),
        }
    }

    #[tokio::test]
    async fn the_personal_shelves_with_details() {
        let (server, yt) = account(feed).await;
        let got = yt.home_feed(None, 10).await.unwrap();
        assert!(got.chips.is_empty());
        let titles: Vec<&str> = got.shelves.iter().map(|s| s.title.as_str()).collect();
        assert_eq!(titles, ["First", "Last"]);
        let tracks: Vec<&YtTrack> = got
            .shelves
            .iter()
            .flat_map(|s| &s.items)
            .filter_map(|i| match i {
                HomeItem::Track(t) => Some(t),
                _ => None,
            })
            .collect();
        assert_eq!(
            tracks[0].artists[0].id.as_ref().unwrap().as_str(),
            "UClinked"
        );
        assert_eq!(tracks[1].id.as_str(), "b");
        assert!(tracks[1].album.is_some());
        assert_eq!(tracks[2].artists[0].name, "x");
        let seen = server.seen();
        assert_eq!(seen[0].json()["browseId"], "FEtopics_music");
        assert_eq!(
            seen.iter().filter(|r| r.path.contains("get_queue")).count(),
            1
        );
        assert_eq!(seen.len(), 4, "three pages and one details request");
    }

    #[tokio::test]
    async fn no_more_pages_than_the_shelves_asked_for() {
        let (server, yt) = account(feed).await;
        assert_eq!(yt.home(1).await.unwrap().len(), 1);
        assert_eq!(server.seen().len(), 2, "one page and its details");
    }

    #[tokio::test]
    async fn no_personal_shelf_is_an_empty_home_not_an_error() {
        let (server, yt) = account(|_| home_page(&[], None)).await;
        assert!(yt.home(8).await.unwrap().is_empty());
        assert_eq!(server.seen().len(), 1);
    }

    #[tokio::test]
    async fn a_mood_is_the_web_feed_without_the_account() {
        let (server, yt) = account(|_| json!({})).await;
        let _ = yt.home_feed(Some("mood"), 4).await;
        let seen = server.seen();
        assert_eq!(seen[0].header("authorization"), None);
        assert_eq!(seen[0].json()["browseId"], "FEmusic_home");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::VideoKind;
    use crate::parse::find_all;
    use serde_json::json;

    fn fixture(name: &str) -> Value {
        let path = format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"));
        serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
    }

    fn kinds(shelf: &HomeShelf) -> Vec<&'static str> {
        let mut out: Vec<&str> = shelf
            .items
            .iter()
            .map(|i| match i {
                HomeItem::Track(t) if t.kind == VideoKind::Audio => "track",
                HomeItem::Track(_) => "video",
                HomeItem::Live(_) => "live",
                HomeItem::Album(_) => "album",
                HomeItem::Playlist(_) => "playlist",
                HomeItem::Artist(_) => "artist",
                HomeItem::Mix { .. } => "mix",
            })
            .collect();
        out.sort();
        out.dedup();
        out
    }

    fn raw_items(resp: &Value) -> usize {
        find_all(resp, "musicTwoRowItemRenderer").len()
            + find_all(resp, "musicResponsiveListItemRenderer").len()
    }

    fn shelf<'a>(page: &'a HomePage, title: &str) -> &'a HomeShelf {
        let titles: Vec<&str> = page.shelves.iter().map(|s| s.title.as_str()).collect();
        page.shelves
            .iter()
            .find(|s| s.title == title)
            .unwrap_or_else(|| panic!("no «{title}» in {titles:?}"))
    }

    #[test]
    fn list_shelves_and_category_tiles() {
        let list = json!({ "musicShelfRenderer": {
            "title": { "runs": [{ "text": "Топ" }] },
            "contents": [{ "musicResponsiveListItemRenderer": {
                "flexColumns": [
                    { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{
                        "text": "Song", "navigationEndpoint": { "watchEndpoint": { "videoId": "vid00000001",
                        "watchEndpointMusicSupportedConfigs": { "watchEndpointMusicConfig": { "musicVideoType": "MUSIC_VIDEO_TYPE_ATV" } } } } }] } } },
                    { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "Artist" }] } } }
                ]
            } }]
        } });
        let got = super::shelf(&list).expect("a list shelf");
        assert_eq!(got.title, "Топ");
        assert_eq!(got.items.len(), 1);

        let page = json!({ "contents": [{ "gridRenderer": {
            "header": { "gridHeaderRenderer": { "title": { "runs": [{ "text": "Жанры" }] } } },
            "items": [
                { "musicNavigationButtonRenderer": { "buttonText": { "runs": [{ "text": "Рок" }] },
                  "solid": { "leftStripeColor": 4294901760_u64 },
                  "clickCommand": { "browseEndpoint": { "browseId": "FEmusic_moods_and_genres_category", "params": "ggMProck" } } } },
                { "musicNavigationButtonRenderer": { "buttonText": { "runs": [{ "text": "Джаз" }] },
                  "solid": { "leftStripeColor": "4278255360" },
                  "clickCommand": { "browseEndpoint": { "params": "ggMPjazz" } } } },
                { "musicNavigationButtonRenderer": { "buttonText": { "runs": [{ "text": "Блюз" }] },
                  "clickCommand": { "browseEndpoint": { "params": "ggMPblues" } } } },
                { "musicNavigationButtonRenderer": { "buttonText": { "runs": [{ "text": "Пусто" }] } } }
            ]
        } }] });
        let tile = |title: &str, params: &str, color| Category {
            title: title.into(),
            params: params.into(),
            color,
        };
        assert_eq!(
            categories(&page),
            vec![CategoryGroup {
                title: "Жанры".into(),
                items: vec![
                    tile("Рок", "ggMProck", Some(0xFFFF_0000)),
                    tile("Джаз", "ggMPjazz", Some(0xFF00_FF00)),
                    tile("Блюз", "ggMPblues", None),
                ],
            }]
        );
    }

    #[test]
    fn a_card_with_the_live_badge_is_a_live_item_and_its_neighbour_stays_a_track() {
        let page = parse_page(&fixture("browse_home_live.json"));
        let items: Vec<&HomeItem> = page.shelves.iter().flat_map(|s| s.items.iter()).collect();
        let live: Vec<&YtTrack> = items
            .iter()
            .filter_map(|i| {
                if let HomeItem::Live(t) = i {
                    Some(t)
                } else {
                    None
                }
            })
            .collect();
        assert_eq!(live.len(), 1, "{items:?}");
        assert_eq!(live[0].id.as_str(), "rFZHOHl-L8A");
        assert_eq!(live[0].duration_ms, 0);
        assert!(
            items.iter().any(|i| matches!(i, HomeItem::Track(_))),
            "the plain card stays a track"
        );
    }

    #[test]
    fn the_plain_home_fixture_has_no_live_item() {
        let page = parse_page(&fixture("browse_home.json"));
        assert!(
            page.shelves
                .iter()
                .flat_map(|s| &s.items)
                .all(|i| !matches!(i, HomeItem::Live(_)))
        );
    }

    #[test]
    fn every_known_live_marker_counts_and_the_localized_text_does_not() {
        let card = |extra: Value| {
            let mut c = json!({ "musicTwoRowItemRenderer": {
                "title": { "runs": [{ "text": "Радио" }] },
                "subtitle": { "runs": [{ "text": "Live" }] },
                "navigationEndpoint": { "watchEndpoint": { "videoId": "vid00000001",
                    "watchEndpointMusicSupportedConfigs": { "watchEndpointMusicConfig": { "musicVideoType": "MUSIC_VIDEO_TYPE_ATV" } } } }
            } });
            c["musicTwoRowItemRenderer"]["subtitleBadges"] = extra;
            c
        };
        let live = |c: &Value| matches!(item(c), Some(HomeItem::Live(_)));
        assert!(live(&card(
            json!([{ "liveBadgeRenderer": { "label": { "runs": [{ "text": "В эфире" }] } } }])
        )));
        assert!(live(&card(
            json!([{ "musicInlineBadgeRenderer": { "style": "BADGE_STYLE_TYPE_LIVE_NOW" } }])
        )));
        assert!(live(&card(
            json!([{ "musicInlineBadgeRenderer": { "icon": { "iconType": "LIVE" } } }])
        )));
        // Text alone (even the word "Live" in the subtitle) is not the badge; an explicit-content badge is not either.
        assert!(!live(&card(json!([]))));
        assert!(!live(&card(
            json!([{ "musicInlineBadgeRenderer": { "icon": { "iconType": "MUSIC_EXPLICIT_BADGE" } } }])
        )));
        // A song row in a list shelf (search-like) with the badge.
        let row = json!({ "musicResponsiveListItemRenderer": {
            "badges": [{ "liveBadgeRenderer": { "label": { "runs": [{ "text": "Live" }] } } }],
            "flexColumns": [
                { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{
                    "text": "Radio", "navigationEndpoint": { "watchEndpoint": { "videoId": "vid00000002",
                    "watchEndpointMusicSupportedConfigs": { "watchEndpointMusicConfig": { "musicVideoType": "MUSIC_VIDEO_TYPE_ATV" } } } } }] } } },
                { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "Channel" }] } } }
            ]
        } });
        assert!(live(&row));
    }

    #[test]
    fn chips_carry_their_params() {
        let page = json!({ "header": { "chipCloudRenderer": { "chips": [
            { "chipCloudChipRenderer": {
                "text": { "runs": [{ "text": "Релакс" }] },
                "navigationEndpoint": { "browseEndpoint": { "browseId": "FEmusic_home", "params": "ggMPOg1" } },
                "isSelected": true
            } },
            { "chipCloudChipRenderer": {
                "text": { "runs": [{ "text": "Энергия" }] },
                "navigationEndpoint": { "browseEndpoint": { "browseId": "FEmusic_home", "params": "ggMPOg2" } }
            } },
            { "chipCloudChipRenderer": {
                "text": { "runs": [{ "text": "Без параметров" }] },
                "navigationEndpoint": { "browseEndpoint": { "browseId": "FEmusic_home" } }
            } }
        ] } } });
        let got = chips(&page);
        assert_eq!(
            got,
            vec![
                HomeChip {
                    title: "Релакс".into(),
                    params: "ggMPOg1".into(),
                    selected: true
                },
                HomeChip {
                    title: "Энергия".into(),
                    params: "ggMPOg2".into(),
                    selected: false
                },
            ]
        );
        // The sanitized fixture's chips have no params: nothing to browse, nothing shown.
        assert!(chips(&fixture("browse_home.json")).is_empty());
    }

    #[test]
    fn first_page() {
        let raw = fixture("browse_home.json");
        let page = parse_page(&raw);
        let titles: Vec<&str> = page.shelves.iter().map(|s| s.title.as_str()).collect();
        assert_eq!(titles, ["Shelf 1", "Shelf 2", "Shelf 3"]);
        assert!(page.continuation.is_some());
        let parsed: usize = page.shelves.iter().map(|s| s.items.len()).sum();
        assert_eq!(parsed, raw_items(&raw), "every card is recognized");

        // Songs played inside their radio (`RDAMVM…`) are tracks, not mixes.
        let again = shelf(&page, "Shelf 1");
        assert_eq!(kinds(again), ["playlist", "track", "video"]);
        let HomeItem::Track(song) = &again.items[0] else {
            panic!("{:?}", again.items[0])
        };
        assert_eq!(song.kind, VideoKind::Audio);
        assert_eq!(song.id.as_str(), "v0000000001");
        assert!(song.title.starts_with("Title "), "{}", song.title);
        // "Композиция • Artist 1": the type label is not an artist.
        assert_eq!(song.artists.len(), 1);
        assert!(
            song.artists[0].name.starts_with("Artist "),
            "{:?}",
            song.artists
        );
        let artist_id = song.artists[0].id.as_ref().map(|a| a.as_str());
        assert!(
            artist_id.is_some_and(|a| a.starts_with("UCsyn")),
            "{:?}",
            song.artists
        );
        assert!(song.thumbnail.is_some());
        let liked = again.items.iter().find_map(|i| match i {
            HomeItem::Playlist(p) => Some(p),
            _ => None,
        });
        assert_eq!(liked.unwrap().id.as_str(), "VLLM");

        let all: Vec<&HomeItem> = page.shelves.iter().flat_map(|s| &s.items).collect();
        assert!(
            all.iter()
                .any(|i| matches!(i, HomeItem::Artist(a) if a.id.as_str().starts_with("UC")))
        );
        for i in all {
            if let HomeItem::Playlist(p) = i {
                assert!(
                    p.id.as_str().starts_with("VL") && !p.title.is_empty(),
                    "{p:?}"
                );
            }
        }
    }

    #[test]
    fn continuation_with_mixes() {
        let raw = fixture("browse_home_more.json");
        let page = parse_page(&raw);
        let titles: Vec<&str> = page.shelves.iter().map(|s| s.title.as_str()).collect();
        assert_eq!(titles, ["Shelf 4", "Shelf 5", "Shelf 6"]);
        assert!(page.continuation.is_some());
        let parsed: usize = page.shelves.iter().map(|s| s.items.len()).sum();
        assert_eq!(parsed, raw_items(&raw));
        let mixes: Vec<&HomeItem> = page
            .shelves
            .iter()
            .flat_map(|s| &s.items)
            .filter(|i| matches!(i, HomeItem::Mix { .. }))
            .collect();
        assert!(!mixes.is_empty());
        for m in mixes {
            let HomeItem::Mix {
                playlist_id,
                title,
                subtitle,
                thumbnail,
                seed,
            } = m
            else {
                unreachable!()
            };
            assert!(playlist_id.starts_with("RDTMAK5uy_syn"), "{playlist_id}");
            assert!(title.starts_with("Playlist "), "{title}");
            assert!(subtitle.is_some() && thumbnail.is_some());
            assert!(seed.is_none());
        }
        // Videos keep their kind: the caller decides whether to show them.
        let videos = page
            .shelves
            .iter()
            .flat_map(|s| &s.items)
            .filter(|i| matches!(i, HomeItem::Track(t) if t.kind == VideoKind::Video));
        assert!(videos.count() > 0);
    }

    #[test]
    fn quick_picks_rows() {
        let raw = fixture("browse_home_rows.json");
        let page = parse_page(&raw);
        let titles: Vec<&str> = page.shelves.iter().map(|s| s.title.as_str()).collect();
        assert_eq!(titles, ["Shelf 7", "Shelf 8", "Shelf 9"]);
        assert!(page.continuation.is_some());
        let parsed: usize = page.shelves.iter().map(|s| s.items.len()).sum();
        assert_eq!(parsed, raw_items(&raw));
        let rows = page
            .shelves
            .iter()
            .find(|s| kinds(s) == ["track"] && s.items.len() >= 10)
            .expect("a shelf of song rows");
        for i in &rows.items {
            let HomeItem::Track(t) = i else {
                unreachable!()
            };
            assert!(t.id.as_str().len() == 11 && t.id.as_str().starts_with('v'));
            assert!(t.title.starts_with("Track "), "{t:?}");
            // "Artist 5 • 12 млн прослушиваний": the play count is not an artist.
            assert!(!t.artists.is_empty(), "{t:?}");
            assert!(
                t.artists
                    .iter()
                    .all(|a| a.id.is_some() && a.name.starts_with("Artist ")),
                "{t:?}"
            );
            let album = t.album.as_ref().map(|a| a.id.as_str());
            assert!(album.is_some_and(|a| a.starts_with("MPREb_syn")), "{t:?}");
        }
        let clips = shelf(&page, "Shelf 7");
        assert_eq!(kinds(clips), ["video"]);
    }

    #[test]
    fn mix_and_playlist_ids() {
        let card = |nav: Value| {
            json!({"musicTwoRowItemRenderer": {
                "title": {"runs": [{"text": "Мой микс 1"}]},
                "subtitle": {"runs": [{"text": "A, B, C"}]},
                "navigationEndpoint": nav}})
        };
        let browse = |id: &str| card(json!({"browseEndpoint": {"browseId": id}}));
        let mix_id = |i: Option<HomeItem>| match i {
            Some(HomeItem::Mix { playlist_id, .. }) => playlist_id,
            other => panic!("{other:?}"),
        };
        assert_eq!(mix_id(item(&browse("VLRDTMAK5uy_x"))), "RDTMAK5uy_x");
        let watch = card(json!({"watchPlaylistEndpoint": {"playlistId": "RDTMAK5uy_y"}}));
        assert_eq!(mix_id(item(&watch)), "RDTMAK5uy_y");
        let bare = card(json!({"watchEndpoint": {"playlistId": "RDEMabc"}}));
        assert_eq!(mix_id(item(&bare)), "RDEMabc");

        for (id, want) in [
            ("VLRDCLAK5uy_z", "VLRDCLAK5uy_z"),
            ("RDCLAK5uy_z", "VLRDCLAK5uy_z"),
            ("PLabc", "VLPLabc"),
        ] {
            match item(&browse(id)) {
                Some(HomeItem::Playlist(p)) => assert_eq!(p.id.as_str(), want),
                other => panic!("{id}: {other:?}"),
            }
        }
        let curated = card(json!({"watchPlaylistEndpoint": {"playlistId": "RDCLAK5uy_q"}}));
        assert!(
            matches!(item(&curated), Some(HomeItem::Playlist(p)) if p.id.as_str() == "VLRDCLAK5uy_q")
        );
        assert!(item(&browse("FEmusic_moods_and_genres")).is_none());
    }

    #[test]
    fn skips_empty_and_foreign_sections() {
        let resp = json!({"contents": {"sectionListRenderer": {"contents": [
            {"musicCarouselShelfRenderer": {
                "header": {"musicCarouselShelfBasicHeaderRenderer": {"title": {"runs": [{"text": "Пусто"}]}}},
                "contents": [{"musicTwoRowItemRenderer": {"title": {"runs": [{"text": "?"}]},
                    "navigationEndpoint": {"browseEndpoint": {"browseId": "FEmusic_x"}}}}]}},
            {"musicTastebuilderShelfRenderer": {}},
        ]}}});
        let page = parse_page(&resp);
        assert!(page.shelves.is_empty());
        assert!(page.continuation.is_none());
        assert_eq!(parse_page(&json!({})), HomePage::default());
    }
}
