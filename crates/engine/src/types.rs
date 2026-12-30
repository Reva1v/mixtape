//! What the island gets about the music, in its own shapes (`engine-v1.jsonl`), so it needs
//! none of Mixtape's types. No colours and no `cover:` addresses: the island makes those
//! from the cover key.

use crate::owner::Owner;
use mixtape_core::{Playlist, Track, TrackState};
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MusicTrack {
    pub id: String,
    pub title: String,
    /// Artist names, in order.
    pub artists: Vec<String>,
    pub album: Option<String>,
    pub duration_ms: u64,
    /// The key of `cover` requests.
    pub cover_key: Option<String>,
    pub liked: bool,
    /// In the library for good (plays without network).
    pub downloaded: bool,
}

impl MusicTrack {
    pub fn from_track(t: &Track) -> Self {
        Self {
            id: t.id.0.clone(),
            title: t.title.clone(),
            artists: t.artists.iter().map(|a| a.name.clone()).collect(),
            album: t.album.as_ref().map(|a| a.title.clone()),
            duration_ms: t.duration_ms,
            cover_key: t.cover_key.clone(),
            liked: t.liked,
            downloaded: t.state == TrackState::Downloaded,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MusicRepeat {
    #[default]
    Off,
    All,
    One,
}

impl From<mixtape_player::Repeat> for MusicRepeat {
    fn from(r: mixtape_player::Repeat) -> Self {
        match r {
            mixtape_player::Repeat::Off => Self::Off,
            mixtape_player::Repeat::All => Self::All,
            mixtape_player::Repeat::One => Self::One,
        }
    }
}

impl From<MusicRepeat> for mixtape_player::Repeat {
    fn from(r: MusicRepeat) -> Self {
        match r {
            MusicRepeat::Off => Self::Off,
            MusicRepeat::All => Self::All,
            MusicRepeat::One => Self::One,
        }
    }
}

/// `api status` and the `status` message.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MusicStatus {
    pub owner: Owner,
    /// The engine's current track (`Idle`/`Playing`/`Parked`).
    pub track: Option<MusicTrack>,
    pub position_ms: u64,
    pub playing: bool,
    /// 0..=1.
    pub volume: f32,
    pub shuffle: bool,
    pub repeat: MusicRepeat,
    /// Signed in to YouTube Music (Mixtape's account).
    pub signed_in: bool,
    /// «Start mix» can run: signed in and online.
    pub can_start_mix: bool,
    /// What the «Начать» card offers when nothing is current: the last saved track.
    pub last_track: Option<MusicTrack>,
    /// `Standalone`: the standalone app's current track as it saved it.
    pub app_track: Option<MusicTrack>,
    /// Unix ms when `position_ms` was sampled.
    pub at_ms: u64,
}

/// A playlist as the track menu lists it.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MusicPlaylist {
    pub id: String,
    pub title: String,
    pub track_count: u32,
}

impl MusicPlaylist {
    pub fn from_playlist(p: &Playlist) -> Self {
        Self {
            id: p.id.0.clone(),
            title: p.title.clone(),
            track_count: p.track_count,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MusicLyricLine {
    pub ms: u64,
    pub text: String,
}

/// `api lyrics`: timed lines when `synced`; plain text comes as lines at `ms` 0.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MusicLyrics {
    pub synced: bool,
    pub lines: Vec<MusicLyricLine>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct RawLyrics {
    synced: bool,
    lines: Vec<RawLine>,
    plain: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct RawLine {
    ms: u64,
    text: String,
}

impl MusicLyrics {
    /// From Mixtape's `Lyrics` as it serializes.
    pub fn from_value(v: Value) -> Option<Self> {
        let raw: RawLyrics = serde_json::from_value(v).ok()?;
        if raw.synced && !raw.lines.is_empty() {
            let lines = raw
                .lines
                .into_iter()
                .map(|l| MusicLyricLine {
                    ms: l.ms,
                    text: l.text,
                })
                .collect();
            return Some(Self {
                synced: true,
                lines,
            });
        }
        let plain = raw.plain.as_deref().unwrap_or("").trim();
        (!plain.is_empty()).then(|| Self {
            synced: false,
            lines: plain
                .lines()
                .map(|t| MusicLyricLine {
                    ms: 0,
                    text: t.to_owned(),
                })
                .collect(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_status_has_the_keys_of_the_sample() {
        let samples = include_str!("../tests/engine-v1.jsonl");
        let sample: Value = samples
            .lines()
            .filter(|l| l.contains(r#""t":"status""#))
            .map(|l| serde_json::from_str::<Value>(l).unwrap()["m"]["status"].clone())
            .next()
            .unwrap();
        let track = MusicTrack {
            id: "a1".into(),
            title: "One".into(),
            artists: vec!["Alpha".into()],
            album: None,
            duration_ms: 1,
            cover_key: None,
            liked: false,
            downloaded: false,
        };
        let status = MusicStatus {
            track: Some(track),
            ..Default::default()
        };
        let ours = serde_json::to_value(status).unwrap();
        let keys = |v: &Value| v.as_object().unwrap().keys().cloned().collect::<Vec<_>>();
        assert_eq!(keys(&ours), keys(&sample));
        assert_eq!(keys(&ours["track"]), keys(&sample["track"]));
    }

    #[test]
    fn lyrics_come_timed_or_as_plain_lines() {
        let timed = json!({"synced": true, "lines": [{"ms": 500, "text": "a"}], "plain": "a"});
        let l = MusicLyrics::from_value(timed).unwrap();
        assert!(l.synced);
        assert_eq!(l.lines[0].ms, 500);
        let plain = json!({"synced": true, "lines": [], "plain": " x\ny "});
        let l = MusicLyrics::from_value(plain).unwrap();
        assert!(!l.synced);
        let texts: Vec<_> = l.lines.iter().map(|l| l.text.as_str()).collect();
        assert_eq!(texts, ["x", "y"]);
        assert_eq!(MusicLyrics::from_value(json!({"plain": "  "})), None);
        assert_eq!(MusicLyrics::from_value(json!(null)), None);
    }
}
