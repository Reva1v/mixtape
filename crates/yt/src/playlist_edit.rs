//! Changing the account's own playlists: add a song (`browse/edit_playlist`,
//! `ACTION_ADD_VIDEO`), remove one (`ACTION_REMOVE_VIDEO`, addressed by the row's
//! `setVideoId`), create a playlist (`playlist/create`), rename it (`browse/edit_playlist`,
//! `ACTION_SET_PLAYLIST_NAME` / `ACTION_SET_PLAYLIST_DESCRIPTION`) and delete it
//! (`playlist/delete`). All need cookies; a guest answer is an auth error like any other
//! signed-in call.

use crate::innertube::{InnerTube, MAX_PAGES};
use crate::parse;
use crate::{Result, YtError};
use crate::api::TV_ROWS;
use crate::tv;
use mixtape_core::{PlaylistId, TrackId, tr};
use serde_json::{Value, json};
use reqwest::Method;
use std::time::Duration;

/// The bare playlist id the edit endpoints want (`VLPL…` → `PL…`).
fn bare(id: &PlaylistId) -> &str {
    id.as_str().strip_prefix("VL").unwrap_or(id.as_str())
}

/// `browse/edit_playlist` body that appends `videos` to `playlist`.
pub fn add_body(playlist: &PlaylistId, videos: &[TrackId]) -> Value {
    let actions: Vec<Value> =
        videos.iter().map(|v| json!({ "action": "ACTION_ADD_VIDEO", "addedVideoId": v.as_str() })).collect();
    json!({ "playlistId": bare(playlist), "actions": actions })
}

/// `browse/edit_playlist` body that removes one row (`set_video_id`) of `video_id` from `playlist`.
pub fn remove_body(playlist: &PlaylistId, video_id: &TrackId, set_video_id: &str) -> Value {
    json!({
        "playlistId": bare(playlist),
        "actions": [{ "action": "ACTION_REMOVE_VIDEO", "setVideoId": set_video_id, "removedVideoId": video_id.as_str() }],
    })
}

/// `(videoId, playlistSetVideoId)` of each playlist row, in order; rows without both are skipped.
pub fn set_id_rows(items: &[&Value]) -> Vec<(TrackId, String)> {
    items
        .iter()
        .filter_map(|i| {
            let data = parse::at(i, &["musicResponsiveListItemRenderer", "playlistItemData"])?;
            let video = data.get("videoId")?.as_str()?;
            let set = data.get("playlistSetVideoId")?.as_str()?;
            Some((TrackId::new(video), set.to_owned()))
        })
        .collect()
}

/// `playlist/create` body: a private playlist named `title` holding `videos`.
pub fn create_body(title: &str, videos: &[TrackId]) -> Value {
    let ids: Vec<&str> = videos.iter().map(TrackId::as_str).collect();
    json!({ "title": title, "privacyStatus": "PRIVATE", "videoIds": ids })
}

/// The new playlist's id (as the library stores it, with `VL`) from a create answer.
pub fn created_id(resp: &Value) -> Option<PlaylistId> {
    let id = resp.get("playlistId")?.as_str()?;
    Some(PlaylistId::new(format!("VL{id}")))
}

/// `browse/edit_playlist` body that renames `playlist` to `title` and, when given, sets its
/// description.
pub fn rename_body(playlist: &PlaylistId, title: &str, description: Option<&str>) -> Value {
    let mut actions = vec![json!({ "action": "ACTION_SET_PLAYLIST_NAME", "playlistName": title })];
    if let Some(d) = description {
        actions.push(json!({ "action": "ACTION_SET_PLAYLIST_DESCRIPTION", "playlistDescription": d }));
    }
    json!({ "playlistId": bare(playlist), "actions": actions })
}

/// `playlist/delete` body for `playlist`.
pub fn delete_body(playlist: &PlaylistId) -> Value {
    json!({ "playlistId": bare(playlist) })
}

/// `STATUS_SUCCEEDED` unless YouTube said otherwise; an answer without a status counts as done.
fn succeeded(resp: &Value) -> bool {
    resp.get("status").and_then(Value::as_str).is_none_or(|s| s == "STATUS_SUCCEEDED")
}

impl InnerTube {
    /// Appends songs to one of the account's playlists.
    pub async fn playlist_add(&self, playlist: &PlaylistId, videos: &[TrackId]) -> Result<()> {
        let resp = self.call_account("browse/edit_playlist", add_body(playlist, videos)).await?;
        if succeeded(&resp) {
            Ok(())
        } else {
            Err(YtError::Parse(
                tr("YouTube Music didn't change the playlist", "YouTube Music не змінив плейлист", "YouTube Music не изменил плейлист")
                    .into(),
            ))
        }
    }

    /// Removes one row (`set_video_id`, from [`Self::playlist_set_ids`]) of `video_id`.
    pub async fn playlist_remove(&self, playlist: &PlaylistId, video_id: &TrackId, set_video_id: &str) -> Result<()> {
        let body = remove_body(playlist, video_id, set_video_id);
        let resp = self.call_account("browse/edit_playlist", body).await?;
        if succeeded(&resp) {
            Ok(())
        } else {
            Err(YtError::Parse(
                tr("YouTube Music didn't change the playlist", "YouTube Music не змінив плейлист", "YouTube Music не изменил плейлист")
                    .into(),
            ))
        }
    }

    /// The playlist's rows in order with their `setVideoId`, across every continuation page.
    /// Signed in: a guest answer is `Auth`.
    pub async fn playlist_set_ids(&self, playlist: &PlaylistId) -> Result<Vec<(TrackId, String)>> {
        let page = self.browse_signed_in(&format!("VL{}", bare(playlist))).await?;
        if self.is_google() {
            let rows = self.tv_items(&page, TV_ROWS).await?.unwrap_or_default();
            return Ok(tv::set_id_rows(&rows));
        }
        let (items, mut token) = parse::shelf_items(&page);
        let mut rows = set_id_rows(&items);
        for _ in 0..MAX_PAGES {
            let Some(t) = token.take() else { break };
            let page = self.browse_continuation(&t).await?;
            let (items, next) = parse::continuation_items(&page);
            rows.extend(set_id_rows(&items));
            token = next;
        }
        Ok(rows)
    }

    /// Renames one of the account's playlists; `description`, when given, replaces its description.
    pub async fn playlist_rename(&self, playlist: &PlaylistId, title: &str, description: Option<&str>) -> Result<()> {
        let body = rename_body(playlist, title, description);
        let resp = self.call_account("browse/edit_playlist", body).await?;
        if succeeded(&resp) {
            Ok(())
        } else {
            Err(YtError::Parse(
                tr("YouTube Music didn't change the playlist", "YouTube Music не змінив плейлист", "YouTube Music не изменил плейлист")
                    .into(),
            ))
        }
    }

    /// Deletes one of the account's playlists.
    pub async fn playlist_delete(&self, playlist: &PlaylistId) -> Result<()> {
        if self.is_google() {
            // The TV client changes playlists but neither makes nor deletes them.
            let path = format!("playlists?id={}", bare(playlist));
            return self.call_data(Method::DELETE, &path, &Value::Null).await.map(drop);
        }
        let resp = self.call_account("playlist/delete", delete_body(playlist)).await?;
        if succeeded(&resp) {
            Ok(())
        } else {
            Err(YtError::Parse(
                tr("YouTube Music didn't delete the playlist", "YouTube Music не видалив плейлист", "YouTube Music не удалил плейлист")
                    .into(),
            ))
        }
    }

    /// Creates a private playlist in the account; returns its id.
    pub async fn playlist_create(&self, title: &str, videos: &[TrackId]) -> Result<PlaylistId> {
        if self.is_google() {
            return self.google_playlist_create(title, videos).await;
        }
        let resp = self.call_account("playlist/create", create_body(title, videos)).await?;
        created_id(&resp).ok_or_else(|| {
            YtError::Parse(
                tr("YouTube Music didn't create the playlist", "YouTube Music не створив плейлист", "YouTube Music не создал плейлист")
                    .into(),
            )
        })
    }

    async fn google_playlist_create(&self, title: &str, videos: &[TrackId]) -> Result<PlaylistId> {
        let body = json!({ "snippet": { "title": title }, "status": { "privacyStatus": "private" } });
        let resp = self.call_data(Method::POST, "playlists?part=snippet,status", &body).await?;
        let id = resp
            .get("id")
            .and_then(Value::as_str)
            .map(|id| PlaylistId::new(format!("VL{id}")))
            .ok_or_else(|| YtError::Parse("data api: a playlist without an id".into()))?;
        if videos.is_empty() {
            return Ok(id);
        }
        let mut added = self.playlist_add(&id, videos).await;
        if matches!(added, Err(YtError::Unavailable(_))) {
            // YouTube may not know the new list everywhere yet.
            tokio::time::sleep(NEW_LIST_WAIT).await;
            added = self.playlist_add(&id, videos).await;
        }
        if let Err(e) = added {
            // The caller tries the whole thing again: no empty twin stays behind.
            if self.playlist_delete(&id).await.is_err() {
                tracing::warn!("an empty playlist stayed after a failed creation");
            }
            return Err(e);
        }
        Ok(id)
    }
}

/// Before the songs of a playlist just made are sent once more.
const NEW_LIST_WAIT: Duration = Duration::from_secs(2);

#[cfg(test)]
mod google_tests {
    use super::*;
    use crate::google::GoogleSession;
    use crate::test_server::{Seen, Server, serve};

    async fn account(answer: impl Fn(&Seen) -> (u16, &'static str) + Send + Sync + 'static) -> (Server, InnerTube) {
        let server = serve(move |r| {
            let (status, body) = answer(r);
            (status, body.to_owned())
        })
        .await;
        let mut yt = InnerTube::new("en", "US").unwrap();
        yt.set_hosts(&server.base);
        yt.set_google(Some(GoogleSession { refresh: "r".into(), access: "a".into(), expires_at: u64::MAX }));
        (server, yt)
    }

    fn paths(server: &Server) -> Vec<String> {
        server.seen().iter().map(|r| r.path.split('?').next().unwrap().to_owned()).collect()
    }

    const DATA: &str = "/youtube/v3/playlists";
    const EDIT: &str = "/youtubei/v1/browse/edit_playlist";

    #[tokio::test]
    async fn a_new_playlist_is_private_and_gets_its_songs() {
        let (server, yt) = account(|_| (200, r#"{"id":"PLnew"}"#)).await;
        let id = yt.playlist_create("Mine", &[TrackId::new("vid00000001")]).await.unwrap();
        assert_eq!(id.as_str(), "VLPLnew");
        let seen = server.seen();
        assert_eq!(paths(&server), [DATA, EDIT]);
        assert_eq!(seen[0].json(), json!({"snippet": {"title": "Mine"}, "status": {"privacyStatus": "private"}}));
        assert_eq!(seen[0].header("authorization"), Some("Bearer a"));
        assert_eq!(seen[1].json()["playlistId"], "PLnew");
        assert_eq!(seen[1].json()["actions"][0]["addedVideoId"], "vid00000001");

        let (server, yt) = account(|_| (200, r#"{"id":"PLnew"}"#)).await;
        yt.playlist_create("Empty", &[]).await.unwrap();
        assert_eq!(paths(&server), [DATA]);
    }

    #[tokio::test]
    async fn a_playlist_whose_songs_do_not_arrive_is_taken_back() {
        let (server, yt) = account(|r| match r.path.contains("edit_playlist") {
            true => (404, "{}"),
            false => (200, r#"{"id":"PLnew"}"#),
        })
        .await;
        let got = yt.playlist_create("Mine", &[TrackId::new("vid00000001")]).await;
        assert!(matches!(got, Err(YtError::Unavailable(_))), "{got:?}");
        assert_eq!(paths(&server), [DATA, EDIT, EDIT, DATA]);
        assert!(server.seen()[3].path.ends_with("?id=PLnew"));
    }

    #[tokio::test]
    async fn deleting_reads_an_empty_answer() {
        let (server, yt) = account(|_| (204, "")).await;
        yt.playlist_delete(&PlaylistId::new("VLPLold")).await.unwrap();
        assert_eq!(server.seen()[0].path, "/youtube/v3/playlists?id=PLold");
    }

    #[tokio::test]
    async fn a_spent_quota_is_not_a_lost_sign_in() {
        for (body, quota) in [
            (r#"{"error":{"errors":[{"reason":"quotaExceeded"}]}}"#, true),
            (r#"{"error":{"errors":[{"reason":"playlistForbidden"}]}}"#, false),
        ] {
            let (_server, yt) = account(move |_| (403, body)).await;
            let got = yt.playlist_delete(&PlaylistId::new("PLold")).await;
            match quota {
                true => assert!(matches!(got, Err(YtError::RateLimited)), "{got:?}"),
                false => assert!(matches!(got, Err(YtError::Unavailable(_))), "{got:?}"),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bodies_and_answers() {
        let body = add_body(&PlaylistId::new("VLPLabc"), &[TrackId::new("vid00000001")]);
        assert_eq!(body["playlistId"], "PLabc");
        assert_eq!(body["actions"][0]["action"], "ACTION_ADD_VIDEO");
        assert_eq!(body["actions"][0]["addedVideoId"], "vid00000001");

        let body = create_body("Мой", &[TrackId::new("vid00000001")]);
        assert_eq!(body["privacyStatus"], "PRIVATE");
        assert_eq!(body["videoIds"][0], "vid00000001");

        assert_eq!(created_id(&json!({ "playlistId": "PLnew" })), Some(PlaylistId::new("VLPLnew")));
        assert_eq!(created_id(&json!({})), None);
        assert!(succeeded(&json!({ "status": "STATUS_SUCCEEDED" })));
        assert!(succeeded(&json!({})));
        assert!(!succeeded(&json!({ "status": "STATUS_FAILED" })));
    }

    #[test]
    fn remove_body_shape() {
        let body = remove_body(&PlaylistId::new("VLPLabc"), &TrackId::new("vid00000001"), "SET1");
        assert_eq!(body["playlistId"], "PLabc");
        assert_eq!(body["actions"][0]["action"], "ACTION_REMOVE_VIDEO");
        assert_eq!(body["actions"][0]["setVideoId"], "SET1");
        assert_eq!(body["actions"][0]["removedVideoId"], "vid00000001");
        assert_eq!(body["actions"].as_array().map(Vec::len), Some(1));
    }

    #[test]
    fn rename_and_delete_bodies() {
        let body = rename_body(&PlaylistId::new("VLPLabc"), "Новое", None);
        assert_eq!(body["playlistId"], "PLabc");
        assert_eq!(body["actions"].as_array().map(Vec::len), Some(1));
        assert_eq!(body["actions"][0]["action"], "ACTION_SET_PLAYLIST_NAME");
        assert_eq!(body["actions"][0]["playlistName"], "Новое");

        let body = rename_body(&PlaylistId::new("PLabc"), "New", Some("About"));
        assert_eq!(body["playlistId"], "PLabc");
        assert_eq!(body["actions"][1]["action"], "ACTION_SET_PLAYLIST_DESCRIPTION");
        assert_eq!(body["actions"][1]["playlistDescription"], "About");

        assert_eq!(delete_body(&PlaylistId::new("VLPLabc")), json!({ "playlistId": "PLabc" }));
        assert_eq!(delete_body(&PlaylistId::new("PLabc")), json!({ "playlistId": "PLabc" }));
    }

    /// Live, on the account: `MIXTAPE_COOKIES=<cookies.txt> cargo test -p mixtape-yt -- --ignored live_own_playlist`.
    /// Creates a private playlist, renames it and deletes it again.
    #[tokio::test]
    #[ignore]
    async fn live_own_playlist_rename_and_delete() {
        let path = std::env::var_os("MIXTAPE_COOKIES").expect("MIXTAPE_COOKIES=<cookies.txt>");
        let cookies = crate::auth::Cookies::parse(&std::fs::read_to_string(path).unwrap()).unwrap();
        let yt = InnerTube::new("en", "US").unwrap();
        yt.set_cookies(Some(cookies));
        let id = yt.playlist_create("mixtape live test", &[]).await.unwrap();
        yt.playlist_rename(&id, "mixtape live test (renamed)", Some("made by a test")).await.unwrap();
        yt.playlist_delete(&id).await.unwrap();
    }

    fn row(video: &str, set: &str) -> Value {
        json!({ "musicResponsiveListItemRenderer": { "playlistItemData": { "videoId": video, "playlistSetVideoId": set } } })
    }

    #[test]
    fn set_ids_from_first_page_and_continuation() {
        let page = json!({ "contents": { "musicPlaylistShelfRenderer": { "contents": [
            row("vidA0000001", "S1"),
            { "musicResponsiveListItemRenderer": { "playlistItemData": { "videoId": "vidNoSet001" } } },
            row("vidB0000001", "S2"),
            row("vidA0000001", "S3"),
            { "continuationItemRenderer": { "continuationEndpoint": { "continuationCommand": { "token": "TOK" } } } },
        ] } } });
        let (items, token) = parse::shelf_items(&page);
        assert_eq!(token.as_deref(), Some("TOK"));
        let rows = set_id_rows(&items);
        let got: Vec<(&str, &str)> = rows.iter().map(|(v, s)| (v.as_str(), s.as_str())).collect();
        assert_eq!(got, vec![("vidA0000001", "S1"), ("vidB0000001", "S2"), ("vidA0000001", "S3")]);

        let cont = json!({ "onResponseReceivedActions": [{ "appendContinuationItemsAction": { "continuationItems": [
            row("vidC0000001", "S4"),
        ] } }] });
        let (items, next) = parse::continuation_items(&cont);
        assert_eq!(next, None);
        let rows = set_id_rows(&items);
        assert_eq!(rows, vec![(TrackId::new("vidC0000001"), "S4".to_owned())]);
    }
}
