//! The messages of the pipe to the island, protocol 1: one JSON object per line. The sample
//! of every message is in `tests/engine-v1.jsonl`, the same file the island checks.

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The protocol versions the engine speaks.
pub const PROTOCOL: Versions = Versions { min: 1, max: 1 };

/// The longest line either side accepts, without its line end.
pub const MAX_LINE: usize = 16 * 1024 * 1024;

/// How many messages may wait to be written before the engine gives the channel up.
pub const MAX_QUEUE: usize = 4096;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Versions {
    pub min: u32,
    pub max: u32,
}

/// The version of the channel: the lower of the two `max`, when both sides know it.
pub fn agree(a: Versions, b: Versions) -> Option<u32> {
    let v = a.max.min(b.max);
    (v >= a.min && v >= b.min).then_some(v)
}

/// What to do with the music when the standalone Mixtape goes away.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum After {
    #[default]
    Pause,
    Play,
    Keep,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Peers {
    /// The standalone Mixtape has a media session.
    pub smtc: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum FromIsland {
    Hello {
        v: Versions,
        island: String,
        after: After,
        peers: Peers,
    },
    Call {
        id: u64,
        cmd: String,
        #[serde(default)]
        args: Value,
    },
    Listen {
        event: String,
    },
    Unlisten {
        event: String,
    },
    Api {
        id: u64,
        op: String,
        #[serde(default)]
        args: Value,
    },
    Cover {
        id: u64,
        path: String,
    },
    Ui {
        seen: bool,
    },
    Settings {
        after: After,
    },
    Peers {
        smtc: bool,
    },
    Ping {
        n: u64,
    },
    Quit,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum NoticeKind {
    Track,
    Liked,
    Unliked,
    Handoff,
    Error,
    Offline,
    SignIn,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum BusyWhy {
    Playing,
    Downloads,
    SignIn,
}

/// A message of a page's channel: a numbered payload, or its end.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Raw {
    pub index: u64,
    /// `null` is a payload too, so only an absent key is `None`.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub message: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end: Option<bool>,
}

fn present<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<Value>, D::Error> {
    Value::deserialize(d).map(Some)
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum FromEngine {
    Hello {
        v: Versions,
        mixtape: String,
        pid: u32,
    },
    Ready,
    Failed {
        code: String,
    },
    Result {
        id: u64,
        ok: bool,
        value: Value,
    },
    Cover {
        id: u64,
        status: u16,
        #[serde(rename = "type", default, skip_serializing_if = "Option::is_none")]
        kind: Option<String>,
        /// Base64.
        body: String,
    },
    Status {
        status: Value,
    },
    Queue {
        queue: Value,
    },
    Notice {
        kind: NoticeKind,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        track: Option<Value>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        text: Option<String>,
        #[serde(rename = "toMixtape", default, skip_serializing_if = "Option::is_none")]
        to_mixtape: Option<bool>,
    },
    Event {
        event: String,
        payload: Value,
    },
    Channel {
        channel: u64,
        raw: Raw,
    },
    Busy {
        busy: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        why: Option<BusyWhy>,
    },
    ShowUi {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        screen: Option<String>,
    },
    Pong {
        n: u64,
    },
    Bye,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn every_sample_is_read_and_written_back() {
        let samples = include_str!("../tests/engine-v1.jsonl");
        let mut lines = 0;
        for line in samples.lines().filter(|l| !l.trim().is_empty()) {
            let sample: Value = serde_json::from_str(line).unwrap();
            let m = sample["m"].clone();
            let back = match sample["from"].as_str() {
                Some("island") => serde_json::from_value::<FromIsland>(m.clone())
                    .map(|x| serde_json::to_value(x).unwrap()),
                Some("engine") => serde_json::from_value::<FromEngine>(m.clone())
                    .map(|x| serde_json::to_value(x).unwrap()),
                other => panic!("unknown side {other:?}"),
            };
            assert_eq!(back.unwrap_or_else(|e| panic!("{e}: {line}")), m, "{line}");
            lines += 1;
        }
        assert!(lines >= 60, "{lines} samples");
    }

    #[test]
    fn unknown_fields_are_skipped_and_unknown_messages_are_not_read() {
        let ping = json!({"t": "ping", "n": 2, "later": true});
        assert_eq!(
            serde_json::from_value::<FromIsland>(ping).unwrap(),
            FromIsland::Ping { n: 2 }
        );
        assert!(serde_json::from_value::<FromIsland>(json!({"t": "dance"})).is_err());
    }

    #[test]
    fn a_null_channel_payload_is_kept() {
        let raw: Raw = serde_json::from_value(json!({"index": 0, "message": null})).unwrap();
        assert_eq!(raw.message, Some(Value::Null));
        assert_eq!(
            serde_json::to_value(&raw).unwrap(),
            json!({"index": 0, "message": null})
        );
    }

    #[test]
    fn a_version_is_agreed_only_when_both_know_it() {
        let v = |min, max| Versions { min, max };
        assert_eq!(agree(v(1, 1), v(1, 1)), Some(1));
        assert_eq!(agree(v(1, 3), v(2, 2)), Some(2));
        assert_eq!(agree(v(2, 3), v(1, 1)), None);
        assert_eq!(agree(v(1, 1), v(2, 3)), None);
    }
}
