//! A track's «Related» page: what YouTube Music shows under «Похожие» on the now-playing screen
//! (similar tracks, playlists, other performances with their badges, similar artists, more from
//! the artist, the song details, the artist's description), read into domain types.
//!
//! The page comes from the `ANDROID_MUSIC` client, signed out: only that client sends the version
//! badges and the song details. If it fails or yields nothing known, the `WEB_REMIX` page is
//! parsed instead (same lists, no badges, no details). Every count goes through [`crate::plays`];
//! the raw display strings stay next to the parsed numbers, so a UI can fall back to YouTube's
//! own text when a number does not parse (constitution IV: the rest of the app sees only these
//! types).

use crate::Result;
use crate::api::{YtAlbumCard, YtArtistCard, YtPlaylistCard, YtTrack};
use crate::home::{self, HomeItem};
use crate::innertube::{ANDROID_MUSIC, InnerTube};
use crate::parse::{self, at, find_all, find_first, runs, text};
use crate::plays::{like_count, play_count, subscriber_count};
use mixtape_core::{AlbumId, AlbumRef, ArtistId, ArtistRef, PlaylistId, TrackId};
use serde_json::{Value, json};

/// Everything the «Related» page of one track holds. A section YouTube did not send is empty
/// (or `None`); the page of a track without one is [`TrackRelated::default`].
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TrackRelated {
    /// «Вам также может понравиться»: tracks to play next.
    pub similar: Vec<RelatedTrack>,
    /// «Рекомендуемые плейлисты».
    pub playlists: Vec<RelatedPlaylist>,
    /// «Другие исполнения»: live, cover, remix and plain re-uploads of the same song.
    pub versions: Vec<RelatedTrack>,
    /// «Похожие исполнители».
    pub artists: Vec<RelatedArtist>,
    /// «Ещё с канала <artist>»: the artist and their albums.
    pub more_from: Option<MoreFrom>,
    /// «Информация о композиции» (only from the Android client).
    pub details: Option<SongDetails>,
    /// «Об исполнителе»: the description and its source links.
    pub about: Option<AboutArtist>,
    /// Which client's answer this is.
    pub source: RelatedSource,
}

impl TrackRelated {
    /// No section at all: nothing to show.
    pub fn is_empty(&self) -> bool {
        self.similar.is_empty()
            && self.playlists.is_empty()
            && self.versions.is_empty()
            && self.artists.is_empty()
            && self.more_from.is_none()
            && self.details.is_none()
            && self.about.is_none()
    }
}

/// Which client's page a [`TrackRelated`] was read from.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum RelatedSource {
    /// The Android app's page: badges and song details included.
    #[default]
    Android,
    /// The web player's page (the fallback): no badges, no details.
    Web,
}

/// A track of a «Related» list. Android rows have no artist ids, no album and no duration
/// (`duration_ms == 0`): a consumer that stores them must not overwrite a richer stored row.
#[derive(Debug, Clone, PartialEq)]
pub struct RelatedTrack {
    pub track: YtTrack,
    /// The row's second line as YouTube sent it («Король и Шут • 10 млн просмотров»).
    pub subtitle: String,
    /// «НАЖИВО», «КАВЕР-ВЕРСИЯ», «РЕМИКС»…: only on «other performances» rows.
    pub badge: Option<VersionBadge>,
    pub explicit: bool,
}

/// A version badge: the kind for styling, YouTube's text (already in the app language) to show.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VersionBadge {
    pub kind: VersionKind,
    pub text: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VersionKind {
    Live,
    Cover,
    Remix,
    /// Any other badge; its text is kept in [`VersionBadge::text`].
    Other,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RelatedPlaylist {
    pub card: YtPlaylistCard,
    /// «Плейлист • Артем Алексеев • 775 просмотров».
    pub subtitle: String,
    /// The playlist's view count, when the subtitle ends in one (`card.track_count` is then `None`).
    pub views: Option<u64>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RelatedArtist {
    pub card: YtArtistCard,
    /// «39,1 тыс. подписчиков».
    pub subtitle: String,
    pub subscribers: Option<u64>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RelatedAlbum {
    pub card: YtAlbumCard,
    /// «Альбом • 2023».
    pub subtitle: String,
    pub explicit: bool,
}

/// «Ещё с канала <artist>».
#[derive(Debug, Clone, PartialEq)]
pub struct MoreFrom {
    /// The artist with their avatar.
    pub artist: YtArtistCard,
    pub albums: Vec<RelatedAlbum>,
}

/// «Информация о композиции».
#[derive(Debug, Clone, PartialEq)]
pub struct SongDetails {
    /// The album the track is on; `None` when either its title or its link is missing.
    pub album: Option<AlbumRef>,
    /// The album cover.
    pub thumbnail: Option<String>,
    /// «artist – title» as sent.
    pub line: String,
    pub plays: Option<u64>,
    pub year: Option<u16>,
    pub likes: Option<u64>,
    /// «10 млн прослушиваний • 2010», as sent, for a UI fallback.
    pub subtitle: String,
    /// «Отметок "Нравится": 7,7 тыс.», as sent, for a UI fallback.
    pub footer: String,
}

/// «Об исполнителе».
#[derive(Debug, Clone, PartialEq)]
pub struct AboutArtist {
    /// The description without the source line.
    pub text: String,
    /// The source line («Источник: Wikipedia (url), лицензия CC-BY-SA 3.0 (url)») as runs,
    /// the linked ones carrying their URL. Empty when the description has no links.
    pub source: Vec<TextRun>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextRun {
    pub text: String,
    pub url: Option<String>,
}

/// The browse id of the «Related» tab (`MPTRt_…`) in the answer of `next`, if the track has one.
pub fn related_browse_id(next: &Value) -> Option<String> {
    find_all(next, "tabs")
        .into_iter()
        .filter_map(Value::as_array)
        .flatten()
        .find_map(|tab| {
            tab.pointer("/tabRenderer/endpoint/browseEndpoint/browseId")
                .and_then(Value::as_str)
                .filter(|id| id.starts_with("MPTRt_"))
                .map(str::to_owned)
        })
}

// -- Android ------------------------------------------------------------------------------------

/// Reads the answer of `browse` as `ANDROID_MUSIC` (`source` is `Android`). `current` is the
/// track the page belongs to: it is dropped from the lists. Sections and models the parser
/// does not know are skipped; a section with no usable item is dropped.
pub fn parse_android(resp: &Value, current: &TrackId) -> TrackRelated {
    let mut c = Collector::default();
    for section in sections(resp) {
        match section {
            Section::Model("musicListItemCarouselModel", body) => {
                c.lists.push(SongList {
                    title: str_at(body, "/header/title"),
                    tracks: items(body).iter().filter_map(android_track).collect(),
                });
            }
            Section::Model("musicGridItemCarouselModel", body) => {
                let shelf = body.get("shelf").unwrap_or(body);
                android_grid(&mut c, shelf);
            }
            Section::Model("songDetailModel", body) => {
                if let Some(details) = body.get("data").and_then(android_details) {
                    c.details.get_or_insert(details);
                }
            }
            Section::Model(..) => {}
            Section::Description(shelf) => {
                if let Some(about) = about(shelf) {
                    c.about.get_or_insert(about);
                }
            }
        }
    }
    c.finish(current, RelatedSource::Android)
}

enum Section<'a> {
    /// `(model name, model body)` of an `elementRenderer` section.
    Model(&'a str, &'a Value),
    Description(&'a Value),
}

/// The sections of the page in document order.
fn sections(resp: &Value) -> Vec<Section<'_>> {
    let contents = find_first(resp, "sectionListRenderer")
        .and_then(|s| s.get("contents"))
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let mut out = Vec::new();
    for section in contents {
        if let Some(shelf) = section.get("musicDescriptionShelfRenderer") {
            out.push(Section::Description(shelf));
        }
        let inner = at(section, &["itemSectionRenderer", "contents"])
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        for content in inner {
            let model = at(
                content,
                &[
                    "elementRenderer",
                    "newElement",
                    "type",
                    "componentType",
                    "model",
                ],
            )
            .and_then(Value::as_object)
            .and_then(|m| m.iter().next());
            if let Some((name, body)) = model {
                out.push(Section::Model(name, body));
            } else if let Some(shelf) = content.get("musicDescriptionShelfRenderer") {
                out.push(Section::Description(shelf));
            }
        }
    }
    out
}

fn items(body: &Value) -> &[Value] {
    body.get("items")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[])
}

fn str_at(v: &Value, pointer: &str) -> String {
    v.pointer(pointer)
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned()
}

/// The largest picture of a `{image: {sources: [{url, width}]}}` holder (sources run small to large).
fn largest_source(holder: Option<&Value>) -> Option<String> {
    let sources = holder?.pointer("/image/sources")?.as_array()?;
    sources
        .iter()
        .filter(|s| s.get("url").and_then(Value::as_str).is_some())
        .max_by_key(|s| s.get("width").and_then(Value::as_u64).unwrap_or(0))
        .and_then(|s| s.get("url").and_then(Value::as_str))
        .map(|u| {
            if u.starts_with("//") {
                format!("https:{u}")
            } else {
                u.to_owned()
            }
        })
}

/// An item's inline badges carry an explicit marker (the «downloaded» badge is ignored).
fn explicit_badge(item: &Value) -> bool {
    ["musicInlineBadges", "inlineBadges"].iter().any(|key| {
        item.get(*key)
            .and_then(Value::as_array)
            .is_some_and(|badges| {
                badges.iter().any(|b| {
                    b.get("iconName")
                        .and_then(Value::as_str)
                        .is_some_and(|n| n.contains("explicit"))
                })
            })
    })
}

/// A subtitle's non-empty parts around « • ».
fn segments(subtitle: &str) -> Vec<&str> {
    subtitle
        .split('•')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect()
}

/// A song row's subtitle → `(plays, artist text)`: the count segment is the plays, the rest is
/// one artist name (not split on «,», «и», «&»: «Би-2 и Prague Metropolitan Symphonic Orchestra»).
fn plays_and_artist(subtitle: &str) -> (Option<u64>, String) {
    let parts = segments(subtitle);
    let plays = parts.iter().find_map(|s| play_count(s));
    if plays.is_none() {
        return (None, subtitle.trim().to_owned());
    }
    let rest: Vec<&str> = parts
        .into_iter()
        .filter(|s| play_count(s).is_none())
        .collect();
    (plays, rest.join(" • "))
}

fn android_track(item: &Value) -> Option<RelatedTrack> {
    let id = at(
        item,
        &["onTap", "innertubeCommand", "watchEndpoint", "videoId"],
    )
    .or_else(|| at(item, &["nowPlayingItem", "videoId"]))
    .and_then(Value::as_str)
    .filter(|id| !id.is_empty())?;
    let subtitle = str_at(item, "/subtitle");
    let (plays, artist) = plays_and_artist(&subtitle);
    let badge = item
        .pointer("/subcategoryBadge/textContent")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .map(|t| VersionBadge {
            kind: badge_kind(t),
            text: t.to_owned(),
        });
    Some(RelatedTrack {
        track: YtTrack {
            id: TrackId::new(id),
            title: str_at(item, "/title"),
            artists: if artist.is_empty() {
                Vec::new()
            } else {
                vec![ArtistRef {
                    id: None,
                    name: artist,
                }]
            },
            album: None,
            duration_ms: 0,
            thumbnail: largest_source(item.get("thumbnail")),
            kind: parse::video_kind(item),
            track_no: None,
            plays,
        },
        subtitle,
        badge,
        explicit: explicit_badge(item),
    })
}

/// A badge text in YouTube's words (ru, uk, en) → its kind.
fn badge_kind(text: &str) -> VersionKind {
    let lower = text.to_lowercase();
    let words: Vec<&str> = lower
        .split(|c: char| !c.is_alphabetic())
        .filter(|w| !w.is_empty())
        .collect();
    let any = |f: &dyn Fn(&str) -> bool| words.iter().any(|w| f(w));
    if any(&|w| {
        matches!(w, "live" | "наживо" | "живое")
            || w.starts_with("выступлен")
            || w.starts_with("виступ")
    }) {
        VersionKind::Live
    } else if any(&|w| w == "cover" || w.starts_with("кавер")) {
        VersionKind::Cover
    } else if any(&|w| w == "remix" || w.starts_with("ремикс") || w.starts_with("ремікс"))
    {
        VersionKind::Remix
    } else {
        VersionKind::Other
    }
}

/// A grid item: where it leads and what it says.
struct GridItem<'a> {
    id: &'a str,
    page_type: Option<&'a str>,
    title: String,
    subtitle: String,
    thumbnail: Option<String>,
    explicit: bool,
}

fn grid_item(item: &Value) -> Option<GridItem<'_>> {
    let tap = item.get("onTap")?;
    let id = at(tap, &["innertubeCommand", "browseEndpoint", "browseId"])
        .and_then(Value::as_str)
        .filter(|id| !id.is_empty())?;
    Some(GridItem {
        id,
        page_type: find_first(tap, "pageType").and_then(Value::as_str),
        title: str_at(item, "/title"),
        subtitle: str_at(item, "/subtitle"),
        thumbnail: largest_source(item.get("thumbnail")),
        explicit: explicit_badge(item),
    })
}

/// A grid shelf: playlists, similar artists, or the artist's albums («more from»), told apart
/// by what each item links to, not by the shelf's title.
fn android_grid(c: &mut Collector, shelf: &Value) {
    let mut albums = Vec::new();
    for item in items(shelf) {
        let Some(g) = grid_item(item) else { continue };
        match g.page_type {
            Some("MUSIC_PAGE_TYPE_PLAYLIST") => {
                let meta = playlist_meta(&g.subtitle);
                c.playlists.push(RelatedPlaylist {
                    card: YtPlaylistCard {
                        id: PlaylistId::new(playlist_browse_id(g.id)),
                        title: g.title,
                        author: meta.author,
                        track_count: meta.track_count,
                        thumbnail: g.thumbnail,
                    },
                    views: meta.views,
                    subtitle: g.subtitle,
                });
            }
            Some("MUSIC_PAGE_TYPE_ARTIST") if g.id.starts_with("UC") => {
                c.artists.push(RelatedArtist {
                    card: YtArtistCard {
                        id: ArtistId::new(g.id),
                        name: g.title,
                        thumbnail: g.thumbnail,
                    },
                    subscribers: subscriber_count(&g.subtitle),
                    subtitle: g.subtitle,
                });
            }
            Some("MUSIC_PAGE_TYPE_ALBUM") => albums.push(related_album(&g)),
            _ => {}
        }
    }
    if albums.is_empty() || c.more_from.is_some() {
        return;
    }
    let header = shelf.get("header");
    let artist = header.and_then(|h| {
        let id = at(
            h,
            &["onTap", "innertubeCommand", "browseEndpoint", "browseId"],
        )
        .and_then(Value::as_str)
        .filter(|id| id.starts_with("UC"))?;
        Some(YtArtistCard {
            id: ArtistId::new(id),
            name: str_at(h, "/title"),
            thumbnail: largest_source(h.get("thumbnail")),
        })
    });
    if let Some(artist) = artist {
        c.more_from = Some((artist, albums));
    }
}

fn related_album(g: &GridItem<'_>) -> RelatedAlbum {
    let parts = segments(&g.subtitle);
    RelatedAlbum {
        card: YtAlbumCard {
            id: AlbumId::new(g.id),
            title: g.title.clone(),
            artists: Vec::new(),
            year: parts.iter().rev().find_map(|s| parse::year(s)),
            album_type: parts.first().and_then(|s| parse::album_type(s)),
            thumbnail: g.thumbnail.clone(),
        },
        subtitle: g.subtitle.clone(),
        explicit: g.explicit,
    }
}

/// Playlists are opened by their `VL…` browse id.
fn playlist_browse_id(id: &str) -> String {
    if id.starts_with("VL") {
        id.to_owned()
    } else {
        format!("VL{id}")
    }
}

#[derive(Default)]
struct PlaylistMeta {
    author: Option<String>,
    views: Option<u64>,
    track_count: Option<u32>,
}

/// «Плейлист • author • 775 просмотров» / «… • 629 треков» / «Плейлист • author». The first
/// segment is the kind word. The last one is a view count when `play_count` takes it, a track
/// count when it is a number and a word and an author comes before it; whatever is left
/// first is the author.
fn playlist_meta(subtitle: &str) -> PlaylistMeta {
    let parts = segments(subtitle);
    let rest = parts.get(1..).unwrap_or(&[]);
    let mut meta = PlaylistMeta::default();
    let mut authors = rest;
    if let Some(last) = rest.last() {
        if let Some(views) = play_count(last) {
            meta.views = Some(views);
            authors = &rest[..rest.len() - 1];
        } else if rest.len() >= 2 && is_number_then_word(last) {
            meta.track_count = parse::leading_number(last);
            authors = &rest[..rest.len() - 1];
        }
    }
    meta.author = authors.first().map(|a| (*a).to_owned());
    meta
}

/// «629 треков»: a number, a space, a word. «2Pac» and «50 Cent» are checked by the caller's position.
fn is_number_then_word(s: &str) -> bool {
    let s = s.trim();
    if !s.starts_with(|c: char| c.is_ascii_digit()) {
        return false;
    }
    let after = s.trim_start_matches(|c: char| {
        c.is_ascii_digit() || matches!(c, ' ' | '\u{a0}' | '\u{202f}' | ',')
    });
    let number = &s[..s.len() - after.len()];
    number.ends_with(char::is_whitespace) && after.starts_with(char::is_alphabetic)
}

fn android_details(data: &Value) -> Option<SongDetails> {
    let line = str_at(data, "/secondaryTitle");
    let subtitle = str_at(data, "/subtitle");
    let footer = str_at(data, "/footer");
    let album_title = str_at(data, "/primaryTitle");
    let album_id = at(
        data,
        &[
            "thumbnail",
            "onTap",
            "innertubeCommand",
            "browseEndpoint",
            "browseId",
        ],
    )
    .and_then(Value::as_str)
    .filter(|id| !id.is_empty());
    let album = match (album_id, album_title.trim()) {
        (Some(id), title) if !title.is_empty() => Some(AlbumRef {
            id: AlbumId::new(id),
            title: title.to_owned(),
        }),
        _ => None,
    };
    if line.is_empty() && subtitle.is_empty() && footer.is_empty() && album.is_none() {
        return None;
    }
    let parts = segments(&subtitle);
    Some(SongDetails {
        album,
        thumbnail: largest_source(data.get("thumbnail")),
        plays: parts.iter().find_map(|s| play_count(s)),
        year: parts
            .iter()
            .filter(|s| play_count(s).is_none())
            .find_map(|s| parse::year(s)),
        likes: like_count(&footer),
        line,
        subtitle,
        footer,
    })
}

// -- «About the artist» (both clients) ----------------------------------------------------------

fn run_url(run: &Value) -> Option<String> {
    let nav = run.get("navigationEndpoint")?;
    at(nav, &["urlEndpoint", "url"])
        .or_else(|| at(nav, &["webviewEndpoint", "url"]))
        .and_then(Value::as_str)
        .map(|u| trim_url(u).to_owned())
}

/// YouTube writes «Источник: Wikipedia (url)» with the closing bracket inside the URL
/// (`…/wiki/Король_и_Шут)`): a trailing «)» is dropped while it has no «(» of its own.
fn trim_url(url: &str) -> &str {
    let mut url = url.trim();
    while url.ends_with(')') && url.matches(')').count() > url.matches('(').count() {
        url = &url[..url.len() - 1];
    }
    url
}

/// The description: everything before the first linked run, cut at its last blank line, is the
/// text; the rest (the «Источник» line) is the source. No link, no source.
fn about(shelf: &Value) -> Option<AboutArtist> {
    let runs = runs(shelf.get("description"));
    let run_text = |r: &Value| {
        r.get("text")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned()
    };
    let first_link = runs.iter().position(|r| run_url(r).is_some());
    let before: String = runs[..first_link.unwrap_or(runs.len())]
        .iter()
        .map(run_text)
        .collect();
    let (body, head) = match (first_link, before.rfind("\n\n")) {
        (Some(_), Some(cut)) => (&before[..cut], before[cut + 2..].trim_start()),
        _ => (before.as_str(), ""),
    };
    let body = body.trim();
    if body.is_empty() {
        return None;
    }
    let mut source = Vec::new();
    if !head.is_empty() {
        source.push(TextRun {
            text: head.to_owned(),
            url: None,
        });
    }
    for run in &runs[first_link.unwrap_or(runs.len())..] {
        let url = run_url(run);
        let text = run_text(run);
        // YouTube pads the links with zero-width spaces.
        if url.is_none() && text.chars().all(|c| matches!(c, '\u{200b}' | '\u{feff}')) {
            continue;
        }
        source.push(TextRun { text, url });
    }
    Some(AboutArtist {
        text: body.to_owned(),
        source,
    })
}

// -- Assembling ---------------------------------------------------------------------------------

struct SongList {
    title: String,
    tracks: Vec<RelatedTrack>,
}

/// What the sections of a page gave, before the song lists are told apart.
#[derive(Default)]
struct Collector {
    lists: Vec<SongList>,
    playlists: Vec<RelatedPlaylist>,
    artists: Vec<RelatedArtist>,
    more_from: Option<(YtArtistCard, Vec<RelatedAlbum>)>,
    details: Option<SongDetails>,
    about: Option<AboutArtist>,
}

/// Titles of the «other performances» list in the languages the app speaks.
fn is_versions_title(title: &str) -> bool {
    matches!(
        title.trim().to_lowercase().as_str(),
        "другое"
            | "другие исполнения"
            | "інші виступи"
            | "інші версії"
            | "other performances"
            | "other versions"
    )
}

/// `current` out, the same id once.
fn clean_tracks(tracks: Vec<RelatedTrack>, current: &TrackId) -> Vec<RelatedTrack> {
    let mut seen: Vec<TrackId> = Vec::new();
    let mut out = Vec::new();
    for t in tracks {
        if t.track.id == *current || seen.contains(&t.track.id) {
            continue;
        }
        seen.push(t.track.id.clone());
        out.push(t);
    }
    out
}

fn unique_by<T, K: PartialEq>(items: Vec<T>, key: impl Fn(&T) -> K) -> Vec<T> {
    let mut seen: Vec<K> = Vec::new();
    let mut out = Vec::new();
    for item in items {
        let k = key(&item);
        if !seen.contains(&k) {
            seen.push(k);
            out.push(item);
        }
    }
    out
}

impl Collector {
    fn finish(self, current: &TrackId, source: RelatedSource) -> TrackRelated {
        // A list whose rows are all the current track (or have no id) is no list.
        let lists: Vec<SongList> = self
            .lists
            .into_iter()
            .map(|l| SongList {
                title: l.title,
                tracks: clean_tracks(l.tracks, current),
            })
            .filter(|l| !l.tracks.is_empty())
            .collect();
        // «Other performances» is told by its title or by any badged row; of the rest the
        // first list is «similar», the second «versions» (when no list was already).
        let (mut versions, mut similar): (Vec<SongList>, Vec<SongList>) =
            lists.into_iter().partition(|l| {
                is_versions_title(&l.title) || l.tracks.iter().any(|t| t.badge.is_some())
            });
        let first = (!similar.is_empty()).then(|| similar.remove(0));
        if versions.is_empty() && !similar.is_empty() {
            versions.push(similar.remove(0));
        }
        let flatten = |lists: Vec<SongList>| {
            clean_tracks(lists.into_iter().flat_map(|l| l.tracks).collect(), current)
        };
        let more_from = self.more_from.map(|(artist, mut albums)| {
            for album in &mut albums {
                if album.card.artists.is_empty() {
                    album.card.artists = vec![ArtistRef {
                        id: Some(artist.id.clone()),
                        name: artist.name.clone(),
                    }];
                }
            }
            MoreFrom {
                artist,
                albums: unique_by(albums, |a| a.card.id.clone()),
            }
        });
        TrackRelated {
            similar: first.map(|l| l.tracks).unwrap_or_default(),
            playlists: unique_by(self.playlists, |p| p.card.id.clone()),
            versions: flatten(versions),
            artists: unique_by(self.artists, |a| a.card.id.clone()),
            more_from,
            details: self.details,
            about: self.about,
            source,
        }
    }
}

// -- Web (the fallback) -------------------------------------------------------------------------

/// Reads the answer of `browse` as `WEB_REMIX` (`source` is `Web`): the same lists through the
/// shelf parsers, but no badges and no song details.
pub fn parse_web(resp: &Value, current: &TrackId) -> TrackRelated {
    let contents = find_first(resp, "sectionListRenderer")
        .and_then(|s| s.get("contents"))
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let mut c = Collector::default();
    for section in contents {
        if let Some(shelf) = section.get("musicDescriptionShelfRenderer") {
            if let Some(about) = about(shelf) {
                c.about.get_or_insert(about);
            }
        } else if let Some(carousel) = section.get("musicCarouselShelfRenderer") {
            web_carousel(&mut c, carousel);
        }
    }
    c.finish(current, RelatedSource::Web)
}

fn web_carousel(c: &mut Collector, carousel: &Value) {
    let header = at(
        carousel,
        &["header", "musicCarouselShelfBasicHeaderRenderer"],
    );
    let mut tracks = Vec::new();
    let mut albums = Vec::new();
    for entry in carousel
        .get("contents")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let subtitle = web_subtitle(entry);
        let explicit = find_all(entry, "iconType")
            .iter()
            .any(|t| t.as_str() == Some("MUSIC_EXPLICIT_BADGE"));
        match home::item(entry) {
            // A broadcast is listed like a track; opening it finds out that it is live.
            Some(HomeItem::Track(track) | HomeItem::Live(track)) => tracks.push(RelatedTrack {
                track,
                subtitle,
                badge: None,
                explicit,
            }),
            Some(HomeItem::Playlist(mut card)) => {
                let meta = playlist_meta(&subtitle);
                card.track_count = meta.track_count;
                if card.author.is_none() {
                    card.author = meta.author;
                }
                c.playlists.push(RelatedPlaylist {
                    card,
                    views: meta.views,
                    subtitle,
                });
            }
            Some(HomeItem::Artist(card)) => c.artists.push(RelatedArtist {
                subscribers: subscriber_count(&subtitle),
                card,
                subtitle,
            }),
            Some(HomeItem::Album(card)) => albums.push(RelatedAlbum {
                card,
                subtitle,
                explicit,
            }),
            Some(HomeItem::Mix { .. }) | None => {}
        }
    }
    if !tracks.is_empty() {
        c.lists.push(SongList {
            title: header.map(|h| text(h.get("title"))).unwrap_or_default(),
            tracks,
        });
    }
    if albums.is_empty() || c.more_from.is_some() {
        return;
    }
    // «More from»: the header names the artist (a linked run) and carries their avatar.
    let artist = header.and_then(|h| {
        let run = runs(h.get("title")).first()?;
        let id = parse::browse_id(run).filter(|id| id.starts_with("UC"))?;
        Some(YtArtistCard {
            id: ArtistId::new(id),
            name: text(h.get("title")),
            thumbnail: h.get("thumbnail").and_then(parse::thumbnail),
        })
    });
    if let Some(artist) = artist {
        c.more_from = Some((artist, albums));
    }
}

/// The second line of a web row or card, as text.
fn web_subtitle(entry: &Value) -> String {
    if let Some(row) = entry.get("musicResponsiveListItemRenderer") {
        let column = at(
            row,
            &[
                "flexColumns",
                "1",
                "musicResponsiveListItemFlexColumnRenderer",
                "text",
            ],
        );
        return text(column);
    }
    entry
        .get("musicTwoRowItemRenderer")
        .map(|card| text(card.get("subtitle")))
        .unwrap_or_default()
}

// -- The method ---------------------------------------------------------------------------------

/// The choice between the two clients, pure: the Android page if it parsed to something, else
/// the web page if it did, else what Android said (its error, or an empty page).
///
/// `web` is called only when the Android page is not enough; it returns `None` when no web page
/// was fetched. A web page that is empty or failed never replaces an Android answer; an Android
/// error followed by an empty web page is an empty page (YouTube answered, there is nothing).
pub fn choose(
    android: Result<TrackRelated>,
    web: impl FnOnce() -> Option<Result<TrackRelated>>,
) -> Result<TrackRelated> {
    if let Ok(page) = &android
        && !page.is_empty()
    {
        return android;
    }
    match web() {
        Some(Ok(page)) if !page.is_empty() => Ok(page),
        Some(Ok(page)) if android.is_err() => Ok(page),
        _ => android,
    }
}

impl InnerTube {
    /// The «Related» page of a track: `next` finds the page's id, `browse` reads it as
    /// `ANDROID_MUSIC` (signed out), and the web page stands in when that fails or is empty.
    /// A track without a related tab gives an empty page without a second request. Two requests
    /// normally, three on the fallback; nothing is cached here.
    pub async fn related(&self, id: &TrackId) -> Result<TrackRelated> {
        let next = self
            .call(
                "next",
                json!({ "videoId": id.as_str(), "isAudioOnly": true }),
            )
            .await?;
        let Some(browse_id) = related_browse_id(&next) else {
            return Ok(TrackRelated::default());
        };
        let android = self
            .call_as(&ANDROID_MUSIC, "browse", json!({ "browseId": browse_id }))
            .await
            .map(|resp| parse_android(&resp, id));
        let web = if android.as_ref().is_ok_and(|page| !page.is_empty()) {
            None
        } else {
            Some(
                self.browse(&browse_id)
                    .await
                    .map(|resp| parse_web(&resp, id)),
            )
        };
        choose(android, || web)
    }
}

#[cfg(test)]
mod tests;
