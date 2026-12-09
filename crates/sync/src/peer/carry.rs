//! Continue playback on the other device (specs 010): the payload of peer revision 2.
//!
//! This file holds the wire types of `contracts/protocol.md` that `wire::Msg` carries; the
//! conversions, the hint rule and the connection loop are added next to them.

use mixtape_library::peer_store::PeerTrack;
use mixtape_player::{MixSession, Origin, QueueContext, Repeat};
use serde::{Deserialize, Serialize};

/// Payload version of [`PlayState`].
pub const STATE_VERSION: u32 = 1;

/// Whether the sender plays.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Status {
    Playing,
    Paused,
    /// No current item, or an error: nothing to resume at once.
    #[default]
    Stopped,
}

/// One queue entry on the wire: the track's names (so the other side can show it without
/// having it) and how it got into the queue.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CarryItem {
    pub track: PeerTrack,
    pub origin: Origin,
}

/// What a device plays: its queue (windowed to `MAX_ITEMS`), position and modes. Unknown
/// fields are ignored and missing ones take their defaults, so a later build can add to it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlayState {
    /// Payload version ([`STATE_VERSION`]).
    #[serde(default = "state_version")]
    pub v: u32,
    /// Changes with every new state: a random start per app run, then +1.
    #[serde(default)]
    pub stamp: u64,
    #[serde(default)]
    pub status: Status,
    /// Milliseconds since it last played (0 while playing); a duration, never a time.
    #[serde(default)]
    pub played_ago_ms: u64,
    #[serde(default)]
    pub items: Vec<CarryItem>,
    /// Index into `items`.
    #[serde(default)]
    pub current: Option<usize>,
    #[serde(default)]
    pub position_ms: u64,
    #[serde(default)]
    pub repeat: Repeat,
    #[serde(default)]
    pub shuffle: bool,
    /// Indices into `items` in the pre-shuffle order, a permutation, or `None`.
    #[serde(default)]
    pub original_order: Option<Vec<usize>>,
    #[serde(default)]
    pub context: QueueContext,
    #[serde(default)]
    pub mix: Option<MixSession>,
}

fn state_version() -> u32 {
    STATE_VERSION
}

/// Why a receiver won't take a transfer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Refuse {
    /// Nothing in the queue it can play.
    Nothing,
    /// A transfer of its own is in flight, or one is being restored.
    Busy,
    /// The state failed validation.
    Invalid,
    /// Any other error, already in the receiver's language.
    Failed(String),
}

/// The answer to a transfer: `{ "ok": true }` or `{ "ok": false, "reason": Refuse }`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "TransferWire", into = "TransferWire")]
pub enum TransferResult {
    Ok,
    Refused(Refuse),
}

#[derive(Serialize, Deserialize)]
struct TransferWire {
    ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    reason: Option<Refuse>,
}

impl From<TransferWire> for TransferResult {
    fn from(w: TransferWire) -> Self {
        match (w.ok, w.reason) {
            (true, _) => Self::Ok,
            (false, Some(reason)) => Self::Refused(reason),
            // A refusal that says nothing about why is still a refusal.
            (false, None) => Self::Refused(Refuse::Failed(String::new())),
        }
    }
}

impl From<TransferResult> for TransferWire {
    fn from(r: TransferResult) -> Self {
        match r {
            TransferResult::Ok => Self {
                ok: true,
                reason: None,
            },
            TransferResult::Refused(reason) => Self {
                ok: false,
                reason: Some(reason),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transfer_results_use_the_contract_shapes() {
        assert_eq!(
            serde_json::to_string(&TransferResult::Ok).unwrap(),
            r#"{"ok":true}"#
        );
        for (r, json) in [
            (Refuse::Nothing, r#"{"ok":false,"reason":"nothing"}"#),
            (Refuse::Busy, r#"{"ok":false,"reason":"busy"}"#),
            (Refuse::Invalid, r#"{"ok":false,"reason":"invalid"}"#),
            (
                Refuse::Failed("нет".into()),
                r#"{"ok":false,"reason":{"failed":"нет"}}"#,
            ),
        ] {
            let result = TransferResult::Refused(r);
            assert_eq!(serde_json::to_string(&result).unwrap(), json);
            assert_eq!(
                serde_json::from_str::<TransferResult>(json).unwrap(),
                result
            );
        }
        // A refusal without a reason still parses as a refusal.
        assert_eq!(
            serde_json::from_str::<TransferResult>(r#"{"ok":false}"#).unwrap(),
            TransferResult::Refused(Refuse::Failed(String::new()))
        );
    }

    #[test]
    fn a_state_with_missing_and_extra_fields_parses() {
        let s: PlayState = serde_json::from_str(r#"{"stamp":5,"future":{"x":1}}"#).unwrap();
        assert_eq!(
            (s.v, s.stamp, s.status),
            (STATE_VERSION, 5, Status::Stopped)
        );
        assert!(s.items.is_empty() && s.current.is_none() && s.mix.is_none());
        assert_eq!(s.repeat, Repeat::Off);
    }
}
