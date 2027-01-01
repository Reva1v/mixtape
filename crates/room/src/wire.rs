//! The messages of a room (design.md, section 6): JSON tagged with `t`. [`decode`] and [`encode`]
//! handle one frame body; framing is the link's job.
//!
//! Everything received is checked here: size before parsing, ids, ranges, list lengths, texts.
//! Unknown messages and unknown values are kept as `Unknown`, to be ignored; unknown fields are
//! dropped.
//!
//! Names beginning with `v.` are never used here: another app on this crate sends its own messages so.

use crate::MAX_TIME_MS;
use crate::plan::Plan;
use crate::text::{MAX_NAME_CHARS, MAX_TEXT_CHARS, clean};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use mixtape_core::TrackId;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::fmt;

/// Protocol revision, sent in the greeting.
pub const REVISION: u32 = 1;
/// The oldest revision this build talks to.
pub const MIN_REVISION: u32 = 1;
/// The largest frame body.
pub const MAX_FRAME: usize = 64 * 1024;
/// Tracks or queue item ids in one message.
pub const MAX_ITEMS_PER_MESSAGE: usize = 100;
/// Tracks in a room's queue (enforced by the host's logic).
pub const MAX_QUEUE: usize = 500;
/// People in a room, the host included (FR-007).
pub const MAX_MEMBERS: usize = 4;
pub const MAX_ARTISTS: usize = 16;

/// Whether a member with this revision can be talked to.
#[must_use]
pub fn compatible(rev: u32) -> bool {
    rev >= MIN_REVISION
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum Message {
    /// Guest's greeting.
    Hello {
        rev: u32,
        app: String,
        name: String,
        secret: Secret,
        /// Pings at least every [`PING_MS`](crate::clock::PING_MS), so that the host may take a
        /// longer silence for a dead link. Absent from a guest of 0.15.0.
        #[serde(default)]
        beats: bool,
    },
    /// Host: waiting to be let in.
    Wait {
        rev: u32,
    },
    /// Host: not let in.
    Refused {
        rev: u32,
        reason: Refusal,
    },
    /// Host: everything.
    State {
        rev: u32,
        epoch: u64,
        revision: u64,
        /// The current item and what follows, at most [`MAX_ITEMS_PER_MESSAGE`].
        queue: Vec<QueueItem>,
        plan: Option<Plan>,
        members: Vec<Member>,
        /// The receiver's own id among them.
        #[serde(default)]
        you: Option<u32>,
        rights: Rights,
    },
    /// Host: the common place.
    Plan(Plan),
    /// Host: the queue changed.
    Queue {
        epoch: u64,
        revision: u64,
        changes: Vec<QueueChange>,
    },
    /// Guest: a request.
    Ask {
        id: u32,
        action: Action,
    },
    /// Host: what became of it.
    Answer {
        id: u32,
        result: AskResult,
    },
    /// Guest: how it goes. `diff_ms` is positive when the guest is ahead.
    Status {
        state: Listening,
        diff_ms: i32,
    },
    Ping {
        t1: u64,
    },
    Pong {
        t1: u64,
        t2: u64,
        t3: u64,
    },
    Bye {
        reason: ByeReason,
    },
    /// A message of a newer version.
    #[serde(other)]
    Unknown,
}

/// The invitation's secret on the wire. Never shown by `Debug`.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Secret([u8; 16]);

impl Secret {
    #[must_use]
    pub fn new(bytes: [u8; 16]) -> Self {
        Self(bytes)
    }

    /// Compares in constant time.
    #[must_use]
    pub fn matches(&self, expected: &[u8; 16]) -> bool {
        let differing = self
            .0
            .iter()
            .zip(expected)
            .fold(0u8, |acc, (a, b)| acc | (a ^ b));
        std::hint::black_box(differing) == 0
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Secret(..)")
    }
}

impl Serialize for Secret {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&URL_SAFE_NO_PAD.encode(self.0))
    }
}

impl<'de> Deserialize<'de> for Secret {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let text = String::deserialize(d)?;
        let bytes = URL_SAFE_NO_PAD.decode(text).ok();
        bytes
            .and_then(|b| <[u8; 16]>::try_from(b).ok())
            .map(Self)
            // Without the value: it may be a secret.
            .ok_or_else(|| serde::de::Error::custom("bad secret"))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Refusal {
    Full,
    Version,
    Secret,
    Removed,
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ByeReason {
    Left,
    Removed,
    Ended,
    #[serde(other)]
    Unknown,
}

/// Who controls playback.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Rights {
    Everyone,
    HostOnly,
    /// Treat as [`Rights::HostOnly`].
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Listening {
    Listening,
    Loading,
    Paused,
    /// Cannot play the current track.
    Unavailable,
    /// No connection (the host's list of members).
    Offline,
    #[serde(other)]
    Unknown,
}

/// How a member is connected.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Link {
    Direct,
    Relay,
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AskResult {
    Done,
    /// It named an item that is no longer current.
    Stale,
    Denied,
    /// The queue is full.
    Full,
    Unsupported,
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TrackInfo {
    pub id: TrackId,
    pub title: String,
    pub artists: Vec<String>,
    pub album: Option<String>,
    pub duration_ms: Option<u64>,
    /// A local file or private upload of the host.
    #[serde(default)]
    pub host_only: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QueueItem {
    /// Names this place in the queue; the same track twice is two items.
    pub item: u64,
    pub track: TrackInfo,
    pub added_by: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Member {
    pub id: u32,
    pub name: String,
    pub state: Listening,
    pub link: Link,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum QueueChange {
    /// After the item `after`, or at the start.
    Add {
        after: Option<u64>,
        items: Vec<QueueItem>,
    },
    Remove {
        items: Vec<u64>,
    },
    Move {
        item: u64,
        after: Option<u64>,
    },
    /// Ask for the whole state.
    #[serde(other)]
    Unknown,
}

/// What a guest asks for. Every one about playback names the item it means.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "do", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum Action {
    /// «Далее» when `next`, else «в конец».
    Add {
        tracks: Vec<TrackInfo>,
        next: bool,
    },
    Remove {
        item: u64,
    },
    Move {
        item: u64,
        after: Option<u64>,
    },
    /// Resume the item, or go to it.
    Play {
        item: u64,
    },
    Pause {
        item: u64,
    },
    Seek {
        item: u64,
        pos_ms: u64,
    },
    /// Leave this item for the next one.
    Skip {
        item: u64,
    },
    /// Send the whole state again.
    Sync,
    #[serde(other)]
    Unknown,
}

/// Why a frame was not accepted or a message not written. It carries nothing from the frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WireError {
    /// Over [`MAX_FRAME`].
    TooLarge,
    /// Not a message: broken JSON, wrong types, a bad track id or secret.
    Malformed,
    /// A time, position or difference beyond 24 hours.
    OutOfRange,
    /// A list over its limit.
    TooMany,
}

impl fmt::Display for WireError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::TooLarge => "frame too large",
            Self::Malformed => "malformed message",
            Self::OutOfRange => "number out of range",
            Self::TooMany => "list too long",
        })
    }
}

impl std::error::Error for WireError {}

/// Reads one frame body. Texts come out cleaned and cut.
pub fn decode(body: &[u8]) -> Result<Message, WireError> {
    if body.len() > MAX_FRAME {
        return Err(WireError::TooLarge);
    }
    let mut message: Message = serde_json::from_slice(body).map_err(|_| WireError::Malformed)?;
    check(&mut message)?;
    Ok(message)
}

/// Writes one frame body, under the same rules as [`decode`].
pub fn encode(message: &Message) -> Result<Vec<u8>, WireError> {
    let mut message = message.clone();
    check(&mut message)?;
    let body = serde_json::to_vec(&message).map_err(|_| WireError::Malformed)?;
    if body.len() > MAX_FRAME {
        return Err(WireError::TooLarge);
    }
    Ok(body)
}

fn check(message: &mut Message) -> Result<(), WireError> {
    match message {
        Message::Hello { app, name, .. } => {
            clean(app, MAX_TEXT_CHARS);
            clean(name, MAX_NAME_CHARS);
            Ok(())
        }
        Message::State {
            queue,
            plan,
            members,
            ..
        } => {
            at_most(queue.len(), MAX_ITEMS_PER_MESSAGE)?;
            at_most(members.len(), MAX_MEMBERS)?;
            queue.iter_mut().try_for_each(item)?;
            members
                .iter_mut()
                .for_each(|m| clean(&mut m.name, MAX_NAME_CHARS));
            plan.as_ref().map_or(Ok(()), check_plan)
        }
        Message::Plan(plan) => check_plan(plan),
        Message::Queue { changes, .. } => {
            at_most(changes.len(), MAX_ITEMS_PER_MESSAGE)?;
            let mut named = 0usize;
            for change in changes {
                named = named.saturating_add(match change {
                    QueueChange::Add { items, .. } => {
                        items.iter_mut().try_for_each(item)?;
                        items.len()
                    }
                    QueueChange::Remove { items } => items.len(),
                    QueueChange::Move { .. } | QueueChange::Unknown => 1,
                });
            }
            at_most(named, MAX_ITEMS_PER_MESSAGE)
        }
        Message::Ask { action, .. } => match action {
            Action::Add { tracks, .. } => {
                at_most(tracks.len(), MAX_ITEMS_PER_MESSAGE)?;
                tracks.iter_mut().try_for_each(track)
            }
            Action::Seek { pos_ms, .. } => time(*pos_ms),
            _ => Ok(()),
        },
        Message::Status { diff_ms, .. } => time(u64::from(diff_ms.unsigned_abs())),
        Message::Ping { t1 } => time(*t1),
        Message::Pong { t1, t2, t3 } => [*t1, *t2, *t3].into_iter().try_for_each(time),
        Message::Wait { .. }
        | Message::Refused { .. }
        | Message::Answer { .. }
        | Message::Bye { .. }
        | Message::Unknown => Ok(()),
    }
}

fn at_most(len: usize, max: usize) -> Result<(), WireError> {
    if len > max {
        Err(WireError::TooMany)
    } else {
        Ok(())
    }
}

fn time(ms: u64) -> Result<(), WireError> {
    if ms > MAX_TIME_MS {
        Err(WireError::OutOfRange)
    } else {
        Ok(())
    }
}

/// `TrackId` checks itself when read, but not when built by `TrackId::new`.
fn check_id(id: &TrackId) -> Result<(), WireError> {
    if id.is_safe() {
        Ok(())
    } else {
        Err(WireError::Malformed)
    }
}

fn check_plan(plan: &Plan) -> Result<(), WireError> {
    check_id(&plan.track)?;
    time(plan.anchor_pos_ms)?;
    time(plan.anchor_at)
}

fn item(item: &mut QueueItem) -> Result<(), WireError> {
    if let Some(name) = &mut item.added_by {
        clean(name, MAX_NAME_CHARS);
    }
    track(&mut item.track)
}

fn track(track: &mut TrackInfo) -> Result<(), WireError> {
    check_id(&track.id)?;
    at_most(track.artists.len(), MAX_ARTISTS)?;
    track.duration_ms.map_or(Ok(()), time)?;
    clean(&mut track.title, MAX_TEXT_CHARS);
    track
        .artists
        .iter_mut()
        .for_each(|a| clean(a, MAX_TEXT_CHARS));
    if let Some(album) = &mut track.album {
        clean(album, MAX_TEXT_CHARS);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info(id: &str) -> TrackInfo {
        TrackInfo {
            id: TrackId::new(id),
            title: "Title".into(),
            artists: vec!["Artist".into()],
            album: Some("Album".into()),
            duration_ms: Some(180_000),
            host_only: false,
        }
    }

    fn queue_item(n: u64) -> QueueItem {
        QueueItem {
            item: n,
            track: info("dQw4w9WgXcQ"),
            added_by: Some("Боб".into()),
        }
    }

    fn a_plan() -> Plan {
        Plan {
            epoch: 1,
            revision: 2,
            item: 3,
            track: TrackId::new("dQw4w9WgXcQ"),
            anchor_pos_ms: 1_000,
            anchor_at: 2_000,
            playing: true,
        }
    }

    fn state(items: usize, members: usize) -> Message {
        Message::State {
            rev: REVISION,
            epoch: 1,
            revision: 2,
            queue: (0..items as u64).map(queue_item).collect(),
            plan: Some(a_plan()),
            members: (0..members as u32)
                .map(|id| Member {
                    id,
                    name: "N".into(),
                    state: Listening::Listening,
                    link: Link::Direct,
                })
                .collect(),
            you: Some(1),
            rights: Rights::Everyone,
        }
    }

    fn every_message() -> Vec<Message> {
        vec![
            Message::Hello {
                rev: REVISION,
                app: "0.15.0".into(),
                name: "Аня".into(),
                secret: Secret::new([3; 16]),
                beats: true,
            },
            Message::Wait { rev: REVISION },
            Message::Refused {
                rev: REVISION,
                reason: Refusal::Full,
            },
            state(3, 2),
            Message::Plan(a_plan()),
            Message::Queue {
                epoch: 1,
                revision: 3,
                changes: vec![
                    QueueChange::Add {
                        after: None,
                        items: vec![queue_item(9)],
                    },
                    QueueChange::Remove { items: vec![1, 2] },
                    QueueChange::Move {
                        item: 3,
                        after: Some(4),
                    },
                ],
            },
            Message::Ask {
                id: 1,
                action: Action::Add {
                    tracks: vec![info("a")],
                    next: true,
                },
            },
            Message::Ask {
                id: 2,
                action: Action::Seek { item: 3, pos_ms: 4 },
            },
            Message::Ask {
                id: 3,
                action: Action::Sync,
            },
            Message::Answer {
                id: 2,
                result: AskResult::Stale,
            },
            Message::Status {
                state: Listening::Paused,
                diff_ms: -120,
            },
            Message::Ping { t1: 5 },
            Message::Pong {
                t1: 5,
                t2: 6,
                t3: 7,
            },
            Message::Bye {
                reason: ByeReason::Ended,
            },
            Message::Unknown,
        ]
    }

    #[test]
    fn every_message_round_trips() {
        for message in every_message() {
            let body = encode(&message).unwrap();
            assert_eq!(decode(&body), Ok(message.clone()), "{message:?}");
        }
    }

    #[test]
    fn the_tag_is_t_and_names_are_camel_case() {
        let json = String::from_utf8(encode(&Message::Plan(a_plan())).unwrap()).unwrap();
        assert!(json.starts_with(r#"{"t":"plan","#), "{json}");
        assert!(json.contains(r#""anchorPosMs":1000"#) && json.contains(r#""anchorAt":2000"#));
        let json = encode(&Message::Status {
            state: Listening::Loading,
            diff_ms: 1,
        })
        .unwrap();
        assert_eq!(json, br#"{"t":"status","state":"loading","diffMs":1}"#);
    }

    #[test]
    fn unknown_messages_values_and_fields_are_tolerated() {
        assert_eq!(decode(br#"{"t":"reaction"}"#), Ok(Message::Unknown));
        assert_eq!(
            decode(br#"{"t":"v.ready","n":1,"item":{"a":[1]}}"#),
            Ok(Message::Unknown),
            "another app's own message"
        );
        assert_eq!(
            decode(br#"{"t":"reaction","x":[1,{"y":2.5}]}"#),
            Ok(Message::Unknown)
        );
        assert_eq!(
            decode(br#"{"t":"ping","t1":1,"new":true}"#),
            Ok(Message::Ping { t1: 1 })
        );
        assert_eq!(
            decode(br#"{"t":"bye","reason":"asleep"}"#),
            Ok(Message::Bye {
                reason: ByeReason::Unknown
            })
        );
        assert_eq!(
            decode(br#"{"t":"ask","id":1,"action":{"do":"shuffle","seed":4}}"#),
            Ok(Message::Ask {
                id: 1,
                action: Action::Unknown
            })
        );
        assert_eq!(
            decode(br#"{"t":"queue","epoch":1,"revision":1,"changes":[{"op":"sort"}]}"#),
            Ok(Message::Queue {
                epoch: 1,
                revision: 1,
                changes: vec![QueueChange::Unknown]
            })
        );
    }

    #[test]
    fn what_is_not_a_message_is_an_error() {
        for body in [
            &b""[..],
            b"{",
            b"null",
            b"5",
            b"[]",
            b"{}",
            br#"{"t":5}"#,
            br#"{"t":"ping"}"#,
            br#"{"t":"ping","t1":-1}"#,
            br#"{"t":"ping","t1":1.5}"#,
            br#"{"t":"ping","t1":NaN}"#,
            br#"{"t":"ping","t1":1e999}"#,
            br#"{"t":"ping","t1":"1"}"#,
            br#"{"t":"ping","t1":1}x"#,
            br#"{"t":"hello","rev":1,"app":"a","name":"b","secret":"short"}"#,
            br#"{"t":"hello","rev":1,"app":"a","name":"b","secret":"!!!!!!!!!!!!!!!!!!!!!!"}"#,
            br#"{"t":"plan","epoch":1,"revision":1,"item":1,"track":"../x","anchorPosMs":0,"anchorAt":0,"playing":true}"#,
            b"\xff\xfe",
        ] {
            assert_eq!(decode(body), Err(WireError::Malformed), "{}", String::from_utf8_lossy(body));
        }
    }

    #[test]
    fn deep_nesting_does_not_overflow_the_stack() {
        for head in [r#"{"t":"ask","id":1,"action":"#, r#"{"t":"nope","x":"#, ""] {
            let body = format!("{head}{}", "[".repeat(MAX_FRAME - head.len()));
            assert_eq!(decode(body.as_bytes()), Err(WireError::Malformed));
        }
        let closed = format!(
            r#"{{"t":"nope","x":{}{}}}"#,
            "[".repeat(10_000),
            "]".repeat(10_000)
        );
        // Either answer is fine, a crash is not.
        let answer = decode(closed.as_bytes());
        assert!(matches!(
            answer,
            Ok(Message::Unknown) | Err(WireError::Malformed)
        ));
    }

    #[test]
    fn the_frame_limit_is_checked_before_parsing() {
        let padded = |len: usize| {
            let mut body = br#"{"t":"ping","t1":1}"#.to_vec();
            body.resize(len, b' ');
            body
        };
        assert_eq!(decode(&padded(MAX_FRAME)), Ok(Message::Ping { t1: 1 }));
        assert_eq!(decode(&padded(MAX_FRAME + 1)), Err(WireError::TooLarge));
        assert_eq!(decode(&vec![b'['; MAX_FRAME + 1]), Err(WireError::TooLarge));
    }

    #[test]
    fn a_message_too_big_for_a_frame_is_not_written() {
        let mut big = info("a");
        big.title = "я".repeat(MAX_TEXT_CHARS);
        let tracks = vec![big; MAX_ITEMS_PER_MESSAGE];
        let message = Message::Ask {
            id: 1,
            action: Action::Add {
                tracks,
                next: false,
            },
        };
        assert_eq!(encode(&message), Err(WireError::TooLarge));
    }

    #[test]
    fn times_and_positions_are_limited_to_a_day() {
        let day = MAX_TIME_MS;
        let cases = |v: u64| {
            vec![
                Message::Ping { t1: v },
                Message::Pong {
                    t1: v,
                    t2: 0,
                    t3: 0,
                },
                Message::Pong {
                    t1: 0,
                    t2: v,
                    t3: 0,
                },
                Message::Pong {
                    t1: 0,
                    t2: 0,
                    t3: v,
                },
                Message::Plan(Plan {
                    anchor_pos_ms: v,
                    ..a_plan()
                }),
                Message::Plan(Plan {
                    anchor_at: v,
                    ..a_plan()
                }),
                Message::Ask {
                    id: 1,
                    action: Action::Seek { item: 1, pos_ms: v },
                },
                Message::Ask {
                    id: 1,
                    action: Action::Add {
                        tracks: vec![TrackInfo {
                            duration_ms: Some(v),
                            ..info("a")
                        }],
                        next: false,
                    },
                },
                Message::Status {
                    state: Listening::Listening,
                    diff_ms: v as i32,
                },
                Message::Status {
                    state: Listening::Listening,
                    diff_ms: -(v as i32),
                },
            ]
        };
        for message in cases(day) {
            assert!(encode(&message).is_ok(), "{message:?}");
        }
        for message in cases(day + 1) {
            assert_eq!(encode(&message), Err(WireError::OutOfRange), "{message:?}");
            let body = serde_json::to_vec(&message).unwrap();
            assert_eq!(decode(&body), Err(WireError::OutOfRange), "{message:?}");
        }
        let extreme = Message::Status {
            state: Listening::Listening,
            diff_ms: i32::MIN,
        };
        assert_eq!(encode(&extreme), Err(WireError::OutOfRange));
    }

    #[test]
    fn lists_are_limited() {
        let many = MAX_ITEMS_PER_MESSAGE + 1;
        let decoded = |m: &Message| decode(&serde_json::to_vec(m).unwrap()).map(|_| ());
        let both = |m: &Message, ok: bool| {
            let expected = if ok { Ok(()) } else { Err(WireError::TooMany) };
            assert_eq!(decoded(m), expected);
            assert_eq!(encode(m).map(|_| ()), expected);
        };
        both(&state(0, 0), true);
        both(&state(MAX_ITEMS_PER_MESSAGE, MAX_MEMBERS), true);
        both(&state(many, 1), false);
        both(&state(1, MAX_MEMBERS + 1), false);

        let queue = |changes| Message::Queue {
            epoch: 1,
            revision: 1,
            changes,
        };
        let remove = |n: usize| QueueChange::Remove { items: vec![1; n] };
        both(&queue(vec![remove(MAX_ITEMS_PER_MESSAGE)]), true);
        both(&queue(vec![remove(many)]), false);
        both(&queue(vec![remove(60), remove(41)]), false);
        both(&queue(vec![remove(0); many]), false);

        let add = |n| Message::Ask {
            id: 1,
            action: Action::Add {
                tracks: vec![info("a"); n],
                next: false,
            },
        };
        both(&add(MAX_ITEMS_PER_MESSAGE), true);
        both(&add(many), false);

        let artists = |n| Message::Ask {
            id: 1,
            action: Action::Add {
                tracks: vec![TrackInfo {
                    artists: vec!["a".into(); n],
                    ..info("a")
                }],
                next: false,
            },
        };
        both(&artists(MAX_ARTISTS), true);
        both(&artists(MAX_ARTISTS + 1), false);
    }

    #[test]
    fn bad_track_ids_are_not_written() {
        for id in ["", "a/b", &"a".repeat(TrackId::MAX_LEN + 1)] {
            let plan = Plan {
                track: TrackId::new(id),
                ..a_plan()
            };
            assert_eq!(
                encode(&Message::Plan(plan)),
                Err(WireError::Malformed),
                "{id}"
            );
            let action = Action::Add {
                tracks: vec![info(id)],
                next: false,
            };
            assert_eq!(
                encode(&Message::Ask { id: 1, action }),
                Err(WireError::Malformed)
            );
        }
    }

    #[test]
    fn texts_are_cleaned_and_cut_on_the_way_in() {
        let dirty = format!("a\u{202E}\n{}", "b".repeat(400));
        let track = TrackInfo {
            title: dirty.clone(),
            artists: vec![dirty.clone()],
            album: Some(dirty.clone()),
            ..info("a")
        };
        let message = Message::State {
            rev: 1,
            epoch: 1,
            revision: 1,
            queue: vec![QueueItem {
                item: 1,
                track,
                added_by: Some(dirty.clone()),
            }],
            plan: None,
            members: vec![Member {
                id: 1,
                name: dirty.clone(),
                state: Listening::Listening,
                link: Link::Relay,
            }],
            you: Some(1),
            rights: Rights::HostOnly,
        };
        let text = format!("a{}", "b".repeat(MAX_TEXT_CHARS - 1));
        let name = format!("a{}", "b".repeat(MAX_NAME_CHARS - 1));
        let Ok(Message::State { queue, members, .. }) =
            decode(&serde_json::to_vec(&message).unwrap())
        else {
            panic!("not a state");
        };
        assert_eq!(queue[0].track.title, text);
        assert_eq!(queue[0].track.artists, std::slice::from_ref(&text));
        assert_eq!(queue[0].track.album.as_ref(), Some(&text));
        assert_eq!(queue[0].added_by.as_ref(), Some(&name));
        assert_eq!(members[0].name, name);

        let hello = Message::Hello {
            rev: 1,
            app: dirty.clone(),
            name: dirty,
            secret: Secret::new([0; 16]),
            beats: true,
        };
        let Ok(Message::Hello { app, name: got, .. }) =
            decode(&serde_json::to_vec(&hello).unwrap())
        else {
            panic!("not a hello");
        };
        assert_eq!((app, got), (text, name));
    }

    #[test]
    fn the_secret_is_compared_and_never_shown() {
        let secret = Secret::new([213; 16]);
        assert!(secret.matches(&[213; 16]));
        let mut other = [213; 16];
        other[15] = 0;
        assert!(!secret.matches(&other));
        let hello = Message::Hello {
            rev: 1,
            app: String::new(),
            name: String::new(),
            secret,
            beats: false,
        };
        let shown = format!("{hello:?} {hello:#?}");
        assert!(!shown.contains("213") && !shown.contains("1dXV"), "{shown}");
    }

    #[test]
    fn a_greeting_of_0_15_says_nothing_of_beats() {
        let old = br#"{"t":"hello","rev":1,"app":"0.15.0","name":"a","secret":"AwMDAwMDAwMDAwMDAwMDAw"}"#;
        assert!(matches!(decode(old), Ok(Message::Hello { beats: false, .. })));
    }

    #[test]
    fn revision_compatibility() {
        assert!(!compatible(0));
        assert!(compatible(MIN_REVISION));
        assert!(compatible(u32::MAX));
    }
}
