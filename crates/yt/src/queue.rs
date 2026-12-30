//! `music/get_queue`: what the TV rows of a Google sign-in lack (album, artist links), asked
//! from the web client, which answers it without an account, many songs a request. It answers
//! 404 for the whole request when it does not know one of the ids (a removed video), so such a
//! batch is asked for again in halves, down to the ids it does not know.
//!
//! When the request fails the list fails with it, and the plain TV rows are not passed on:
//! storing a row replaces the artists a song already has (`repo::upsert_track`), so rows
//! without links would take the artist links off the library's songs.

use crate::api::YtTrack;
use crate::innertube::InnerTube;
use crate::parse;
use crate::radio::{borrow_artist_links, wrapper_versions};
use crate::{Result, YtError};
use mixtape_core::TrackId;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};

/// The most ids one request takes.
const QUEUE_BATCH: usize = 100;

/// Every version of every row of an answer, one list per row.
fn rows(resp: &Value) -> Result<Vec<Vec<YtTrack>>> {
    let rows = resp
        .get("queueDatas")
        .and_then(Value::as_array)
        .ok_or_else(|| YtError::Parse("music/get_queue: queueDatas".into()))?;
    Ok(rows
        .iter()
        .filter_map(|r| r.get("content"))
        .map(|c| match c.get("playlistPanelVideoWrapperRenderer") {
            Some(w) => wrapper_versions(w),
            None => c
                .get("playlistPanelVideoRenderer")
                .and_then(parse::panel_track)
                .into_iter()
                .collect(),
        })
        .collect())
}

/// The queue's answer about a song over what its TV row said.
fn merged(row: YtTrack, queue: &YtTrack) -> YtTrack {
    let q = queue.clone();
    YtTrack {
        id: row.id,
        title: if q.title.is_empty() {
            row.title
        } else {
            q.title
        },
        artists: if q.artists.is_empty() {
            row.artists
        } else {
            q.artists
        },
        album: q.album.or(row.album),
        duration_ms: if q.duration_ms > 0 {
            q.duration_ms
        } else {
            row.duration_ms
        },
        thumbnail: q.thumbnail.or(row.thumbnail),
        // The account's own row knows what was liked; the queue may offer the paired version.
        kind: match row.kind {
            crate::api::VideoKind::Unknown => q.kind,
            known => known,
        },
        track_no: row.track_no,
        plays: row.plays.or(q.plays),
    }
}

impl InnerTube {
    /// The songs of `ids` that the queue knows, in the order asked, each once.
    pub async fn queue_tracks(&self, ids: &[TrackId]) -> Result<Vec<YtTrack>> {
        let mut seen = HashSet::new();
        let ids: Vec<&str> = ids
            .iter()
            .map(TrackId::as_str)
            .filter(|id| seen.insert(*id))
            .collect();
        let mut out = Vec::with_capacity(ids.len());
        for batch in ids.chunks(QUEUE_BATCH) {
            let mut found: HashMap<String, YtTrack> = HashMap::new();
            let mut pending = vec![batch];
            while let Some(part) = pending.pop() {
                let body = json!({ "videoIds": part });
                let Some(resp) = self.call_guest("music/get_queue", body).await? else {
                    if part.len() > 1 {
                        let (first, second) = part.split_at(part.len() / 2);
                        pending.extend([second, first]);
                    }
                    continue;
                };
                for versions in rows(&resp)? {
                    // By the asked id: the other version of a song is another video.
                    if let Some(mine) = versions.iter().find(|t| part.contains(&t.id.as_str())) {
                        let mut track = mine.clone();
                        borrow_artist_links(&mut track, &versions);
                        found.insert(track.id.0.clone(), track);
                    }
                }
            }
            out.extend(batch.iter().filter_map(|id| found.remove(*id)));
        }
        Ok(out)
    }

    /// TV rows with album and artists filled in, same rows in the same order; a row the queue
    /// does not know stays as it was.
    pub(crate) async fn with_details(&self, rows: Vec<YtTrack>) -> Result<Vec<YtTrack>> {
        let ids: Vec<TrackId> = rows.iter().map(|t| t.id.clone()).collect();
        let known: HashMap<TrackId, YtTrack> = self
            .queue_tracks(&ids)
            .await?
            .into_iter()
            .map(|t| (t.id.clone(), t))
            .collect();
        Ok(rows
            .into_iter()
            .map(|row| match known.get(&row.id) {
                Some(q) => merged(row, q),
                None => row,
            })
            .collect())
    }

    /// The songs a playlist's queue starts with (an artist's mix names the artist); none for
    /// a list the queue does not have.
    pub(crate) async fn queue_of(&self, playlist_id: &str) -> Result<Vec<YtTrack>> {
        let body = json!({ "playlistId": playlist_id });
        let Some(resp) = self.call_guest("music/get_queue", body).await? else {
            return Ok(Vec::new());
        };
        Ok(rows(&resp)?.into_iter().flatten().collect())
    }
}

/// Made-up `get_queue` answers for tests.
#[cfg(test)]
pub(crate) mod made_up {
    use serde_json::{Value, json};

    pub fn row(id: &str, title: &str, artist: (&str, &str), album: Option<(&str, &str)>) -> Value {
        let link = |text: &str, id: &str, page: &str| {
            json!({"text": text, "navigationEndpoint": {"browseEndpoint": {"browseId": id,
                "browseEndpointContextSupportedConfigs": {"browseEndpointContextMusicConfig": {"pageType": page}}}}})
        };
        let mut byline = vec![link(artist.0, artist.1, "MUSIC_PAGE_TYPE_ARTIST")];
        if let Some((name, id)) = album {
            byline.push(json!({"text": " • "}));
            byline.push(link(name, id, "MUSIC_PAGE_TYPE_ALBUM"));
        }
        json!({"playlistPanelVideoRenderer": {
            "videoId": id, "title": {"runs": [{"text": title}]},
            "longBylineText": {"runs": byline}, "lengthText": {"runs": [{"text": "3:06"}]}}})
    }

    pub fn queue(rows: &[Value]) -> Value {
        let datas: Vec<Value> = rows.iter().map(|r| json!({"content": r})).collect();
        json!({ "queueDatas": datas })
    }

    /// Answers an ids request with a linked row for every asked id that is not `unknown…`.
    pub fn answer(asked: &Value) -> Value {
        let rows: Vec<Value> = asked["videoIds"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .filter(|id| !id.starts_with("unknown"))
            .rev()
            .map(|id| {
                row(
                    id,
                    &format!("Title {id}"),
                    ("Linked", "UClinked"),
                    Some(("Record", "MPREb_r")),
                )
            })
            .collect();
        queue(&rows)
    }
}

#[cfg(test)]
mod tests {
    use super::made_up::{answer, queue, row};
    use super::*;
    use crate::api::VideoKind;
    use crate::test_server::{Server, serve};
    use mixtape_core::ArtistRef;

    fn client(server: &Server) -> InnerTube {
        let mut yt = InnerTube::new("en", "US").unwrap();
        yt.set_hosts(&server.base);
        yt
    }

    fn tv_row(id: &str) -> YtTrack {
        YtTrack {
            id: TrackId::new(id),
            title: format!("TV {id}"),
            artists: vec![ArtistRef {
                id: None,
                name: "Plain".into(),
            }],
            album: None,
            duration_ms: 1000,
            thumbnail: Some("tile".into()),
            kind: VideoKind::Video,
            track_no: None,
            plays: Some(7),
        }
    }

    #[tokio::test]
    async fn a_hundred_ids_a_request_in_the_asked_order() {
        let server = serve(|r| (200, answer(&r.json()).to_string())).await;
        let ids: Vec<TrackId> = (0..250).map(|i| TrackId::new(format!("v{i:03}"))).collect();
        let got = client(&server).queue_tracks(&ids).await.unwrap();
        assert_eq!(
            got.iter().map(|t| &t.id).collect::<Vec<_>>(),
            ids.iter().collect::<Vec<_>>()
        );
        let seen = server.seen();
        let sizes: Vec<usize> = seen
            .iter()
            .map(|r| r.json()["videoIds"].as_array().unwrap().len())
            .collect();
        assert_eq!(sizes, [100, 100, 50]);
        assert_eq!(
            seen[0].json()["context"]["client"]["clientName"],
            "WEB_REMIX"
        );
    }

    #[tokio::test]
    async fn no_ids_no_request_and_a_repeated_id_is_asked_once() {
        let server = serve(|r| (200, answer(&r.json()).to_string())).await;
        let yt = client(&server);
        assert!(yt.queue_tracks(&[]).await.unwrap().is_empty());
        assert!(server.seen().is_empty());
        let ids = [TrackId::new("a"), TrackId::new("b"), TrackId::new("a")];
        assert_eq!(yt.queue_tracks(&ids).await.unwrap().len(), 2);
        assert_eq!(server.seen()[0].json()["videoIds"], json!(["a", "b"]));
    }

    #[tokio::test]
    async fn details_fill_the_rows_and_unknown_ones_keep_what_the_tile_said() {
        let server = serve(|r| (200, answer(&r.json()).to_string())).await;
        let rows = vec![tv_row("a"), tv_row("unknown1"), tv_row("b"), tv_row("a")];
        let got = client(&server).with_details(rows).await.unwrap();
        let ids: Vec<&str> = got.iter().map(|t| t.id.as_str()).collect();
        assert_eq!(ids, ["a", "unknown1", "b", "a"]);
        assert_eq!(got[0].artists[0].id.as_ref().unwrap().as_str(), "UClinked");
        assert_eq!(got[0].album.as_ref().unwrap().id.as_str(), "MPREb_r");
        assert_eq!(got[0].title, "Title a");
        assert_eq!(got[0].duration_ms, 186_000);
        assert_eq!(
            got[0].thumbnail.as_deref(),
            Some("tile"),
            "the queue gave none"
        );
        assert_eq!(got[0].kind, VideoKind::Video);
        assert_eq!(got[0].plays, Some(7));
        assert_eq!(got[1], tv_row("unknown1"));
    }

    #[tokio::test]
    async fn a_wrapper_row_answers_for_the_asked_version_with_the_links_of_either() {
        let server = serve(|_| {
            let mut clip = row("clip", "Clip", ("Band", "UCb"), None);
            clip["playlistPanelVideoRenderer"]["longBylineText"] =
                json!({"runs": [{"text": "Band"}]});
            let wrapper = json!({"playlistPanelVideoWrapperRenderer": {
                "primaryRenderer": row("audio", "Audio", ("Band", "UCb"), None),
                "counterpart": [{"counterpartRenderer": clip}]}});
            (200, queue(&[wrapper]).to_string())
        })
        .await;
        let got = client(&server)
            .queue_tracks(&[TrackId::new("clip")])
            .await
            .unwrap();
        assert_eq!(got.len(), 1);
        assert_eq!(
            got[0].id.as_str(),
            "clip",
            "the liked video stays the liked video"
        );
        assert_eq!(got[0].artists[0].id.as_ref().unwrap().as_str(), "UCb");
    }

    const NOT_FOUND: &str = r#"{"error":{"code":404,"status":"NOT_FOUND","message":"Requested entity was not found."}}"#;

    #[tokio::test]
    async fn an_unknown_id_fails_its_request_and_is_found_by_halves() {
        // As the real endpoint does: 404 for the whole request when one id is unknown.
        let server = serve(|r| {
            let asked = r.json();
            let gone = asked["videoIds"]
                .as_array()
                .unwrap()
                .iter()
                .any(|id| id.as_str().unwrap().starts_with("gone"));
            if gone {
                (404, NOT_FOUND.into())
            } else {
                (200, answer(&asked).to_string())
            }
        })
        .await;
        let mut rows: Vec<YtTrack> = (0..120).map(|i| tv_row(&format!("v{i:03}"))).collect();
        rows[0] = tv_row("gone1");
        rows[57] = tv_row("gone2");
        rows[119] = tv_row("gone3");
        let got = client(&server).with_details(rows.clone()).await.unwrap();
        assert_eq!(got.len(), 120);
        for (got, asked) in got.iter().zip(&rows) {
            assert_eq!(got.id, asked.id, "order kept");
            if asked.id.as_str().starts_with("gone") {
                assert_eq!(got, asked, "what the tile said");
            } else {
                assert!(got.artists[0].id.is_some(), "{}", asked.id);
            }
        }
        let requests = server.seen().len();
        assert!(requests < 40, "{requests} requests");
    }

    #[tokio::test]
    async fn a_lone_unknown_id_and_a_missing_endpoint() {
        let server = serve(|_| (404, NOT_FOUND.into())).await;
        let got = client(&server).with_details(vec![tv_row("a")]).await;
        assert_eq!(got.unwrap(), [tv_row("a")]);
        assert_eq!(server.seen().len(), 1);
        assert!(client(&server).queue_of("RDEMx").await.unwrap().is_empty());

        // Any other 404 is not an answer about the ids.
        let server = serve(|_| (404, "<html>Not Found</html>".into())).await;
        let got = client(&server).with_details(vec![tv_row("a")]).await;
        assert!(matches!(got, Err(YtError::Network(_))), "{got:?}");
    }

    #[tokio::test]
    async fn the_queue_is_asked_without_the_account_even_with_cookies() {
        let server = serve(|r| (200, answer(&r.json()).to_string())).await;
        let yt = client(&server);
        let jar = ".youtube.com\tTRUE\t/\tFALSE\t0\tSAPISID\tkey\n";
        yt.set_cookies(Some(crate::auth::Cookies::parse(jar).unwrap()));
        yt.queue_tracks(&[TrackId::new("a")]).await.unwrap();
        assert_eq!(server.seen()[0].header("cookie"), None);
        assert_eq!(server.seen()[0].header("authorization"), None);
    }

    #[tokio::test]
    async fn a_failed_or_foreign_answer_is_an_error() {
        let server = serve(|_| (500, "{}".into())).await;
        let got = client(&server).with_details(vec![tv_row("a")]).await;
        assert!(matches!(got, Err(YtError::Network(_))), "{got:?}");
        let server = serve(|_| (200, "{}".into())).await;
        let got = client(&server).with_details(vec![tv_row("a")]).await;
        assert!(matches!(got, Err(YtError::Parse(_))), "{got:?}");
    }
}
