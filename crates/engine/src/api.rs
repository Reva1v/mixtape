//! The operations the island calls itself (contract §5): names, arguments, answers and errors
//! of its former `music_*` commands. With the standalone Mixtape the buttons it has no SMTC
//! verb for go to it over the hand-off pipe; the transport the island presses itself.

use crate::calls::json;
use crate::core::{Core, ERR_NOTHING, ERR_OFFLINE, ERR_STANDALONE, ERR_TITLE, err, now_ms};
use crate::link_in;
use crate::owner::Owner;
use crate::phone::{PhoneNow, ids_after, position_now};
use crate::proto::{FromEngine, NoticeKind};
use crate::types::{MusicLyrics, MusicPlaylist, MusicRepeat};
use mixtape_core::{Playlist, PlaylistId, PlaylistOrigin, TrackId};
use mixtape_library::views::{self, ViewIds, ViewKind, ViewSort};
use mixtape_session::Session;
use mixtape_session::commands::library::{PlaylistEdit, playlist_edit};
use mixtape_session::commands::player::{self as mx_player, QueuePosition};
use mixtape_session::handoff::Command;
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::Arc;
use tauri::Manager;

/// Every operation of this engine; anything else is `unsupported`.
pub const OPS: [&str; 26] = [
    "status",
    "toggle",
    "next",
    "prev",
    "seek",
    "volume",
    "shuffle",
    "repeat",
    "like",
    "startMix",
    "queue",
    "jump",
    "remove",
    "move",
    "resume",
    "enqueue",
    "playlists",
    "playlistAdd",
    "playlistCreate",
    "lyrics",
    "phoneNow",
    "phonePause",
    "linkKind",
    "linkOpen",
    "linkReady",
    "showStandalone",
];

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(
    tag = "op",
    content = "args",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum Op {
    Status {},
    Toggle {},
    Next {},
    Prev {},
    Seek {
        ms: u64,
    },
    Volume {
        volume: f32,
    },
    Shuffle {
        on: bool,
    },
    Repeat {
        mode: MusicRepeat,
    },
    Like {
        on: bool,
    },
    StartMix {
        track_id: Option<String>,
    },
    Queue {},
    Jump {
        uid: u64,
    },
    Remove {
        uid: u64,
    },
    Move {
        uid: u64,
        to: u32,
    },
    Resume {},
    Enqueue {
        track_id: String,
        next: bool,
    },
    Playlists {},
    PlaylistAdd {
        playlist_id: String,
        track_id: String,
    },
    PlaylistCreate {
        title: String,
        track_id: String,
    },
    Lyrics {},
    PhoneNow {},
    PhonePause {},
    LinkKind {
        url: String,
    },
    LinkOpen {
        url: String,
    },
    LinkReady {},
    ShowStandalone {
        screen: Option<String>,
    },
}

impl Op {
    pub fn parse(op: &str, args: Value) -> Result<Op, Value> {
        if !OPS.contains(&op) {
            return Err(err("unsupported"));
        }
        let args = if args.is_null() { json!({}) } else { args };
        serde_json::from_value(json!({ "op": op, "args": args }))
            .map_err(|e| err(&format!("invalid args for `{op}`: {e}")))
    }
}

/// One operation, to its answer.
pub async fn run(core: &Arc<Core>, op: &str, args: Value) -> Result<Value, Value> {
    let op = Op::parse(op, args)?;
    core.enabled().await;
    if core.owner() == Owner::Off && !matches!(op, Op::Status {} | Op::LinkKind { .. }) {
        return Err(core.refusal());
    }
    match op {
        Op::Status {} => {
            let core = core.clone();
            blocking(move || Ok(json(&core.status()))).await
        }
        Op::Toggle {} => transport(core, Transport::Toggle).await,
        Op::Next {} => transport(core, Transport::Next).await,
        Op::Prev {} => transport(core, Transport::Prev).await,
        Op::Seek { ms } => transport(core, Transport::Seek(ms)).await,
        Op::Volume { volume } => {
            let volume = clamp_volume(volume);
            own_player(core, move |p| p.set_volume(volume)).await
        }
        Op::Shuffle { on } => own_player(core, move |p| p.set_shuffle(on)).await,
        Op::Repeat { mode } => own_player(core, move |p| p.set_repeat(mode.into())).await,
        Op::Like { on } => like(core, on).await,
        Op::StartMix { track_id } => start_mix(core, track_id).await,
        Op::Queue {} => queue(core).await,
        Op::Jump { uid } => queue_op(core, QueueOp::Jump(uid)).await,
        Op::Remove { uid } => queue_op(core, QueueOp::Remove(uid)).await,
        Op::Move { uid, to } => queue_op(core, QueueOp::Move(uid, to)).await,
        Op::Resume {} => {
            let c = core.clone();
            blocking(move || {
                c.engine_player()?.play();
                Ok(())
            })
            .await?;
            done(core)
        }
        Op::Enqueue { track_id, next } => enqueue(core, track_id, next).await,
        Op::Playlists {} => playlists(core).await,
        Op::PlaylistAdd {
            playlist_id,
            track_id,
        } => {
            let session = library_session(core)?;
            playlist_add(core, &session, PlaylistId(playlist_id), track_id).await?;
            Ok(Value::Null)
        }
        Op::PlaylistCreate { title, track_id } => playlist_create(core, title, track_id).await,
        Op::Lyrics {} => lyrics(core).await,
        Op::PhoneNow {} => {
            let core = core.clone();
            blocking(move || Ok(json(&phone_now(&core)))).await
        }
        Op::PhonePause {} => {
            let core = core.clone();
            blocking(move || {
                if let Some(player) = core.session().and_then(|s| s.running_player()) {
                    player.pause();
                    core.emit_status(true);
                }
                Ok(Value::Null)
            })
            .await
        }
        Op::LinkKind { url } => Ok(json!(link_in::kind_of(&url).name())),
        Op::LinkOpen { url } => {
            let core = core.clone();
            blocking(move || link_in::open(&core, url).map(|()| Value::Null)).await
        }
        Op::LinkReady {} => link_in::ready(core).map(|()| Value::Null),
        Op::ShowStandalone { screen } => match core.owner() {
            Owner::Legacy => Err(core.refusal()),
            _ => cmd(core, Command::ShowWindow { screen }).await,
        },
    }
}

async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> Result<T, Value> + Send + 'static,
) -> Result<T, Value> {
    tauri::async_runtime::spawn_blocking(f)
        .await
        .map_err(|e| err(&e.to_string()))?
}

fn mx(e: mixtape_core::AppError) -> Value {
    err(&e.message)
}

/// The status follows an action; the answer has nothing to say.
fn done(core: &Arc<Core>) -> Result<Value, Value> {
    core.emit_status(true);
    Ok(Value::Null)
}

/// A button SMTC has no verb for, run by the standalone app.
async fn cmd(core: &Core, command: Command) -> Result<Value, Value> {
    let channel = core.channel().ok_or_else(|| err(ERR_STANDALONE))?;
    channel.cmd(command).await.map_err(|e| err(&e))?;
    Ok(Value::Null)
}

/// Mixtape's own volume (0..=1), not the Windows one.
pub fn clamp_volume(volume: f32) -> f32 {
    if volume.is_finite() {
        volume.clamp(0.0, 1.0)
    } else {
        1.0
    }
}

enum Transport {
    Toggle,
    Next,
    Prev,
    Seek(u64),
}

/// The engine for a user's action (owner → `Playing`).
async fn engine(core: &Arc<Core>) -> Result<(), Value> {
    let core = core.clone();
    blocking(move || core.engine_player().map(|_| ())).await
}

/// The transport of the standalone and of an old Mixtape is pressed by the island through SMTC:
/// the engine refuses it there.
async fn transport(core: &Arc<Core>, button: Transport) -> Result<Value, Value> {
    engine(core).await?;
    let state = || core.app().state::<Arc<Session>>();
    match button {
        Transport::Toggle => mx_player::player_toggle(state()),
        Transport::Next => mx_player::player_next(state()).await.map_err(mx)?,
        Transport::Prev => mx_player::player_prev(state()).await.map_err(mx)?,
        Transport::Seek(ms) => mx_player::player_seek(state(), ms),
    }
    done(core)
}

/// Volume, shuffle and repeat of the engine's own player: it starts for them as for any other
/// action of the user's.
async fn own_player(
    core: &Arc<Core>,
    set: impl FnOnce(&mixtape_player::Player) + Send + 'static,
) -> Result<Value, Value> {
    let c = core.clone();
    blocking(move || {
        let player = c.engine_player()?;
        set(&player);
        Ok(())
    })
    .await?;
    done(core)
}

/// The current track's id, or the saved one's.
fn current_id(core: &Core) -> Option<TrackId> {
    let status = core.status();
    status.track.or(status.last_track).map(|t| TrackId(t.id))
}

async fn like(core: &Arc<Core>, on: bool) -> Result<Value, Value> {
    match core.owner() {
        Owner::Legacy | Owner::Off => Err(core.refusal()),
        Owner::Standalone => {
            let id = String::new();
            let command = if on {
                Command::Like { id }
            } else {
                Command::Unlike { id }
            };
            cmd(core, command).await
        }
        _ => {
            let c = core.clone();
            let id = blocking(move || current_id(&c).ok_or_else(|| err(ERR_NOTHING))).await?;
            mixtape_session::commands::mix::track_set_liked(
                core.app().state::<Arc<Session>>(),
                id,
                on,
            )
            .await
            .map_err(mx)?;
            let c = core.clone();
            let status = blocking(move || Ok(c.status())).await?;
            if let Some(track) = status.track.or(status.last_track) {
                let kind = if on {
                    NoticeKind::Liked
                } else {
                    NoticeKind::Unliked
                };
                core.notice(kind, Some(&track), None, None);
            }
            done(core)
        }
    }
}

/// «Start mix» from `track_id` (the queue's menu) or else the current (or last) track. Not
/// signed in: the window opens on Mixtape's sign-in; offline: a notice and an error.
async fn start_mix(core: &Arc<Core>, track_id: Option<String>) -> Result<Value, Value> {
    match core.owner() {
        Owner::Off | Owner::Legacy => Err(core.refusal()),
        Owner::Standalone => cmd(core, Command::StartMix { seed: track_id }).await,
        _ => {
            let c = core.clone();
            let status = blocking(move || Ok(c.status())).await?;
            if !status.signed_in {
                core.show_ui(Some("login"));
                core.notice(NoticeKind::SignIn, None, None, None);
                return Ok(Value::Null);
            }
            if !status.can_start_mix {
                core.notice(NoticeKind::Offline, None, None, None);
                return Err(err(ERR_OFFLINE));
            }
            let seed = track_id
                .filter(|id| !id.is_empty())
                .or_else(|| status.track.or(status.last_track).map(|t| t.id))
                .map(TrackId)
                .ok_or_else(|| err(ERR_NOTHING))?;
            engine(core).await?;
            mixtape_session::commands::mix::mix_start(core.app().state::<Arc<Session>>(), seed)
                .await
                .map_err(mx)?;
            done(core)
        }
    }
}

/// Mixtape's `QueueView` of the engine's player (the standalone app's queue is not visible
/// over the pipe).
async fn queue(core: &Arc<Core>) -> Result<Value, Value> {
    let c = core.clone();
    blocking(move || Ok(json(&c.engine_player()?.queue_view()))).await
}

enum QueueOp {
    Jump(u64),
    Remove(u64),
    Move(u64, u32),
}

async fn queue_op(core: &Arc<Core>, op: QueueOp) -> Result<Value, Value> {
    match core.owner() {
        Owner::Off | Owner::Legacy => Err(core.refusal()),
        Owner::Standalone => {
            let command = match op {
                QueueOp::Jump(uid) => Command::Jump { uid },
                QueueOp::Remove(uid) => Command::Remove { uid },
                QueueOp::Move(uid, to) => Command::Move {
                    uid,
                    to: to as usize,
                },
            };
            cmd(core, command).await
        }
        _ => {
            engine(core).await?;
            let state = core.app().state::<Arc<Session>>();
            match op {
                QueueOp::Jump(uid) => mx_player::queue_jump(state, uid).await,
                QueueOp::Remove(uid) => mx_player::queue_remove(state, uid).await,
                QueueOp::Move(uid, to) => mx_player::queue_move(state, uid, to).await,
            }
            .map_err(mx)?;
            done(core)
        }
    }
}

/// Puts `track_id` right after the current track or at the queue's end.
async fn enqueue(core: &Arc<Core>, track_id: String, next: bool) -> Result<Value, Value> {
    match core.owner() {
        Owner::Off | Owner::Legacy => Err(core.refusal()),
        Owner::Standalone => {
            let command = Command::Enqueue {
                ids: vec![track_id],
                next,
            };
            cmd(core, command).await
        }
        _ => {
            engine(core).await?;
            let at = if next {
                QueuePosition::Next
            } else {
                QueuePosition::End
            };
            let state = core.app().state::<Arc<Session>>();
            mx_player::queue_add(state, vec![TrackId(track_id)], at)
                .await
                .map_err(mx)?;
            done(core)
        }
    }
}

/// The session for a library edit, which needs no engine (the «Продолжить» card must stay).
/// A standalone Mixtape has no playlist verb over the pipe.
fn library_session(core: &Core) -> Result<Arc<Session>, Value> {
    match core.owner() {
        Owner::Off | Owner::Standalone | Owner::Legacy => Err(core.refusal()),
        _ => core.session().ok_or_else(|| core.refusal()),
    }
}

/// What the picker offers, as Mixtape's own: its local playlists, newest first. A YouTube
/// Music mirror is left out because adding to one would make a silent local copy of it.
fn pickable(list: &[Playlist]) -> Vec<MusicPlaylist> {
    list.iter()
        .filter(|p| matches!(p.origin, PlaylistOrigin::Local))
        .map(MusicPlaylist::from_playlist)
        .collect()
}

async fn playlists(core: &Arc<Core>) -> Result<Value, Value> {
    let session = library_session(core)?;
    blocking(move || {
        let list = session
            .db
            .read(|conn| {
                match views::build_filtered(conn, ViewKind::Playlists, ViewSort::Recent, "")? {
                    ViewIds::Playlists(ids) => mixtape_library::repo::playlists_by_ids(conn, &ids),
                    _ => Ok(Vec::new()),
                }
            })
            .map_err(|e| err(&e.to_string()))?;
        Ok(json(&pickable(&list)))
    })
    .await
}

async fn playlist_add(
    core: &Arc<Core>,
    session: &Arc<Session>,
    id: PlaylistId,
    track_id: String,
) -> Result<(), Value> {
    let app = core.app().clone();
    let edit = PlaylistEdit::Add {
        id,
        track_ids: vec![TrackId(track_id)],
    };
    debug_assert!(Arc::ptr_eq(session, app.state::<Arc<Session>>().inner()));
    playlist_edit(app.clone(), app.state::<Arc<Session>>(), edit)
        .await
        .map_err(mx)?;
    Ok(())
}

/// The name a new playlist gets: a blank one is refused here too.
fn playlist_title(title: &str) -> Result<String, Value> {
    match title.trim() {
        "" => Err(err(ERR_TITLE)),
        t => Ok(t.to_string()),
    }
}

/// Creates a playlist holding `track_id`; answers its id.
async fn playlist_create(
    core: &Arc<Core>,
    title: String,
    track_id: String,
) -> Result<Value, Value> {
    let session = library_session(core)?;
    let title = playlist_title(&title)?;
    let app = core.app().clone();
    let id = playlist_edit(
        app.clone(),
        app.state::<Arc<Session>>(),
        PlaylistEdit::Create { title },
    )
    .await
    .map_err(mx)?
    .ok_or_else(|| err("the playlist was not created"))?;
    playlist_add(core, &session, id.clone(), track_id).await?;
    Ok(json!(id.0))
}

/// The current track's text from Mixtape (lrclib through its cache), `null` when there is
/// none or the engine does not own the playback.
async fn lyrics(core: &Arc<Core>) -> Result<Value, Value> {
    if !core.owner().is_island() {
        return Ok(Value::Null);
    }
    let c = core.clone();
    let Some(id) = blocking(move || Ok(current_id(&c))).await? else {
        return Ok(Value::Null);
    };
    let lyrics =
        mixtape_session::commands::lyrics::lyrics_get(core.app().state::<Arc<Session>>(), id)
            .await
            .map_err(mx)?;
    Ok(json(
        &lyrics.and_then(|l| MusicLyrics::from_value(json(&l))),
    ))
}

/// The engine's own player for the phone: `None` while a standalone or an old Mixtape plays
/// or there is no current track (a paused one still counts).
fn phone_now(core: &Arc<Core>) -> Option<PhoneNow> {
    let status = core.status();
    if !status.owner.is_island() {
        return None;
    }
    let track = status.track?;
    let queue = if status.owner == Owner::Playing {
        core.session()?.running_player().map(|p| p.queue_view())
    } else {
        // Parked: the engine was let go with its queue, it starts again (silent) to give it.
        core.engine_player().ok().map(|p| p.queue_view())
    };
    let mut ids = vec![track.id.clone()];
    if let Some(view) = queue {
        let rows: Vec<&str> = view.items.iter().map(|i| i.track.id.as_str()).collect();
        let current = view.current.map(|i| i as usize);
        ids.extend(ids_after(&rows, current, &track.id));
    }
    Some(PhoneNow {
        position_ms: position_now(status.position_ms, status.at_ms, now_ms(), status.playing),
        playing: status.playing,
        ids,
        title: track.title.clone(),
        artist: track.artists.join(", "),
    })
}

impl Core {
    /// Asks the island to show Mixtape's interface.
    pub fn show_ui(&self, screen: Option<&str>) {
        self.send(FromEngine::ShowUi {
            screen: screen.map(str::to_owned),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn samples() -> Vec<(String, Value)> {
        include_str!("../tests/engine-v1.jsonl")
            .lines()
            .filter(|l| !l.trim().is_empty())
            .map(|l| serde_json::from_str::<Value>(l).unwrap()["m"].clone())
            .filter(|m| m["t"] == "api")
            .map(|m| (m["op"].as_str().unwrap().to_owned(), m["args"].clone()))
            .collect()
    }

    #[test]
    fn every_operation_of_the_samples_is_read() {
        let samples = samples();
        for (op, args) in &samples {
            Op::parse(op, args.clone()).unwrap_or_else(|e| panic!("{op}: {e}"));
        }
        let mut seen: Vec<&str> = samples.iter().map(|(op, _)| op.as_str()).collect();
        seen.dedup();
        assert_eq!(
            seen, OPS,
            "one sample of every operation, in the contract's order"
        );
    }

    #[test]
    fn what_the_engine_does_not_have_is_unsupported() {
        assert_eq!(Op::parse("later", json!({})), Err(err("unsupported")));
        assert_eq!(Op::parse("", json!({})), Err(err("unsupported")));
        assert_eq!(
            Op::parse("playlistRemove", json!(null)),
            Err(err("unsupported"))
        );
    }

    #[test]
    fn arguments_at_their_limits() {
        let parse = |op: &str, args| Op::parse(op, args);
        assert_eq!(parse("toggle", json!(null)), Ok(Op::Toggle {}));
        assert_eq!(parse("status", json!({"later": 1})), Ok(Op::Status {}));
        assert_eq!(
            parse("jump", json!({"uid": u64::MAX})),
            Ok(Op::Jump { uid: u64::MAX })
        );
        assert_eq!(
            parse("move", json!({"uid": 0, "to": u32::MAX})),
            Ok(Op::Move {
                uid: 0,
                to: u32::MAX
            })
        );
        for (op, args) in [
            ("jump", json!({"uid": -1})),
            ("jump", json!({})),
            ("move", json!({"uid": 1, "to": u64::from(u32::MAX) + 1})),
            ("move", json!({"uid": 1})),
            ("volume", json!({"volume": "loud"})),
            ("repeat", json!({"mode": "twice"})),
        ] {
            let e = parse(op, args.clone()).unwrap_err();
            let message = e["message"].as_str().unwrap();
            assert!(
                message.starts_with(&format!("invalid args for `{op}`")),
                "{op} {args}: {e}"
            );
        }
    }

    #[test]
    fn the_volume_stays_between_0_and_1() {
        for (given, set) in [
            (-1.0, 0.0),
            (0.0, 0.0),
            (0.25, 0.25),
            (1.0, 1.0),
            (7.5, 1.0),
        ] {
            assert_eq!(clamp_volume(given), set, "{given}");
        }
        for odd in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            assert_eq!(clamp_volume(odd), 1.0);
        }
    }

    #[test]
    fn the_picker_leaves_youtube_music_mirrors_out() {
        let playlist = |id: &str, origin| Playlist {
            id: PlaylistId(id.into()),
            title: id.to_uppercase(),
            origin,
            track_count: 3,
            cover_key: None,
        };
        let list = [
            playlist("a", PlaylistOrigin::Ytm),
            playlist("b", PlaylistOrigin::Local),
        ];
        let got = pickable(&list);
        assert_eq!(got.len(), 1);
        assert_eq!((got[0].id.as_str(), got[0].track_count), ("b", 3));
    }

    #[test]
    fn a_new_playlist_needs_a_name() {
        assert_eq!(playlist_title("  Road  ").unwrap(), "Road");
        assert_eq!(playlist_title(" \t ").unwrap_err(), err(ERR_TITLE));
    }
}
