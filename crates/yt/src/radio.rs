//! Radio ("Mix") on a seed track: the `next` queue `RDAMVM<id>`, its filter chips and
//! continuation pages, plus the like button. Parsing follows `parse.rs`: `Value` helpers,
//! a broken item is skipped instead of failing the page.

use crate::api::{VideoKind, YtTrack};
use crate::innertube::{InnerTube, logged_in};
use crate::parse::{self, find_all, find_first, text};
use crate::{Result, YtError};
use mixtape_core::{TrackId, tr};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// A filter over the mix ("Все", "Знакомое", "Популярное", genres…).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RadioChip {
    /// Stable across requests: the chip's playlist id (`params` change on every response),
    /// else its params, else its title.
    pub id: String,
    pub title: String,
    pub playlist_id: Option<String>,
    pub params: Option<String>,
    pub selected: bool,
}

/// One page of a mix. Chip responses and continuation pages carry no chips: keep the first ones.
#[derive(Debug, Clone, Default)]
pub struct RadioPage {
    pub tracks: Vec<YtTrack>,
    pub chips: Vec<RadioChip>,
    pub continuation: Option<String>,
    pub playlist_id: Option<String>,
}

/// `next` body for the first page of the mix on `seed`.
pub fn radio_body(seed: &TrackId) -> Value {
    json!({ "videoId": seed.as_str(), "playlistId": format!("RDAMVM{seed}"), "isAudioOnly": true })
}

/// `next` body for the mix filtered by `chip`. The chip's endpoint has no `videoId`: its
/// playlist and params already encode the seed; the seed is sent only for a chip without a playlist.
pub fn chip_body(seed: &TrackId, chip: &RadioChip) -> Value {
    let mut body = json!({ "isAudioOnly": true });
    match &chip.playlist_id {
        Some(pl) => body["playlistId"] = json!(pl),
        None => {
            body["videoId"] = json!(seed.as_str());
            body["playlistId"] = json!(format!("RDAMVM{seed}"));
        }
    }
    if let Some(params) = &chip.params {
        body["params"] = json!(params);
    }
    body
}

/// `next` body for the first page of a ready-made mix (a home page card, `RD…`).
pub fn playlist_body(playlist_id: &str) -> Value {
    json!({ "playlistId": playlist_id, "isAudioOnly": true })
}

/// `next` body for the page after `continuation`.
pub fn more_body(playlist_id: &str, continuation: &str) -> Value {
    json!({ "playlistId": playlist_id, "continuation": continuation, "isAudioOnly": true })
}

/// Endpoint and body for the like button: `like/like` or `like/removelike`.
pub fn like_request(id: &TrackId, liked: bool) -> (&'static str, Value) {
    let endpoint = if liked {
        "like/like"
    } else {
        "like/removelike"
    };
    (endpoint, json!({ "target": { "videoId": id.as_str() } }))
}

/// A `next` response → mix page; `None` if it has no queue panel at all.
pub fn parse_page(resp: &Value) -> Option<RadioPage> {
    let panel = find_first(resp, "playlistPanelRenderer")
        .or_else(|| find_first(resp, "playlistPanelContinuation"))?;
    let items = panel
        .get("contents")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let continuation = panel
        .get("continuations")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .find_map(|c| {
            c.get("nextRadioContinuationData")
                .or_else(|| c.get("nextContinuationData"))?
                .get("continuation")?
                .as_str()
        })
        .map(str::to_owned);
    Some(RadioPage {
        tracks: items.iter().filter_map(queue_item).collect(),
        chips: find_first(resp, "musicQueueRenderer")
            .map(chips)
            .unwrap_or_default(),
        continuation,
        playlist_id: panel
            .get("playlistId")
            .and_then(Value::as_str)
            .map(str::to_owned),
    })
}

/// A queue row: a plain `playlistPanelVideoRenderer`, or a wrapper holding the audio and the
/// clip of one song, from which the audio version (ATV) is taken.
pub fn queue_item(item: &Value) -> Option<YtTrack> {
    if let Some(r) = item.get("playlistPanelVideoRenderer") {
        return parse::panel_track(r);
    }
    let versions = wrapper_versions(item.get("playlistPanelVideoWrapperRenderer")?);
    let pick = versions
        .iter()
        .position(|t| t.kind == VideoKind::Audio)
        .unwrap_or(0);
    let mut track = versions.get(pick)?.clone();
    borrow_artist_links(&mut track, &versions);
    Some(track)
}

/// Every version a wrapper row holds: the primary one first, then the counterparts.
pub(crate) fn wrapper_versions(w: &Value) -> Vec<YtTrack> {
    let primary = w
        .get("primaryRenderer")
        .and_then(|p| p.get("playlistPanelVideoRenderer"));
    let counterparts = w
        .get("counterpart")
        .and_then(Value::as_array)
        .into_iter()
        .flatten();
    primary
        .into_iter()
        .chain(counterparts.filter_map(|c| find_first(c, "playlistPanelVideoRenderer")))
        .filter_map(parse::panel_track)
        .collect()
}

/// The audio side of a clip-first wrapper often has bare artist names; borrow the links.
pub(crate) fn borrow_artist_links(track: &mut YtTrack, versions: &[YtTrack]) {
    if track.artists.iter().all(|a| a.id.is_none())
        && let Some(linked) = versions
            .iter()
            .find(|t| t.artists.iter().any(|a| a.id.is_some()))
    {
        track.artists = linked.artists.clone();
    }
}

/// What a `next` response says about its seed video: what kind of upload it is and, when it is
/// a clip, the audio version (ATV) YouTube Music pairs with it in the queue panel.
#[derive(Debug, Clone, PartialEq)]
pub struct SeedVersions {
    /// `Unknown` when the seed is not in the panel or has no music video type.
    pub seed_kind: VideoKind,
    /// The paired audio version of a seed that is not itself audio; `None` for an audio seed,
    /// an unpaired clip or a missing seed.
    pub audio: Option<YtTrack>,
}

/// Cookies are set but YouTube answered as to a guest: the session is dead. A Google session
/// sends the web client no account, so its guest answer says nothing about the sign-in.
fn session_lost(cookies: bool, resp: &Value) -> bool {
    cookies && logged_in(resp) == Some(false)
}

/// Finds the panel row of `seed` in a `next` response (a plain row, or a wrapper with the seed
/// as its primary or a counterpart) and reads its kind and its audio counterpart.
pub fn seed_versions(resp: &Value, seed: &TrackId) -> SeedVersions {
    let missing = SeedVersions {
        seed_kind: VideoKind::Unknown,
        audio: None,
    };
    let Some(panel) = find_first(resp, "playlistPanelRenderer")
        .or_else(|| find_first(resp, "playlistPanelContinuation"))
    else {
        return missing;
    };
    let items = panel
        .get("contents")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    for item in items {
        let versions = match item.get("playlistPanelVideoWrapperRenderer") {
            Some(w) => wrapper_versions(w),
            None => item
                .get("playlistPanelVideoRenderer")
                .and_then(parse::panel_track)
                .into_iter()
                .collect(),
        };
        let Some(me) = versions.iter().find(|t| &t.id == seed) else {
            continue;
        };
        if me.kind == VideoKind::Audio {
            return SeedVersions {
                seed_kind: VideoKind::Audio,
                audio: None,
            };
        }
        let audio = versions
            .iter()
            .find(|t| t.kind == VideoKind::Audio && &t.id != seed)
            .map(|a| {
                let mut a = a.clone();
                borrow_artist_links(&mut a, &versions);
                a
            });
        return SeedVersions {
            seed_kind: me.kind,
            audio,
        };
    }
    missing
}

/// Filter chips of the queue header. Actions such as "Сохранить" (save the queue) have no
/// watch endpoint behind them and are skipped.
pub fn chips(queue: &Value) -> Vec<RadioChip> {
    find_all(queue, "chipCloudChipRenderer")
        .into_iter()
        .filter_map(|c| {
            let watch = find_first(c.get("navigationEndpoint")?, "watchEndpoint")?;
            let field = |k: &str| watch.get(k).and_then(Value::as_str).map(str::to_owned);
            let (playlist_id, params) = (field("playlistId"), field("params"));
            let title = text(c.get("text"));
            if title.is_empty() && playlist_id.is_none() {
                return None;
            }
            Some(RadioChip {
                id: playlist_id
                    .clone()
                    .or_else(|| params.clone())
                    .unwrap_or_else(|| title.clone()),
                title,
                playlist_id,
                params,
                selected: c
                    .get("isSelected")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
            })
        })
        .collect()
}

impl InnerTube {
    /// `next` {videoId: seed, playlistId: "RDAMVM"+seed} — first page of the mix (~48 tracks
    /// + continuation), with chips. The first track is usually the seed itself.
    pub async fn radio(&self, seed: &TrackId) -> Result<RadioPage> {
        let resp = self.call("next", radio_body(seed)).await?;
        let mut page = parse_page(&resp)
            .ok_or_else(|| YtError::Unavailable(
                tr("No mix for this track", "Мікс для цього треку недоступний", "микс для этого трека недоступен").into(),
            ))?;
        page.playlist_id
            .get_or_insert_with(|| format!("RDAMVM{seed}"));
        Ok(page)
    }

    /// Same mix filtered by a chip: `next` with the chip's playlistId/params.
    pub async fn radio_by_chip(&self, seed: &TrackId, chip: &RadioChip) -> Result<RadioPage> {
        let resp = self.call("next", chip_body(seed, chip)).await?;
        let mut page =
            parse_page(&resp).ok_or_else(|| YtError::Unavailable(tr("Mix unavailable", "Мікс недоступний", "микс недоступен").into()))?;
        if page.playlist_id.is_none() {
            page.playlist_id = chip
                .playlist_id
                .clone()
                .or_else(|| Some(format!("RDAMVM{seed}")));
        }
        Ok(page)
    }

    /// A ready-made mix (`RD…`, from a home page card): `next` {playlistId}. The first track
    /// is where the mix starts; continuations work as for a track's mix. With a Google session a
    /// mix made for the account (`RDTMAK…`) is empty to the guest `next`: the TV has its songs.
    pub async fn radio_playlist(&self, playlist_id: &str) -> Result<RadioPage> {
        let resp = self.call("next", playlist_body(playlist_id)).await?;
        let page = parse_page(&resp).filter(|p| !self.is_google() || !p.tracks.is_empty());
        if page.is_none() && self.is_google() {
            let list = self.tv_playlist(format!("VL{playlist_id}")).await?;
            return Ok(RadioPage {
                tracks: list.tracks,
                playlist_id: Some(playlist_id.to_owned()),
                ..RadioPage::default()
            });
        }
        let mut page =
            page.ok_or_else(|| YtError::Unavailable(tr("Mix unavailable", "Мікс недоступний", "микс недоступен").into()))?;
        page.playlist_id
            .get_or_insert_with(|| playlist_id.to_owned());
        Ok(page)
    }

    /// Kind of `seed` and its paired audio version: one `next` call with the same body as
    /// [`InnerTube::radio`] (the panel's first row is the seed). A response with no queue panel
    /// is an error, not «no audio version». So is an answer served to a guest although cookies
    /// are set: the pairing rows are not sent then, and «no pairing» would be a false answer
    /// (`Auth`, as for [`InnerTube::browse_signed_in`]).
    pub async fn seed_versions(&self, seed: &TrackId) -> Result<SeedVersions> {
        let resp = self.call("next", radio_body(seed)).await?;
        if session_lost(self.cookies().is_some(), &resp) {
            return Err(YtError::Auth);
        }
        if parse_page(&resp).is_none() {
            return Err(YtError::Unavailable(
                tr(
                    "No mix for this track",
                    "Мікс для цього треку недоступний",
                    "микс для этого трека недоступен",
                )
                .into(),
            ));
        }
        Ok(seed_versions(&resp, seed))
    }

    /// Next page: `next` {playlistId, continuation} → `nextRadioContinuationData`. A response
    /// without a queue is the end of the mix: an empty page without a continuation.
    pub async fn radio_more(&self, playlist_id: &str, continuation: &str) -> Result<RadioPage> {
        let resp = self
            .call("next", more_body(playlist_id, continuation))
            .await?;
        let mut page = parse_page(&resp).unwrap_or_default();
        page.playlist_id
            .get_or_insert_with(|| playlist_id.to_owned());
        Ok(page)
    }

    /// like/like or like/removelike with {target:{videoId}}.
    pub async fn set_like(&self, id: &TrackId, liked: bool) -> Result<()> {
        let (endpoint, body) = like_request(id, liked);
        self.call_account(endpoint, body).await.map(drop)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(name: &str) -> Value {
        let path = format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"));
        serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
    }

    fn panel_video(id: &str, kind: &str, artist_id: Option<&str>) -> Value {
        let mut artist = json!({"text": "Rick Astley"});
        if let Some(a) = artist_id {
            artist["navigationEndpoint"] = json!({"browseEndpoint": {"browseId": a,
                "browseEndpointContextSupportedConfigs": {"browseEndpointContextMusicConfig": {"pageType": "MUSIC_PAGE_TYPE_ARTIST"}}}});
        }
        json!({"playlistPanelVideoRenderer": {
            "videoId": id, "title": {"runs": [{"text": "Never Gonna Give You Up"}]},
            "longBylineText": {"runs": [artist, {"text": " • "}, {"text": "1,8 млрд просмотров"}]},
            "lengthText": {"runs": [{"text": "3:34"}]},
            "navigationEndpoint": {"watchEndpoint": {"videoId": id,
                "watchEndpointMusicSupportedConfigs": {"watchEndpointMusicConfig": {"musicVideoType": kind}}}}}})
    }

    #[test]
    fn first_page() {
        let page = parse_page(&fixture("next_radio.json")).unwrap();
        assert!(page.tracks.len() >= 40, "{} tracks", page.tracks.len());
        assert_eq!(
            page.tracks[0].id.as_str(),
            "lYBUbBu4W08",
            "the seed comes first"
        );
        assert!(page.tracks.iter().all(|t| !t.title.is_empty()));
        assert!(page.continuation.is_some());
        assert_eq!(page.playlist_id.as_deref(), Some("RDAMVMlYBUbBu4W08"));
        // Every wrapper in this response is audio-first: no clip may leak into the queue.
        let raw = fixture("next_radio.json");
        let clips: Vec<&str> = find_all(&raw, "counterpartRenderer")
            .into_iter()
            .filter_map(|c| find_first(c, "videoId").and_then(Value::as_str))
            .collect();
        assert!(!clips.is_empty());
        assert!(page.tracks.iter().all(|t| !clips.contains(&t.id.as_str())));
        let seed = &page.tracks[0];
        assert_eq!(seed.kind, VideoKind::Audio);
        assert_eq!(seed.artists[0].name, "Rick Astley");
        assert!(seed.artists[0].id.is_some());
        assert!(seed.album.is_some());
    }

    #[test]
    fn chips_skip_the_save_action() {
        let raw = fixture("next_radio.json");
        let raw_titles: Vec<String> = find_all(&raw, "chipCloudChipRenderer")
            .into_iter()
            .map(|c| text(c.get("text")))
            .collect();
        assert!(
            raw_titles.iter().any(|t| t == "Сохранить"),
            "the response has the action"
        );
        let page = parse_page(&raw).unwrap();
        let titles: Vec<&str> = page.chips.iter().map(|c| c.title.as_str()).collect();
        assert!(!titles.contains(&"Сохранить"), "{titles:?}");
        for t in ["Все", "Знакомое", "Популярное"] {
            assert!(titles.contains(&t), "{t} missing in {titles:?}");
        }
        let selected: Vec<&str> = page
            .chips
            .iter()
            .filter(|c| c.selected)
            .map(|c| c.title.as_str())
            .collect();
        assert_eq!(selected, ["Все"]);
        assert!(
            page.chips
                .iter()
                .all(|c| c.playlist_id.is_some() && c.params.is_some())
        );
        let all = &page.chips[0];
        assert_eq!(all.id, "RDAMVMlYBUbBu4W08");
        let mut ids: Vec<&str> = page.chips.iter().map(|c| c.id.as_str()).collect();
        ids.dedup();
        assert_eq!(ids.len(), page.chips.len());
    }

    #[test]
    fn continuation_page() {
        let page = parse_page(&fixture("next_radio_more.json")).unwrap();
        assert!(page.tracks.len() >= 40, "{} tracks", page.tracks.len());
        assert!(page.continuation.is_some());
        assert!(page.chips.is_empty());
        assert_eq!(page.playlist_id.as_deref(), Some("RDAMVMlYBUbBu4W08"));
    }

    #[test]
    fn chip_page() {
        let page = parse_page(&fixture("next_radio_chip.json")).unwrap();
        assert!(page.tracks.len() >= 20, "{} tracks", page.tracks.len());
        assert!(page.continuation.is_some());
        assert!(
            page.chips.is_empty(),
            "only the save action is in a chip response"
        );
        assert!(
            page.playlist_id
                .as_deref()
                .is_some_and(|p| p.starts_with("RDAT"))
        );
    }

    #[test]
    fn wrapper_takes_audio_version() {
        // Clip first, audio as the counterpart (seed was a music video): audio wins and
        // borrows the artist link from the clip.
        let wrapper = json!({"playlistPanelVideoWrapperRenderer": {
            "primaryRenderer": panel_video("dQw4w9WgXcQ", "MUSIC_VIDEO_TYPE_OMV", Some("UCrick")),
            "counterpart": [{"counterpartRenderer": panel_video("lYBUbBu4W08", "MUSIC_VIDEO_TYPE_ATV", None)}]}});
        let t = queue_item(&wrapper).unwrap();
        assert_eq!(t.id.as_str(), "lYBUbBu4W08");
        assert_eq!(t.kind, VideoKind::Audio);
        assert_eq!(t.artists[0].id.as_ref().map(|a| a.as_str()), Some("UCrick"));
        assert_eq!(t.duration_ms, 214_000);
        // No audio at all: the primary stays.
        let clips = json!({"playlistPanelVideoWrapperRenderer": {
            "primaryRenderer": panel_video("aaaaaaaaaaa", "MUSIC_VIDEO_TYPE_OMV", None),
            "counterpart": [{"counterpartRenderer": panel_video("bbbbbbbbbbb", "MUSIC_VIDEO_TYPE_UGC", None)}]}});
        assert_eq!(queue_item(&clips).unwrap().id.as_str(), "aaaaaaaaaaa");
    }

    #[test]
    fn unplayable_items_are_skipped() {
        let resp = json!({"playlistPanelRenderer": {"playlistId": "RDAMVMx", "contents": [
            {"playlistPanelVideoRenderer": {"title": {"runs": [{"text": "Видео недоступно"}]}}},
            panel_video("lYBUbBu4W08", "MUSIC_VIDEO_TYPE_ATV", None),
            {"automixPreviewVideoRenderer": {}}
        ], "continuations": [{"nextContinuationData": {"continuation": "C2"}}]}});
        let page = parse_page(&resp).unwrap();
        assert_eq!(page.tracks.len(), 1);
        assert_eq!(page.continuation.as_deref(), Some("C2"));
        assert!(parse_page(&json!({"contents": {}})).is_none());
    }

    #[test]
    fn request_bodies() {
        let seed = TrackId::new("lYBUbBu4W08");
        let b = radio_body(&seed);
        assert_eq!(b["videoId"], "lYBUbBu4W08");
        assert_eq!(b["playlistId"], "RDAMVMlYBUbBu4W08");
        let chip = RadioChip {
            id: "RDATiYvlYBUbBu4W08".into(),
            title: "Знакомое".into(),
            playlist_id: Some("RDATiYvlYBUbBu4W08".into()),
            params: Some("kgQj".into()),
            selected: false,
        };
        let b = chip_body(&seed, &chip);
        assert_eq!(b["playlistId"], "RDATiYvlYBUbBu4W08");
        assert_eq!(b["params"], "kgQj");
        assert!(b.get("videoId").is_none());
        let bare = RadioChip {
            playlist_id: None,
            ..chip
        };
        assert_eq!(chip_body(&seed, &bare)["videoId"], "lYBUbBu4W08");
        let b = more_body("RDAMVMx", "CTOKEN");
        assert_eq!(
            (b["playlistId"].as_str(), b["continuation"].as_str()),
            (Some("RDAMVMx"), Some("CTOKEN"))
        );
        let b = playlist_body("RDTMAK5uy_x");
        assert_eq!(b["playlistId"], "RDTMAK5uy_x");
        assert!(b.get("videoId").is_none() && b.get("continuation").is_none());
    }

    const CLIP_ID: &str = "dQw4w9WgXcQ";
    const AUDIO_ID: &str = "lYBUbBu4W08";

    #[test]
    fn seed_clip_with_an_audio_counterpart() {
        let resp = fixture("next_clip_paired.json");
        let v = seed_versions(&resp, &TrackId::new(CLIP_ID));
        assert_eq!(v.seed_kind, VideoKind::Video);
        let audio = v.audio.expect("the paired audio version");
        assert_eq!(audio.id.as_str(), AUDIO_ID);
        assert_eq!(audio.kind, VideoKind::Audio);
        assert_eq!(audio.title, "Never Gonna Give You Up");
        assert_eq!(audio.duration_ms, 214_000);
        assert!(audio.album.is_some());
        assert_eq!(audio.artists[0].name, "Rick Astley");
        // The page parser still takes the audio side of that row for the queue.
        let page = parse_page(&resp).unwrap();
        assert_eq!(page.tracks[0].id.as_str(), AUDIO_ID);
    }

    #[test]
    fn seed_clip_without_a_counterpart() {
        let resp = fixture("next_clip_unpaired.json");
        let v = seed_versions(&resp, &TrackId::new("aGCdLKXNF3w"));
        assert_eq!(
            v,
            SeedVersions {
                seed_kind: VideoKind::Video,
                audio: None
            }
        );
        // Other songs in the queue are not the seed's audio version.
        assert!(parse_page(&resp).unwrap().tracks.len() >= 3);
    }

    #[test]
    fn seed_that_is_the_audio_version() {
        let resp = fixture("next_seed_is_audio.json");
        let v = seed_versions(&resp, &TrackId::new(AUDIO_ID));
        assert_eq!(
            v,
            SeedVersions {
                seed_kind: VideoKind::Audio,
                audio: None
            }
        );
        // A plain audio row, no wrapper.
        let v = seed_versions(&resp, &TrackId::new("TgHi0LxiPfg"));
        assert_eq!(v.seed_kind, VideoKind::Audio);
        assert_eq!(v.audio, None);
    }

    #[test]
    fn seed_as_the_counterpart_of_an_audio_first_row() {
        // The mix fixture lists the audio first and the clip as its counterpart: asking about
        // the clip finds the audio version through the other side of the wrapper.
        let resp = fixture("next_radio.json");
        let v = seed_versions(&resp, &TrackId::new(CLIP_ID));
        assert_eq!(v.seed_kind, VideoKind::Video);
        let audio = v.audio.unwrap();
        assert_eq!(audio.id.as_str(), AUDIO_ID);
        assert_eq!(audio.artists[0].id.as_ref().map(|a| a.as_str()), Some("UCwZEU0wAwIyZb4x5G_KJp2w"));
        // And a clip deeper in the queue, with its audio.
        let v = seed_versions(&resp, &TrackId::new("Gs069dndIYk"));
        assert_eq!(v.seed_kind, VideoKind::Video);
        assert_eq!(v.audio.unwrap().id.as_str(), "OBM0DO8Xt1c");
    }

    #[test]
    fn signed_out_queue_has_no_counterparts() {
        // Real signed-out responses (2026-12-09, the session cookies had expired): every row is a
        // plain renderer of the seed's own kind, and nothing in them names the other version.
        // The audio/clip pairing has to come from elsewhere then (the songs search).
        let resp = fixture("next_guest_clip.json");
        assert!(find_all(&resp, "playlistPanelVideoWrapperRenderer").is_empty());
        let v = seed_versions(&resp, &TrackId::new("N2Y2vQ-1m7M"));
        assert_eq!(
            v,
            SeedVersions {
                seed_kind: VideoKind::Video,
                audio: None
            }
        );
        let page = parse_page(&resp).unwrap();
        assert_eq!(page.tracks[0].id.as_str(), "N2Y2vQ-1m7M");
        assert_eq!(page.tracks[0].kind, VideoKind::Video);
        assert_eq!(page.tracks[0].duration_ms, 178_000);

        let resp = fixture("next_guest_audio.json");
        let v = seed_versions(&resp, &TrackId::new("LXyjfMkw5zU"));
        assert_eq!(
            v,
            SeedVersions {
                seed_kind: VideoKind::Audio,
                audio: None
            }
        );
        // The clip is not in the audio seed's queue at all.
        assert_eq!(
            seed_versions(&resp, &TrackId::new("N2Y2vQ-1m7M")).seed_kind,
            VideoKind::Unknown
        );
    }

    #[test]
    fn a_guest_answer_to_a_signed_in_client_is_a_lost_session() {
        let answer = |flag: &str| {
            json!({"responseContext": {"serviceTrackingParams": [
                {"service": "GFEEDBACK", "params": [{"key": "logged_in", "value": flag}]}]}})
        };
        assert!(session_lost(true, &answer("0")));
        assert!(!session_lost(true, &answer("1")));
        // A guest client was never signed in; an answer with no flag says nothing.
        assert!(!session_lost(false, &answer("0")));
        assert!(!session_lost(true, &json!({})));
    }

    #[tokio::test]
    async fn a_guest_answer_to_a_google_session_is_not_a_lost_session() {
        let answer = json!({
            "responseContext": {"serviceTrackingParams": [{"params": [{"key": "logged_in", "value": "0"}]}]},
            "playlistPanelRenderer": {"contents": [panel_video("seed0000001", "MUSIC_VIDEO_TYPE_OMV", None)]},
        })
        .to_string();
        let server = crate::test_server::serve(move |_| (200, answer.clone())).await;
        let mut yt = InnerTube::new("en", "US").unwrap();
        yt.set_hosts(&server.base);
        yt.set_google(Some(crate::google::GoogleSession {
            refresh: "r".into(),
            access: "a".into(),
            expires_at: u64::MAX,
        }));
        let got = yt.seed_versions(&TrackId::new("seed0000001")).await.unwrap();
        assert_eq!(got.seed_kind, VideoKind::Video);
        assert_eq!(server.seen()[0].header("authorization"), None);
    }

    #[tokio::test]
    async fn a_like_of_a_google_session_goes_through_the_tv() {
        let server = crate::test_server::serve(|_| (200, "{}".into())).await;
        let mut yt = InnerTube::new("en", "US").unwrap();
        yt.set_hosts(&server.base);
        yt.set_google(Some(crate::google::GoogleSession {
            refresh: "r".into(),
            access: "a".into(),
            expires_at: u64::MAX,
        }));
        yt.set_like(&TrackId::new("vid00000001"), true).await.unwrap();
        yt.set_like(&TrackId::new("vid00000001"), false).await.unwrap();
        let seen = server.seen();
        assert!(seen[0].path.contains("/like/like?"));
        assert!(seen[1].path.contains("/like/removelike?"));
        for r in &seen {
            assert_eq!(r.header("authorization"), Some("Bearer a"));
            assert_eq!(r.json()["context"]["client"]["clientName"], "TVHTML5");
            assert_eq!(r.json()["target"]["videoId"], "vid00000001");
        }
    }

    #[test]
    fn seed_missing_or_no_panel() {
        let resp = fixture("next_clip_paired.json");
        let v = seed_versions(&resp, &TrackId::new("zzzzzzzzzzz"));
        assert_eq!(
            v,
            SeedVersions {
                seed_kind: VideoKind::Unknown,
                audio: None
            }
        );
        assert_eq!(
            seed_versions(&json!({"contents": {}}), &TrackId::new(CLIP_ID)).seed_kind,
            VideoKind::Unknown
        );
        // An empty queue and a row without an id do not panic.
        let empty = json!({"playlistPanelRenderer": {"playlistId": "RDAMVMx", "contents": [
            {"playlistPanelVideoRenderer": {"title": {"runs": [{"text": "Видео недоступно"}]}}},
            {"playlistPanelVideoWrapperRenderer": {}},
            {"automixPreviewVideoRenderer": {}}
        ]}});
        assert_eq!(seed_versions(&empty, &TrackId::new(CLIP_ID)).audio, None);
    }

    #[test]
    fn seed_clip_with_an_unknown_kind_counterpart() {
        // A clip whose counterpart is another clip (UGC): no audio version.
        let wrapper = json!({"playlistPanelRenderer": {"contents": [{
            "playlistPanelVideoWrapperRenderer": {
                "primaryRenderer": panel_video("aaaaaaaaaaa", "MUSIC_VIDEO_TYPE_OMV", None),
                "counterpart": [{"counterpartRenderer": panel_video("bbbbbbbbbbb", "MUSIC_VIDEO_TYPE_UGC", None)}]}}]}});
        let v = seed_versions(&wrapper, &TrackId::new("aaaaaaaaaaa"));
        assert_eq!((v.seed_kind, v.audio), (VideoKind::Video, None));
        // A seed with no musicVideoType at all.
        let mut bare = panel_video("ccccccccccc", "MUSIC_VIDEO_TYPE_OMV", None);
        bare["playlistPanelVideoRenderer"]["navigationEndpoint"]["watchEndpoint"]
            .as_object_mut()
            .unwrap()
            .remove("watchEndpointMusicSupportedConfigs");
        let resp = json!({"playlistPanelRenderer": {"contents": [bare]}});
        assert_eq!(
            seed_versions(&resp, &TrackId::new("ccccccccccc")).seed_kind,
            VideoKind::Unknown
        );
    }

    #[test]
    fn like_bodies() {
        let id = TrackId::new("lYBUbBu4W08");
        let (endpoint, body) = like_request(&id, true);
        assert_eq!(endpoint, "like/like");
        assert_eq!(body, json!({"target": {"videoId": "lYBUbBu4W08"}}));
        assert_eq!(like_request(&id, false).0, "like/removelike");
    }
}
