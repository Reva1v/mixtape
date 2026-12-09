//! Housekeeping after start: pending likes go out, missing pictures of library artists
//! are fetched, and covers nothing refers to any more are deleted. Each runs once, a little
//! after start, so the window comes up first; none of them repeats on a timer. The likes
//! check alone runs all the time: a like made on the phone shows here within seconds.

use crate::commands;
use crate::state::Session;
use mixtape_library::views::ViewKind;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

/// Startup work waits this long so it does not compete with the first screen.
const START_DELAY: Duration = Duration::from_secs(60);
/// Covers written within this long are never deleted: a card on screen or a sync still
/// saving may not be in the database yet.
const COVER_MIN_AGE: Duration = Duration::from_secs(24 * 60 * 60);

/// How often the liked list is checked while the window is on screen and while it is hidden.
const LIKES_SEEN: Duration = Duration::from_secs(20);
const LIKES_HIDDEN: Duration = Duration::from_secs(2 * 60);
static LIKES_NOW: tokio::sync::Notify = tokio::sync::Notify::const_new();

/// Checks the likes at once: the window came back, or the network did.
pub fn nudge_likes() {
    LIKES_NOW.notify_one();
}

fn spawn_likes_check(st: Arc<Session>) {
    tauri::async_runtime::spawn(async move {
        let state = mixtape_sync::likes::CheckState::default();
        loop {
            if crate::account::usable(&st)
                && st.online.load(Ordering::SeqCst)
                && !st.syncing.load(Ordering::SeqCst)
            {
                check_likes(&st, &state).await;
            }
            let wait = if crate::host::ui_unseen(&st.app) {
                LIKES_HIDDEN
            } else {
                LIKES_SEEN
            };
            tokio::select! {
                _ = tokio::time::sleep(wait) => {}
                _ = LIKES_NOW.notified() => {}
            }
        }
    });
}

async fn check_likes(st: &Arc<Session>, state: &mixtape_sync::likes::CheckState) {
    match mixtape_sync::likes::check(&*st.yt, st.yt.http(), &st.db, &st.covers, state).await {
        Ok(changes) if !changes.is_empty() => {
            tracing::info!(changed = changes.len(), "likes followed YouTube Music");
            commands::library::emit_changed(
                &st.app,
                &[ViewKind::Liked, ViewKind::Tracks, ViewKind::Albums],
            );
        }
        Ok(_) => {}
        Err(mixtape_yt::YtError::Auth) => crate::account::auth_failed(&st.app, false),
        Err(e) => tracing::debug!(error = %e, "likes check failed"),
    }
}

/// The session is refreshed as often as an open YouTube tab does it, and sooner after a failure.
const KEEP_ALIVE: Duration = Duration::from_secs(10 * 60);
const KEEP_ALIVE_RETRY: Duration = Duration::from_secs(60);

fn spawn_keep_alive(st: Arc<Session>) {
    tauri::async_runtime::spawn(async move {
        loop {
            let done = st.online.load(Ordering::SeqCst) && crate::account::keep_alive(&st).await;
            tokio::time::sleep(if done { KEEP_ALIVE } else { KEEP_ALIVE_RETRY }).await;
        }
    });
}

pub fn spawn(st: Arc<Session>) {
    commands::mix::flush_likes(&st);
    spawn_keep_alive(st.clone());
    spawn_likes_check(st.clone());
    wire_audio_versions(&st);
    purge_trash_in_background(st.clone());
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(START_DELAY).await;
        if st.yt.is_authenticated() && st.online.load(Ordering::SeqCst) {
            fetch_artist_pictures(&st).await;
        }
        sweep_audio_versions(&st);
        clean_covers_in_background(st);
    });
}

/// What the app does when the checker finds an audio version for a clip.
fn wire_audio_versions(st: &Arc<Session>) {
    let app = Arc::downgrade(st);
    st.checker.set_on_change(move |applied| {
        if let Some(st) = app.upgrade() {
            commands::audio::source_changed(&st, &applied.clip, &applied.change, &applied.followup);
        }
    });
}

/// Looks for the audio versions of clips in the background (at most 100 a run, paced; one run at
/// a time). Called a minute after start and after every sync.
pub fn sweep_audio_versions(st: &Arc<Session>) {
    if !st.online.load(Ordering::SeqCst) {
        return;
    }
    let st = st.clone();
    tauri::async_runtime::spawn(async move {
        st.checker.sweep(mixtape_sync::audio_source::SWEEP_LIMIT).await;
    });
}

/// A restart ends the undo window of «Remove from library»: the trash is emptied (the
/// tombstones stay). Off the start path: a folder of a few files at most.
fn purge_trash_in_background(st: Arc<Session>) {
    tauri::async_runtime::spawn_blocking(move || {
        match commands::audio::purge_old_trash(&st.db, &st.paths.root, 0) {
            Ok(n) if n > 0 => tracing::info!(files = n, "trash emptied"),
            Ok(_) => {}
            Err(e) => tracing::warn!(error = %e, "trash purge failed"),
        }
    });
}

/// Pictures of library artists that have none and were not looked for within a week.
pub async fn fetch_artist_pictures(st: &Arc<Session>) {
    let n = mixtape_sync::artists::fetch_missing(
        st.yt.clone(),
        st.yt.http().clone(),
        st.db.clone(),
        st.covers.clone(),
    )
    .await;
    if n > 0 {
        commands::library::emit_changed(&st.app, &[ViewKind::Artists]);
    }
}

/// Runs [`clean_covers`] on a thread of its own in background mode.
pub fn clean_covers_in_background(st: Arc<Session>) {
    let spawned = std::thread::Builder::new()
        .name("cover-cleanup".into())
        .spawn(move || {
            mixtape_win::enter_background_mode();
            clean_covers(&st);
        });
    if let Err(e) = spawned {
        tracing::warn!(error = %e, "cover cleanup not started");
    }
}

/// Deletes covers no row refers to, and the 1024 px size of covers outside the library.
pub fn clean_covers(st: &Session) {
    let keys = match st.db.read(mixtape_library::covers::keys_in_use) {
        Ok(k) => k,
        Err(e) => {
            tracing::warn!(error = %e, "cover cleanup skipped");
            return;
        }
    };
    let mut keep = keys.any;
    keep.insert(crate::account::AVATAR_KEY.to_owned());
    match st.covers.cleanup(&keep, &keys.full, COVER_MIN_AGE) {
        Ok(r) if r.covers + r.full_files > 0 => {
            tracing::info!(
                covers = r.covers,
                full_files = r.full_files,
                mb = r.bytes / 1_048_576,
                "covers cleaned up"
            );
        }
        Ok(_) => {}
        Err(e) => tracing::warn!(error = %e, "cover cleanup failed"),
    }
}
