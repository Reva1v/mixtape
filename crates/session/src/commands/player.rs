//! Playback and queue commands (contracts/ipc.md, «Воспроизведение и очередь»).

use super::{CmdResult, blocking};
use crate::state::Session;
use mixtape_core::{AppError, ErrorKind, TrackId, tr};
use mixtape_library::repo;
use mixtape_player::{
    PlaySource, PlaybackState, Player, QueueContext, QueueView, Repeat, SleepRequest, SleepView,
};
use serde::Deserialize;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use tauri::State;
use tauri::ipc::Channel;
use ts_rs::TS;

type St<'a> = State<'a, Arc<Session>>;

/// Numbers the requests that replace what plays. One that waited on the network acts only
/// if no newer one came meanwhile, so a slow album page cannot replace a mix started later.
#[derive(Default)]
pub struct PlayRequests(AtomicU64);

impl PlayRequests {
    pub const fn new() -> Self {
        Self(AtomicU64::new(0))
    }

    /// A new request; it supersedes every earlier one.
    pub fn begin(&self) -> u64 {
        self.0.fetch_add(1, Ordering::SeqCst) + 1
    }

    pub fn is_latest(&self, n: u64) -> bool {
        self.0.load(Ordering::SeqCst) == n
    }
}

pub static PLAY_REQUESTS: PlayRequests = PlayRequests::new();

#[tauri::command]
pub async fn player_subscribe(state: St<'_>, channel: Channel<PlaybackState>) -> CmdResult<()> {
    let _ = channel.send(state.player()?.state());
    *state.player_channel.lock().expect("channel slot poisoned") = Some(channel);
    // Re-announce the current track so a reloaded UI shows it right away.
    let st = state.inner().clone();
    blocking(move || {
        if let Some(track) = st.player()?.current_track() {
            crate::events::announce_track(&st, track);
        }
        Ok(())
    })
    .await
}

#[tauri::command]
pub async fn play(state: St<'_>, source: PlaySource, start_index: Option<u32>) -> CmdResult<()> {
    let st = state.inner().clone();
    let req = PLAY_REQUESTS.begin();
    // Catalog items (search, home) may not have their tracks stored yet.
    let source = match source {
        PlaySource::Album { id } => {
            let (n, total) = st.db.read(|c| {
                Ok((
                    repo::album_track_ids(c, &id)?.len(),
                    repo::album(c, &id)?.and_then(|a| a.track_count),
                ))
            })?;
            crate::commands::catalog::fill_album(&st, &id, Some((n, total))).await;
            if !PLAY_REQUESTS.is_latest(req) {
                return Ok(());
            }
            PlaySource::Album { id }
        }
        PlaySource::Playlist { id } if st.db.read(|c| repo::playlist(c, &id))?.is_none() => {
            let (_, tracks) = crate::commands::catalog::catalog_playlist_to_play(&st, &id).await?;
            let ids = tracks.into_iter().map(|t| t.id).collect();
            if !PLAY_REQUESTS.is_latest(req) {
                return Ok(());
            }
            return blocking(move || {
                st.player()?.play_tracks(
                    ids,
                    start_index.unwrap_or(0) as usize,
                    QueueContext::Playlist(id),
                );
                Ok(())
            })
            .await;
        }
        PlaySource::Artist { id } if st.db.read(|c| repo::artist_track_ids(c, &id))?.is_empty() => {
            let found =
                mixtape_sync::catalog::store_artist(&*st.yt, st.yt.http(), &st.db, &st.covers, &id)
                    .await
                    .map_err(AppError::from)?;
            if !PLAY_REQUESTS.is_latest(req) {
                return Ok(());
            }
            return blocking(move || {
                st.player()?.play_tracks(
                    found.top,
                    start_index.unwrap_or(0) as usize,
                    QueueContext::Artist(id),
                );
                Ok(())
            })
            .await;
        }
        other => other,
    };
    blocking(move || {
        let (ids, context) = match source {
            PlaySource::Album { id } => (
                st.db.read(|c| repo::album_track_ids(c, &id))?,
                QueueContext::Album(id),
            ),
            PlaySource::Playlist { id } => (
                st.db.read(|c| repo::playlist_track_ids(c, &id))?,
                QueueContext::Playlist(id),
            ),
            PlaySource::Artist { id } => (
                st.db.read(|c| repo::artist_track_ids(c, &id))?,
                QueueContext::Artist(id),
            ),
            PlaySource::View { view_id, liked } => {
                let ids = st.views.track_ids(view_id).ok_or_else(|| {
                    AppError::new(
                        ErrorKind::Invalid,
                        tr(
                            "The list is out of date, refresh the screen",
                            "Список застарів, оновіть екран",
                            "Список устарел, обновите экран",
                        ),
                    )
                })?;
                (
                    ids,
                    if liked {
                        QueueContext::Liked
                    } else {
                        QueueContext::Library
                    },
                )
            }
            PlaySource::Tracks { track_ids } => (track_ids, QueueContext::Search),
        };
        st.player()?
            .play_tracks(ids, start_index.unwrap_or(0) as usize, context);
        Ok(())
    })
    .await
}

#[tauri::command]
pub fn player_toggle(state: St<'_>) {
    if let Ok(p) = state.player() {
        p.toggle();
    }
}
#[tauri::command]
pub async fn player_next(state: St<'_>) -> CmdResult<()> {
    let st = state.inner().clone();
    blocking(move || {
        st.player()?.next();
        Ok(())
    })
    .await
}
#[tauri::command]
pub async fn player_prev(state: St<'_>) -> CmdResult<()> {
    let st = state.inner().clone();
    blocking(move || {
        st.player()?.prev();
        Ok(())
    })
    .await
}
#[tauri::command]
pub fn player_seek(state: St<'_>, position_ms: u64) {
    if let Ok(p) = state.player() {
        p.seek(position_ms);
    }
    state.media.timeline_dirty();
}
#[tauri::command]
pub fn player_set_volume(state: St<'_>, volume: f32) {
    if let Ok(p) = state.player() {
        p.set_volume(volume);
    }
}
#[tauri::command]
pub fn player_set_repeat(state: St<'_>, repeat: Repeat) {
    if let Ok(p) = state.player() {
        p.set_repeat(repeat);
    }
}
#[tauri::command]
pub fn player_set_shuffle(state: St<'_>, on: bool) {
    if let Ok(p) = state.player() {
        p.set_shuffle(on);
    }
}

/// Arms the sleep timer; the player checks the request (1 to 720 minutes, «end of track»
/// needs a track) and answers `ErrorKind::Invalid` with a translated message otherwise.
fn sleep_set(player: &Player, request: SleepRequest) -> CmdResult<SleepView> {
    player.set_sleep(request)
}

#[tauri::command]
pub async fn player_sleep_set(state: St<'_>, request: SleepRequest) -> CmdResult<SleepView> {
    let st = state.inner().clone();
    blocking(move || {
        let player = st.player()?;
        sleep_set(&player, request)
    })
    .await
}

/// Turns the sleep timer off; without a timer (or a running engine) nothing happens.
#[tauri::command]
pub fn player_sleep_cancel(state: St<'_>) {
    if let Some(p) = state.running_player() {
        p.cancel_sleep();
    }
}

#[tauri::command]
pub async fn queue_get(state: St<'_>) -> CmdResult<QueueView> {
    let st = state.inner().clone();
    blocking(move || Ok(st.player()?.queue_view())).await
}

#[derive(Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum QueuePosition {
    Next,
    End,
}

#[tauri::command]
pub async fn queue_add(
    state: St<'_>,
    track_ids: Vec<TrackId>,
    position: QueuePosition,
) -> CmdResult<()> {
    let st = state.inner().clone();
    blocking(move || {
        #[cfg(feature = "rooms")]
        if st.room.press(|| crate::room::Press::Add { tracks: track_ids.clone(), next: matches!(position, QueuePosition::Next) }) {
            return Ok(());
        }
        st.player()?.edit_queue(|q| match position {
            QueuePosition::Next => q.play_next(track_ids),
            QueuePosition::End => q.add_to_queue(track_ids),
        });
        Ok(())
    })
    .await
}

#[tauri::command]
pub async fn queue_remove(state: St<'_>, uid: u64) -> CmdResult<()> {
    let st = state.inner().clone();
    blocking(move || {
        #[cfg(feature = "rooms")]
        if st.room.press(|| crate::room::Press::Remove(uid)) {
            return Ok(());
        }
        st.player()?.edit_queue(|q| q.remove(uid));
        Ok(())
    })
    .await
}

/// The item that will stand before `uid` once it is moved to `to`.
#[cfg(feature = "rooms")]
fn item_before(player: &Player, uid: u64, to: usize) -> Option<u64> {
    let items = player.queue_view().items;
    let mut rest = items.iter().map(|i| i.uid).filter(|u| *u != uid);
    to.checked_sub(1).and_then(|n| rest.nth(n))
}

#[tauri::command]
pub async fn queue_move(state: St<'_>, uid: u64, to_index: u32) -> CmdResult<()> {
    let st = state.inner().clone();
    blocking(move || {
        #[cfg(feature = "rooms")]
        {
            let player = st.player()?;
            if st.room.press(|| crate::room::Press::Place(uid, item_before(&player, uid, to_index as usize))) {
                return Ok(());
            }
        }
        st.player()?
            .edit_queue(|q| q.move_item(uid, to_index as usize));
        Ok(())
    })
    .await
}

#[tauri::command]
pub async fn queue_clear(state: St<'_>) -> CmdResult<()> {
    let st = state.inner().clone();
    blocking(move || {
        #[cfg(feature = "rooms")]
        if st.room.press(|| crate::room::Press::Other) {
            return Ok(());
        }
        let player = st.player()?;
        // First, so a radio page still on its way is dropped instead of refilling the queue
        // the owner just emptied (spec 013).
        player.autoplay_dismiss();
        player.edit_queue(|q| q.clear_upcoming());
        Ok(())
    })
    .await
}

#[tauri::command]
pub async fn queue_jump(state: St<'_>, uid: u64) -> CmdResult<()> {
    let st = state.inner().clone();
    PLAY_REQUESTS.begin();
    blocking(move || {
        st.player()?.jump(uid);
        Ok(())
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::{PlayRequests, sleep_set};
    use mixtape_core::ErrorKind;
    use mixtape_library::Db;
    use mixtape_player::{Player, SleepKind, SleepRequest};
    use std::sync::Arc;

    /// A player over an empty library: nothing loaded, no audio device opened.
    fn idle_player() -> (tempfile::TempDir, Arc<Player>) {
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open(&dir.path().join("t.db")).unwrap();
        let player = Player::start(db, dir.path().to_path_buf(), Arc::new(|_| {}), None).unwrap();
        (dir, player)
    }

    #[test]
    fn sleep_minutes_outside_1_to_720_are_invalid() {
        let (_dir, p) = idle_player();
        for minutes in [0, 721, u32::MAX] {
            let e = sleep_set(&p, SleepRequest::After { minutes }).unwrap_err();
            assert_eq!(e.kind, ErrorKind::Invalid, "{minutes}");
            assert!(!e.message.is_empty());
        }
        assert!(p.sleep().is_none(), "a refused request arms nothing");
        for minutes in [1, 720] {
            let v = sleep_set(&p, SleepRequest::After { minutes }).unwrap();
            assert_eq!((v.kind, v.minutes), (SleepKind::After, Some(minutes)));
        }
    }

    #[test]
    fn end_of_track_needs_a_track() {
        let (_dir, p) = idle_player();
        let e = sleep_set(&p, SleepRequest::EndOfTrack).unwrap_err();
        assert_eq!(e.kind, ErrorKind::Invalid);
        assert!(p.sleep().is_none());
    }

    #[test]
    fn a_refused_request_keeps_the_running_timer() {
        let (_dir, p) = idle_player();
        sleep_set(&p, SleepRequest::After { minutes: 15 }).unwrap();
        assert!(sleep_set(&p, SleepRequest::After { minutes: 0 }).is_err());
        assert_eq!(p.sleep().unwrap().minutes, Some(15));
    }

    #[test]
    fn cancel_without_a_timer_does_nothing_and_with_one_clears_it() {
        let (_dir, p) = idle_player();
        p.cancel_sleep();
        assert!(p.sleep().is_none());
        sleep_set(&p, SleepRequest::After { minutes: 30 }).unwrap();
        assert!(p.state().sleep.is_some());
        p.cancel_sleep();
        assert!(p.sleep().is_none());
        assert!(p.state().sleep.is_none());
    }

    #[test]
    fn a_newer_play_request_supersedes_an_older_one() {
        let r = PlayRequests::new();
        let album = r.begin();
        assert!(r.is_latest(album));
        let mix = r.begin();
        // The album page arrives after the mix was asked for: it must not replace it.
        assert!(!r.is_latest(album));
        assert!(r.is_latest(mix));
    }
}
