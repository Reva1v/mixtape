//! «О треке»: what YouTube Music shows under «Похожие» on its now-playing screen, as both apps
//! show it. The core reads and parses the page (`InnerTube::related`); this module turns its
//! types into the UI's, keeps the last pages in memory and says which links may be opened.
//! Nothing is written to the database: a row YouTube's Android client sends has no duration and
//! no artist ids, so it must not replace a richer stored one; a track reaches the library only
//! when it is played or queued.

use crate::search::CoverJob;
use mixtape_core::l10n::Lang;
use mixtape_core::{AlbumId, AlbumType, ArtistId, PlaylistId, TrackId};
use mixtape_library::likes::is_youtube_track;
use mixtape_yt::api::VideoKind;
use mixtape_yt::related::{
    AboutArtist, MoreFrom, RelatedAlbum, RelatedArtist, RelatedPlaylist, RelatedTrack, SongDetails,
    TextRun, TrackRelated, VersionBadge, VersionKind,
};
use serde::Serialize;
use std::sync::{Mutex, MutexGuard, PoisonError};
use ts_rs::TS;

// ---------- the page, as the UI gets it ----------

/// The seven sections, in the order of YouTube Music. A section YouTube sent nothing for is empty
/// (or `None`), and the UI leaves it out.
#[derive(Serialize, TS, Clone, Debug, PartialEq, Default)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct RelatedPage {
    pub similar: Vec<RelatedRow>,
    pub playlists: Vec<PlaylistCardView>,
    pub versions: Vec<RelatedRow>,
    pub artists: Vec<ArtistCardView>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub more_from: Option<MoreFromView>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub details: Option<DetailsView>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub about: Option<AboutView>,
}

/// A track of «Вам также может понравиться» or «Другие исполнения».
#[derive(Serialize, TS, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct RelatedRow {
    pub id: TrackId,
    pub title: String,
    /// The artists (or the channel of a video) joined with «, »; empty when YouTube sent none.
    pub artist: String,
    /// YouTube's play count (audio) or view count (video), when the row had one.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub plays: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub badge: Option<BadgeView>,
    pub explicit: bool,
    /// A music video or a plain upload: the number is views, not plays.
    pub video: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub cover_key: Option<String>,
}

#[derive(Serialize, TS, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum BadgeKind {
    Live,
    Cover,
    Remix,
    Other,
}

/// A version badge: the UI writes the three known kinds in its own words and shows `text`
/// (YouTube's, in the app language) for the rest.
#[derive(Serialize, TS, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct BadgeView {
    pub kind: BadgeKind,
    pub text: String,
}

#[derive(Serialize, TS, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct PlaylistCardView {
    pub id: PlaylistId,
    pub title: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub author: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub views: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub track_count: Option<u32>,
    /// YouTube's own second line, shown when no number parsed.
    pub subtitle: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub cover_key: Option<String>,
}

#[derive(Serialize, TS, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ArtistCardView {
    pub id: ArtistId,
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub subscribers: Option<u64>,
    pub subtitle: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub cover_key: Option<String>,
}

#[derive(Serialize, TS, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct AlbumCardView {
    pub id: AlbumId,
    pub title: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub album_type: Option<AlbumType>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub year: Option<u16>,
    pub explicit: bool,
    pub subtitle: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub cover_key: Option<String>,
}

/// «Ещё с канала <artist>».
#[derive(Serialize, TS, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct MoreFromView {
    pub artist_id: ArtistId,
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub avatar_key: Option<String>,
    pub albums: Vec<AlbumCardView>,
}

/// «Информация о композиции».
#[derive(Serialize, TS, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct DetailsView {
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub album_id: Option<AlbumId>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub album_title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub cover_key: Option<String>,
    /// «artist – title» as YouTube wrote it.
    pub line: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub plays: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub year: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub likes: Option<u64>,
    /// «10 млн прослушиваний • 2010» as YouTube wrote it, for when no number parsed.
    pub subtitle: String,
    /// «Отметок "Нравится": 7,7 тыс.» as YouTube wrote it, for when no number parsed.
    pub footer: String,
}

/// «Об исполнителе».
#[derive(Serialize, TS, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct AboutView {
    pub text: String,
    /// The source line: plain runs and links, in order.
    pub source: Vec<LinkRun>,
}

#[derive(Serialize, TS, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct LinkRun {
    pub text: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub url: Option<String>,
}

// ---------- the core's page -> the UI's ----------

/// YouTube separates words with no-break spaces in numbers and dates; lines that are cut with an
/// ellipsis (not wrapped) are better with the plain ones.
fn plain(s: &str) -> String {
    s.replace(['\u{a0}', '\u{202f}', '\u{2009}'], " ")
}

fn badge(b: VersionBadge) -> BadgeView {
    let kind = match b.kind {
        VersionKind::Live => BadgeKind::Live,
        VersionKind::Cover => BadgeKind::Cover,
        VersionKind::Remix => BadgeKind::Remix,
        VersionKind::Other => BadgeKind::Other,
    };
    BadgeView { kind, text: b.text }
}

/// The covers to fetch, gathered while the page is mapped.
#[derive(Default)]
struct Covers(Vec<CoverJob>);

impl Covers {
    /// `key` when there is a thumbnail to fetch for it (and the job is kept), otherwise none.
    fn key(&mut self, key: &str, url: Option<&str>) -> Option<String> {
        let url = url.filter(|u| !u.is_empty())?;
        self.0.push(CoverJob {
            key: key.to_owned(),
            url: url.to_owned(),
        });
        Some(key.to_owned())
    }
}

fn row(r: RelatedTrack, covers: &mut Covers) -> RelatedRow {
    let t = r.track;
    RelatedRow {
        cover_key: covers.key(t.id.as_str(), t.thumbnail.as_deref()),
        artist: t
            .artists
            .iter()
            .map(|a| a.name.as_str())
            .collect::<Vec<_>>()
            .join(", "),
        plays: t.plays,
        badge: r.badge.map(badge),
        explicit: r.explicit,
        video: t.kind == VideoKind::Video,
        id: t.id,
        title: t.title,
    }
}

fn playlist(p: RelatedPlaylist, covers: &mut Covers) -> PlaylistCardView {
    let c = p.card;
    PlaylistCardView {
        cover_key: covers.key(c.id.as_str(), c.thumbnail.as_deref()),
        subtitle: plain(&p.subtitle),
        views: p.views,
        track_count: c.track_count,
        author: c.author,
        id: c.id,
        title: c.title,
    }
}

fn artist(a: RelatedArtist, covers: &mut Covers) -> ArtistCardView {
    let c = a.card;
    ArtistCardView {
        cover_key: covers.key(c.id.as_str(), c.thumbnail.as_deref()),
        subtitle: plain(&a.subtitle),
        subscribers: a.subscribers,
        id: c.id,
        name: c.name,
    }
}

fn album(a: RelatedAlbum, covers: &mut Covers) -> AlbumCardView {
    let c = a.card;
    AlbumCardView {
        cover_key: covers.key(c.id.as_str(), c.thumbnail.as_deref()),
        subtitle: plain(&a.subtitle),
        album_type: c.album_type,
        year: c.year,
        explicit: a.explicit,
        id: c.id,
        title: c.title,
    }
}

fn more_from(m: MoreFrom, covers: &mut Covers) -> MoreFromView {
    let a = m.artist;
    MoreFromView {
        avatar_key: covers.key(a.id.as_str(), a.thumbnail.as_deref()),
        albums: m.albums.into_iter().map(|a| album(a, covers)).collect(),
        artist_id: a.id,
        name: a.name,
    }
}

/// The cover of «Информация» is the album's (under the album id) or, for a track with no album,
/// the track's own (under its id).
fn details(d: SongDetails, current: &TrackId, covers: &mut Covers) -> DetailsView {
    let key = d.album.as_ref().map_or(current.as_str(), |a| a.id.as_str());
    DetailsView {
        cover_key: covers.key(key, d.thumbnail.as_deref()),
        album_id: d.album.as_ref().map(|a| a.id.clone()),
        album_title: d.album.map(|a| a.title),
        line: plain(&d.line),
        plays: d.plays,
        year: d.year,
        likes: d.likes,
        subtitle: plain(&d.subtitle),
        footer: plain(&d.footer),
    }
}

fn about(a: AboutArtist) -> AboutView {
    let run = |r: TextRun| LinkRun {
        text: r.text,
        url: r.url,
    };
    AboutView {
        text: a.text,
        source: a.source.into_iter().map(run).collect(),
    }
}

/// Pure: the core's page for `current` → the UI's, and the covers to fetch for it, in the order
/// of the screen. An item with no thumbnail has no cover key (and no job); the UI then asks
/// `cover://` by the item's own id, which finds a stand-in.
pub fn to_page(r: TrackRelated, current: &TrackId) -> (RelatedPage, Vec<CoverJob>) {
    let mut covers = Covers::default();
    let page = RelatedPage {
        similar: r.similar.into_iter().map(|t| row(t, &mut covers)).collect(),
        playlists: r
            .playlists
            .into_iter()
            .map(|p| playlist(p, &mut covers))
            .collect(),
        versions: r
            .versions
            .into_iter()
            .map(|t| row(t, &mut covers))
            .collect(),
        artists: r
            .artists
            .into_iter()
            .map(|a| artist(a, &mut covers))
            .collect(),
        more_from: r.more_from.map(|m| more_from(m, &mut covers)),
        details: r.details.map(|d| details(d, current, &mut covers)),
        about: r.about.map(about),
    };
    (page, covers.0)
}

// ---------- the memory cache ----------

/// How many pages stay in memory (per track and language).
pub const CACHE_MAX: usize = 20;

/// A page as it is kept: with its cover jobs, so that a hit also brings back the covers the
/// cache cleanup has removed since.
#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub page: RelatedPage,
    pub covers: Vec<CoverJob>,
}

/// A page's key: the track and the language its texts are in.
type Key = (TrackId, Lang);

/// The last pages that were read; the least recently used goes first.
#[derive(Default)]
pub struct RelatedCache(Mutex<Vec<(Key, Entry)>>);

/// What there is to do for a track.
// The hit carries the page by value and lives only until the command answers: no box.
#[allow(clippy::large_enum_variant)]
#[derive(Clone, Debug, PartialEq)]
pub enum Look {
    /// Not a YouTube track (a local, SoundCloud or Bandcamp file): there is nothing to ask.
    NotYoutube,
    Cached(Entry),
    Ask,
}

impl RelatedCache {
    pub const fn new() -> Self {
        Self(Mutex::new(Vec::new()))
    }

    // Poisoning is ignored: every change leaves the list whole.
    fn pages(&self) -> MutexGuard<'_, Vec<(Key, Entry)>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// One lock for «is it there» and «take it», so no other page can push it out in between.
    /// A hit becomes the most recently used.
    pub fn look(&self, id: &TrackId, lang: Lang) -> Look {
        if !is_youtube_track(id) {
            return Look::NotYoutube;
        }
        let mut pages = self.pages();
        let Some(at) = pages.iter().position(|((i, l), _)| i == id && *l == lang) else {
            return Look::Ask;
        };
        let kept = pages.remove(at);
        let entry = kept.1.clone();
        pages.push(kept);
        Look::Cached(entry)
    }

    /// Keeps a page that was read, replacing an older one of the same track and language. An
    /// error has no way in, so the next try asks again.
    pub fn keep(&self, id: &TrackId, lang: Lang, entry: Entry) {
        let mut pages = self.pages();
        pages.retain(|((i, l), _)| !(i == id && *l == lang));
        pages.push(((id.clone(), lang), entry));
        if pages.len() > CACHE_MAX {
            pages.remove(0);
        }
    }
}

// ---------- links ----------

/// `url` when it may be opened: `http://` or `https://` (the scheme in any case) with something
/// after the `//` and no spaces or control characters. `javascript:`, `file:`, `intent:` and
/// the app's own schemes never reach the system.
pub fn web_url(url: &str) -> Option<&str> {
    let (scheme, rest) = url.split_once("://")?;
    let web = scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https");
    let clean = !url.chars().any(|c| c.is_whitespace() || c.is_control());
    (web && !rest.is_empty() && clean).then_some(url)
}

#[cfg(test)]
mod tests {
    use super::*;
    use mixtape_core::{AlbumRef, ArtistRef};
    use mixtape_yt::api::{YtAlbumCard, YtArtistCard, YtPlaylistCard, YtTrack};

    fn job(key: &str, url: &str) -> CoverJob {
        CoverJob {
            key: key.to_owned(),
            url: url.to_owned(),
        }
    }

    fn id(s: &str) -> TrackId {
        TrackId::new(s)
    }

    fn yt_track(
        i: &str,
        artists: &[&str],
        kind: VideoKind,
        plays: Option<u64>,
        thumb: Option<&str>,
    ) -> YtTrack {
        YtTrack {
            id: id(i),
            title: format!("title {i}"),
            artists: artists
                .iter()
                .map(|n| ArtistRef {
                    id: None,
                    name: (*n).to_owned(),
                })
                .collect(),
            album: None,
            duration_ms: 0,
            thumbnail: thumb.map(str::to_owned),
            kind,
            track_no: None,
            plays,
        }
    }

    fn rel_track(t: YtTrack, badge: Option<VersionBadge>, explicit: bool) -> RelatedTrack {
        RelatedTrack {
            track: t,
            subtitle: String::new(),
            badge,
            explicit,
        }
    }

    fn full() -> TrackRelated {
        TrackRelated {
            similar: vec![
                rel_track(
                    yt_track(
                        "sim000000a",
                        &["A"],
                        VideoKind::Audio,
                        Some(10),
                        Some("https://x/a"),
                    ),
                    None,
                    true,
                ),
                rel_track(
                    yt_track(
                        "sim000000b",
                        &["B", "C"],
                        VideoKind::Audio,
                        None,
                        Some("https://x/b"),
                    ),
                    None,
                    false,
                ),
            ],
            playlists: vec![
                RelatedPlaylist {
                    card: YtPlaylistCard {
                        id: PlaylistId::new("VLpl1"),
                        title: "Лав".into(),
                        author: Some("grigoriy".into()),
                        track_count: Some(629),
                        thumbnail: Some("https://x/pl1".into()),
                    },
                    subtitle: "Плейлист\u{a0}• grigoriy\u{a0}• 629 треков".into(),
                    views: None,
                },
                RelatedPlaylist {
                    card: YtPlaylistCard {
                        id: PlaylistId::new("VLpl2"),
                        title: "ВЕЧНЫЕ".into(),
                        author: None,
                        track_count: None,
                        thumbnail: None,
                    },
                    subtitle: "Плейлист".into(),
                    views: Some(775),
                },
            ],
            versions: vec![
                rel_track(
                    yt_track(
                        "ver000000a",
                        &["Король и Шут"],
                        VideoKind::Video,
                        Some(10_000_000),
                        Some("https://x/v1"),
                    ),
                    None,
                    false,
                ),
                rel_track(
                    yt_track(
                        "ver000000b",
                        &["MedvezhuT"],
                        VideoKind::Video,
                        Some(2_400_000),
                        None,
                    ),
                    Some(VersionBadge {
                        kind: VersionKind::Live,
                        text: "НАЖИВО".into(),
                    }),
                    false,
                ),
                rel_track(
                    yt_track(
                        "ver000000c",
                        &["Shadow"],
                        VideoKind::Video,
                        None,
                        Some("https://x/v3"),
                    ),
                    Some(VersionBadge {
                        kind: VersionKind::Cover,
                        text: "КАВЕР-ВЕРСИЯ".into(),
                    }),
                    false,
                ),
                rel_track(
                    yt_track("ver000000d", &["R"], VideoKind::Unknown, None, None),
                    Some(VersionBadge {
                        kind: VersionKind::Remix,
                        text: "РЕМИКС".into(),
                    }),
                    false,
                ),
                rel_track(
                    yt_track("ver000000e", &["O"], VideoKind::Audio, None, None),
                    Some(VersionBadge {
                        kind: VersionKind::Other,
                        text: "Караоке".into(),
                    }),
                    false,
                ),
            ],
            artists: vec![
                RelatedArtist {
                    card: YtArtistCard {
                        id: ArtistId::new("UCa"),
                        name: "КняZz".into(),
                        thumbnail: Some("https://x/ua".into()),
                    },
                    subtitle: "39,1 тыс.\u{a0}подписчиков".into(),
                    subscribers: Some(39_100),
                },
                RelatedArtist {
                    card: YtArtistCard {
                        id: ArtistId::new("UCb"),
                        name: "Горшенев".into(),
                        thumbnail: None,
                    },
                    subtitle: "154 тыс. подписчиков".into(),
                    subscribers: None,
                },
            ],
            more_from: Some(MoreFrom {
                artist: YtArtistCard {
                    id: ArtistId::new("UCkish"),
                    name: "Король и Шут".into(),
                    thumbnail: Some("https://x/kish".into()),
                },
                albums: vec![
                    RelatedAlbum {
                        card: YtAlbumCard {
                            id: AlbumId::new("MPREa"),
                            title: "Саундтрек".into(),
                            artists: vec![],
                            year: Some(2023),
                            album_type: Some(AlbumType::Album),
                            thumbnail: Some("https://x/al1".into()),
                        },
                        subtitle: "Альбом • 2023".into(),
                        explicit: false,
                    },
                    RelatedAlbum {
                        card: YtAlbumCard {
                            id: AlbumId::new("MPREb"),
                            title: "Single".into(),
                            artists: vec![],
                            year: None,
                            album_type: Some(AlbumType::Single),
                            thumbnail: None,
                        },
                        subtitle: "Сингл".into(),
                        explicit: true,
                    },
                ],
            }),
            details: Some(SongDetails {
                album: Some(AlbumRef {
                    id: AlbumId::new("MPREt"),
                    title: "Театръ демона".into(),
                }),
                thumbnail: Some("https://x/theatre".into()),
                line: "Король и Шут\u{a0}– Танец злобного гения".into(),
                plays: Some(10_000_000),
                year: Some(2010),
                likes: Some(7_700),
                subtitle: "10 млн воспроизведений • 2010".into(),
                footer: "Понравилось 7,7 тыс.\u{a0}пользователям".into(),
            }),
            about: Some(AboutArtist {
                text: "Рок-группа".into(),
                source: vec![
                    TextRun {
                        text: "Источник: ".into(),
                        url: None,
                    },
                    TextRun {
                        text: "Wikipedia".into(),
                        url: Some("https://uk.wikipedia.org/wiki/x".into()),
                    },
                ],
            }),
            source: Default::default(),
        }
    }

    #[test]
    fn every_section_comes_over_in_order() {
        let (p, _) = to_page(full(), &id("cur00000000"));
        assert_eq!(
            p.similar.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(),
            ["sim000000a", "sim000000b"]
        );
        assert_eq!(
            p.playlists
                .iter()
                .map(|c| c.title.as_str())
                .collect::<Vec<_>>(),
            ["Лав", "ВЕЧНЫЕ"]
        );
        assert_eq!(p.versions.len(), 5);
        assert_eq!(p.versions[0].id.as_str(), "ver000000a");
        assert_eq!(p.versions[4].id.as_str(), "ver000000e");
        assert_eq!(
            p.artists
                .iter()
                .map(|a| a.name.as_str())
                .collect::<Vec<_>>(),
            ["КняZz", "Горшенев"]
        );
        let m = p.more_from.expect("more from");
        assert_eq!(
            (m.artist_id.as_str(), m.name.as_str()),
            ("UCkish", "Король и Шут")
        );
        assert_eq!(
            m.albums.iter().map(|a| a.id.as_str()).collect::<Vec<_>>(),
            ["MPREa", "MPREb"]
        );
        assert_eq!(m.albums[0].album_type, Some(AlbumType::Album));
        assert_eq!(m.albums[0].year, Some(2023));
        assert!(m.albums[1].explicit);
        assert!(p.details.is_some());
        let a = p.about.expect("about");
        assert_eq!(a.text, "Рок-группа");
        assert_eq!(a.source.len(), 2);
        assert_eq!(a.source[0].url, None);
        assert_eq!(
            a.source[1].url.as_deref(),
            Some("https://uk.wikipedia.org/wiki/x")
        );
    }

    #[test]
    fn badges_keep_their_kind_and_text() {
        let (p, _) = to_page(full(), &id("cur00000000"));
        let got: Vec<_> = p
            .versions
            .iter()
            .map(|r| r.badge.as_ref().map(|b| (b.kind, b.text.as_str())))
            .collect();
        assert_eq!(
            got,
            [
                None,
                Some((BadgeKind::Live, "НАЖИВО")),
                Some((BadgeKind::Cover, "КАВЕР-ВЕРСИЯ")),
                Some((BadgeKind::Remix, "РЕМИКС")),
                Some((BadgeKind::Other, "Караоке")),
            ]
        );
        let json = serde_json::to_value(&p.versions[1]).unwrap();
        assert_eq!(json["badge"]["kind"], "live");
        assert_eq!(serde_json::to_value(BadgeKind::Other).unwrap(), "other");
        assert_eq!(serde_json::to_value(BadgeKind::Cover).unwrap(), "cover");
        assert_eq!(serde_json::to_value(BadgeKind::Remix).unwrap(), "remix");
    }

    #[test]
    fn a_video_is_flagged_and_artists_are_joined() {
        let (p, _) = to_page(full(), &id("cur00000000"));
        assert!(p.versions[0].video);
        assert!(!p.similar[0].video);
        assert!(!p.versions[3].video, "an unknown kind is not a video");
        assert_eq!(p.similar[1].artist, "B, C");
        assert!(p.similar[0].explicit);
        assert!(!p.similar[1].explicit);
    }

    #[test]
    fn numbers_pass_as_they_are() {
        let (p, _) = to_page(full(), &id("cur00000000"));
        assert_eq!(p.similar[0].plays, Some(10));
        assert_eq!(p.similar[1].plays, None);
        assert_eq!(p.versions[0].plays, Some(10_000_000));
        assert_eq!(p.playlists[0].views, None);
        assert_eq!(p.playlists[0].track_count, Some(629));
        assert_eq!(p.playlists[1].views, Some(775));
        assert_eq!(p.playlists[1].track_count, None);
        assert_eq!(p.artists[0].subscribers, Some(39_100));
        assert_eq!(p.artists[1].subscribers, None);
        let d = p.details.expect("details");
        assert_eq!(
            (d.plays, d.year, d.likes),
            (Some(10_000_000), Some(2010), Some(7_700))
        );
    }

    #[test]
    fn details_take_the_album_and_its_cover() {
        let (p, jobs) = to_page(full(), &id("cur00000000"));
        let d = p.details.expect("details");
        assert_eq!(d.album_id.as_ref().map(|a| a.as_str()), Some("MPREt"));
        assert_eq!(d.album_title.as_deref(), Some("Театръ демона"));
        assert_eq!(d.cover_key.as_deref(), Some("MPREt"));
        assert!(jobs.contains(&job("MPREt", "https://x/theatre")));
    }

    #[test]
    fn details_without_an_album_use_the_current_track_for_the_cover() {
        let mut r = full();
        r.details.as_mut().unwrap().album = None;
        let (p, jobs) = to_page(r, &id("cur00000000"));
        let d = p.details.expect("details");
        assert_eq!((d.album_id, d.album_title), (None, None));
        assert_eq!(d.cover_key.as_deref(), Some("cur00000000"));
        assert!(jobs.contains(&job("cur00000000", "https://x/theatre")));
    }

    #[test]
    fn cover_keys_are_the_ids_of_what_they_belong_to() {
        let (p, jobs) = to_page(full(), &id("cur00000000"));
        assert_eq!(p.similar[0].cover_key.as_deref(), Some("sim000000a"));
        assert_eq!(p.playlists[0].cover_key.as_deref(), Some("VLpl1"));
        assert_eq!(p.artists[0].cover_key.as_deref(), Some("UCa"));
        let m = p.more_from.unwrap();
        assert_eq!(m.avatar_key.as_deref(), Some("UCkish"));
        assert_eq!(m.albums[0].cover_key.as_deref(), Some("MPREa"));
        for pair in [
            ("sim000000a", "https://x/a"),
            ("VLpl1", "https://x/pl1"),
            ("ver000000a", "https://x/v1"),
            ("UCa", "https://x/ua"),
            ("UCkish", "https://x/kish"),
            ("MPREa", "https://x/al1"),
        ] {
            assert!(jobs.contains(&job(pair.0, pair.1)), "{pair:?}");
        }
    }

    #[test]
    fn an_item_without_a_url_has_no_key_and_no_job() {
        let (p, jobs) = to_page(full(), &id("cur00000000"));
        assert_eq!(p.playlists[1].cover_key, None);
        assert_eq!(p.artists[1].cover_key, None);
        assert_eq!(p.versions[1].cover_key, None);
        assert_eq!(p.more_from.unwrap().albums[1].cover_key, None);
        for gone in ["VLpl2", "UCb", "ver000000b", "MPREb"] {
            assert!(jobs.iter().all(|j| j.key != gone), "{gone}");
        }
        let mut keys: Vec<_> = jobs.iter().map(|j| j.key.as_str()).collect();
        keys.sort_unstable();
        keys.dedup();
        assert_eq!(keys.len(), jobs.len(), "no key twice");
    }

    #[test]
    fn an_empty_url_is_no_url() {
        let mut r = TrackRelated::default();
        r.similar.push(rel_track(
            yt_track("sim000000a", &["A"], VideoKind::Audio, None, Some("")),
            None,
            false,
        ));
        let (p, jobs) = to_page(r, &id("cur00000000"));
        assert_eq!(p.similar[0].cover_key, None);
        assert!(jobs.is_empty());
    }

    #[test]
    fn no_break_spaces_become_plain_ones_in_the_lines() {
        let (p, _) = to_page(full(), &id("cur00000000"));
        assert_eq!(p.playlists[0].subtitle, "Плейлист • grigoriy • 629 треков");
        assert_eq!(p.artists[0].subtitle, "39,1 тыс. подписчиков");
        let d = p.details.unwrap();
        assert_eq!(d.line, "Король и Шут – Танец злобного гения");
        assert_eq!(d.footer, "Понравилось 7,7 тыс. пользователям");
        assert!(!format!("{d:?}").contains('\u{a0}'));
    }

    #[test]
    fn an_empty_page_has_nothing() {
        let (p, jobs) = to_page(TrackRelated::default(), &id("cur00000000"));
        assert_eq!(p, RelatedPage::default());
        assert!(jobs.is_empty());
        let json = serde_json::to_value(&p).unwrap();
        assert_eq!(json["similar"], serde_json::json!([]));
        assert!(
            json.get("moreFrom").is_none()
                && json.get("details").is_none()
                && json.get("about").is_none()
        );
    }

    #[test]
    fn optional_fields_are_left_out_of_the_json_not_null() {
        let (p, _) = to_page(full(), &id("cur00000000"));
        let json = serde_json::to_value(&p.similar[1]).unwrap();
        assert!(
            json.get("plays").is_none()
                && json.get("badge").is_none()
                && json.get("coverKey").is_some()
        );
        let json = serde_json::to_value(&p.playlists[1]).unwrap();
        assert!(json.get("author").is_none() && json.get("coverKey").is_none());
        assert_eq!(json["views"], 775);
    }

    #[test]
    fn details_without_a_thumbnail_have_no_cover() {
        for thumbnail in [None, Some(String::new())] {
            let mut r = TrackRelated {
                details: full().details,
                ..Default::default()
            };
            r.details.as_mut().unwrap().thumbnail = thumbnail;
            let (p, jobs) = to_page(r, &id("cur00000000"));
            assert_eq!(p.details.unwrap().cover_key, None);
            assert!(jobs.is_empty());
        }
    }

    #[test]
    fn narrow_and_thin_no_break_spaces_become_plain_ones_too() {
        assert_eq!(plain("1\u{202f}000\u{2009}000\u{a0}+"), "1 000 000 +");
    }

    // ---- cache ----

    fn entry(title: &str) -> Entry {
        Entry {
            page: RelatedPage {
                playlists: vec![PlaylistCardView {
                    id: PlaylistId::new("VLx"),
                    title: title.into(),
                    author: None,
                    views: None,
                    track_count: None,
                    subtitle: String::new(),
                    cover_key: Some("VLx".into()),
                }],
                ..Default::default()
            },
            covers: vec![job("VLx", "https://x/pl")],
        }
    }

    /// An 11-character id, as YouTube's are.
    fn yt(i: usize) -> TrackId {
        id(&format!("trk{i:08}"))
    }

    fn kept(c: &RelatedCache, i: usize) -> bool {
        // Looks without touching the order, which `look` would.
        c.pages().iter().any(|((t, _), _)| *t == yt(i))
    }

    #[test]
    fn a_miss_asks_and_a_hit_brings_the_page_and_its_covers() {
        let c = RelatedCache::new();
        assert_eq!(c.look(&yt(1), Lang::Ru), Look::Ask);
        c.keep(&yt(1), Lang::Ru, entry("one"));
        assert_eq!(c.look(&yt(1), Lang::Ru), Look::Cached(entry("one")));
        assert_eq!(c.look(&yt(2), Lang::Ru), Look::Ask);
    }

    #[test]
    fn the_same_track_in_another_language_is_a_miss() {
        let c = RelatedCache::new();
        c.keep(&yt(1), Lang::Ru, entry("ru"));
        assert_eq!(c.look(&yt(1), Lang::Uk), Look::Ask);
        assert_eq!(c.look(&yt(1), Lang::En), Look::Ask);
    }

    #[test]
    fn the_21st_page_pushes_out_the_least_recently_used() {
        let c = RelatedCache::new();
        for i in 0..CACHE_MAX {
            c.keep(&yt(i), Lang::Ru, entry(&i.to_string()));
        }
        assert_eq!(c.pages().len(), CACHE_MAX);
        assert!(kept(&c, 0), "twenty fit");
        c.keep(&yt(CACHE_MAX), Lang::Ru, entry("new"));
        assert_eq!(c.pages().len(), CACHE_MAX);
        assert_eq!(c.look(&yt(0), Lang::Ru), Look::Ask);
        assert!(kept(&c, 1) && kept(&c, CACHE_MAX));
    }

    #[test]
    fn a_page_that_was_read_again_survives() {
        let c = RelatedCache::new();
        for i in 0..CACHE_MAX {
            c.keep(&yt(i), Lang::Ru, entry(&i.to_string()));
        }
        assert_eq!(c.look(&yt(0), Lang::Ru), Look::Cached(entry("0")));
        c.keep(&yt(100), Lang::Ru, entry("new"));
        assert!(kept(&c, 0), "just read, stays");
        assert!(!kept(&c, 1), "the next oldest goes");
    }

    #[test]
    fn the_same_key_replaces_and_does_not_duplicate() {
        let c = RelatedCache::new();
        c.keep(&yt(1), Lang::Ru, entry("old"));
        c.keep(&yt(2), Lang::Ru, entry("other"));
        c.keep(&yt(1), Lang::Ru, entry("new"));
        assert_eq!(c.pages().len(), 2);
        assert_eq!(c.look(&yt(1), Lang::Ru), Look::Cached(entry("new")));
    }

    #[test]
    fn ids_youtube_does_not_have_are_never_asked_about() {
        let c = RelatedCache::new();
        for other in [
            "local0123456789a",
            "sc0123456789abcdef",
            "bc0123456789abcdef",
            "local012345", // eleven characters
            "",
        ] {
            let other = id(other);
            assert_eq!(c.look(&other, Lang::En), Look::NotYoutube, "{other:?}");
            c.keep(&other, Lang::En, entry("kept"));
            assert_eq!(c.look(&other, Lang::En), Look::NotYoutube, "{other:?}");
        }
        assert_eq!(
            c.look(&id("lOcal012345"), Lang::En),
            Look::Ask,
            "the prefix is lower case"
        );
    }

    // ---- links ----

    #[test]
    fn web_links_pass() {
        for url in [
            "https://uk.wikipedia.org/wiki/Король_и_Шут",
            "http://creativecommons.org/licenses/by-sa/3.0/legalcode",
            "HTTPS://uk.wikipedia.org/wiki/X",
            "Http://example.com",
            "https://example.com/a?b=c#d",
        ] {
            assert_eq!(web_url(url), Some(url), "{url}");
        }
    }

    #[test]
    fn everything_else_is_refused() {
        for url in [
            "javascript:alert(1)",
            "file:///sdcard/x",
            "intent://scan/#Intent;scheme=zxing;end",
            "mixtape://open",
            "",
            "https:/x",
            "https//x",
            "ht tps://x.org",
            " https://x.org",
            "https://",
            "https://x.org/a b",
            "https://x.org/\n",
            "https://x.org/\u{0}",
            "ftp://x.org",
            "https:// x.org",
            "x://https://y",
        ] {
            assert_eq!(web_url(url), None, "{url:?}");
        }
    }
}
