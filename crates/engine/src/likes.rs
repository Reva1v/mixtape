//! Likes follow YouTube Music while the engine holds the session, and the sign-in is kept
//! fresh. The Mixtape app starts these from its own background loop, which has no stop: here
//! they run under the owner machine, so a standalone Mixtape checks for itself.

use crate::core::Core;
use crate::owner::Owner;
use mixtape_library::views::ViewKind;
use mixtape_session::Session;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Weak};
use std::time::Duration;

/// Mixtape's two rates: its page on screen, and everything else.
pub const SEEN: Duration = Duration::from_secs(20);
pub const HIDDEN: Duration = Duration::from_secs(2 * 60);
/// Mixtape's rate of refreshing the session, and sooner after a failure.
const KEEP_ALIVE: Duration = Duration::from_secs(10 * 60);
const KEEP_ALIVE_RETRY: Duration = Duration::from_secs(60);

/// How long until the next check.
pub fn interval(seen: bool) -> Duration {
    if seen { SEEN } else { HIDDEN }
}

/// Only the playback's owner asks.
pub fn due(owner: Owner, signed_in: bool, online: bool, syncing: bool) -> bool {
    owner.is_island() && signed_in && online && !syncing
}

/// Starts once per session. Likes queued while the engine was away go out first, as in
/// Mixtape.
pub fn spawn(core: Weak<Core>, session: Arc<Session>) {
    mixtape_session::commands::mix::flush_likes(&session);
    spawn_keep_alive(core.clone(), session.clone());
    tauri::async_runtime::spawn(async move {
        let state = mixtape_sync::likes::CheckState::default();
        loop {
            // A new sign-in, or the cookies Mixtape refreshed while it held the session.
            mixtape_session::account::reload_from_disk(&session);
            let Some(owner) = core.upgrade().map(|c| c.owner()) else {
                return;
            };
            let online = session.online.load(Ordering::SeqCst);
            let syncing = session.syncing.load(Ordering::SeqCst);
            if due(
                owner,
                mixtape_session::account::usable(&session),
                online,
                syncing,
            ) {
                check(&core, &session, &state).await;
            }
            let seen = core.upgrade().is_some_and(|c| c.seen());
            tokio::time::sleep(interval(seen)).await;
        }
    });
}

/// Refreshes the session as an open YouTube tab does, only while the engine owns it: two
/// processes rotating one cookie jar on their own would invalidate each other.
fn spawn_keep_alive(core: Weak<Core>, session: Arc<Session>) {
    tauri::async_runtime::spawn(async move {
        loop {
            let Some(owner) = core.upgrade().map(|c| c.owner()) else {
                return;
            };
            let online = session.online.load(Ordering::SeqCst);
            let done = if owner.is_island() && online {
                mixtape_session::account::keep_alive(&session).await
            } else {
                // Not ours to refresh now; look again soon, so a hand-over is not left waiting.
                false
            };
            tokio::time::sleep(if done { KEEP_ALIVE } else { KEEP_ALIVE_RETRY }).await;
        }
    });
}

async fn check(core: &Weak<Core>, s: &Arc<Session>, state: &mixtape_sync::likes::CheckState) {
    let found = mixtape_sync::likes::check(&*s.yt, s.yt.http(), &s.db, &s.covers, state).await;
    match found {
        Ok(changes) if !changes.is_empty() => {
            tracing::info!(
                changed = changes.len(),
                "engine: likes followed YouTube Music"
            );
            let kinds = [ViewKind::Liked, ViewKind::Tracks, ViewKind::Albums];
            mixtape_session::commands::library::emit_changed(&s.app, &kinds);
            // The like in the island's status reads the database.
            if let Some(core) = core.upgrade() {
                core.emit_status(true);
            }
        }
        Ok(_) => {}
        Err(mixtape_yt::YtError::Auth) => {
            mixtape_session::account::auth_failed(&s.app, false);
        }
        Err(e) => tracing::debug!(error = %e, "engine: the likes check failed"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn asks_only_as_the_owner_signed_in_online_and_not_syncing() {
        for owner in [Owner::Idle, Owner::Playing, Owner::Parked] {
            assert!(due(owner, true, true, false), "{owner:?}");
        }
        for owner in [Owner::Off, Owner::Standalone, Owner::Legacy] {
            assert!(!due(owner, true, true, false), "{owner:?}");
        }
        assert!(!due(Owner::Idle, false, true, false));
        assert!(!due(Owner::Idle, true, false, false));
        assert!(!due(Owner::Idle, true, true, true));
    }

    #[test]
    fn every_20_seconds_on_screen_and_2_minutes_off_it() {
        assert_eq!(interval(true), Duration::from_secs(20));
        assert_eq!(interval(false), Duration::from_secs(120));
    }
}
