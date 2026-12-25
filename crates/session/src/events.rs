//! Rare global events sent to the UI with `emit` (contracts/ipc.md, «События»), and
//! the bridge from player events to the UI and to Windows media controls.

use crate::commands::eq::EqOutput;
use crate::state::Session;
use mixtape_core::{Lang, Track, TrackId, Unplayable};
use mixtape_player::PlayerEvent;
use serde::Serialize;
use std::sync::Mutex;
use tauri::{AppHandle, Manager};
use ts_rs::TS;

/// `track:changed` — a new track became current.
#[derive(Debug, Clone, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct TrackChanged {
    pub track: Track,
    /// Cover colours, most prominent first; empty when unknown.
    pub palette: Vec<String>,
}

/// `plays:changed` — the owner's play count of a track grew (a play was counted). Lists patch
/// the number in place instead of reloading; `library:changed` would rebuild every list.
#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct PlaysChanged {
    pub track_id: TrackId,
    /// Plays on all devices (`play_stats.play_count`), this one included.
    pub my_plays: u32,
}

/// The event for `track_id` with its stored count; `None` when the library cannot be read
/// (the next list load shows the number anyway).
fn plays_changed(db: &mixtape_library::Db, track_id: &TrackId) -> Option<PlaysChanged> {
    let id = track_id.clone();
    let my_plays = db.read(move |c| mixtape_library::repo::play_count(c, &id)).ok()?;
    Some(PlaysChanged { track_id: track_id.clone(), my_plays })
}

/// `track:unplayable` — a track's mark was set (`unplayable` present) or cleared (absent). Lists patch the row in place.
#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct UnplayableChanged {
    pub track_id: TrackId,
    #[ts(optional)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unplayable: Option<Unplayable>,
}

/// Tells the interface that the mark of `track_id` changed (`None`: it is gone). One place for
/// every writer of marks: the player, and the downloader when a file arrives.
pub fn emit_unplayable_changed(app: &AppHandle, track_id: TrackId, unplayable: Option<Unplayable>) {
    crate::host::emit(app, "track:unplayable", UnplayableChanged { track_id, unplayable });
}

#[derive(Clone, Serialize)]
struct Toast {
    level: &'static str,
    text: String,
}

pub fn toast_error(app: &AppHandle, text: impl Into<String>) {
    crate::host::emit(app, "toast", Toast { level: "error", text: text.into() });
}

pub fn toast_info(app: &AppHandle, text: impl Into<String>) {
    crate::host::emit(app, "toast", Toast { level: "info", text: text.into() });
}

/// "3 tracks" in the app language.
pub fn tracks_word(n: usize) -> String {
    tracks_word_in(mixtape_core::l10n::lang(), n)
}

/// "1 track", "3 tracks"; «1 трек», «3 треки», «12 треків»; «1 трек», «3 трека», «12 треков».
fn tracks_word_in(lang: Lang, n: usize) -> String {
    let (m10, m100) = (n % 10, n % 100);
    let one = m10 == 1 && m100 != 11;
    let few = (2..=4).contains(&m10) && !(12..=14).contains(&m100);
    let word = match lang {
        Lang::En if n == 1 => "track",
        Lang::En => "tracks",
        Lang::Uk if one => "трек",
        Lang::Uk if few => "треки",
        Lang::Uk => "треків",
        Lang::Ru if one => "трек",
        Lang::Ru if few => "трека",
        Lang::Ru => "треков",
    };
    format!("{n} {word}")
}

pub fn announce_track(st: &Session, track: Track) {
    let palette = track
        .album
        .as_ref()
        .and_then(|a| st.db.read(|c| mixtape_library::repo::album(c, &a.id)).ok().flatten())
        .map(|a| a.palette)
        .unwrap_or_default();
    crate::host::emit(&st.app, "track:changed", TrackChanged { track, palette });
}

/// Remembers the opened output for `eq_get` and makes the `eq:output` event.
fn note_output(slot: &Mutex<Option<EqOutput>>, device: String, rate: u32) -> EqOutput {
    let output = EqOutput::new(device, rate);
    *slot.lock().expect("eq output poisoned") = Some(output.clone());
    output
}

/// Forwards player events. Called on the player's event thread.
///
/// A fragment of the discovery game is not music the owner listens to: while the game holds the
/// player, Last.fm, Discord, SMTC, the host (tray) and the carry pushes do not hear it, and an
/// engine error of a card is not a toast (the card is replaced). The interface still gets the
/// states, which is how the game's screen follows the fragment.
pub fn on_player_event(app: &AppHandle, ev: PlayerEvent) {
    use crate::commands::discover::Flow;
    let Some(st) = app.try_state::<std::sync::Arc<Session>>() else { return };
    let flow = crate::commands::discover::on_player_event(st.inner(), &ev);
    match &flow {
        Flow::Pass => {
            crate::lastfm::on_player_event(st.inner(), &ev);
            crate::discord::on_player_event(&st, &ev);
            crate::commands::carry::on_player_event(st.inner(), &ev);
        }
        // The music that was playing is stashed paused: the outside world is told so, once.
        Flow::Pause(s) => {
            let paused = PlayerEvent::State((**s).clone());
            crate::lastfm::on_player_event(st.inner(), &paused);
            crate::discord::on_player_event(&st, &paused);
            st.media.on_state(s);
            st.host.on_state(app, s);
        }
        Flow::Mute => {}
    }
    let muted = flow != Flow::Pass;
    match ev {
        PlayerEvent::State(s) => {
            if let Some(ch) = st.player_channel.lock().expect("channel slot poisoned").as_ref() {
                let _ = ch.send(s.clone());
            }
            if !muted {
                st.media.on_state(&s);
                st.host.on_state(app, &s);
            }
        }
        PlayerEvent::TrackChanged { track, palette } => {
            if !muted {
                // The analyser looks at the new current and next track (only a message: event
                // handlers must not call into the player).
                if let Some(e) = st.running() {
                    e.analyzer.kick();
                }
                st.media.on_track(&st, &track);
                st.host.on_track(app, &track);
            }
            crate::host::emit(app, "track:changed", TrackChanged { track, palette });
        }
        PlayerEvent::QueueChanged => {
            #[cfg(feature = "rooms")]
            st.room.queue_changed();
            crate::host::emit(app, "queue:changed", ());
            crate::commands::mix::top_up(st.inner());
        }
        PlayerEvent::Played { track_id, full, full_plays } => {
            if full {
                crate::commands::mix::autosave(st.inner(), &track_id, full_plays);
            }
            // Every counted play, full or not; one event per play, far below 10 Hz.
            if let Some(ev) = plays_changed(&st.db, &track_id) {
                crate::host::emit(app, "plays:changed", ev);
            }
        }
        // The statistics screen re-reads its recap (debounced on its side).
        PlayerEvent::Listened(_) => {
            crate::host::emit(app, "stats:changed", ());
        }
        PlayerEvent::Error(msg) => {
            if !muted {
                toast_error(app, msg);
            }
        }
        // Tracks the queue passed over because YouTube refuses them: a plain note, one per run
        // (never an error toast).
        PlayerEvent::Skipped { message, .. } => toast_info(app, message),
        PlayerEvent::Unplayable { track_id, unplayable } => emit_unplayable_changed(app, track_id, unplayable),
        // The discovery game took it above (`discover:preview ended`).
        PlayerEvent::PreviewEnded { .. } => {}
        // Which headphone correction the panel shows; during the game too.
        PlayerEvent::Output { device, rate } => {
            crate::host::emit(app, "eq:output", note_output(&st.eq_output, device, rate));
        }
        // The queue is about to end: fetch the mix that follows it (spec 013).
        PlayerEvent::AutoplayDue(req) => crate::commands::mix::autoplay(st.inner(), req),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tracks_word_plurals() {
        let words = |lang| [1, 2, 5, 11, 21, 22, 112].map(|n| tracks_word_in(lang, n));
        assert_eq!(
            words(Lang::En),
            ["1 track", "2 tracks", "5 tracks", "11 tracks", "21 tracks", "22 tracks", "112 tracks"]
        );
        assert_eq!(
            words(Lang::Uk),
            ["1 трек", "2 треки", "5 треків", "11 треків", "21 трек", "22 треки", "112 треків"]
        );
        assert_eq!(
            words(Lang::Ru),
            ["1 трек", "2 трека", "5 треков", "11 треков", "21 трек", "22 трека", "112 треков"]
        );
    }

    #[test]
    fn an_opened_output_is_remembered_and_sent_with_its_key() {
        let slot = Mutex::new(None);
        note_output(&slot, "Old".into(), 44_100);
        let ev = note_output(&slot, "Speakers (2- FiiO K11)".into(), 96_000);
        assert_eq!(
            serde_json::to_string(&ev).unwrap(),
            r#"{"key":"Speakers (FiiO K11)","name":"Speakers (2- FiiO K11)","rate":96000}"#
        );
        assert_eq!(*slot.lock().unwrap(), Some(ev));
        let name = concat!("\"eq:", "output\", note_output(&st.eq_output");
        assert!(include_str!("events.rs").contains(name), "the handler sends it");
    }

    #[test]
    fn plays_changed_serializes_as_the_interface_reads_it() {
        let ev = PlaysChanged { track_id: TrackId::new("abcdefghijk"), my_plays: 3 };
        assert_eq!(serde_json::to_string(&ev).unwrap(), r#"{"trackId":"abcdefghijk","myPlays":3}"#);
    }

    #[test]
    fn unplayable_changed_serializes_as_the_interface_reads_it() {
        use mixtape_core::UnplayableKind;
        let set = UnplayableChanged {
            track_id: TrackId::new("abcdefghijk"),
            unplayable: Some(Unplayable { kind: UnplayableKind::Region, reason: "blocked".into() }),
        };
        assert_eq!(
            serde_json::to_string(&set).unwrap(),
            r#"{"trackId":"abcdefghijk","unplayable":{"kind":"region","reason":"blocked"}}"#
        );
        // Cleared: the key is absent, not null (the binding is `unplayable?:`).
        let cleared = UnplayableChanged { track_id: TrackId::new("abcdefghijk"), unplayable: None };
        assert_eq!(serde_json::to_string(&cleared).unwrap(), r#"{"trackId":"abcdefghijk"}"#);
    }

    #[test]
    fn plays_changed_reads_the_stored_count() {
        use mixtape_library::repo::{self, TrackMeta};
        let dir = tempfile::tempdir().unwrap();
        let db = mixtape_library::Db::open(&dir.path().join("t.db")).unwrap();
        let id = TrackId::new("abcdefghijk");
        let meta = TrackMeta {
            id: id.clone(),
            title: "Song".into(),
            artists: Vec::new(),
            album: None,
            track_no: None,
            duration_ms: 1_000,
            cover_key: None,
        };
        db.write(move |t| repo::upsert_track(t, &meta)).unwrap();
        assert_eq!(plays_changed(&db, &id).unwrap().my_plays, 0);
        for _ in 0..3 {
            let id = id.clone();
            db.write(move |t| repo::record_play(t, &id, true)).unwrap();
        }
        assert_eq!(plays_changed(&db, &id).unwrap(), PlaysChanged { track_id: id.clone(), my_plays: 3 });
        let unknown = plays_changed(&db, &TrackId::new("zzzzzzzzzzz")).unwrap();
        assert_eq!(unknown.my_plays, 0, "a track the library does not know has no plays");
    }
}
