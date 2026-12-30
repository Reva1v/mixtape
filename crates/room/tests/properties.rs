//! Nothing from outside may panic; everything written is read back.

use mixtape_core::TrackId;
use mixtape_room::follow::Follow;
use mixtape_room::invite::{Invite, InviteError, find_in_text};
use mixtape_room::limits::TokenBucket;
use mixtape_room::plan::Plan;
use mixtape_room::wire::{
    Action, AskResult, ByeReason, Link, Listening, MAX_FRAME, Member, Message, QueueChange,
    QueueItem, Refusal, Rights, Secret, TrackInfo, decode, encode,
};
use mixtape_room::{MAX_NAME_CHARS, MAX_TIME_MS};
use proptest::collection::vec;
use proptest::option;
use proptest::prelude::*;
use proptest::test_runner::FileFailurePersistence;

/// Text the cleaning leaves as it is.
fn text(max: usize) -> impl Strategy<Value = String> {
    vec(any::<char>(), 0..=max).prop_map(|chars| {
        chars
            .into_iter()
            .filter(|&c| {
                !c.is_control()
                    && !matches!(c, '\u{061C}' | '\u{200E}' | '\u{200F}')
                    && !('\u{2028}'..='\u{202E}').contains(&c)
                    && !('\u{2066}'..='\u{2069}').contains(&c)
            })
            .collect()
    })
}

fn ms() -> impl Strategy<Value = u64> {
    prop_oneof![Just(0), Just(MAX_TIME_MS), 0..=MAX_TIME_MS]
}

fn track_id() -> impl Strategy<Value = TrackId> {
    "[A-Za-z0-9_-]{1,64}".prop_map(TrackId::new)
}

fn track() -> impl Strategy<Value = TrackInfo> {
    (
        track_id(),
        text(40),
        vec(text(20), 0..4),
        option::of(text(20)),
        option::of(ms()),
        any::<bool>(),
    )
        .prop_map(
            |(id, title, artists, album, duration_ms, host_only)| TrackInfo {
                id,
                title,
                artists,
                album,
                duration_ms,
                host_only,
            },
        )
}

fn queue_item() -> impl Strategy<Value = QueueItem> {
    (any::<u64>(), track(), option::of(text(MAX_NAME_CHARS))).prop_map(|(item, track, added_by)| {
        QueueItem {
            item,
            track,
            added_by,
        }
    })
}

fn plan() -> impl Strategy<Value = Plan> {
    (
        any::<u64>(),
        any::<u64>(),
        any::<u64>(),
        track_id(),
        ms(),
        ms(),
        any::<bool>(),
    )
        .prop_map(
            |(epoch, revision, item, track, anchor_pos_ms, anchor_at, playing)| Plan {
                epoch,
                revision,
                item,
                track,
                anchor_pos_ms,
                anchor_at,
                playing,
            },
        )
}

fn member() -> impl Strategy<Value = Member> {
    (
        any::<u32>(),
        text(MAX_NAME_CHARS),
        prop_oneof![
            Just(Listening::Listening),
            Just(Listening::Loading),
            Just(Listening::Paused),
            Just(Listening::Unavailable),
            Just(Listening::Offline),
            Just(Listening::Unknown)
        ],
        prop_oneof![Just(Link::Direct), Just(Link::Relay), Just(Link::Unknown)],
    )
        .prop_map(|(id, name, state, link)| Member {
            id,
            name,
            state,
            link,
        })
}

fn change() -> impl Strategy<Value = QueueChange> {
    prop_oneof![
        (option::of(any::<u64>()), vec(queue_item(), 0..4))
            .prop_map(|(after, items)| QueueChange::Add { after, items }),
        vec(any::<u64>(), 0..4).prop_map(|items| QueueChange::Remove { items }),
        (any::<u64>(), option::of(any::<u64>()))
            .prop_map(|(item, after)| QueueChange::Move { item, after }),
        Just(QueueChange::Unknown),
    ]
}

fn action() -> impl Strategy<Value = Action> {
    prop_oneof![
        (vec(track(), 0..4), any::<bool>()).prop_map(|(tracks, next)| Action::Add { tracks, next }),
        any::<u64>().prop_map(|item| Action::Remove { item }),
        (any::<u64>(), option::of(any::<u64>()))
            .prop_map(|(item, after)| Action::Move { item, after }),
        any::<u64>().prop_map(|item| Action::Play { item }),
        any::<u64>().prop_map(|item| Action::Pause { item }),
        (any::<u64>(), ms()).prop_map(|(item, pos_ms)| Action::Seek { item, pos_ms }),
        any::<u64>().prop_map(|item| Action::Skip { item }),
        Just(Action::Sync),
        Just(Action::Unknown),
    ]
}

fn message() -> impl Strategy<Value = Message> {
    let refusal = prop_oneof![
        Just(Refusal::Full),
        Just(Refusal::Version),
        Just(Refusal::Secret),
        Just(Refusal::Removed),
        Just(Refusal::Unknown)
    ];
    let result = prop_oneof![
        Just(AskResult::Done),
        Just(AskResult::Stale),
        Just(AskResult::Denied),
        Just(AskResult::Full),
        Just(AskResult::Unsupported),
        Just(AskResult::Unknown)
    ];
    let bye = prop_oneof![
        Just(ByeReason::Left),
        Just(ByeReason::Removed),
        Just(ByeReason::Ended),
        Just(ByeReason::Unknown)
    ];
    let rights = prop_oneof![
        Just(Rights::Everyone),
        Just(Rights::HostOnly),
        Just(Rights::Unknown)
    ];
    let diff = -(MAX_TIME_MS as i32)..=MAX_TIME_MS as i32;
    prop_oneof![
        (
            any::<u32>(),
            text(20),
            text(MAX_NAME_CHARS),
            any::<[u8; 16]>(),
            any::<bool>()
        )
            .prop_map(|(rev, app, name, secret, beats)| Message::Hello {
                rev,
                app,
                name,
                secret: Secret::new(secret),
                beats
            }),
        any::<u32>().prop_map(|rev| Message::Wait { rev }),
        (any::<u32>(), refusal).prop_map(|(rev, reason)| Message::Refused { rev, reason }),
        (
            (any::<u32>(), any::<u64>(), any::<u64>()),
            vec(queue_item(), 0..5),
            option::of(plan()),
            vec(member(), 0..=4),
            rights,
        )
            .prop_map(|((rev, epoch, revision), queue, plan, members, rights)| {
                Message::State {
                    rev,
                    epoch,
                    revision,
                    queue,
                    plan,
                    members,
                    you: None,
                    rights,
                }
            }),
        plan().prop_map(Message::Plan),
        (any::<u64>(), any::<u64>(), vec(change(), 0..4)).prop_map(|(epoch, revision, changes)| {
            Message::Queue {
                epoch,
                revision,
                changes,
            }
        }),
        (any::<u32>(), action()).prop_map(|(id, action)| Message::Ask { id, action }),
        (any::<u32>(), result).prop_map(|(id, result)| Message::Answer { id, result }),
        (Just(Listening::Loading), diff)
            .prop_map(|(state, diff_ms)| Message::Status { state, diff_ms }),
        ms().prop_map(|t1| Message::Ping { t1 }),
        (ms(), ms(), ms()).prop_map(|(t1, t2, t3)| Message::Pong { t1, t2, t3 }),
        bye.prop_map(|reason| Message::Bye { reason }),
        Just(Message::Unknown),
    ]
}

/// JSON that looks much like a message.
fn nearly_a_message() -> impl Strategy<Value = String> {
    let tag = prop_oneof![
        Just("hello"),
        Just("state"),
        Just("plan"),
        Just("queue"),
        Just("ask"),
        Just("ping"),
        Just("pong"),
        Just("status"),
        Just("zzz")
    ];
    let key = prop_oneof![
        Just("t"),
        Just("rev"),
        Just("epoch"),
        Just("revision"),
        Just("queue"),
        Just("changes"),
        Just("action"),
        Just("do"),
        Just("op"),
        Just("items"),
        Just("tracks"),
        Just("track"),
        Just("secret"),
        Just("t1"),
        Just("id"),
        Just("members")
    ];
    let value = prop_oneof![
        Just("null".to_owned()),
        Just("[]".to_owned()),
        Just("{}".to_owned()),
        Just("-1".to_owned()),
        Just("1e400".to_owned()),
        Just("18446744073709551616".to_owned()),
        Just(r#""add""#.to_owned()),
        Just(r#""\ud800""#.to_owned()),
        Just(r#"[{"op":"add","items":[{}]}]"#.to_owned()),
        any::<u64>().prop_map(|n| n.to_string()),
        "\\PC{0,30}".prop_map(|s| format!("\"{s}\"")),
    ];
    (tag, vec((key, value), 0..8)).prop_map(|(tag, fields)| {
        let fields: String = fields
            .iter()
            .map(|(k, v)| format!(",\"{k}\":{v}"))
            .collect();
        format!("{{\"t\":\"{tag}\"{fields}}}")
    })
}

fn invite() -> impl Strategy<Value = Invite> {
    let relay = option::of("https://[a-z][a-z0-9-]{0,20}\\.[a-z]{2,6}(\\.)?(:[1-9][0-9]{0,3})?/?");
    let name = option::of(text(MAX_NAME_CHARS).prop_filter("not empty", |n| !n.is_empty()));
    (any::<[u8; 32]>(), any::<[u8; 16]>(), relay, name, any::<bool>()).prop_map(
        |(host_key, secret, relay, host_name, hidden)| Invite {
            host_key,
            secret,
            relay,
            host_name,
            hidden,
        },
    )
}

proptest! {
    #![proptest_config(ProptestConfig {
        // An integration test has no lib.rs beside it for the default place.
        failure_persistence: Some(Box::new(FileFailurePersistence::WithSource("regressions"))),
        ..ProptestConfig::with_cases(512)
    })]

    #[test]
    fn any_bytes_decode_or_fail(body in vec(any::<u8>(), 0..2_000)) {
        let _ = decode(&body);
    }

    #[test]
    fn nearly_messages_decode_or_fail(body in nearly_a_message()) {
        if let Ok(message) = decode(body.as_bytes()) {
            // What was accepted can be written again.
            prop_assert!(encode(&message).is_ok());
        }
    }

    #[test]
    fn a_damaged_frame_decodes_or_fails(
        message in message(),
        changes in vec((any::<prop::sample::Index>(), any::<u8>()), 1..8),
        cut in any::<prop::sample::Index>(),
    ) {
        let mut body = encode(&message).unwrap();
        for (at, byte) in changes {
            let at = at.index(body.len());
            body[at] = byte;
        }
        let _ = decode(&body);
        body.truncate(cut.index(body.len()));
        let _ = decode(&body);
    }

    #[test]
    fn messages_round_trip(message in message()) {
        let body = encode(&message).unwrap();
        prop_assert!(body.len() <= MAX_FRAME);
        prop_assert_eq!(decode(&body), Ok(message));
    }

    #[test]
    fn any_text_is_an_invitation_or_an_error(text in any::<String>(), junk in "[A-Za-z0-9_=#:/-]{0,600}") {
        let _ = Invite::decode(&text);
        let _ = find_in_text(&text);
        let _ = Invite::decode(&junk);
        let _ = find_in_text(&junk);
        let _ = find_in_text(&format!("{text}mixtape#room={junk}{text}"));
    }

    #[test]
    fn invitations_round_trip(invite in invite(), around in "\\PC{0,40}") {
        let code = invite.encode().unwrap();
        prop_assert_eq!(Invite::decode(&code), Ok(invite.clone()));
        let text = format!("{around} {} \n{around}", invite.link().unwrap());
        prop_assert_eq!(find_in_text(&text), Ok(invite));
    }

    #[test]
    fn a_damaged_invitation_is_never_taken(
        invite in invite(),
        at in any::<prop::sample::Index>(),
        with in "[A-Za-z0-9_-]",
    ) {
        let mut code = invite.encode().unwrap();
        let at = at.index(code.len());
        if code.get(at..=at) != Some(with.as_str()) {
            code.replace_range(at..=at, &with);
            prop_assert_eq!(Invite::decode(&code), Err(InviteError::Damaged));
        }
    }

    #[test]
    fn follow_takes_any_numbers(
        steps in vec(
            (any::<u64>(), option::of(any::<u64>()), any::<i64>(), any::<u64>(), any::<u64>(),
             0u64..3, any::<bool>(), 0u8..6),
            0..60,
        ),
    ) {
        let mut follow = Follow::new();
        for (now, measured, offset, anchor_pos_ms, anchor_at, item, playing, what) in steps {
            let plan = Plan {
                epoch: 1,
                revision: 1,
                item,
                track: TrackId::new("a"),
                anchor_pos_ms,
                anchor_at,
                playing,
            };
            match what {
                0 => { follow.start(now, &plan, offset); }
                1 => follow.reset(),
                _ => { follow.step(now, measured, &plan, offset); }
            }
        }
    }

    #[test]
    fn the_bucket_never_allows_more_than_its_rate(times in vec(0u64..100_000, 1..300)) {
        let mut sorted = times;
        sorted.sort_unstable();
        let mut bucket = TokenBucket::new(0);
        let mut allowed = 0u64;
        for &t in &sorted {
            if bucket.take(t) == mixtape_room::limits::Verdict::Allow {
                allowed += 1;
                prop_assert!(allowed <= 10 + t * 5 / 1000, "{allowed} by {t}");
            }
        }
    }
}
