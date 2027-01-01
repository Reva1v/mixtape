//! Guided mode (specs/019-listening-rooms): somebody else's app says what plays. A child of
//! `player.rs`, so that everything about the mode is in one place.
//!
//! While it is on, what the user presses (window, media keys, tray, mini player) goes to the
//! gate instead of the player, and `guided_*` calls move it. The user's own queue is set aside;
//! nothing is saved meanwhile, so it comes back even after a crash. Nothing is skipped, topped up
//! or blended: a track that cannot play stays silent until the guide moves on.

use super::*;
use crate::queue::QueueItem;

/// What the user asked for while the player is guided.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UserAction {
    Toggle,
    Play,
    Pause,
    Next,
    Prev,
    Seek(u64),
    Jump(u64),
    PlayTracks(Vec<TrackId>),
    /// Something that makes no sense while guided (mixes, shuffle, repeat).
    Other,
}

/// Called on the thread of the action, without the player's lock.
pub type Gate = Arc<dyn Fn(UserAction) + Send + Sync>;

pub(super) struct Guide {
    gate: Gate,
    stash: Snapshot,
    /// The item that could not be played.
    failed: Option<u64>,
}

/// Where the player is, for a room: the host's and a guest's.
#[derive(Debug, Clone, PartialEq)]
pub struct Spot {
    /// The queue item.
    pub current: Option<u64>,
    pub status: Status,
    pub position_ms: u64,
    pub duration_ms: u64,
    pub live: bool,
    /// The position comes from sound that was played, not from what was asked for.
    pub heard: bool,
    /// The item cannot be played here (guided only).
    pub failed: bool,
}

impl Player {
    pub fn is_guided(&self) -> bool {
        self.lock().guide.is_some()
    }

    /// Hands `action` to the gate; `false` when the player is the user's own.
    pub(super) fn gated(&self, action: UserAction) -> bool {
        let Some(gate) = self.lock().guide.as_ref().map(|g| g.gate.clone()) else { return false };
        gate(action);
        true
    }

    /// Sets the user's queue aside, paused, and starts with an empty one. `false` while a
    /// fragment of the discovery game plays or the player is guided already.
    pub fn guided_start(&self, gate: Gate) -> bool {
        {
            let inner = self.lock();
            if inner.preview.is_some() || inner.guide.is_some() {
                return false;
            }
        }
        self.pause_now();
        self.record_end(false);
        let done = self.lock().listens.finish();
        self.log_listens(done);
        self.engine.stop();
        {
            let mut inner = self.lock();
            let stash = inner.live_snapshot();
            inner.guide = Some(Guide { gate, stash, failed: None });
            inner.load_seq += 1;
            inner.queue = Queue::new();
            inner.mix = None;
            inner.autoplay.reset();
            inner.skips = 0;
            inner.pending_next = None;
            inner.next_request = None;
            inner.deferred = None;
            inner.state.track_id = None;
            inner.state.live = false;
            // The length stays: the end of the old play is still on its way and is judged by it.
            inner.state.repeat = Repeat::Off;
            inner.state.shuffle = false;
            inner.set_status(Status::Idle);
            inner.set_position(0);
            self.emit_state(&mut inner);
        }
        self.set_plain_transitions(true);
        (self.sink)(PlayerEvent::QueueChanged);
        true
    }

    /// The queue as the guide has it, with its ids of the items. The playing item goes on when
    /// it is still there.
    pub fn guided_queue(&self, items: Vec<QueueItem>) {
        let gone = {
            let mut inner = self.lock();
            if inner.guide.is_none() {
                return;
            }
            let uid = inner.queue.current().map(|i| i.uid);
            let queue = Queue::guided(items, uid);
            if queue == inner.queue {
                return;
            }
            inner.queue = queue;
            uid.is_some() && inner.queue.current().is_none()
        };
        if gone {
            // The guide's plan names what plays instead.
            self.guided_silence();
        } else {
            self.refresh_next();
        }
        (self.sink)(PlayerEvent::QueueChanged);
    }

    fn guided_silence(&self) {
        self.engine.stop();
        let mut inner = self.lock();
        inner.load_seq += 1;
        inner.deferred = None;
        inner.pending_next = None;
        inner.next_request = None;
        inner.set_status(Status::Idle);
        self.emit_state(&mut inner);
    }

    /// Plays the item from `ms`, or waits there. `false` when the queue has no such item.
    pub fn guided_load(&self, uid: u64, ms: u64, play: bool) -> bool {
        let id = {
            let mut inner = self.lock();
            let Some(guide) = inner.guide.as_mut() else { return false };
            guide.failed = None;
            match inner.queue.jump(uid) {
                Some(item) => item.track_id.clone(),
                None => return false,
            }
        };
        self.record_end(false);
        if !self.load_track(&id, ms, play) {
            self.guided_failed();
        }
        (self.sink)(PlayerEvent::QueueChanged);
        true
    }

    pub fn guided_play(&self) {
        if self.is_guided() {
            self.play_now();
        }
    }

    pub fn guided_pause(&self) {
        if self.is_guided() {
            self.pause_now();
        }
    }

    pub fn guided_seek(&self, ms: u64) {
        if !self.is_guided() {
            return;
        }
        // A stream that was not opened yet starts at the new place.
        if let Some((_, at)) = self.lock().deferred.as_mut() {
            *at = ms;
        }
        self.seek_now(ms);
    }

    /// Plays slightly faster or slower, back to the common place without a break.
    pub fn guided_speed(&self, speed: f32) {
        if self.is_guided() {
            self.engine.set_speed(speed);
        }
    }

    /// The current item cannot be played here: silence until the guide moves on.
    pub(super) fn guided_failed(&self) {
        self.engine.stop();
        let mut inner = self.lock();
        let uid = inner.queue.current().map(|i| i.uid);
        if let Some(g) = inner.guide.as_mut() {
            g.failed = uid;
        }
        inner.set_status(Status::Error);
        self.emit_state(&mut inner);
    }

    pub fn spot(&self) -> Spot {
        let inner = self.lock();
        let failed = inner.guide.as_ref().and_then(|g| g.failed);
        let current = inner.queue.current().map(|i| i.uid);
        Spot {
            current,
            status: inner.state.status,
            position_ms: inner.live_position(),
            duration_ms: inner.state.duration_ms,
            live: inner.state.live,
            heard: inner.asked_ms.is_none(),
            failed: failed.is_some() && failed == current,
        }
    }

    /// The current item and those after it, `n` at most.
    pub fn queue_window(&self, n: usize) -> Vec<QueueItem> {
        let inner = self.lock();
        let from = inner.queue.current_index().unwrap_or(usize::MAX);
        inner.queue.items().iter().skip(from).take(n).cloned().collect()
    }

    /// The user's own queue comes back, paused where it was, at the volume of now.
    pub fn guided_end(&self) {
        if !self.is_guided() {
            return;
        }
        self.record_end(false);
        let Some(guide) = self.lock().guide.take() else { return };
        let mut stash = guide.stash;
        stash.volume = self.lock().state.volume;
        self.set_plain_transitions(false);
        self.restore_snapshot(stash, false);
    }

    /// The queue that was set aside, for what must see the user's own.
    pub(super) fn guide_stash(inner: &Inner) -> Option<Snapshot> {
        inner.guide.as_ref().map(|g| Snapshot { volume: inner.state.volume, ..g.stash.clone() })
    }

    /// Every item of the queue, played ones too.
    pub fn queue_uids(&self) -> HashSet<u64> {
        self.lock().queue.items().iter().map(|i| i.uid).collect()
    }

    /// In a room tracks follow each other without blending, or the members' positions would
    /// differ by the length of the blend. The settings stay as they are.
    pub fn set_plain_transitions(&self, on: bool) {
        let (crossfade, smart) = {
            let mut inner = self.lock();
            inner.plain = on;
            (inner.crossfade_ms, inner.smart)
        };
        self.engine.set_speed(1.0);
        self.engine.set_crossfade(if on { 0 } else { crossfade });
        self.engine.set_smart(smart && !on);
        self.refresh_next();
    }
}
