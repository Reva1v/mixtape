//! The `YtMusic` boundary: what the rest of Mixtape may ask YouTube Music, in domain types.
//! `InnerTube` is the only implementation; sync code is generic so tests can fake it.

use crate::innertube::{InnerTube, MAX_PAGES};
use crate::parse::{self, at, find_all, find_first, runs, text};
use crate::tv::{self, ArtistMix};
use crate::{Result, YtError};
use mixtape_core::{AlbumId, AlbumRef, AlbumType, ArtistId, ArtistRef, PlaylistId, TrackId, tr};
use serde_json::{Value, json};
use std::collections::HashSet;
use std::future::Future;

/// The list of a playlist page as the TV sends it.
pub(crate) const TV_ROWS: &str = "playlistVideoListRenderer";
/// Upper bound on continuation pages of a TV list (15 rows each → 30k rows).
const TV_MAX_PAGES: usize = 2000;

/// What kind of upload a video is: the audio-only "art track" or a music video.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VideoKind {
    Audio,
    Video,
    Unknown,
}

#[derive(Debug, Clone, PartialEq)]
pub struct YtTrack {
    pub id: TrackId,
    pub title: String,
    pub artists: Vec<ArtistRef>,
    pub album: Option<AlbumRef>,
    pub duration_ms: u64,
    /// Small thumbnail URL as YouTube sent it; see `thumbs` for the large one.
    pub thumbnail: Option<String>,
    pub kind: VideoKind,
    pub track_no: Option<u32>,
    /// YouTube's play or view count from the row, when it gave one.
    pub plays: Option<u64>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct YtAlbumCard {
    pub id: AlbumId,
    pub title: String,
    pub artists: Vec<ArtistRef>,
    pub year: Option<u16>,
    pub album_type: Option<AlbumType>,
    pub thumbnail: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct YtAlbum {
    pub card: YtAlbumCard,
    /// `OLAK5uy_…` playlist with the album's audio tracks.
    pub playlist_id: Option<String>,
    pub tracks: Vec<YtTrack>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct YtPlaylistCard {
    /// Browse id, `VL…`.
    pub id: PlaylistId,
    pub title: String,
    pub author: Option<String>,
    pub track_count: Option<u32>,
    pub thumbnail: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct YtPlaylist {
    pub card: YtPlaylistCard,
    pub tracks: Vec<YtTrack>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct YtArtistCard {
    pub id: ArtistId,
    pub name: String,
    pub thumbnail: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct YtArtist {
    pub card: YtArtistCard,
    pub top_tracks: Vec<YtTrack>,
    /// Albums, EPs and singles, newest first as YouTube lists them.
    pub discography: Vec<YtAlbumCard>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Account {
    pub name: String,
    pub handle: Option<String>,
    pub avatar: Option<String>,
}

pub trait YtMusic: Send + Sync {
    fn account(&self) -> impl Future<Output = Result<Account>> + Send;
    fn liked_tracks(&self) -> impl Future<Output = Result<Vec<YtTrack>>> + Send;
    fn library_playlists(&self) -> impl Future<Output = Result<Vec<YtPlaylistCard>>> + Send;
    fn library_albums(&self) -> impl Future<Output = Result<Vec<YtAlbumCard>>> + Send;
    /// Artists the user subscribed to.
    fn library_artists(&self) -> impl Future<Output = Result<Vec<YtArtistCard>>> + Send;
    fn playlist(&self, id: &PlaylistId) -> impl Future<Output = Result<YtPlaylist>> + Send;
    fn album(&self, id: &AlbumId) -> impl Future<Output = Result<YtAlbum>> + Send;
    fn artist(&self, id: &ArtistId) -> impl Future<Output = Result<YtArtist>> + Send;
    /// One song by video id, with album and artists, as the watch page shows it.
    fn track(&self, id: &TrackId) -> impl Future<Output = Result<YtTrack>> + Send;
}

impl InnerTube {
    /// Changes whenever the account's liked list does, at the cost of one request: a like
    /// moves the first page, an unlike anywhere changes the count the header shows.
    pub async fn liked_fingerprint(&self) -> Result<u64> {
        use std::hash::{Hash, Hasher};
        let page = self.browse_signed_in("VLLM").await?;
        let mut h = std::collections::hash_map::DefaultHasher::new();
        let (count, first) = if self.is_google() {
            let items = tv::first_list(&page, TV_ROWS).map_or(&[][..], |(items, _)| items);
            (tv::page_header(&page).map(tv::header_byline), tv::tiles(items).filter_map(tv::song).collect())
        } else {
            let count = text(page_header(&page).and_then(|h| h.get("secondSubtitle")));
            let (items, _) = parse::shelf_items(&page);
            (Some(count), items.iter().filter_map(|i| row_track(i)).collect::<Vec<_>>())
        };
        count.unwrap_or_default().hash(&mut h);
        for t in &first {
            t.id.as_str().hash(&mut h);
        }
        Ok(h.finish())
    }

    /// Every item of the TV list `key`, from its first page to the last; `None` when the first
    /// page has no such list. A page that fails or has no list fails the whole read: half a
    /// list would look like songs taken out of it.
    pub(crate) async fn tv_items(&self, first: &Value, key: &str) -> Result<Option<Vec<Value>>> {
        let Some((items, mut token)) = tv::first_list(first, key) else { return Ok(None) };
        let mut out = items.to_vec();
        let mut asked = HashSet::new();
        while let Some(t) = token.take() {
            // The same token again would read the same pages for ever.
            if !asked.insert(t.clone()) {
                break;
            }
            if asked.len() > TV_MAX_PAGES {
                return Err(YtError::Parse("browse: the list does not end".into()));
            }
            let page = self.call_tv("browse", json!({ "continuation": t })).await?;
            let (items, next) = tv::next_list(&page)
                .ok_or_else(|| YtError::Parse("browse: a continuation without a list".into()))?;
            out.extend_from_slice(items);
            token = next;
        }
        Ok(Some(out))
    }

    async fn tv_account(&self) -> Result<Account> {
        let resp = self.call_tv("account/accounts_list", json!({})).await?;
        let items = find_all(&resp, "accountItem");
        let item = items
            .iter()
            .find(|i| i.get("isSelected").and_then(Value::as_bool) == Some(true))
            .or_else(|| items.first())
            .ok_or(YtError::Auth)?;
        Ok(Account {
            name: text(item.get("accountName")),
            // The byline may be an address or a subscriber count instead.
            handle: ["channelHandle", "accountByline"]
                .iter()
                .map(|k| text(item.get(k)))
                .find(|s| s.starts_with('@')),
            avatar: item.get("accountPhoto").and_then(parse::thumbnail),
        })
    }

    async fn tv_liked(&self) -> Result<Vec<YtTrack>> {
        let page = self.browse_signed_in("VLLM").await?;
        let rows = self.tv_items(&page, TV_ROWS).await?.unwrap_or_default();
        let mut seen = HashSet::new();
        let tracks: Vec<YtTrack> =
            tv::tiles(&rows).filter_map(tv::song).filter(|t| seen.insert(t.id.clone())).collect();
        // Nothing read where the page counts songs (or is not a list page at all) is a page we
        // cannot read, and the sync would take every like off for it.
        if tracks.is_empty()
            && tv::page_header(&page).is_none_or(|h| tv::header_count(h).is_some_and(|n| n > 0))
        {
            return Err(YtError::Parse("browse VLLM: no liked songs could be read".into()));
        }
        self.with_details(tracks).await
    }

    /// The songs of a generated mix, each once: it may offer pages without end, so reading stops
    /// at [`MIX_ROWS`] songs or at a page with nothing new.
    async fn tv_mix_rows(&self, first: &Value) -> Result<Vec<YtTrack>> {
        let mut seen = HashSet::new();
        let mut out: Vec<YtTrack> = Vec::new();
        let mut list = tv::first_list(first, TV_ROWS).map(|(items, next)| (items.to_vec(), next));
        while let Some((items, next)) = list {
            let had = out.len();
            out.extend(tv::tiles(&items).filter_map(tv::song).filter(|t| seen.insert(t.id.clone())));
            let Some(token) = next.filter(|_| out.len() > had && out.len() < MIX_ROWS) else { break };
            let page = self.call_tv("browse", json!({ "continuation": token })).await?;
            list = tv::next_list(&page).map(|(items, next)| (items.to_vec(), next));
        }
        Ok(out)
    }

    /// The cards of a library tab of the TV.
    async fn tv_grid<T>(&self, browse_id: &str, map: fn(&Value) -> Option<T>) -> Result<Vec<T>> {
        let page = self.browse_signed_in(browse_id).await?;
        let items = self.tv_items(&page, "gridRenderer").await?.unwrap_or_default();
        Ok(tv::tiles(&items).filter_map(map).collect())
    }

    async fn tv_artists(&self) -> Result<Vec<YtArtistCard>> {
        let page = self.browse_signed_in("FEmusic_library_corpus_artists").await?;
        let items = self.tv_items(&page, "gridRenderer").await?.unwrap_or_default();
        let tiles: Vec<&Value> = tv::tiles(&items).collect();
        let card = async |tile: Option<&&Value>| -> Result<Option<YtArtistCard>> {
            let Some(tile) = tile else { return Ok(None) };
            match (tv::artist(tile), tv::artist_mix(tile)) {
                (Some(card), _) => Ok(Some(card)),
                (None, Some(mix)) => self.artist_of_mix(mix).await,
                (None, None) => Ok(None),
            }
        };
        let mut out = Vec::new();
        let mut seen = HashSet::new();
        // A request for each artist, four at a time: a person may wait for the list.
        for four in tiles.chunks(4) {
            let (a, b, c, d) = tokio::try_join!(
                card(four.first()),
                card(four.get(1)),
                card(four.get(2)),
                card(four.get(3))
            )?;
            out.extend([a, b, c, d].into_iter().flatten().filter(|c| seen.insert(c.id.clone())));
        }
        Ok(out)
    }

    /// The channel of an artist listed by their mix: the mix's songs link it under the name.
    async fn artist_of_mix(&self, mix: ArtistMix) -> Result<Option<YtArtistCard>> {
        let wanted = mix.name.trim().to_lowercase();
        let id = self
            .queue_of(&mix.playlist_id)
            .await?
            .into_iter()
            .flat_map(|t| t.artists)
            .filter(|a| a.name.trim().to_lowercase() == wanted)
            .find_map(|a| a.id.filter(|id| id.as_str().starts_with("UC")));
        if id.is_none() {
            tracing::debug!("a followed artist's mix does not name them: left out");
        }
        Ok(id.map(|id| YtArtistCard { id, name: mix.name, thumbnail: mix.thumbnail }))
    }

    pub(crate) async fn tv_playlist(&self, browse_id: String) -> Result<YtPlaylist> {
        let page = match self.browse_signed_in(&browse_id).await {
            // The TV has no page for some saved lists (an endless mix, for one).
            Err(YtError::Unavailable(_)) => return Err(playlist_not_found()),
            page => page?,
        };
        let tracks: Vec<YtTrack> = if is_generated_radio(&browse_id) {
            self.tv_mix_rows(&page).await?
        } else {
            let rows = self.tv_items(&page, TV_ROWS).await?.unwrap_or_default();
            tv::tiles(&rows).filter_map(tv::song).collect()
        };
        let tracks = self.with_details(tracks).await?;
        let header = tv::page_header(&page);
        let card = YtPlaylistCard {
            id: PlaylistId::new(browse_id),
            title: text(header.and_then(|h| h.get("title"))),
            author: header.and_then(tv::header_author),
            track_count: header.and_then(tv::header_count).or(Some(tracks.len() as u32)),
            thumbnail: header.and_then(|h| h.get("thumbnail")).and_then(parse::thumbnail),
        };
        if card.title.is_empty() && tracks.is_empty() {
            return Err(playlist_not_found());
        }
        Ok(YtPlaylist { card, tracks })
    }

    /// Rows of a song list (playlist, likes) across every continuation page.
    async fn all_rows(&self, first: &Value) -> Result<Vec<YtTrack>> {
        let (items, mut token) = parse::shelf_items(first);
        let mut tracks: Vec<YtTrack> = items.iter().filter_map(|i| row_track(i)).collect();
        for _ in 0..MAX_PAGES {
            let Some(t) = token.take() else { break };
            let page = self.browse_continuation(&t).await?;
            let (items, next) = parse::continuation_items(&page);
            tracks.extend(items.iter().filter_map(|i| row_track(i)));
            token = next;
        }
        Ok(tracks)
    }

    async fn all_grid<T>(&self, first: &Value, map: impl Fn(&Value) -> Option<T>) -> Result<Vec<T>> {
        let (items, mut token) = parse::grid_items(first);
        let mut out: Vec<T> = items.iter().filter_map(|i| i.get("musicTwoRowItemRenderer").and_then(&map)).collect();
        for _ in 0..MAX_PAGES {
            let Some(t) = token.take() else { break };
            let page = self.browse_continuation(&t).await?;
            let (items, next) = parse::continuation_items(&page);
            out.extend(items.iter().filter_map(|i| i.get("musicTwoRowItemRenderer").and_then(&map)));
            token = next;
        }
        Ok(out)
    }
}

fn row_track(item: &Value) -> Option<YtTrack> {
    parse::list_item_track(item.get("musicResponsiveListItemRenderer")?)
}

/// A radio YouTube generates (`RDAT…`, `RDTMAK…`, `RDEM…`), with or without `VL`. It has no
/// end: every page offers another, mostly of repeats. `RDCLAK…` lists are curated and finite.
pub fn is_generated_radio(id: &str) -> bool {
    let id = id.strip_prefix("VL").unwrap_or(id);
    id.starts_with("RD") && !id.starts_with("RDCLAK")
}

/// The first page's tracks, each once.
fn first_page_once(page: &Value) -> Vec<YtTrack> {
    let (items, _) = parse::shelf_items(page);
    let mut seen = std::collections::HashSet::new();
    items.iter().filter_map(|i| row_track(i)).filter(|t| seen.insert(t.id.clone())).collect()
}

impl YtMusic for InnerTube {
    async fn account(&self) -> Result<Account> {
        if self.is_google() {
            return self.tv_account().await;
        }
        let resp = self.call("account/account_menu", json!({})).await?;
        let header = find_first(&resp, "activeAccountHeaderRenderer").ok_or(YtError::Auth)?;
        Ok(Account {
            name: text(header.get("accountName")),
            handle: header.get("channelHandle").map(|h| text(Some(h))).filter(|s| !s.is_empty()),
            avatar: header.get("accountPhoto").and_then(parse::thumbnail),
        })
    }

    async fn liked_tracks(&self) -> Result<Vec<YtTrack>> {
        if self.is_google() {
            return self.tv_liked().await;
        }
        let page = self.browse_signed_in("VLLM").await?;
        self.all_rows(&page).await
    }

    async fn library_playlists(&self) -> Result<Vec<YtPlaylistCard>> {
        let mut out = if self.is_google() {
            self.tv_grid("FEmusic_liked_playlists", tv::playlist).await?
        } else {
            let page = self.browse_signed_in("FEmusic_liked_playlists").await?;
            self.all_grid(&page, parse::two_row_playlist).await?
        };
        // Likes are a source of their own; "Episodes for later" is not music; an album's audio
        // playlist is a saved album.
        out.retain(|p| {
            let id = p.id.as_str();
            id != "VLLM" && id != "VLSE" && !id.starts_with("VLOLAK")
        });
        Ok(out)
    }

    async fn library_albums(&self) -> Result<Vec<YtAlbumCard>> {
        if self.is_google() {
            return self.tv_grid("FEmusic_liked_albums", tv::album).await;
        }
        let page = self.browse_signed_in("FEmusic_liked_albums").await?;
        self.all_grid(&page, parse::two_row_album).await
    }

    async fn library_artists(&self) -> Result<Vec<YtArtistCard>> {
        if self.is_google() {
            return self.tv_artists().await;
        }
        let page = self.browse_signed_in("FEmusic_library_corpus_artists").await?;
        let (items, mut token) = parse::shelf_items(&page);
        let pick = |i: &&Value| i.get("musicResponsiveListItemRenderer").and_then(parse::list_item_artist);
        let mut out: Vec<YtArtistCard> = items.iter().filter_map(pick).collect();
        for _ in 0..MAX_PAGES {
            let Some(t) = token.take() else { break };
            let page = self.browse_continuation(&t).await?;
            let (items, next) = parse::continuation_items(&page);
            out.extend(items.iter().filter_map(pick));
            token = next;
        }
        Ok(out)
    }

    async fn playlist(&self, id: &PlaylistId) -> Result<YtPlaylist> {
        let browse_id = if id.as_str().starts_with("VL") { id.0.clone() } else { format!("VL{}", id) };
        if self.is_google() && !is_catalogue_list(&browse_id) {
            return self.tv_playlist(browse_id).await;
        }
        let page = self.browse(&browse_id).await?;
        let header = page_header(&page);
        let tracks = if is_generated_radio(&browse_id) { first_page_once(&page) } else { self.all_rows(&page).await? };
        let second = text(header.and_then(|h| h.get("secondSubtitle")));
        let card = YtPlaylistCard {
            id: PlaylistId::new(browse_id),
            title: text(header.and_then(|h| h.get("title"))),
            author: header
                .and_then(|h| h.get("facepile").or_else(|| h.get("straplineTextOne")))
                .map(|v| text(find_first(v, "text").or(Some(v))))
                .filter(|s| !s.is_empty()),
            track_count: parse::leading_number(&second).or(Some(tracks.len() as u32)),
            thumbnail: header.and_then(|h| h.get("thumbnail")).and_then(parse::thumbnail),
        };
        if card.title.is_empty() && tracks.is_empty() {
            return Err(playlist_not_found());
        }
        Ok(YtPlaylist { card, tracks })
    }

    async fn album(&self, id: &AlbumId) -> Result<YtAlbum> {
        let page = self.browse(id.as_str()).await?;
        let header = page_header(&page).ok_or_else(|| YtError::Unavailable(tr("Album not found", "Альбом не знайдено", "альбом не найден").into()))?;
        let sub = runs(header.get("subtitle"));
        let artists = parse::artists_from_runs(runs(header.get("straplineTextOne")));
        let card = YtAlbumCard {
            id: id.clone(),
            title: text(header.get("title")),
            artists: artists.clone(),
            year: sub.iter().find_map(|r| parse::year(r.get("text").and_then(Value::as_str).unwrap_or(""))),
            album_type: sub.first().and_then(|r| parse::album_type(r.get("text").and_then(Value::as_str)?)),
            thumbnail: header.get("thumbnail").and_then(parse::thumbnail),
        };
        let album_ref = AlbumRef { id: id.clone(), title: card.title.clone() };
        let mut tracks = self.all_rows(&page).await?;
        for t in &mut tracks {
            if t.artists.is_empty() {
                t.artists = artists.clone();
            }
            t.album.get_or_insert_with(|| album_ref.clone());
            if t.thumbnail.is_none() {
                t.thumbnail = card.thumbnail.clone();
            }
        }
        let playlist_id = find_all(&page, "playlistId")
            .into_iter()
            .filter_map(Value::as_str)
            .find(|p| p.starts_with("OLAK"))
            .map(str::to_owned);
        Ok(YtAlbum { card, playlist_id, tracks })
    }

    async fn artist(&self, id: &ArtistId) -> Result<YtArtist> {
        let page = self.browse(id.as_str()).await?;
        let header = page
            .get("header")
            .and_then(|h| h.as_object()?.values().next())
            .ok_or_else(|| YtError::Unavailable(tr("Artist not found", "Виконавця не знайдено", "исполнитель не найден").into()))?;
        let card = YtArtistCard {
            id: id.clone(),
            name: text(header.get("title")),
            thumbnail: header.get("thumbnail").and_then(parse::thumbnail),
        };
        let top_tracks = parse::shelf_items(&page).0.iter().filter_map(|i| row_track(i)).collect();
        let mut discography: Vec<YtAlbumCard> = Vec::new();
        for shelf in find_all(&page, "musicCarouselShelfRenderer") {
            let items = shelf.get("contents").and_then(Value::as_array).map(Vec::as_slice).unwrap_or(&[]);
            let cards: Vec<YtAlbumCard> =
                items.iter().filter_map(|i| i.get("musicTwoRowItemRenderer").and_then(parse::two_row_album)).collect();
            if cards.is_empty() {
                continue;
            }
            // "See all" pages list only years; the shelf title ("Синглы и EP") gives the type.
            let shelf_type = parse::album_type(&text(shelf.get("header").and_then(|h| find_first(h, "title"))));
            let typed = |mut a: YtAlbumCard| {
                a.album_type = a.album_type.or(shelf_type);
                a
            };
            // A full list sits behind "more" (`UC…` + params); the library shelf (`MPLA…`) is ours already.
            let more = shelf.get("header").and_then(|h| find_first(h, "browseEndpoint"));
            let more = more.and_then(|b| Some((b.get("browseId")?.as_str()?, b.get("params")?.as_str()?)));
            match more {
                Some((bid, _)) if bid.starts_with("MPLA") => continue,
                Some((bid, params)) => {
                    let all = self.browse_params(bid, params).await?;
                    discography.extend(self.all_grid(&all, parse::two_row_album).await?.into_iter().map(typed));
                }
                None => discography.extend(cards.into_iter().map(typed)),
            }
        }
        let mut seen = std::collections::HashSet::new();
        discography.retain(|a| seen.insert(a.id.clone()));
        Ok(YtArtist { card, top_tracks, discography })
    }

    async fn track(&self, id: &TrackId) -> Result<YtTrack> {
        let resp = self.call("next", json!({ "videoId": id.as_str(), "isAudioOnly": true })).await?;
        let item = find_all(&resp, "playlistPanelVideoRenderer")
            .into_iter()
            .find(|v| v.get("videoId").and_then(Value::as_str) == Some(id.as_str()))
            .ok_or_else(|| YtError::Unavailable(tr("Track unavailable", "Трек недоступний", "трек недоступен").into()))?;
        parse::panel_track(item).ok_or_else(|| YtError::Parse("next: playlistPanelVideoRenderer".into()))
    }
}

fn playlist_not_found() -> YtError {
    YtError::Unavailable(
        tr("Playlist not found or hidden", "Плейлист не знайдено або приховано", "плейлист не найден или скрыт").into(),
    )
}

/// Songs read of a generated mix: about what the web client's first page has.
const MIX_ROWS: usize = 50;

/// Lists of the catalogue, read without the account under a Google session too: an album's
/// audio playlist, curated lists and the mixes of a song or an artist. Any other list may be
/// the account's own, or private.
fn is_catalogue_list(id: &str) -> bool {
    let id = id.strip_prefix("VL").unwrap_or(id);
    ["OLAK", "RDCLAK", "RDAMVM", "RDEM", "RDAT"].iter().any(|p| id.starts_with(p))
}

/// The header of an album or playlist page, wherever this layout version keeps it.
fn page_header(page: &Value) -> Option<&Value> {
    find_first(page, "musicResponsiveHeaderRenderer")
        .or_else(|| find_first(page, "musicDetailHeaderRenderer"))
        .or_else(|| at(page, &["header"]).and_then(|h| h.as_object()?.values().next()))
}

#[cfg(test)]
mod radio_tests {
    use super::*;

    #[test]
    fn only_generated_radios_are_endless() {
        for id in ["VLRDATgy", "RDATgy", "VLRDTMAK5uy_x", "RDEMabc"] {
            assert!(is_generated_radio(id), "{id}");
        }
        for id in ["VLRDCLAK5uy_z", "RDCLAK5uy_z", "VLPLabc", "PLabc", "VLLM"] {
            assert!(!is_generated_radio(id), "{id}");
        }
    }
}

#[cfg(test)]
mod google_tests {
    use super::*;
    use crate::google::{GoogleApp, GoogleSession};
    use crate::queue::made_up as queue;
    use crate::test_server::{Seen, Server, serve};
    use crate::tv::made_up::*;

    /// A client signed in by Google: the TV answers come from `tv`, the queue knows every id
    /// that does not start with `unknown`.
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
        yt.set_google_app(GoogleApp::new("id", "secret").with_base(&server.base));
        yt.set_google(Some(GoogleSession { refresh: "r".into(), access: "a".into(), expires_at: u64::MAX }));
        (server, yt)
    }

    fn rows(ids: &[&str]) -> Vec<Value> {
        ids.iter().map(|id| song_tile(id, "T", "A")).collect()
    }

    fn ids(tracks: &[YtTrack]) -> Vec<&str> {
        tracks.iter().map(|t| t.id.as_str()).collect()
    }

    /// Likes on three pages; a repeated song and, on the last page, a token seen before.
    fn liked(r: &Seen) -> Value {
        match r.json()["continuation"].as_str() {
            None => playlist_page("Liked", "4 songs", &rows(&["a", "b"]), Some("p2")),
            Some("p2") => playlist_next(&rows(&["b", "unknown1"]), Some("p3")),
            _ => playlist_next(&rows(&["c"]), Some("p2")),
        }
    }

    #[tokio::test]
    async fn likes_are_read_to_the_end_in_order_without_repeats_and_with_details() {
        let (server, yt) = account(liked).await;
        let got = yt.liked_tracks().await.unwrap();
        assert_eq!(ids(&got), ["a", "b", "unknown1", "c"]);
        assert_eq!(got[0].artists[0].id.as_ref().unwrap().as_str(), "UClinked");
        assert_eq!(got[0].album.as_ref().unwrap().id.as_str(), "MPREb_r");
        assert_eq!(got[2].artists[0].name, "A");
        let seen = server.seen();
        let browses: Vec<&Seen> = seen.iter().filter(|r| r.path.contains("/browse?")).collect();
        assert_eq!(browses.len(), 3, "the repeated token ends the list");
        assert_eq!(browses[0].json()["browseId"], "VLLM");
        assert!(browses.iter().all(|r| r.header("authorization") == Some("Bearer a")));
        let asked = seen.iter().find(|r| r.path.contains("get_queue")).unwrap();
        assert_eq!(asked.header("authorization"), None, "details without the account");
    }

    #[tokio::test]
    async fn a_broken_later_page_fails_the_whole_read() {
        for broken in [json!({}), json!({"continuationContents": {}})] {
            let (_server, yt) = account(move |r| match r.json()["continuation"].as_str() {
                None => playlist_page("Liked", "4 songs", &rows(&["a"]), Some("p2")),
                _ => broken.clone(),
            })
            .await;
            let got = yt.liked_tracks().await;
            assert!(matches!(got, Err(YtError::Parse(_))), "{got:?}");
        }
    }

    #[tokio::test]
    async fn a_failed_details_request_fails_the_list() {
        let server = serve(|r| {
            if r.path.contains("get_queue") {
                (500, "{}".into())
            } else {
                (200, playlist_page("Liked", "1 song", &rows(&["a"]), None).to_string())
            }
        })
        .await;
        let mut yt = InnerTube::new("en", "US").unwrap();
        yt.set_hosts(&server.base);
        yt.set_google(Some(GoogleSession { refresh: "r".into(), access: "a".into(), expires_at: u64::MAX }));
        assert!(matches!(yt.liked_tracks().await, Err(YtError::Network(_))));
    }

    #[tokio::test]
    async fn no_likes_is_an_empty_list_and_an_unreadable_page_is_not() {
        let (_server, yt) = account(|_| playlist_page("Liked", "No songs", &[], None)).await;
        assert!(yt.liked_tracks().await.unwrap().is_empty());

        let (_server, yt) = account(|_| playlist_page("Liked", "9 songs", &[], None)).await;
        assert!(matches!(yt.liked_tracks().await, Err(YtError::Parse(_))));

        let (_server, yt) = account(|_| json!({"responseContext": logged_in()})).await;
        assert!(matches!(yt.liked_tracks().await, Err(YtError::Parse(_))));
    }

    #[tokio::test]
    async fn the_fingerprint_follows_the_count_and_the_first_page() {
        async fn print(count: &'static str, first: &'static str) -> u64 {
            let (server, yt) =
                account(move |_| playlist_page("Liked", count, &rows(&[first]), Some("p2"))).await;
            let got = yt.liked_fingerprint().await.unwrap();
            assert_eq!(server.seen().len(), 1, "one light request");
            got
        }
        let same = print("2 songs", "a").await;
        assert_eq!(same, print("2 songs", "a").await);
        assert_ne!(same, print("1 song", "a").await);
        assert_ne!(same, print("2 songs", "b").await);
    }

    #[tokio::test]
    async fn library_playlists_drop_likes_episodes_and_albums() {
        let (_server, yt) = account(|r| {
            let card = |id: &str| {
                with_links(tile("PLAYLIST", "v", id, &["Me", "Playlist • 2 songs"]), Some(id), &[])
            };
            match r.json()["continuation"].as_str() {
                None => grid_page(&[card("VLLM"), card("VLSE"), card("VLOLAK5uy_a"), card("VLPLone")], Some("g2")),
                Some(_) => json!({"continuationContents": {"gridContinuation": {"items": [card("VLPLtwo")]}}}),
            }
        })
        .await;
        let got = yt.library_playlists().await.unwrap();
        let got: Vec<&str> = got.iter().map(|p| p.id.as_str()).collect();
        assert_eq!(got, ["VLPLone", "VLPLtwo"]);
    }

    /// Mix pages without end: page `n` has `per` songs of its own, or repeats when `n` > `fresh`.
    fn endless(per: usize, fresh: usize) -> impl Fn(&Seen) -> Value {
        move |r| {
            let n = r.json()["continuation"].as_str().map_or(1, |t| t.parse::<usize>().unwrap());
            let page = n.min(fresh);
            let names: Vec<String> = (0..per).map(|i| format!("s{page}x{i}")).collect();
            let rows = rows(&names.iter().map(String::as_str).collect::<Vec<_>>());
            let next = (n + 1).to_string();
            match n {
                1 => playlist_page("Mix", "", &rows, Some(&next)),
                _ => playlist_next(&rows, Some(&next)),
            }
        }
    }

    #[tokio::test]
    async fn an_endless_mix_ends_at_enough_songs_or_at_repeats() {
        let (server, yt) = account(endless(20, 99)).await;
        let got = yt.playlist(&PlaylistId::new("RDTMAKx")).await.unwrap();
        assert_eq!(got.tracks.len(), 60, "whole pages until there are 50");
        assert_eq!(server.seen().iter().filter(|r| r.path.contains("/browse?")).count(), 3);

        let (_server, yt) = account(endless(4, 2)).await;
        let got = yt.playlist(&PlaylistId::new("RDTMAKx")).await.unwrap();
        assert_eq!(got.tracks.len(), 8);
    }

    #[tokio::test]
    async fn a_mix_made_for_the_account_plays_from_the_tv() {
        let (_server, yt) = account(|r| {
            // The guest `next` answers without a queue, as measured.
            if r.path.contains("/next?") { json!({}) } else { endless(20, 1)(r) }
        })
        .await;
        let page = yt.radio_playlist("RDTMAKx").await.unwrap();
        assert_eq!(page.tracks.len(), 20);
        assert_eq!(page.playlist_id.as_deref(), Some("RDTMAKx"));
        assert_eq!(page.continuation, None);

        yt.set_google(None);
        assert!(matches!(yt.radio_playlist("RDTMAKx").await, Err(YtError::Unavailable(_))), "a guest has no such mix");
    }

    #[tokio::test]
    async fn a_list_the_tv_refuses_is_missing_and_not_a_lost_network() {
        for status in [400, 404] {
            let server = serve(move |_| (status, r#"{"error":{"message":"invalid"}}"#.into())).await;
            let mut yt = InnerTube::new("en", "US").unwrap();
            yt.set_hosts(&server.base);
            yt.set_google(Some(GoogleSession { refresh: "r".into(), access: "a".into(), expires_at: u64::MAX }));
            let got = yt.playlist(&PlaylistId::new("VLRDREx")).await;
            assert!(matches!(got, Err(YtError::Unavailable(_))), "{got:?}");
        }
    }

    #[tokio::test]
    async fn library_albums_and_an_empty_library() {
        let (server, yt) = account(|_| {
            let record = tile("PLAYLIST", "OLAK5uy_a", "Record", &["Band", "Album • 2020"]);
            grid_page(&[with_links(record, Some("VLOLAK5uy_a"), &["MPREb_r"])], None)
        })
        .await;
        let got = yt.library_albums().await.unwrap();
        assert_eq!(got[0].id.as_str(), "MPREb_r");
        assert_eq!(server.seen()[0].json()["browseId"], "FEmusic_liked_albums");

        let (_server, yt) = account(|_| json!({"responseContext": logged_in()})).await;
        assert!(yt.library_albums().await.unwrap().is_empty());
        assert!(yt.library_playlists().await.unwrap().is_empty());
        assert!(yt.library_artists().await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn followed_artists_get_their_channel_from_their_mix() {
        let server = serve(|r| {
            let body = if r.path.contains("get_queue") {
                // The mix starts with a guest, then the artist: the name picks the channel.
                let known = r.json()["playlistId"] == "RDEMone";
                let name = if known { "band " } else { "Somebody else" };
                queue::queue(&[
                    queue::row("x", "X", ("Guest", "UCguest"), None),
                    queue::row("y", "Y", (name, "UCband"), None),
                ])
            } else {
                grid_page(&[
                    tile("CHANNEL", "RDEMone", "Band", &["Mix"]),
                    tile("CHANNEL", "RDEMtwo", "Unnamed", &["Mix"]),
                    tile("CHANNEL", "UCdirect", "Direct", &[]),
                ], None)
            };
            (200, body.to_string())
        })
        .await;
        let mut yt = InnerTube::new("en", "US").unwrap();
        yt.set_hosts(&server.base);
        yt.set_google(Some(GoogleSession { refresh: "r".into(), access: "a".into(), expires_at: u64::MAX }));
        let got = yt.library_artists().await.unwrap();
        let got: Vec<(&str, &str)> = got.iter().map(|a| (a.id.as_str(), a.name.as_str())).collect();
        assert_eq!(got, [("UCband", "Band"), ("UCdirect", "Direct")]);
    }

    #[tokio::test]
    async fn an_own_playlist_is_read_by_the_tv_with_every_row() {
        let (_server, yt) = account(|r| match r.json()["continuation"].as_str() {
            None => playlist_page("Road", "3 songs", &rows(&["a", "a"]), Some("p2")),
            Some(_) => playlist_next(&rows(&["b"]), None),
        })
        .await;
        let got = yt.playlist(&PlaylistId::new("PLroad")).await.unwrap();
        assert_eq!(got.card.id.as_str(), "VLPLroad");
        assert_eq!(got.card.title, "Road");
        assert_eq!(got.card.track_count, Some(3));
        assert_eq!(ids(&got.tracks), ["a", "a", "b"], "a playlist may hold a song twice");
    }

    #[tokio::test]
    async fn a_missing_playlist_is_unavailable_and_a_catalogue_list_asks_no_account() {
        let (_server, yt) = account(|_| json!({"responseContext": logged_in()})).await;
        let got = yt.playlist(&PlaylistId::new("PLgone")).await;
        assert!(matches!(got, Err(YtError::Unavailable(_))), "{got:?}");

        let (server, yt) = account(|_| json!({})).await;
        let _ = yt.playlist(&PlaylistId::new("RDCLAK5uy_x")).await;
        assert_eq!(server.seen()[0].header("authorization"), None);
        assert_eq!(server.seen()[0].json()["context"]["client"]["clientName"], "WEB_REMIX");
        for (id, catalogue) in [
            ("VLOLAK5uy_a", true), ("RDAMVMx", true), ("VLRDEMx", true), ("RDATx", true),
            ("VLLM", false), ("VLPLx", false), ("VLRDTMAK5uy_x", false), ("RDREx", false),
        ] {
            assert_eq!(is_catalogue_list(id), catalogue, "{id}");
        }
    }

    #[tokio::test]
    async fn the_account_is_the_selected_one() {
        let (server, yt) = account(|_| {
            let item = |name: &str, selected: bool, byline: &str| {
                json!({"accountItem": {"accountName": {"simpleText": name}, "isSelected": selected,
                    "accountByline": {"simpleText": byline},
                    "accountPhoto": {"thumbnails": [{"url": "https://img.invalid/me"}]}}})
            };
            json!({"contents": [item("Other", false, "@other"), item("Me", true, "me@example.com")]})
        })
        .await;
        let got = yt.account().await.unwrap();
        assert_eq!(got, Account { name: "Me".into(), handle: None, avatar: Some("https://img.invalid/me".into()) });
        assert!(server.seen()[0].path.contains("/account/accounts_list?"));

        let (_server, yt) = account(|_| json!({})).await;
        assert!(matches!(yt.account().await, Err(YtError::Auth)));
    }
}
