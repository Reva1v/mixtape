//! Types the player exposes to the UI.

use crate::queue::Repeat;
use crate::sleep::SleepView;
use mixtape_core::{AlbumId, ArtistId, PlaylistId, TrackId};
use serde::{Deserialize, Serialize};
use ts_rs::TS;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum Status {
    #[default]
    Idle,
    Loading,
    Buffering,
    Playing,
    Paused,
    Error,
}

/// Sent to the UI at ≤10 Hz while playing and on every change.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct PlaybackState {
    #[ts(optional)]
    pub track_id: Option<TrackId>,
    pub status: Status,
    #[ts(type = "number")]
    pub position_ms: u64,
    #[ts(type = "number")]
    pub duration_ms: u64,
    pub volume: f32,
    pub repeat: Repeat,
    pub shuffle: bool,
    /// Unix ms when `position_ms` was sampled.
    #[ts(type = "number")]
    pub timestamp_ms: u64,
    /// The sleep timer, while one runs. Changes only when it is armed, cancelled, starts
    /// fading or ends; the interface counts the time left itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub sleep: Option<SleepView>,
}

/// What the user asked to play.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase", tag = "kind")]
#[ts(export)]
pub enum PlaySource {
    Album { id: AlbumId },
    Playlist { id: PlaylistId },
    Artist { id: ArtistId },
    /// A library list the UI is showing (tracks or liked), by its view id.
    View {
        #[ts(type = "number")]
        view_id: u64,
        liked: bool,
    },
    Tracks { track_ids: Vec<TrackId> },
}

/// A mix filter chip ("Знакомое", "Популярное", …).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct Chip {
    pub id: String,
    pub title: String,
    pub selected: bool,
}

#[derive(Debug, Clone, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct QueueEntry {
    #[ts(type = "number")]
    pub uid: u64,
    pub origin: crate::queue::Origin,
    pub track: mixtape_core::Track,
}

/// What the queue panel shows.
#[derive(Debug, Clone, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct QueueView {
    pub items: Vec<QueueEntry>,
    #[ts(optional)]
    pub current: Option<u32>,
    pub context: crate::queue::QueueContext,
    /// Present while a mix is running.
    #[ts(optional)]
    pub chips: Option<Vec<Chip>>,
    /// The playlist id of the Home mix card that started the running mix.
    #[ts(optional)]
    pub mix_source: Option<String>,
    /// How many seeds the running mix was made from (1 for a one-track mix, 2+ for a blend of
    /// selected tracks); `None` while no mix runs, and before a blend's radios arrive.
    #[serde(default)]
    #[ts(optional)]
    pub mix_seed_count: Option<u32>,
    /// The track an autoplay mix was started from (the queue's last track when it ran out):
    /// set while a mix runs in a queue that is not a mix itself, for the «Up next: mix from …»
    /// divider. Absent otherwise (spec 013).
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub autoplay_seed: Option<mixtape_core::TrackId>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sleep::SleepKind;

    #[test]
    fn old_state_json_without_sleep_reads_none() {
        let json = r#"{"status":"paused","positionMs":5,"durationMs":9,"volume":0.5,
            "repeat":"off","shuffle":false,"timestampMs":1}"#;
        let s: PlaybackState = serde_json::from_str(json).unwrap();
        assert_eq!(s.sleep, None);
        assert_eq!(s.position_ms, 5);
    }

    #[test]
    fn a_missing_sleep_is_not_serialized() {
        let json = serde_json::to_value(PlaybackState::default()).unwrap();
        assert!(json.get("sleep").is_none(), "{json}");
    }

    #[test]
    fn sleep_round_trips_in_the_state() {
        let view = SleepView {
            kind: SleepKind::After,
            minutes: Some(30),
            deadline_ms: Some(1_800_000_000_000),
            fade_start_ms: Some(1_799_999_970_000),
            fading: true,
        };
        let state = PlaybackState { sleep: Some(view), ..Default::default() };
        let json = serde_json::to_string(&state).unwrap();
        assert!(json.contains(r#""sleep":{"kind":"after","minutes":30"#), "{json}");
        let back: PlaybackState = serde_json::from_str(&json).unwrap();
        assert_eq!(back.sleep, Some(view));
        assert_eq!(back, state);
    }
}
