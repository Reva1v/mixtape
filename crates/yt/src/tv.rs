//! Readers of the TV app's answers (`TVHTML5`), the only ones a Google sign-in gives the
//! account in: a list is rows of `tileRenderer`, a page continues with
//! `nextContinuationData`. The answers follow `hl`, so nothing is told by its words: only by
//! `contentType`, id prefixes, renderer names and `musicVideoType`. A broken tile is skipped.

use crate::api::{YtAlbumCard, YtArtistCard, YtPlaylistCard, YtTrack};
use crate::home::{HomeItem, HomeShelf, has_live_badge};
use crate::parse::{self, at, find_all, find_first, text};
use crate::plays::play_count;
use mixtape_core::{AlbumId, ArtistId, ArtistRef, PlaylistId, TrackId};
use serde_json::Value;

/// A followed artist as the TV lists them: by the artist's mix, without the channel id.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArtistMix {
    /// `RDEM…`.
    pub playlist_id: String,
    pub name: String,
    pub thumbnail: Option<String>,
}

/// The items of the list `key` on a first page, plus the token for the next one; `None` when
/// the page has no such list.
pub fn first_list<'a>(page: &'a Value, key: &str) -> Option<(&'a [Value], Option<String>)> {
    find_first(page, key).map(list)
}

/// The same from the answer to a continuation; `None` when it is not one.
pub fn next_list(resp: &Value) -> Option<(&[Value], Option<String>)> {
    let next = resp.get("continuationContents")?.as_object()?;
    next.values().next().map(list)
}

fn list(renderer: &Value) -> (&[Value], Option<String>) {
    let items = renderer
        .get("contents")
        .or_else(|| renderer.get("items"))
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let token = renderer
        .get("continuations")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .find_map(|c| c.pointer("/nextContinuationData/continuation")?.as_str())
        .map(str::to_owned);
    (items, token)
}

/// The tiles among the items of a list.
pub fn tiles(items: &[Value]) -> impl Iterator<Item = &Value> {
    items.iter().filter_map(|i| i.get("tileRenderer"))
}

#[derive(PartialEq)]
enum Kind {
    Video,
    Playlist,
    Channel,
}

fn kind(tile: &Value) -> Option<Kind> {
    let kind = tile.get("contentType")?.as_str()?;
    match kind.rsplit('_').next()? {
        "VIDEO" => Some(Kind::Video),
        "PLAYLIST" => Some(Kind::Playlist),
        "CHANNEL" => Some(Kind::Channel),
        _ => None,
    }
}

fn content_id(tile: &Value) -> Option<&str> {
    tile.get("contentId")?.as_str().filter(|s| !s.is_empty())
}

fn title(tile: &Value) -> String {
    text(at(tile, &["metadata", "tileMetadataRenderer", "title"]))
}

/// The text of each line under the title.
fn lines(tile: &Value) -> Vec<String> {
    at(tile, &["metadata", "tileMetadataRenderer", "lines"])
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .map(line)
        .collect()
}

fn line(line: &Value) -> String {
    find_all(line, "lineItemRenderer")
        .into_iter()
        .map(|i| text(i.get("text")))
        .collect()
}

/// A line's parts between the bullets.
fn parts(line: &str) -> impl Iterator<Item = &str> {
    line.split('•').map(str::trim).filter(|p| !p.is_empty())
}

fn thumbnail(tile: &Value) -> Option<String> {
    tile.get("header").and_then(parse::thumbnail)
}

/// The names of a line as one artist without a link: the TV gives no ids, and splitting by
/// commas would cut names that have them. `queue` fills the real ones in.
fn unlinked(name: Option<&String>) -> Vec<ArtistRef> {
    name.map(|n| n.trim())
        .filter(|n| !n.is_empty())
        .map(|n| ArtistRef {
            id: None,
            name: n.to_owned(),
        })
        .into_iter()
        .collect()
}

/// The browse ids the tile's long-press menu leads to.
fn menu_ids(tile: &Value) -> impl Iterator<Item = &str> {
    tile.get("onLongPressCommand")
        .map(|m| find_all(m, "browseId"))
        .unwrap_or_default()
        .into_iter()
        .filter_map(Value::as_str)
}

/// A song or a music video. The TV row has no album and no artist link.
pub fn song(tile: &Value) -> Option<YtTrack> {
    if kind(tile)? != Kind::Video {
        return None;
    }
    let lines = lines(tile);
    let length = tile
        .get("header")
        .and_then(|h| find_first(h, "thumbnailOverlayTimeStatusRenderer"))
        .map(|o| text(o.get("text")))
        .unwrap_or_default();
    Some(YtTrack {
        id: TrackId::new(content_id(tile)?),
        title: title(tile),
        artists: unlinked(lines.first()),
        album: None,
        duration_ms: parse::duration_ms(&length).unwrap_or(0),
        thumbnail: thumbnail(tile),
        kind: parse::video_kind(tile),
        track_no: None,
        plays: lines
            .iter()
            .skip(1)
            .flat_map(|l| parts(l))
            .find_map(play_count),
    })
}

/// A saved album: its `MPREb_…` page is in the long-press menu (the tile's own id is the
/// album's audio playlist).
pub fn album(tile: &Value) -> Option<YtAlbumCard> {
    if kind(tile)? != Kind::Playlist {
        return None;
    }
    let id = menu_ids(tile).find(|id| id.starts_with("MPRE"))?;
    let lines = lines(tile);
    // «Album • 2020» under the artist.
    let about = lines.get(1).map(String::as_str).unwrap_or_default();
    Some(YtAlbumCard {
        id: AlbumId::new(id),
        title: title(tile),
        artists: unlinked(lines.first()),
        year: parse::year(about),
        album_type: parts(about).next().and_then(parse::album_type),
        thumbnail: thumbnail(tile),
    })
}

/// The id of the list a playlist tile opens, without `VL`.
fn list_id(tile: &Value) -> Option<&str> {
    let select = tile.get("onSelectCommand");
    select
        .and_then(|s| at(s, &["browseEndpoint", "browseId"])?.as_str())
        .into_iter()
        .chain(menu_ids(tile))
        .find_map(|id| id.strip_prefix("VL"))
        .or_else(|| find_first(select?, "playlistId")?.as_str())
        .filter(|id| !id.is_empty())
}

/// A playlist card. `contentId` is a video of the list, not an id of it.
pub fn playlist(tile: &Value) -> Option<YtPlaylistCard> {
    if kind(tile)? != Kind::Playlist {
        return None;
    }
    let id = list_id(tile)?;
    let lines = lines(tile);
    // The count ends the last line («Playlist • 9 views • 99 tracks»); a line of one part
    // («Mix») has none.
    let about: Vec<&str> = lines.last().map(|l| parts(l).collect()).unwrap_or_default();
    let track_count = about
        .last()
        .filter(|p| about.len() > 1 && p.starts_with(|c: char| c.is_ascii_digit()))
        .and_then(|p| parse::leading_number(p));
    Some(YtPlaylistCard {
        id: PlaylistId::new(format!("VL{id}")),
        title: title(tile),
        author: (lines.len() > 1)
            .then(|| lines[0].trim().to_owned())
            .filter(|a| !a.is_empty()),
        track_count,
        thumbnail: thumbnail(tile),
    })
}

/// A followed artist listed by their mix.
pub fn artist_mix(tile: &Value) -> Option<ArtistMix> {
    let id = content_id(tile)?;
    (kind(tile)? == Kind::Channel && id.starts_with("RD")).then(|| ArtistMix {
        playlist_id: id.to_owned(),
        name: title(tile),
        thumbnail: thumbnail(tile),
    })
}

/// An artist tile that names the channel itself.
pub fn artist(tile: &Value) -> Option<YtArtistCard> {
    let id = content_id(tile)?;
    (kind(tile)? == Kind::Channel && id.starts_with("UC")).then(|| YtArtistCard {
        id: ArtistId::new(id),
        name: title(tile),
        thumbnail: thumbnail(tile),
    })
}

/// `(videoId, setVideoId)` of each row of an own playlist, in order; rows without both are
/// skipped.
pub fn set_id_rows(items: &[Value]) -> Vec<(TrackId, String)> {
    tiles(items)
        .filter_map(|t| {
            let set =
                find_first(t, "playlistSetVideoId").or_else(|| find_first(t, "setVideoId"))?;
            Some((TrackId::new(content_id(t)?), set.as_str()?.to_owned()))
        })
        .collect()
}

/// A shelf of the personal Home; `None` for other sections and for shelves left empty.
pub fn shelf(section: &Value) -> Option<HomeShelf> {
    let shelf = section.get("shelfRenderer")?;
    let row = at(shelf, &["content", "horizontalListRenderer"])?;
    let items: Vec<HomeItem> = tiles(list(row).0).filter_map(home_item).collect();
    let title = shelf
        .get("headerRenderer")
        .and_then(|h| find_first(h, "title"))
        .or_else(|| shelf.get("title"))
        .map(|t| text(Some(t)).trim().to_owned())
        .unwrap_or_default();
    (!items.is_empty()).then_some(HomeShelf { title, items })
}

/// One card of a shelf, told apart as the web Home's are.
fn home_item(tile: &Value) -> Option<HomeItem> {
    match kind(tile)? {
        Kind::Video => {
            let track = song(tile)?;
            let live = has_live_badge(tile)
                || find_first(tile, "thumbnailOverlayTimeStatusRenderer")
                    .is_some_and(|o| o.get("style").and_then(Value::as_str) == Some("LIVE"));
            Some(if live {
                HomeItem::Live(track)
            } else {
                HomeItem::Track(track)
            })
        }
        Kind::Channel => artist(tile)
            .map(HomeItem::Artist)
            .or_else(|| artist_mix(tile).map(|m| mix(tile, &m.playlist_id))),
        Kind::Playlist => {
            if let Some(album) = album(tile) {
                return Some(HomeItem::Album(album));
            }
            let id = list_id(tile)?;
            if id.starts_with("RD") && !id.starts_with("RDCLAK") {
                Some(mix(tile, id))
            } else {
                playlist(tile).map(HomeItem::Playlist)
            }
        }
    }
}

fn mix(tile: &Value, playlist_id: &str) -> HomeItem {
    let subtitle = lines(tile).join(" ").trim().to_owned();
    HomeItem::Mix {
        playlist_id: playlist_id.to_owned(),
        title: title(tile).trim().to_owned(),
        subtitle: (!subtitle.is_empty()).then_some(subtitle),
        thumbnail: thumbnail(tile),
        seed: None,
    }
}

/// The header of a TV playlist page.
pub fn page_header(page: &Value) -> Option<&Value> {
    find_first(page, "entityMetadataRenderer")
}

/// The header's line («Playlist • Author • 99 songs») as one text.
pub fn header_byline(header: &Value) -> String {
    header
        .get("bylines")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .map(line)
        .collect()
}

/// How many songs the header says the list has: the number that ends its line.
pub fn header_count(header: &Value) -> Option<u32> {
    let byline = header_byline(header);
    let last = parts(&byline).last()?;
    last.starts_with(|c: char| c.is_ascii_digit())
        .then(|| parse::leading_number(last))?
}

/// The list's author: the channel linked in the header's details.
pub fn header_author(header: &Value) -> Option<String> {
    let about = find_first(header, "overlayPanelHeaderRenderer")?;
    parse::runs(about.get("subtitle"))
        .iter()
        .find(|r| parse::browse_id(r).is_some_and(|id| id.starts_with("UC")))
        .and_then(|r| r.get("text")?.as_str())
        .map(str::to_owned)
}

/// Made-up TV answers for tests, shaped as the real ones are.
#[cfg(test)]
pub(crate) mod made_up {
    use serde_json::{Value, json};

    pub fn texts(line: &str) -> Value {
        json!({"lineRenderer": {"items": [{"lineItemRenderer": {"text": {"simpleText": line}}}]}})
    }

    pub fn tile(content_type: &str, content_id: &str, title: &str, lines: &[&str]) -> Value {
        let lines: Vec<Value> = lines.iter().map(|l| texts(l)).collect();
        json!({"tileRenderer": {
            "contentType": format!("TILE_CONTENT_TYPE_{content_type}"),
            "contentId": content_id,
            "header": {"tileHeaderRenderer": {"thumbnail": {"thumbnails": [
                {"url": format!("https://img.invalid/{content_id}/small"), "width": 100},
                {"url": format!("https://img.invalid/{content_id}"), "width": 300}]}}},
            "metadata": {"tileMetadataRenderer": {"title": {"runs": [{"text": title}]}, "lines": lines}},
        }})
    }

    pub fn song_tile(id: &str, title: &str, artist: &str) -> Value {
        let mut t = tile("VIDEO", id, title, &[artist, "Song • 1.5K views"]);
        t["tileRenderer"]["header"]["tileHeaderRenderer"]["thumbnailOverlays"] = json!([
            {"thumbnailOverlayTimeStatusRenderer": {"text": {"simpleText": "3:05"}}}]);
        t["tileRenderer"]["customData"] =
            json!({"playlistPageTileData": {"musicVideoType": "MUSIC_VIDEO_TYPE_ATV"}});
        t
    }

    /// Adds where the tile leads and what its long-press menu offers.
    pub fn with_links(mut tile: Value, select: Option<&str>, menu: &[&str]) -> Value {
        if let Some(id) = select {
            tile["tileRenderer"]["onSelectCommand"] = json!({"browseEndpoint": {"browseId": id}});
        }
        let items: Vec<Value> = menu
            .iter()
            .map(|id| {
                json!({"menuNavigationItemRenderer": {"navigationEndpoint": {"browseEndpoint": {"browseId": id}}}})
            })
            .collect();
        tile["tileRenderer"]["onLongPressCommand"] =
            json!({"showMenuCommand": {"menu": {"menuRenderer": {"items": items}}}});
        tile
    }

    fn continuations(token: Option<&str>) -> Value {
        match token {
            Some(t) => json!([{"nextContinuationData": {"continuation": t}}]),
            None => json!([]),
        }
    }

    pub fn logged_in() -> Value {
        json!({"serviceTrackingParams": [{"params": [{"key": "logged_in", "value": "1"}]}]})
    }

    /// The first page of a playlist (or of the likes) whose header counts `count` songs.
    pub fn playlist_page(title: &str, count: &str, rows: &[Value], token: Option<&str>) -> Value {
        json!({
            "responseContext": logged_in(),
            "contents": {"tvBrowseRenderer": {"content": {"tvSurfaceContentRenderer": {"content": {"twoColumnRenderer": {
                "leftColumn": {"entityMetadataRenderer": {
                    "title": {"simpleText": title},
                    "bylines": [{"lineRenderer": {"items": [
                        {"lineItemRenderer": {"text": {"simpleText": "Playlist"}}},
                        {"lineItemRenderer": {"text": {"simpleText": " • "}}},
                        {"lineItemRenderer": {"text": {"simpleText": count}}}]}}],
                }},
                "rightColumn": {"playlistVideoListRenderer": {"contents": rows, "continuations": continuations(token)}},
            }}}}}},
        })
    }

    pub fn playlist_next(rows: &[Value], token: Option<&str>) -> Value {
        json!({"continuationContents": {"playlistVideoListContinuation": {
            "contents": rows, "continuations": continuations(token)}}})
    }

    pub fn grid_page(items: &[Value], token: Option<&str>) -> Value {
        json!({
            "responseContext": logged_in(),
            "contents": {"tvBrowseRenderer": {"content": {"gridRenderer": {
                "items": items, "continuations": continuations(token)}}}},
        })
    }

    pub fn shelf_of(title: &str, items: &[Value]) -> Value {
        json!({"shelfRenderer": {
            "headerRenderer": {"shelfHeaderRenderer": {"avatarLockup": {"avatarLockupRenderer": {
                "title": {"runs": [{"text": title}]}}}}},
            "content": {"horizontalListRenderer": {"items": items}},
        }})
    }

    pub fn home_page(shelves: &[Value], token: Option<&str>) -> Value {
        json!({
            "responseContext": logged_in(),
            "contents": {"tvBrowseRenderer": {"content": {"sectionListRenderer": {
                "contents": shelves, "continuations": continuations(token)}}}},
        })
    }

    pub fn home_next(shelves: &[Value], token: Option<&str>) -> Value {
        json!({"continuationContents": {"sectionListContinuation": {
            "contents": shelves, "continuations": continuations(token)}}})
    }
}

#[cfg(test)]
mod tests {
    use super::made_up::*;
    use super::*;
    use crate::api::VideoKind;
    use mixtape_core::AlbumType;
    use serde_json::json;

    fn inner(t: Value) -> Value {
        t["tileRenderer"].clone()
    }

    #[test]
    fn a_song_row() {
        let t = song(&inner(song_tile("vid1", "Title", "One & Two"))).unwrap();
        assert_eq!(t.id.as_str(), "vid1");
        assert_eq!(t.title, "Title");
        assert_eq!(t.artists, unlinked(Some(&"One & Two".to_owned())));
        assert_eq!(t.artists[0].id, None);
        assert_eq!(t.duration_ms, 185_000);
        assert_eq!(t.kind, VideoKind::Audio);
        assert_eq!(t.plays, Some(1500));
        assert_eq!(t.album, None);
        assert_eq!(t.thumbnail.as_deref(), Some("https://img.invalid/vid1"));
    }

    #[test]
    fn a_song_row_in_another_language_and_with_nothing_under_the_title() {
        let ru = inner(tile(
            "VIDEO",
            "vid1",
            "T",
            &["А", "Песня • 2 тыс. просмотров"],
        ));
        assert_eq!(song(&ru).unwrap().plays, Some(2000));
        let bare = song(&inner(tile("VIDEO", "vid1", "T", &[]))).unwrap();
        assert!(bare.artists.is_empty());
        assert_eq!((bare.duration_ms, bare.plays), (0, None));
        assert_eq!(bare.kind, VideoKind::Unknown);
    }

    #[test]
    fn each_reader_takes_only_its_own_tiles() {
        let video = inner(song_tile("vid1", "T", "A"));
        let channel = inner(tile("CHANNEL", "RDEMx", "Artist", &["Mix"]));
        for t in [&video, &channel, &json!({}), &json!({"contentId": "x"})] {
            assert!(album(t).is_none() && playlist(t).is_none());
        }
        assert!(song(&channel).is_none());
        assert!(song(&inner(tile("VIDEO", "", "T", &[]))).is_none());
        assert!(artist_mix(&video).is_none() && artist(&video).is_none());
        assert!(artist(&channel).is_none());
        let mix = artist_mix(&channel).unwrap();
        assert_eq!(
            (mix.playlist_id.as_str(), mix.name.as_str()),
            ("RDEMx", "Artist")
        );
        let direct = inner(tile("CHANNEL", "UCx", "Artist", &[]));
        assert_eq!(artist(&direct).unwrap().id.as_str(), "UCx");
        assert!(artist_mix(&direct).is_none());
    }

    #[test]
    fn a_saved_album_takes_the_page_from_its_menu() {
        let t = inner(with_links(
            tile(
                "PLAYLIST",
                "OLAK5uy_a",
                "Record",
                &["Band", "Single • 2019"],
            ),
            Some("VLOLAK5uy_a"),
            &["MPREb_r", "OLAK5uy_a"],
        ));
        let a = album(&t).unwrap();
        assert_eq!(a.id.as_str(), "MPREb_r");
        assert_eq!(a.title, "Record");
        assert_eq!(a.artists[0].name, "Band");
        assert_eq!(a.year, Some(2019));
        assert_eq!(a.album_type, Some(AlbumType::Single));
        let no_page = inner(tile("PLAYLIST", "OLAK5uy_a", "Record", &["Band"]));
        assert!(album(&no_page).is_none());
    }

    #[test]
    fn a_playlist_card_takes_its_id_from_the_link_not_from_the_content_id() {
        let t = inner(with_links(
            tile(
                "PLAYLIST",
                "aVideoId001",
                "Road",
                &["Someone", "Playlist • 9K views • 1,234 tracks"],
            ),
            Some("VLPLroad"),
            &["VLPLroad"],
        ));
        let p = playlist(&t).unwrap();
        assert_eq!(p.id.as_str(), "VLPLroad");
        assert_eq!(p.author.as_deref(), Some("Someone"));
        assert_eq!(p.track_count, Some(1234));

        // Opened by playing it: the menu still leads to the page.
        let mut played = inner(with_links(
            tile("PLAYLIST", "v", "Recap", &["Someone", "Mix"]),
            None,
            &["VLRDREx"],
        ));
        played["onSelectCommand"] = json!({"watchPlaylistEndpoint": {"playlistId": "RDREx"}});
        let p = playlist(&played).unwrap();
        assert_eq!(p.id.as_str(), "VLRDREx");
        assert_eq!(p.track_count, None);
        // And with no menu at all the play command names the list.
        played["onLongPressCommand"] = json!({});
        assert_eq!(playlist(&played).unwrap().id.as_str(), "VLRDREx");
        played["onSelectCommand"] = json!({});
        assert!(playlist(&played).is_none());
    }

    #[test]
    fn a_card_of_one_line_has_no_author_and_a_year_is_not_a_count() {
        let t = inner(with_links(
            tile("PLAYLIST", "v", "Likes", &["Auto playlist • A • 5 songs"]),
            Some("VLLM"),
            &[],
        ));
        let p = playlist(&t).unwrap();
        assert_eq!((p.author, p.track_count), (None, Some(5)));
    }

    #[test]
    fn a_first_page_and_its_continuation() {
        let page = playlist_page("P", "2 songs", &[song_tile("a", "A", "x")], Some("t1"));
        let (items, token) = first_list(&page, "playlistVideoListRenderer").unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(token.as_deref(), Some("t1"));
        assert!(first_list(&page, "gridRenderer").is_none());
        assert!(next_list(&page).is_none());

        let next = playlist_next(&[song_tile("b", "B", "x")], None);
        let (items, token) = next_list(&next).unwrap();
        assert_eq!((items.len(), token), (1, None));
        assert!(next_list(&json!({"continuationContents": {}})).is_none());
    }

    #[test]
    fn set_video_ids_of_own_playlist_rows() {
        let mut played = song_tile("a", "A", "x");
        played["tileRenderer"]["onSelectCommand"] =
            json!({"watchEndpoint": {"playlistSetVideoId": "S1"}});
        let mut menu = song_tile("b", "B", "x");
        menu["tileRenderer"]["onLongPressCommand"] =
            json!({"actions": [{"action": "ACTION_REMOVE_VIDEO", "setVideoId": "S2"}]});
        let rows = set_id_rows(&[played, song_tile("c", "C", "x"), menu]);
        assert_eq!(
            rows,
            [
                (TrackId::new("a"), "S1".to_owned()),
                (TrackId::new("b"), "S2".to_owned())
            ]
        );
    }

    #[test]
    fn a_shelf_tells_its_cards_apart() {
        let mut live = song_tile("live1", "Radio", "x");
        live["tileRenderer"]["header"]["tileHeaderRenderer"]["thumbnailOverlays"] =
            json!([{"thumbnailOverlayTimeStatusRenderer": {"style": "LIVE"}}]);
        let cards = [
            song_tile("vid1", "T", "A"),
            live,
            with_links(
                tile("PLAYLIST", "v", "Mix", &["a, b"]),
                Some("VLRDTMAK5uy_m"),
                &[],
            ),
            with_links(
                tile("PLAYLIST", "v", "Curated", &["a", "Playlist • 9 songs"]),
                Some("VLRDCLAK5uy_c"),
                &[],
            ),
            with_links(
                tile("PLAYLIST", "v", "Record", &["Band", "Album • 2020"]),
                Some("VLOLAK5uy_a"),
                &["MPREb_r"],
            ),
            tile("CHANNEL", "RDEMx", "Artist", &["Mix"]),
            tile("SOMETHING", "x", "?", &[]),
        ];
        let got = shelf(&shelf_of("Listen again", &cards)).unwrap();
        assert_eq!(got.title, "Listen again");
        assert_eq!(got.items.len(), 6, "{:?}", got.items);
        assert!(matches!(got.items[0], HomeItem::Track(_)));
        assert!(matches!(got.items[1], HomeItem::Live(_)));
        assert!(matches!(&got.items[2],
            HomeItem::Mix { playlist_id, subtitle, .. }
            if playlist_id == "RDTMAK5uy_m" && subtitle.as_deref() == Some("a, b")));
        assert!(matches!(&got.items[3],
            HomeItem::Playlist(p) if p.id.as_str() == "VLRDCLAK5uy_c"));
        assert!(matches!(&got.items[4],
            HomeItem::Album(a) if a.id.as_str() == "MPREb_r"));
        assert!(matches!(&got.items[5],
            HomeItem::Mix { playlist_id, .. } if playlist_id == "RDEMx"));
    }

    #[test]
    fn an_empty_shelf_and_other_sections_are_dropped() {
        assert!(shelf(&shelf_of("Empty", &[])).is_none());
        assert!(shelf(&json!({"itemSectionRenderer": {}})).is_none());
    }

    #[test]
    fn the_header_gives_the_count_and_the_linked_author() {
        let page = playlist_page("P", "1 234 songs", &[], None);
        let header = page_header(&page).unwrap();
        assert_eq!(header_byline(header), "Playlist • 1 234 songs");
        assert_eq!(header_count(header), Some(1234));
        assert_eq!(header_author(header), None);
        for none in ["No songs", "Updated today"] {
            let page = playlist_page("P", none, &[], None);
            assert_eq!(header_count(page_header(&page).unwrap()), None, "{none}");
        }
        let header = json!({"buttons": [{"overlayPanelHeaderRenderer": {"subtitle": {"runs": [
            {"text": "Playlist • "},
            {"text": "Someone", "navigationEndpoint": {"browseEndpoint": {"browseId": "UCs"}}}]}}}]});
        assert_eq!(header_author(&header).as_deref(), Some("Someone"));
    }
}
