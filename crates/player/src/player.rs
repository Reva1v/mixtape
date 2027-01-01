//! The player: owns the queue and the audio engine, turns engine events into state the
//! UI shows, keeps the next track lined up for gapless playback and remembers where the
//! user stopped.

use crate::autoplay::{Autoplay, AutoplayRequest, Facts, Phase};
use crate::listen::{Listen, Listens};
use crate::mix::{MixPage, MixSession, MorePage, MoreRequest};
use crate::prefetch::{self, OpenError, StreamProvider};
use crate::queue::{Origin, Pass, Queue, QueueContext, Repeat};
use crate::sleep::{EndDecision, RESTORE_MS, SleepAction, SleepRequest, SleepTimer, SleepView};
use crate::state::{PlaybackState, QueueEntry, QueueView, Status};
use mixtape_audio::{Engine, EngineEvent, EqConfig, Source, SpectrumSink, TrackAnalysis};
use mixtape_core::{AppError, AppResult, ErrorKind, Track, TrackId, Unplayable, tr, trf};
use mixtape_library::{Db, analysis, integrity, live, repo, settings, stats, unplayable};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, Weak};
use std::time::{Duration, Instant};

#[path = "guide.rs"]
mod guide;
pub use guide::{Gate, Spot, UserAction};

/// Notifications for the shell (Tauri) to forward to the UI and to Windows.
#[derive(Debug, Clone)]
pub enum PlayerEvent {
    State(PlaybackState),
    TrackChanged { track: Track, palette: Vec<String> },
    QueueChanged,
    /// A play finished: `full` when it counts as a complete listen.
    Played { track_id: TrackId, full: bool, full_plays: u32 },
    /// A play was added to the listening log (`play_events`).
    Listened(Listen),
    Error(String),
    /// A preview ([`Player::preview`]) reached its end: the fragment's `until`, or the track's
    /// own end. Once per play; hosts drop one whose `generation` is not the latest.
    PreviewEnded { track_id: TrackId, generation: u64 },
    /// The queue is about to run out: the shell fetches a radio from `seed` and hands the page
    /// to [`Player::autoplay_accept`] (or tells [`Player::autoplay_failed`]). Once per queue,
    /// plus at most one retry ([`Player::autoplay_retry`]); spec 013.
    AutoplayDue(AutoplayRequest),
    /// A track's «YouTube will not play this» mark was set (`Some`) or cleared (`None`), so lists
    /// can grey or restore the row without reloading (spec 017).
    Unplayable { track_id: TrackId, unplayable: Option<Unplayable> },
    /// The queue passed over `count` tracks YouTube refuses: one event per run of skips, never one
    /// per track, and never an `Error`. `message` is ready for an info toast (the title and reason
    /// of the first track when `count` is 1, else the count; «nothing can be played» when the run
    /// ended the queue).
    Skipped { count: u32, message: String },
    /// The engine opened an output: its name and rate (spec 018). Sent during a preview too.
    Output { device: String, rate: u32 },
}

/// What [`Player::end_preview`] does with the state that was set aside.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EndPreview {
    /// Put the queue, current item and position back, paused.
    Restore,
    /// Forget it: something else is about to play, or the old queue no longer matters.
    Drop,
}

/// Preview mode: a track is played as a fragment outside the queue. The queue is not touched;
/// what is set aside is the player's state as it was, to put back afterwards. While this is set
/// nothing is logged (plays, listens), saved (queue snapshot, position) or lined up (mix
/// top-ups, gapless successor, prefetch), and next/previous do nothing.
struct Preview {
    stash: Snapshot,
    track: TrackId,
    from_ms: u64,
    /// Where the fragment ends now; `None` once the track plays on to its own end.
    until_ms: Option<u64>,
    /// The fragment's end as asked for, so a replay stops there again.
    fragment_until_ms: Option<u64>,
    generation: u64,
    /// The engine reported this load as started. Position reports before that can still belong
    /// to a track that played earlier (even this one) and must not end the preview.
    started: bool,
    /// `PreviewEnded` went out for the current play.
    ended: bool,
}

pub type EventSink = Arc<dyn Fn(PlayerEvent) + Send + Sync>;

/// Stop skipping after this many tracks failed in a row.
const MAX_SKIPS: u32 = 3;
/// The queue and mix; written only when they change.
const SNAPSHOT_KEY: &str = "queue_snapshot";
/// Where in the current track playback is, and the volume; small, written often.
const POSITION_KEY: &str = "playback_pos";
/// Upper bound for the blend on next/previous/jump, so skipping still feels instant.
const MANUAL_FADE_MS: u32 = 2_000;
/// The position is saved this often while playing (and on pause, stop and exit).
const POSITION_SAVE_EVERY: Duration = Duration::from_secs(20);
/// A volume change or seek is saved at most this often.
const POSITION_SAVE_CHANGED: Duration = Duration::from_secs(2);
/// While playing the UI extrapolates the position itself; state goes out on every change
/// and, to correct drift, at least this often.
const STATE_EVERY: Duration = Duration::from_secs(5);

/// The queue, position, volume and mix: what is saved under `queue_snapshot`, and what a
/// hand-off between the app and the island carries (`mixtape_session::handoff::Handoff`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Snapshot {
    pub queue: Queue,
    /// Position when the queue was saved; superseded by [`PlaybackPos`] for the same item.
    pub position_ms: u64,
    pub volume: f32,
    #[serde(default)]
    pub mix: Option<MixSession>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct PlaybackPos {
    /// Queue item the position belongs to.
    #[serde(default)]
    uid: Option<u64>,
    #[serde(default)]
    track_id: Option<TrackId>,
    position_ms: u64,
    volume: f32,
}

/// Queue, position, volume and mix to start with. The position comes from `pos` when it
/// belongs to the snapshot's current item (snapshots written before `playback_pos` existed
/// carry their own).
fn restore(snapshot: Option<Snapshot>, pos: Option<PlaybackPos>) -> (Queue, u64, f32, Option<MixSession>) {
    let (queue, mut position_ms, mut volume, mix) = match snapshot {
        Some(s) => (s.queue, s.position_ms, s.volume, s.mix.map(MixSession::restored)),
        None => (Queue::new(), 0, 0.8, None),
    };
    if let Some(p) = pos {
        volume = p.volume;
        if p.uid.is_some() && p.uid == queue.current().map(|i| i.uid) {
            position_ms = p.position_ms;
        }
    }
    (queue, position_ms, volume, mix)
}

/// Wakes the `player-sleep` thread: when the timer changes, and when the player goes away.
#[derive(Default)]
struct SleepWake {
    state: Mutex<WakeState>,
    cv: Condvar,
}

#[derive(Default)]
struct WakeState {
    /// Bumped on every poke, so a poke that lands while the thread works is not lost.
    pokes: u64,
    closed: bool,
}

impl SleepWake {
    fn lock(&self) -> MutexGuard<'_, WakeState> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn generation(&self) -> u64 {
        self.lock().pokes
    }

    fn poke(&self) {
        self.lock().pokes += 1;
        self.cv.notify_all();
    }

    fn close(&self) {
        self.lock().closed = true;
        self.cv.notify_all();
    }

    /// Waits for a poke after `seen`, for `wait` at most (for ever when `None`). `false`
    /// once the player is gone.
    fn sleep(&self, seen: u64, wait: Option<Duration>) -> bool {
        let keep_waiting = |s: &mut WakeState| !s.closed && s.pokes == seen;
        let guard = self.lock();
        let guard = match wait {
            Some(d) => self.cv.wait_timeout_while(guard, d, keep_waiting).unwrap_or_else(|e| e.into_inner()).0,
            None => self.cv.wait_while(guard, keep_waiting).unwrap_or_else(|e| e.into_inner()),
        };
        !guard.closed
    }
}

/// The `player-sleep` thread: ticks the timer while one is armed, otherwise waits to be
/// poked (no wake-ups without a timer). Holds the player only while it works, so dropping
/// the player ends it.
fn sleep_loop(player: Weak<Player>, wake: Arc<SleepWake>) {
    loop {
        let seen = wake.generation();
        let wait = match player.upgrade() {
            Some(p) => p.sleep_step(),
            None => return,
        };
        if !wake.sleep(seen, wait) {
            return;
        }
    }
}

/// The successor to line up: none while «until end of track» is armed.
fn successor_for<T>(blocks: bool, next: Option<T>) -> Option<T> {
    if blocks { None } else { next }
}

pub struct Player {
    me: Weak<Player>,
    inner: Mutex<Inner>,
    sleep_wake: Arc<SleepWake>,
    streams: Option<Arc<dyn StreamProvider>>,
    engine: Engine,
    db: Db,
    data_root: PathBuf,
    sink: EventSink,
}

struct Inner {
    queue: Queue,
    state: PlaybackState,
    /// Track handed to the engine as the gapless successor.
    pending_next: Option<TrackId>,
    /// Position the current play started from, to judge "full listen".
    seeked_forward: bool,
    skips: u32,
    /// The queue or mix changed since `queue_snapshot` was written.
    queue_dirty: bool,
    /// Volume or position changed by the user since `playback_pos` was written.
    position_dirty: bool,
    last_position_save: Instant,
    /// When `state.position_ms` was last set; it is extrapolated from there while playing.
    position_at: Instant,
    last_emit: Instant,
    /// The last `StreamProvider::prefetch` arguments, so an unchanged window is not re-sent.
    last_prefetch: Option<(Option<TrackId>, Vec<TrackId>)>,
    /// Crossfade for automatic transitions, ms; 0 = gapless.
    crossfade_ms: u32,
    mix: Option<MixSession>,
    /// What follows a finite queue when it ends; see [`crate::autoplay`].
    autoplay: Autoplay,
    /// Bumped on every load, so a stream that resolves late does not replace a newer track.
    load_seq: u64,
    /// The `load_seq` whose stream was asked for and has not answered: see [`Player::is_opening`].
    opening: u64,
    /// In a room: whether that stream plays once it is there, or waits for the room.
    opening_plays: bool,
    /// A streamed track restored paused at startup: loaded on the first play, so launching
    /// the app does not start a download.
    deferred: Option<(TrackId, u64)>,
    /// The remote successor whose stream is being opened.
    next_request: Option<TrackId>,
    /// A successor the engine failed to open: not lined up again, so the current track
    /// plays to its end and the failure is handled when it becomes current.
    failed_next: Option<TrackId>,
    /// Tracks whose source last opened as a live broadcast (spec 014): no play of them is
    /// counted. A set, not one id: the engine reports the end of a play after the next track
    /// was taken up. An id leaves it when it loads from a file again.
    live_ids: HashSet<TrackId>,
    /// Listening time of the plays in progress, for the statistics log.
    listens: Listens,
    /// The sleep timer; its view is mirrored in `state.sleep`.
    sleep: SleepTimer,
    /// When the status last left Playing/Buffering/Loading; `None` before it ever did.
    left_playing: Option<Instant>,
    /// Set while a fragment plays outside the queue (see [`Preview`]).
    preview: Option<Preview>,
    /// Set while a room says what plays (see [`guide`]).
    guide: Option<guide::Guide>,
    /// Where a load or seek asked to be, until the engine reports a place it really played.
    asked_ms: Option<u64>,
    /// No blending between tracks, whatever the settings say.
    plain: bool,
    /// Smart transitions as set by the user.
    smart: bool,
    /// Numbers the previews, so an event of an older one is told apart.
    preview_generation: u64,
    /// The tracks passed over since the last toast (spec 017); flushed as one
    /// [`PlayerEvent::Skipped`].
    skip_run: Option<SkipRun>,
    /// Plays on without sound ([`Player::set_muted`]); never saved.
    muted: bool,
    /// The track whose play was counted when the sound was muted: its end counts no second one.
    counted: Option<TrackId>,
    /// The audible track has no listen open because of the mute.
    unlisted: Option<TrackId>,
    /// See [`Player::stops`].
    stops: u64,
}

/// A run of tracks skipped because YouTube refuses them: how many, and the first one's title and
/// reason for the toast.
struct SkipRun {
    count: u32,
    title: String,
    label: String,
}

/// Playing, or about to: the states `snapshot` reports as playing.
fn is_active(status: Status) -> bool {
    matches!(status, Status::Playing | Status::Buffering | Status::Loading)
}

impl Inner {
    /// Where playback is now: positions arrive about once a second, so it is extrapolated
    /// while playing.
    fn live_position(&self) -> u64 {
        let ms = self.state.position_ms;
        if self.state.status != Status::Playing {
            return ms;
        }
        let ms = ms + self.position_at.elapsed().as_millis() as u64;
        if self.state.duration_ms > 0 { ms.min(self.state.duration_ms) } else { ms }
    }

    /// The position to save or hand over: a broadcast is joined at its live edge, so nothing.
    fn kept_position(&self) -> u64 {
        if self.state.live { 0 } else { self.live_position() }
    }

    /// The player stops on a live item: nothing in the engine can resume it, so the next
    /// Play opens the broadcast again.
    fn keep_live_rejoin(&mut self) {
        let current = self.queue.current().map(|i| &i.track_id);
        if self.state.live && self.preview.is_none() && current == self.state.track_id.as_ref() {
            self.deferred = current.map(|id| (id.clone(), 0));
        }
    }

    fn set_position(&mut self, ms: u64) {
        self.state.position_ms = ms;
        self.position_at = Instant::now();
    }

    fn set_status(&mut self, status: Status) {
        if status != self.state.status {
            let ms = self.live_position();
            if is_active(self.state.status) && !is_active(status) {
                self.left_playing = Some(Instant::now());
            }
            self.state.status = status;
            self.set_position(ms);
        }
    }

    fn played_ago(&self) -> Option<Duration> {
        if is_active(self.state.status) {
            return None;
        }
        self.left_playing.map(|at| at.elapsed())
    }

    fn live_state(&self) -> PlaybackState {
        PlaybackState { position_ms: self.live_position(), ..self.state.clone() }
    }

    /// What the autoplay decision reads.
    fn autoplay_facts(&self, db: &Db) -> Facts {
        let last = self.queue.items().last().map(|i| i.track_id.clone());
        let last_live = last
            .as_ref()
            .is_some_and(|id| self.live_ids.contains(id) || db.read(|c| live::is_live(c, id)).unwrap_or(false));
        Facts {
            is_mix: matches!(self.queue.context(), QueueContext::Mix(_)) || self.mix.is_some(),
            repeat: self.queue.repeat(),
            active: is_active(self.state.status),
            remaining: self.queue.remaining(),
            last,
            last_live,
        }
    }

    /// The queue, mix, volume and position as they are now.
    fn live_snapshot(&self) -> Snapshot {
        Snapshot {
            queue: self.queue.clone(),
            position_ms: self.kept_position(),
            volume: self.state.volume,
            mix: self.mix.clone(),
        }
    }
}

/// An engine error about `id` concerns the lined-up successor, not the playing track.
fn is_successor_error(id: &str, current: Option<&TrackId>, pending: Option<&TrackId>, next: Option<&TrackId>) -> bool {
    current.is_some_and(|t| t.as_str() != id)
        && (pending.is_some_and(|t| t.as_str() == id) || next.is_some_and(|t| t.as_str() == id))
}

fn now_ms() -> u64 {
    repo::now_ms() as u64
}

fn err(kind: ErrorKind, msg: impl Into<String>) -> AppError {
    AppError::new(kind, msg)
}

impl Player {
    pub fn start(
        db: Db,
        data_root: PathBuf,
        sink: EventSink,
        streams: Option<Arc<dyn StreamProvider>>,
    ) -> AppResult<Arc<Self>> {
        let (engine, events) =
            Engine::start().map_err(|e| {
                err(
                    ErrorKind::Audio,
                    trf!("Couldn't start the audio: {e}", "Не вдалося запустити звук: {e}", "Не удалось запустить звук: {e}"),
                )
            })?;
        let snapshot: Option<Snapshot> = settings::get(&db, SNAPSHOT_KEY).ok().flatten();
        let pos: Option<PlaybackPos> = settings::get(&db, POSITION_KEY).ok().flatten();
        let (queue, position_ms, volume, mix) = restore(snapshot, pos);
        let state = PlaybackState {
            track_id: queue.current().map(|i| i.track_id.clone()),
            status: if queue.current().is_some() { Status::Paused } else { Status::Idle },
            position_ms,
            volume,
            repeat: queue.repeat(),
            shuffle: queue.shuffle(),
            ..Default::default()
        };
        engine.set_volume(volume);
        let player = Arc::new_cyclic(|me| Self {
            me: me.clone(),
            streams,
            inner: Mutex::new(Inner {
                queue,
                state,
                pending_next: None,
                seeked_forward: false,
                skips: 0,
                queue_dirty: false,
                position_dirty: false,
                last_position_save: Instant::now(),
                position_at: Instant::now(),
                last_emit: Instant::now(),
                last_prefetch: None,
                crossfade_ms: 0,
                mix,
                autoplay: Autoplay::default(),
                load_seq: 0,
                opening: 0,
                opening_plays: true,
                deferred: None,
                next_request: None,
                failed_next: None,
                live_ids: HashSet::new(),
                listens: Listens::default(),
                sleep: SleepTimer::new(),
                left_playing: None,
                preview: None,
                guide: None,
                asked_ms: None,
                plain: false,
                smart: false,
                preview_generation: 0,
                skip_run: None,
                muted: false,
                counted: None,
                unlisted: None,
                stops: 0,
            }),
            sleep_wake: Arc::new(SleepWake::default()),
            engine,
            db,
            data_root,
            sink,
        });
        // Restore the last track paused at its position, without making a sound.
        // Take the id first: a guard in the `if let` scrutinee would stay locked through
        // the body, and `load_track` locks again.
        let restored = player.lock().queue.current().map(|i| i.track_id.clone());
        if let Some(id) = restored {
            player.load_track(&id, position_ms, false);
        }
        let weak = Arc::downgrade(&player);
        std::thread::Builder::new()
            .name("player-events".into())
            .spawn(move || {
                while let Ok(ev) = events.recv() {
                    let Some(p) = weak.upgrade() else { break };
                    p.on_engine(ev);
                }
            })
            .map_err(|e| err(ErrorKind::Internal, e.to_string()))?;
        let (weak, wake) = (Arc::downgrade(&player), player.sleep_wake.clone());
        std::thread::Builder::new()
            .name("player-sleep".into())
            .spawn(move || sleep_loop(weak, wake))
            .map_err(|e| err(ErrorKind::Internal, e.to_string()))?;
        Ok(player)
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().expect("player state poisoned")
    }

    pub fn state(&self) -> PlaybackState {
        PlaybackState { timestamp_ms: now_ms(), ..self.lock().live_state() }
    }

    pub fn current_track(&self) -> Option<Track> {
        let id = self.lock().state.track_id.clone()?;
        self.db.read(|c| repo::track(c, &id)).ok().flatten()
    }

    fn emit_state(&self, inner: &mut Inner) {
        inner.state.timestamp_ms = now_ms();
        inner.last_emit = Instant::now();
        (self.sink)(PlayerEvent::State(inner.live_state()));
    }

    /// Builds an engine source for a track that has audio on disk. `NotFound` also when only the
    /// record is left and the file is gone: such a track is streamed.
    fn source(&self, id: &TrackId) -> AppResult<Source> {
        let media = integrity::present_file(&self.db, &self.data_root, id)
            .map_err(AppError::from)?
            .ok_or_else(|| err(ErrorKind::NotFound, tr("The track isn't downloaded yet", "Трек ще не завантажено", "Трек ещё не скачан")))?;
        let mut src = Source::file(id.as_str(), self.data_root.join(&media.path), self.track_gain(id));
        src.hint_ext = Some(media.container);
        src.analysis = self.track_analysis(id);
        Ok(src)
    }

    /// The stored analysis of a track for smart transitions, if it is current and usable.
    fn track_analysis(&self, id: &TrackId) -> Option<Arc<TrackAnalysis>> {
        let stored = self.db.read(|c| analysis::get(c, id)).ok().flatten()?;
        let a = crate::analyzer::to_audio(&stored)?;
        a.usable().then(|| Arc::new(a))
    }

    /// The analysis of `id` was stored: a playing or queued source of it picks it up.
    pub fn refresh_analysis(&self, id: &TrackId) {
        // Like `refresh_gain`: the stream callbacks hand sources over under this lock.
        let _inner = self.lock();
        self.engine.set_analysis(id.as_str(), self.track_analysis(id));
    }

    /// Smart transitions («Умные переходы») on or off; off, the crossfade setting applies.
    pub fn set_smart_transitions(&self, on: bool) {
        let plain = {
            let mut inner = self.lock();
            inner.smart = on;
            inner.plain
        };
        self.engine.set_smart(on && !plain);
    }

    /// The current track and the one that plays after it, if any.
    pub fn upcoming(&self) -> Vec<TrackId> {
        let next = self.pass_next(true).map(|p| p.track_id);
        let inner = self.lock();
        inner.queue.current().map(|i| i.track_id.clone()).into_iter().chain(next).collect()
    }

    /// The audio file of `id` moved (cache → library, or a download finished). A successor
    /// lined up from the old path is lined up again, so it does not fail when it is due.
    pub fn media_moved(&self, id: &TrackId) {
        let next = self.pass_next(true).map(|p| p.track_id);
        let lined_up = {
            let inner = self.lock();
            inner.pending_next.as_ref() == Some(id)
                || inner.failed_next.as_ref() == Some(id)
                || next.as_ref() == Some(id)
        };
        if lined_up {
            self.lock().failed_next = None;
            self.refresh_next();
        }
    }

    /// Normalisation gain of a track from what is known about its loudness (0 dB if nothing).
    fn track_gain(&self, id: &TrackId) -> f32 {
        let l = self.db.read(|c| repo::track_loudness(c, id)).unwrap_or_default();
        mixtape_audio::gain_for(l.lufs, l.true_peak)
    }

    /// The loudness of `id` became known (YouTube answered, or its file was measured): a
    /// playing or queued source of it glides to the new gain.
    pub fn refresh_gain(&self, id: &TrackId) {
        // The stream callbacks read the gain and hand the source over under this lock.
        let _inner = self.lock();
        self.engine.set_gain(id.as_str(), self.track_gain(id));
    }

    /// Loudness normalisation on or off; applies to the playing track at once.
    pub fn set_normalization(&self, on: bool) {
        self.engine.set_normalization(on);
    }

    fn has_audio(&self, id: &TrackId) -> bool {
        let media = self.db.read(|c| repo::media_file(c, id)).ok().flatten();
        media.is_some_and(|m| !integrity::is_gone(&self.data_root.join(&m.path)))
    }

    /// Loads `id` into the engine as the current track and announces it. A track without
    /// audio on disk streams: it is announced now and reaches the engine once its URL
    /// resolves.
    fn load_track(&self, id: &TrackId, start_ms: u64, play: bool) -> bool {
        let src = match self.source(id) {
            Ok(src) => Some(src),
            Err(e) if e.kind == ErrorKind::NotFound && self.streams.is_some() => None,
            Err(e) => {
                let m = e.message;
                (self.sink)(PlayerEvent::Error(trf!(
                    "Couldn't play: {m}",
                    "Не вдалося відтворити: {m}",
                    "Не удалось воспроизвести: {m}",
                )));
                return false;
            }
        };
        let streamed = src.is_none();
        // A hint until the source opens; a file on disk is never a broadcast.
        let live_hint = streamed && self.db.read(|c| live::is_live(c, id)).unwrap_or(false);
        let (seq, was_playing) = {
            let mut inner = self.lock();
            let was_playing = matches!(inner.state.status, Status::Playing | Status::Buffering | Status::Loading);
            // Another track is taken up: whatever the end of the queue waited for is moot.
            inner.autoplay.clear_waiting();
            inner.load_seq += 1;
            inner.deferred = None;
            inner.next_request = None;
            inner.failed_next = None;
            inner.unlisted = None;
            // A new track: let the provider hear about the window again (retries failures).
            inner.last_prefetch = None;
            // Before the stream is asked for: its answer has the last word.
            inner.state.live = live_hint;
            if !streamed {
                inner.live_ids.remove(id);
            }
            (inner.load_seq, was_playing)
        };
        match src {
            Some(src) => {
                self.engine_load(src, start_ms, play);
                // Playing from a pause puts the audio fader back to full: a sleep fade that is
                // still running starts again from there over the time that is left.
                if play && !was_playing {
                    self.refade_after_play();
                }
            }
            None => {
                // Silence the old track while the new one resolves.
                self.engine.stop();
                // In a room a paused load is fetched too: everybody waits for the same start.
                if play || (self.is_guided() && !live_hint) {
                    self.open_stream(id, seq, start_ms, play);
                } else {
                    self.lock().deferred = Some((id.clone(), start_ms));
                }
            }
        }
        let mut inner = self.lock();
        inner.pending_next = None;
        inner.seeked_forward = start_ms > 0;
        inner.state.track_id = Some(id.clone());
        inner.set_status(if play { Status::Loading } else { Status::Paused });
        let live = inner.state.live;
        inner.set_position(if live { 0 } else { start_ms });
        inner.asked_ms = Some(start_ms);
        if live {
            inner.state.duration_ms = 0;
        }
        if let Ok(Some(t)) = self.db.read(|c| repo::track(c, id)) {
            inner.state.duration_ms = if live { 0 } else { t.duration_ms };
            drop(inner);
            self.announce(t);
            let mut inner = self.lock();
            self.emit_state(&mut inner);
        } else {
            self.emit_state(&mut inner);
            // `prefetch` takes the lock again.
            drop(inner);
        }
        if streamed {
            self.prefetch();
        }
        true
    }

    fn engine_load(&self, src: Source, start_ms: u64, play: bool) {
        // A manual switch while music plays blends briefly when crossfade is on.
        let fade = {
            let inner = self.lock();
            let playing = matches!(inner.state.status, Status::Playing | Status::Buffering);
            if play && start_ms == 0 && playing && !inner.plain { inner.crossfade_ms.min(MANUAL_FADE_MS) } else { 0 }
        };
        if fade > 0 {
            self.engine.crossfade_to(src, fade);
        } else {
            self.engine.load(src, start_ms, play);
        }
    }

    /// Asks the provider for the stream of the current track; a late answer for a track the
    /// user already left is dropped.
    fn open_stream(&self, id: &TrackId, seq: u64, start_ms: u64, play: bool) {
        let Some(streams) = &self.streams else { return };
        let me = self.me.clone();
        let id2 = id.clone();
        {
            let mut inner = self.lock();
            inner.opening = seq;
            inner.opening_plays = play;
        }
        streams.open(
            id,
            Box::new(move |res| {
                let Some(p) = me.upgrade() else { return };
                {
                    let mut inner = p.lock();
                    if inner.load_seq != seq {
                        return;
                    }
                    inner.opening = 0;
                }
                match res {
                    Ok(src) => p.stream_opened(&id2, seq, start_ms, src),
                    Err(OpenError { unplayable: Some(u), message }) => p.open_refused(id2, message, u),
                    Err(e) => p.on_engine(EngineEvent::Error { id: id2.0, message: e.message }),
                }
            }),
        );
    }

    /// The stream of the current track is there: what it is decides whether the track is a
    /// broadcast, then the engine takes it.
    fn stream_opened(&self, id: &TrackId, seq: u64, start_ms: u64, mut src: Source) {
        let live = src.is_live();
        let row_ms = self.db.read(|c| repo::track(c, id)).ok().flatten().map(|t| t.duration_ms);
        let cancelled = {
            // Under the lock, so a `refresh_gain` cannot slip in between.
            let mut inner = self.lock();
            // A pause of a broadcast may have dropped the load while this waited.
            if inner.load_seq != seq {
                return;
            }
            let was_live = std::mem::replace(&mut inner.state.live, live);
            src.gain_db = self.track_gain(id);
            src.analysis = if live { None } else { self.track_analysis(id) };
            let guided = inner.guide.is_some();
            let play = !guided || inner.opening_plays;
            let at = match inner.asked_ms.filter(|_| guided) {
                _ if live => 0,
                // The room may have moved back meanwhile.
                Some(asked) => asked,
                None => inner.live_position().max(start_ms),
            };
            if live && !play {
                // It is not held: Play joins it at its edge.
                inner.state.duration_ms = 0;
                inner.live_ids.insert(id.clone());
                inner.set_position(0);
                inner.deferred = Some((id.clone(), 0));
                self.emit_state(&mut inner);
                return;
            }
            let mut cancelled = false;
            if live {
                inner.live_ids.insert(id.clone());
                inner.state.duration_ms = 0;
                inner.set_position(0);
                // A broadcast has no end to stop at. That timer never fades: no fader to restore.
                if inner.sleep.blocks_successor() {
                    inner.sleep.cancel();
                    inner.state.sleep = None;
                    cancelled = true;
                }
            } else {
                inner.live_ids.remove(id);
                if was_live {
                    inner.state.duration_ms = row_ms.unwrap_or(0);
                }
            }
            self.engine.load(src, at, play);
            // The engine was stopped for this load, so its fader is back at full.
            let mut changed = live || was_live;
            if play && let Some(SleepAction::Refade { ms }) = inner.sleep.on_play(now_ms()) {
                self.engine.set_fader(0.0, ms);
                inner.state.sleep = inner.sleep.view();
                changed = true;
            }
            if changed {
                self.emit_state(&mut inner);
            }
            cancelled
        };
        if cancelled {
            (self.sink)(PlayerEvent::Error(
                tr(
                    "The sleep timer «until end of track» was cancelled: a live broadcast has no end",
                    "Таймер сну «до кінця треку» скасовано: ефір не має кінця",
                    "Таймер сна «до конца трека» отменён: у эфира нет конца",
                )
                .to_owned(),
            ));
            self.sleep_wake.poke();
            // The timer had cleared the successor.
            self.refresh_next();
        }
    }

    /// The provider says YouTube refuses the current track for good. The track is marked at once.
    /// During a preview this is an ordinary failure (the card is replaced, as before). Otherwise
    /// it is not an error: the queue passes over the track, and the skip is counted in the run
    /// that becomes one toast, not in `skips` (the stop after [`MAX_SKIPS`] failures in a row).
    fn open_refused(&self, id: TrackId, message: String, u: Unplayable) {
        self.note_unplayable(&id, u.clone());
        if self.lock().preview.is_some() {
            self.on_engine(EngineEvent::Error { id: id.0, message });
            return;
        }
        if self.is_guided() {
            self.guided_failed();
            return;
        }
        tracing::info!(%id, kind = ?u.kind, "track cannot be played, skipping");
        let listened = self.lock().listens.end(id.as_str(), None);
        self.log_listens(listened.into_iter().collect());
        self.skip_run_add(std::slice::from_ref(&id), Some(&u));
        // The run has gone round the whole queue (a track that cannot be marked would loop).
        let (run, len) = {
            let inner = self.lock();
            (inner.skip_run.as_ref().map_or(0, |r| r.count as usize), inner.queue.items().len())
        };
        if run >= len {
            self.stop_idle();
        } else if self.advance_playable(false) {
            (self.sink)(PlayerEvent::QueueChanged);
            self.start_current(0);
        } else {
            self.queue_ran_out(false);
        }
    }

    // ---------- tracks YouTube refuses (spec 017) ----------

    /// Which of `ids` carry a fresh mark and have no audio on this device.
    fn marked_among(&self, ids: &[TrackId]) -> HashSet<TrackId> {
        if ids.is_empty() {
            return HashSet::new();
        }
        self.db.read(|c| unplayable::fresh_among(c, ids, repo::now_ms())).unwrap_or_default()
    }

    /// The marked tracks of the queue: one query, read when a move needs it.
    fn blocked_in_queue(&self) -> HashSet<TrackId> {
        // The others may be able to play it: this member waits.
        if self.is_guided() {
            return HashSet::new();
        }
        let mut seen = HashSet::new();
        let ids: Vec<TrackId> = {
            let inner = self.lock();
            inner.queue.items().iter().filter(|i| seen.insert(&i.track_id)).map(|i| i.track_id.clone()).collect()
        };
        self.marked_among(&ids)
    }

    /// Where an automatic (`auto`) or manual move forward lands, passing over marked tracks.
    fn pass_next(&self, auto: bool) -> Option<Pass> {
        let blocked = self.blocked_in_queue();
        self.lock().queue.next_where(auto, |id| blocked.contains(id))
    }

    /// Where «previous» lands, passing over marked tracks.
    fn pass_back(&self) -> Option<Pass> {
        let blocked = self.blocked_in_queue();
        self.lock().queue.back_where(|id| blocked.contains(id))
    }

    /// Makes the pass's item current and counts what it passed over in the skip run.
    fn take_pass(&self, pass: Pass) -> bool {
        let moved = self.lock().queue.jump(pass.uid).is_some();
        if moved {
            self.skip_run_add(&pass.skipped, None);
        }
        moved
    }

    /// Moves the queue to the next item that can play; `false` (and nothing moves) when none can.
    fn advance_playable(&self, auto: bool) -> bool {
        match self.pass_next(auto) {
            Some(pass) => self.take_pass(pass),
            None => false,
        }
    }

    /// Adds `ids` (in the order passed) to the skip run. `known` is the mark of the first one when
    /// the caller has it in hand; otherwise it is read from the library.
    fn skip_run_add(&self, ids: &[TrackId], known: Option<&Unplayable>) {
        let Some(first) = ids.first() else { return };
        let title = self
            .db
            .read(|c| repo::track(c, first))
            .ok()
            .flatten()
            .map_or_else(|| first.as_str().to_owned(), |t| t.title);
        let label = match known.cloned().or_else(|| self.db.read(|c| unplayable::get(c, first, repo::now_ms())).ok().flatten())
        {
            Some(u) => u.kind.label().to_owned(),
            None => tr("Unavailable", "Недоступно", "Недоступно").to_owned(),
        };
        let mut inner = self.lock();
        let n = ids.len() as u32;
        match inner.skip_run.as_mut() {
            Some(run) => run.count += n,
            None => inner.skip_run = Some(SkipRun { count: n, title, label }),
        }
    }

    /// The queue ended with marked tracks the move would have passed over (repeat-all with
    /// everything marked): they are the skip run, so the stop carries its one toast.
    fn note_marked_ahead(&self) {
        let blocked = self.blocked_in_queue();
        if blocked.is_empty() {
            return;
        }
        let passed: Vec<TrackId> = {
            let inner = self.lock();
            let (c, wrap) = (inner.queue.current_index(), inner.queue.repeat() != Repeat::Off);
            inner
                .queue
                .items()
                .iter()
                .enumerate()
                .filter(|(i, it)| Some(*i) != c && (wrap || c.is_some_and(|c| *i > c)) && blocked.contains(&it.track_id))
                .map(|(_, it)| it.track_id.clone())
                .collect()
        };
        self.skip_run_add(&passed, None);
    }

    /// Ends the skip run with its toast, if one is open: `nothing_playable` when the player stops
    /// because nothing in the queue can play. Never with the player's lock held.
    fn flush_skips(&self, nothing_playable: bool) {
        let Some(run) = self.lock().skip_run.take() else { return };
        let message = if nothing_playable {
            tr("Nothing in the queue can be played", "У черзі немає доступних треків", "В очереди нет доступных треков").to_owned()
        } else if run.count == 1 {
            let (title, label) = (run.title, run.label);
            trf!("Skipped «{title}»: {label}", "Пропущено «{title}»: {label}", "Пропущен «{title}»: {label}")
        } else {
            let n = run.count;
            trf!(
                "Skipped {n} unavailable tracks",
                "Пропущено недоступних треків: {n}",
                "Пропущено недоступных треков: {n}"
            )
        };
        (self.sink)(PlayerEvent::Skipped { count: run.count, message });
    }

    /// YouTube refuses `id` for good (a provider that resolves ahead found out, or an open
    /// failed): stores the mark, tells the lists, and lines up the successor again if `id` was
    /// near the front. Nothing happens for a track that has audio here or no library row.
    pub fn note_unplayable(&self, id: &TrackId, u: Unplayable) {
        let (id2, u2) = (id.clone(), u.clone());
        let written = self.db.write(move |t| unplayable::mark(t, &id2, &u2, repo::now_ms())).unwrap_or(false);
        if !written {
            return;
        }
        (self.sink)(PlayerEvent::Unplayable { track_id: id.clone(), unplayable: Some(u) });
        let near_front = {
            let mut inner = self.lock();
            let lined = inner.pending_next.as_ref() == Some(id);
            if lined {
                inner.pending_next = None;
            }
            if inner.next_request.as_ref() == Some(id) {
                inner.next_request = None;
            }
            // In a room nothing is passed over, so it stays the next one: not asked for again
            // until it is due.
            if inner.guide.is_some() && inner.queue.peek_next(true).is_some_and(|i| &i.track_id == id) {
                inner.failed_next = Some(id.clone());
            }
            inner.preview.is_none()
                && (lined || inner.queue.upcoming(prefetch::RESOLVE_AHEAD).any(|i| &i.track_id == id))
        };
        if near_front {
            // The engine may hold the marked track as its successor: drop it before choosing again.
            self.engine.set_next(None);
            self.refresh_next();
        }
    }

    /// The track started playing: a mark it had is stale.
    fn clear_mark(&self, id: &TrackId) {
        if self.marked_among(std::slice::from_ref(id)).is_empty() {
            return;
        }
        let id2 = id.clone();
        if self.db.write(move |t| unplayable::clear(t, &id2)).unwrap_or(false) {
            (self.sink)(PlayerEvent::Unplayable { track_id: id.clone(), unplayable: None });
        }
    }

    /// Tells the provider which remote tracks come next.
    fn prefetch(&self) {
        let Some(streams) = &self.streams else { return };
        let (current, window) = {
            let inner = self.lock();
            // A preview is not part of the queue; the provider would drop the work of what the
            // host prepares for it as "outside the window".
            if inner.preview.is_some() {
                return;
            }
            (inner.state.track_id.clone(), prefetch::window(&inner.queue))
        };
        let blocked = self.marked_among(&window);
        let upcoming = prefetch::upcoming_remote(window, |id| self.has_audio(id), |id| blocked.contains(id));
        {
            let mut inner = self.lock();
            let call = (current, upcoming);
            if inner.last_prefetch.as_ref() == Some(&call) {
                return;
            }
            inner.last_prefetch = Some(call.clone());
            drop(inner);
            streams.prefetch(call.0.as_ref(), &call.1);
        }
    }

    fn announce(&self, track: Track) {
        let palette = track
            .album
            .as_ref()
            .and_then(|a| self.db.read(|c| repo::album(c, &a.id)).ok().flatten())
            .map(|a| a.palette)
            .unwrap_or_default();
        (self.sink)(PlayerEvent::TrackChanged { track, palette });
    }

    /// Starts the current queue item, skipping forward over tracks that cannot play.
    /// Callers moved the queue's current item (or replaced the queue), so the queue snapshot
    /// is saved here.
    fn start_current(&self, start_ms: u64) {
        {
            let mut inner = self.lock();
            inner.queue_dirty = true;
            // Playing a queue item is something else starting: a preview ends.
            inner.preview = None;
        }
        for _ in 0..=MAX_SKIPS {
            let Some(id) = self.lock().queue.current().map(|i| i.track_id.clone()) else {
                self.save_snapshot(false);
                return;
            };
            if self.load_track(&id, start_ms, true) {
                self.save_snapshot(false);
                return;
            }
            if !self.advance_playable(false) {
                // The last item cannot play and nothing playable follows it.
                self.queue_ran_out(false);
                return;
            }
        }
        self.stop_idle();
    }

    /// The queue has nothing left to play (the last track ended, or could not be played).
    /// While autoplay's radio is still on its way the player waits for it in `Loading` instead
    /// of going `Idle`: the phone's foreground service stops on `Idle`, and with the screen off
    /// it would not be there when the page lands. Otherwise it ends as it always did.
    /// `natural`: the last track played to its end (the engine is already silent).
    fn queue_ran_out(&self, natural: bool) {
        let waiting = {
            let mut inner = self.lock();
            inner.preview.is_none() && inner.autoplay.ran_out()
        };
        if waiting {
            if !natural {
                self.engine.stop();
            }
            let mut inner = self.lock();
            inner.set_status(Status::Loading);
            self.emit_state(&mut inner);
            drop(inner);
            self.save_snapshot(false);
        } else if natural {
            let mut inner = self.lock();
            inner.set_status(Status::Idle);
            inner.set_position(0);
            inner.keep_live_rejoin();
            self.emit_state(&mut inner);
            drop(inner);
            self.save_snapshot(true);
            self.flush_skips(true);
        } else {
            self.stop_idle();
        }
    }

    fn stop_idle(&self) {
        self.engine.stop();
        let mut inner = self.lock();
        inner.set_status(Status::Idle);
        inner.keep_live_rejoin();
        self.emit_state(&mut inner);
        drop(inner);
        self.save_snapshot(true);
        // Stopping with a run of skips open: nothing in the queue could be played.
        self.flush_skips(true);
    }

    // ---------- commands ----------

    pub fn play_tracks(&self, ids: Vec<TrackId>, start: usize, context: QueueContext) {
        if ids.is_empty() {
            return;
        }
        if self.is_guided() {
            let from = start.min(ids.len() - 1);
            self.gated(UserAction::PlayTracks(ids[from..].to_vec()));
            return;
        }
        // A pick by the user is tried even if marked; what was skipped before is reported first.
        self.flush_skips(false);
        {
            let mut inner = self.lock();
            inner.queue.set(ids, start, context);
            inner.skips = 0;
            inner.mix = None;
            inner.autoplay.reset();
            inner.queue_dirty = true;
        }
        (self.sink)(PlayerEvent::QueueChanged);
        self.start_current(0);
        self.save_snapshot(false);
    }

    // ---------- mixes ----------

    /// Replaces the queue with a mix's first page. A seed that is already the current track
    /// keeps playing without a restart.
    pub fn start_mix(&self, seed: TrackId, page: MixPage) {
        self.start_mix_from(seed, page, None);
    }

    /// [`Player::start_mix`] that remembers what started the mix (a Home mix card's playlist id).
    pub fn start_mix_from(&self, seed: TrackId, page: MixPage, source: Option<String>) {
        let (session, tracks) = MixSession::start_from(seed.clone(), page, source);
        if self.is_guided() {
            self.gated(UserAction::PlayTracks(tracks));
            return;
        }
        self.flush_skips(false);
        let keep_playing = {
            let mut inner = self.lock();
            // A preview of the seed is a fragment, not the queue's item: start it properly.
            let was_previewing = inner.preview.take().is_some();
            let keep = !was_previewing
                && inner.state.track_id.as_ref() == Some(&seed)
                && matches!(inner.state.status, Status::Playing | Status::Buffering | Status::Loading);
            inner.queue.set(tracks, 0, QueueContext::Mix(seed));
            inner.skips = 0;
            inner.mix = Some(session);
            inner.autoplay.reset();
            inner.queue_dirty = true;
            keep
        };
        (self.sink)(PlayerEvent::QueueChanged);
        if keep_playing {
            self.refresh_next();
        } else {
            self.start_current(0);
        }
        self.save_snapshot(false);
    }

    /// Plays `seeds` at once as a queue of their own, while the mix built from them is still
    /// being fetched ([`Player::start_blend`] swaps it in). The context is `Mix(seeds[0])`
    /// like a mix's, but no mix session runs yet.
    pub fn play_seeds(&self, seeds: Vec<TrackId>) {
        let Some(first) = seeds.first().cloned() else { return };
        self.play_tracks(seeds, 0, QueueContext::Mix(first));
    }

    /// Replaces the queue with `seeds` followed by the blend's first page, and starts the mix
    /// session. The track that plays now stays at its place without a restart when it is one
    /// of the seeds (the user may have moved on to seed 2 meanwhile); otherwise the queue
    /// starts at the first seed. Tracks the user queued with «Играть далее» / «В очередь» in
    /// the meantime go right after the current track, ahead of the other seeds and the page.
    /// One seed is exactly [`Player::start_mix`]. `page`'s first radio belongs to `seeds[0]`.
    pub fn start_blend(&self, seeds: Vec<TrackId>, page: MixPage) {
        // The seeds were handed over by `play_seeds`; a room has no mix of a guest's.
        if self.is_guided() {
            return;
        }
        if let [seed] = seeds.as_slice() {
            self.start_mix(seed.clone(), page);
            return;
        }
        let Some((session, tracks)) = MixSession::start_seeds(seeds.clone(), page, None) else { return };
        self.flush_skips(false);
        let keep_playing = {
            let mut inner = self.lock();
            let was_previewing = inner.preview.take().is_some();
            let playing = is_active(inner.state.status) && !was_previewing;
            // The seeds come first in `tracks`, so the first match is the seed itself.
            let at = inner
                .state
                .track_id
                .as_ref()
                .filter(|id| playing && seeds.contains(id))
                .and_then(|id| tracks.iter().position(|t| t == id));
            let after = inner.queue.current_index().map_or(0, |c| c + 1);
            let user: Vec<TrackId> = inner.queue.items()[after..]
                .iter()
                .filter(|i| i.origin == Origin::User)
                .map(|i| i.track_id.clone())
                .collect();
            inner.queue.set(tracks, at.unwrap_or(0), QueueContext::Mix(seeds[0].clone()));
            if !user.is_empty() {
                inner.queue.play_next(user);
            }
            inner.skips = 0;
            inner.mix = Some(session);
            inner.autoplay.reset();
            inner.queue_dirty = true;
            at.is_some()
        };
        (self.sink)(PlayerEvent::QueueChanged);
        if keep_playing {
            self.refresh_next();
        } else {
            self.start_current(0);
        }
        self.save_snapshot(false);
    }

    /// Tracks after the current one.
    pub fn remaining(&self) -> usize {
        self.lock().queue.remaining()
    }

    /// The current track and the tracks already in the queue, for an offline continuation.
    pub fn queued_ids(&self) -> Vec<TrackId> {
        self.lock().queue.items().iter().map(|i| i.track_id.clone()).collect()
    }

    pub fn mix(&self) -> Option<MixSession> {
        self.lock().mix.clone()
    }

    /// The continuation to fetch when the mix is running low.
    pub fn mix_begin_more(&self) -> Option<MoreRequest> {
        let mut inner = self.lock();
        // The queue is set aside while a preview plays; what it needs is not low.
        if inner.preview.is_some() {
            return None;
        }
        let remaining = inner.queue.remaining();
        inner.mix.as_mut()?.begin_more(remaining)
    }

    /// Takes the blended page of a [`MoreRequest`] and appends what is new to the queue.
    pub fn mix_accept_more(&self, generation: u64, page: MorePage) {
        let added = match self.lock().mix.as_mut() {
            Some(mix) => mix.accept_more(generation, page),
            None => return,
        };
        if !added.is_empty() {
            self.edit_with(false, |q| q.append_mix(added));
        }
    }

    pub fn mix_more_failed(&self, generation: u64) {
        let mut inner = self.lock();
        if let Some(mix) = inner.mix.as_mut() {
            mix.more_failed(generation);
            inner.queue_dirty = true;
        }
    }

    /// Marks a chip selected; returns the seed, the chip and the generation its page belongs to.
    pub fn mix_select_chip(&self, chip_id: &str) -> Option<(TrackId, crate::mix::MixChip, u64)> {
        let picked = {
            let mut inner = self.lock();
            let mix = inner.mix.as_mut()?;
            let generation = mix.select_chip(chip_id)?;
            let picked = (mix.seed.clone(), mix.chip(chip_id)?.clone(), generation);
            inner.queue_dirty = true;
            picked
        };
        (self.sink)(PlayerEvent::QueueChanged);
        Some(picked)
    }

    /// Replaces what is ahead in the mix with the chip's page; the current track plays on.
    pub fn mix_accept_chip(&self, generation: u64, page: MixPage) {
        let added = {
            let mut inner = self.lock();
            let cur = inner.queue.current_index().unwrap_or(0);
            // Everything `replace_upcoming_mix` keeps stays out of the chip's page: the played
            // items and the current one, and also the user's and the album's items ahead.
            let kept: Vec<TrackId> = inner
                .queue
                .items()
                .iter()
                .enumerate()
                .filter(|(i, item)| *i <= cur || item.origin != Origin::Mix)
                .map(|(_, item)| item.track_id.clone())
                .collect();
            match inner.mix.as_mut() {
                Some(mix) if mix.generation() == generation => mix.accept_chip(generation, &kept, page),
                _ => return,
            }
        };
        self.edit_with(false, |q| q.replace_upcoming_mix(added));
    }

    // ---------- autoplay (spec 013) ----------

    /// Takes the page of an [`PlayerEvent::AutoplayDue`] request: its tracks (minus every id the
    /// queue already holds) go after the queue as `Origin::Mix` items and a one-seed mix session
    /// feeds them from then on; the queue's context stays as it was. A page for an older queue
    /// (or one that was dismissed) is dropped. A page with nothing new is a failure: the queue
    /// ends as it would have. When the queue had already run out and the player waited for this
    /// page, the first new track starts now (loaded paused if the owner paused meanwhile).
    pub fn autoplay_accept(&self, generation: u64, page: MixPage) {
        enum Then {
            Nothing,
            Idle,
            Play,
            LoadPaused,
        }
        let mut moved_on = false;
        let then = {
            let mut inner = self.lock();
            let Some(seed) = inner.autoplay.seed().filter(|_| inner.autoplay.accepts(generation)).cloned() else {
                return;
            };
            let queued: Vec<TrackId> = inner.queue.items().iter().map(|i| i.track_id.clone()).collect();
            let (session, tracks) = MixSession::continue_from(seed, page, &queued);
            if tracks.is_empty() {
                inner.autoplay.failed(generation, false);
                if inner.autoplay.take_waiting() && inner.state.status == Status::Loading {
                    Then::Idle
                } else {
                    Then::Nothing
                }
            } else {
                inner.mix = Some(session);
                inner.autoplay.appended();
                let waiting = inner.autoplay.take_waiting();
                let status = inner.state.status;
                if waiting && matches!(status, Status::Loading | Status::Paused) {
                    // The queue ran out: append and move on in one step, so nothing lines up
                    // a successor for a track that has already ended.
                    inner.queue.append_mix(tracks);
                    inner.queue_dirty = true;
                    moved_on = true;
                    if status == Status::Loading { Then::Play } else { Then::LoadPaused }
                } else {
                    drop(inner);
                    self.edit_with(false, |q| q.append_mix(tracks));
                    return;
                }
            }
        };
        // Radio tracks YouTube is known to refuse are passed over like any others.
        let then = match then {
            Then::Play | Then::LoadPaused if moved_on && !self.advance_playable(false) => Then::Idle,
            other => other,
        };
        match then {
            Then::Nothing => {}
            Then::Idle => self.stop_idle(),
            Then::Play => {
                (self.sink)(PlayerEvent::QueueChanged);
                self.start_current(0);
            }
            Then::LoadPaused => {
                (self.sink)(PlayerEvent::QueueChanged);
                let id = self.lock().queue.current().map(|i| i.track_id.clone());
                if let Some(id) = id {
                    self.load_track(&id, 0, false);
                    self.refresh_next();
                }
                self.save_snapshot(false);
            }
        }
    }

    /// The fetch for `generation` gave nothing. `network`: the connection was down, so one retry
    /// is allowed when it comes back ([`Player::autoplay_retry`]). Never an error to show: the
    /// queue just ends as it would have, now at once if the player was waiting at its end.
    pub fn autoplay_failed(&self, generation: u64, network: bool) {
        let idle = {
            let mut inner = self.lock();
            if !inner.autoplay.failed(generation, network) {
                return;
            }
            inner.autoplay.take_waiting() && inner.state.status == Status::Loading
        };
        if idle {
            self.stop_idle();
        }
    }

    /// The network is back: asks for autoplay's radio again if it failed for lack of it and is
    /// still wanted (once per queue).
    pub fn autoplay_retry(&self) {
        let request = {
            let mut inner = self.lock();
            if inner.preview.is_some() || inner.guide.is_some() {
                return;
            }
            let facts = inner.autoplay_facts(&self.db);
            inner.autoplay.retry(&facts)
        };
        if let Some(request) = request {
            (self.sink)(PlayerEvent::AutoplayDue(request));
        }
    }

    /// The owner cleared the queue: no autoplay for it, and a page still on its way is dropped.
    /// Does nothing while a mix item plays (the queue is a mix then, «Clear» keeps it feeding).
    pub fn autoplay_dismiss(&self) {
        let idle = {
            let mut inner = self.lock();
            if inner.queue.current().is_some_and(|i| i.origin == Origin::Mix) {
                return;
            }
            if inner.autoplay.phase() == &Phase::Active {
                inner.mix = None;
            }
            // Waiting at the end for a page that will now be dropped: nothing more is coming.
            let waiting = inner.autoplay.take_waiting() && inner.state.status == Status::Loading;
            inner.autoplay.dismiss();
            waiting
        };
        if idle {
            self.stop_idle();
        }
    }

    pub fn toggle(&self) {
        if self.gated(UserAction::Toggle) {
            return;
        }
        let (status, has_track) = {
            let inner = self.lock();
            (inner.state.status, inner.queue.current().is_some() || inner.preview.is_some())
        };
        match status {
            Status::Playing | Status::Buffering | Status::Loading => self.pause(),
            _ if has_track => self.play(),
            _ => {}
        }
    }

    pub fn play(&self) {
        if !self.gated(UserAction::Play) {
            self.play_now();
        }
    }

    fn play_now(&self) {
        let deferred = self.lock().deferred.take();
        if let Some((id, at)) = deferred {
            self.load_track(&id, at, true);
            // A restored queue that waited paused on its last tracks is listened to now.
            self.check_autoplay();
            return;
        }
        {
            let mut inner = self.lock();
            // In a room: paused while its stream was on the way, which goes on from there.
            if inner.guide.is_some() && inner.opening != 0 && inner.opening == inner.load_seq {
                inner.opening_plays = true;
                if inner.state.status != Status::Loading {
                    inner.set_status(Status::Loading);
                    self.emit_state(&mut inner);
                }
                return;
            }
        }
        self.engine.play();
        let mut inner = self.lock();
        // The engine put its fader back to full on this Play (when it was paused).
        let was_playing = matches!(inner.state.status, Status::Playing | Status::Buffering | Status::Loading);
        let refade = if was_playing { None } else { inner.sleep.on_play(now_ms()) };
        if let Some(SleepAction::Refade { ms }) = refade {
            self.engine.set_fader(0.0, ms);
            inner.state.sleep = inner.sleep.view();
            self.emit_state(&mut inner);
        }
        if inner.state.status != Status::Playing {
            inner.set_status(Status::Playing);
            self.emit_state(&mut inner);
        }
        drop(inner);
        self.check_autoplay();
    }

    pub fn pause(&self) {
        if !self.gated(UserAction::Pause) {
            self.pause_now();
        }
    }

    fn pause_now(&self) {
        let mut inner = self.lock();
        inner.stops += 1;
        // In a room (guided, or muted for a call) a track that is still opening must not start by
        // itself once it is there. A guest's is fetched all the same and waits (bug room-stutter:
        // dropped, it was fetched anew after every pause of the room); a host's is dropped and
        // opened again by the next Play.
        // The status may already read «paused», by the engine's word about the track left.
        let asked = inner.opening != 0 && inner.opening == inner.load_seq;
        let guided = inner.guide.is_some();
        if guided && !inner.state.live {
            inner.opening_plays = false;
            inner.autoplay.clear_waiting();
        }
        let opening = inner.muted && !guided && (inner.state.status == Status::Loading || asked);
        if opening {
            inner.autoplay.clear_waiting();
        }
        match inner.state.track_id.clone().filter(|_| inner.state.live || opening) {
            // A broadcast is not held where it was: it stops, and Play joins the live edge.
            Some(id) => {
                let at = inner.kept_position();
                // A stream answer still on its way must not start it.
                inner.load_seq += 1;
                inner.next_request = None;
                inner.pending_next = None;
                self.engine.stop();
                inner.set_status(Status::Paused);
                inner.set_position(at);
                inner.deferred = Some((id, at));
            }
            None => {
                self.engine.pause();
                inner.set_status(Status::Paused);
            }
        }
        self.emit_state(&mut inner);
        drop(inner);
        self.save_snapshot(true);
    }

    pub fn next(&self) {
        if self.gated(UserAction::Next) {
            return;
        }
        if self.is_previewing() {
            return;
        }
        self.record_end(false);
        let moved = self.advance_playable(false);
        if moved {
            (self.sink)(PlayerEvent::QueueChanged);
            self.start_current(0);
        }
    }

    /// Previous track in the queue. Never restarts the current one; with nothing before
    /// it (and repeat off) it does nothing.
    pub fn prev(&self) {
        if self.gated(UserAction::Prev) {
            return;
        }
        if self.is_previewing() {
            return;
        }
        let moved = self.pass_back().is_some_and(|pass| self.take_pass(pass));
        if moved {
            (self.sink)(PlayerEvent::QueueChanged);
            self.start_current(0);
        }
    }

    /// Nothing while a live broadcast plays: there is nowhere to go in it.
    pub fn seek(&self, ms: u64) {
        if !self.gated(UserAction::Seek(ms)) {
            self.seek_now(ms);
        }
    }

    fn seek_now(&self, ms: u64) {
        if self.lock().state.live {
            return;
        }
        self.engine.seek(ms);
        let mut inner = self.lock();
        if ms > inner.live_position() + 5_000 {
            inner.seeked_forward = true;
        }
        if let Some(id) = inner.state.track_id.clone() {
            inner.listens.seek(id.as_str(), ms);
        }
        inner.set_position(ms);
        inner.asked_ms = Some(ms);
        inner.position_dirty = true;
        self.emit_state(&mut inner);
    }

    /// Plays on without sound, apart from the volume and the sleep fader, or with sound again.
    /// Never saved. Muted time is not listening: the play in progress is closed on muting and
    /// nothing is counted until the sound is back.
    pub fn set_muted(&self, muted: bool) {
        if self.lock().muted == muted {
            return;
        }
        // The engine first when muting, so that the books are never ahead of the sound.
        self.engine.set_muted(muted);
        if muted {
            let (active, id, pos) = {
                let inner = self.lock();
                (is_active(inner.state.status), inner.state.track_id.clone(), inner.live_position())
            };
            if active {
                self.record_end(false);
            }
            let done = {
                let mut inner = self.lock();
                inner.muted = true;
                inner.counted = id.clone().filter(|_| active && pos > 30_000);
                inner.unlisted = id.filter(|t| inner.listens.is_open(t.as_str()));
                inner.listens.finish()
            };
            self.log_listens(done);
        } else {
            let closed = {
                let mut inner = self.lock();
                inner.muted = false;
                let unlisted = inner.unlisted.take();
                match unlisted.filter(|t| inner.state.track_id.as_ref() == Some(t) && inner.preview.is_none()) {
                    Some(id) => {
                        // What passed unheard makes this play a partial one.
                        inner.seeked_forward = true;
                        let at = inner.live_position();
                        inner.listens.start(id, at, now_ms() as i64)
                    }
                    None => Vec::new(),
                }
            };
            self.log_listens(closed);
        }
    }

    pub fn is_muted(&self) -> bool {
        self.lock().muted
    }

    /// Goes up each time the music is told to stop by the user or the sleep timer (which may
    /// find it stopped already): whoever holds the player for a while asks whether it was.
    pub fn stops(&self) -> u64 {
        self.lock().stops
    }

    /// A track was asked for and its stream is not here yet; it starts when it comes. The status
    /// does not always say so: the end of the track before may still show «paused».
    pub fn is_opening(&self) -> bool {
        let inner = self.lock();
        inner.opening != 0 && inner.opening == inner.load_seq
    }

    pub fn set_volume(&self, v: f32) {
        let v = v.clamp(0.0, 1.0);
        self.engine.set_volume(v);
        let mut inner = self.lock();
        inner.state.volume = v;
        inner.position_dirty = true;
        self.emit_state(&mut inner);
        drop(inner);
        self.save_snapshot(false);
    }

    /// Crossfade length for automatic transitions; 0 keeps playback gapless.
    pub fn set_crossfade(&self, ms: u32) {
        let plain = {
            let mut inner = self.lock();
            inner.crossfade_ms = ms;
            inner.plain
        };
        self.engine.set_crossfade(if plain { 0 } else { ms });
        self.refresh_next();
    }

    /// The equalizer's settings ([`Engine::set_eq`]).
    pub fn set_eq(&self, config: EqConfig) {
        self.engine.set_eq(config);
    }

    /// «Compare» ([`Engine::set_eq_compare`]).
    pub fn set_eq_compare(&self, on: bool) {
        self.engine.set_eq_compare(on);
    }

    /// Where the spectrum goes ([`Engine::set_spectrum`]).
    pub fn set_spectrum(&self, sink: Option<SpectrumSink>) {
        self.engine.set_spectrum(sink);
    }

    pub fn set_repeat(&self, r: Repeat) {
        if self.gated(UserAction::Other) {
            return;
        }
        let mut inner = self.lock();
        inner.queue.set_repeat(r);
        inner.state.repeat = r;
        inner.queue_dirty = true;
        self.emit_state(&mut inner);
        drop(inner);
        self.refresh_next();
        self.save_snapshot(false);
        // Repeat switched off on the last tracks makes autoplay due at once.
        self.check_autoplay();
    }

    pub fn set_shuffle(&self, on: bool) {
        if self.gated(UserAction::Other) {
            return;
        }
        let mut inner = self.lock();
        inner.queue.set_shuffle(on);
        inner.state.shuffle = on;
        inner.queue_dirty = true;
        self.emit_state(&mut inner);
        drop(inner);
        (self.sink)(PlayerEvent::QueueChanged);
        self.refresh_next();
        self.save_snapshot(false);
        // Shuffle moves the last track, and so the seed.
        self.check_autoplay();
    }

    /// Switches autoplay on or off (the «Автопродолжение» setting). Off by default in the
    /// core: a host that never turns it on sees no change. Turning it on near the end of a
    /// queue asks for the radio at once.
    pub fn set_autoplay(&self, on: bool) {
        self.lock().autoplay.set_enabled(on);
        self.check_autoplay();
    }

    /// Asks the shell for autoplay's radio when it is due; once per queue (the phase is the
    /// guard). Never during a preview: the queue is set aside then and nobody listens to it.
    fn check_autoplay(&self) {
        let request = {
            let mut inner = self.lock();
            if inner.preview.is_some() || inner.guide.is_some() {
                return;
            }
            let facts = inner.autoplay_facts(&self.db);
            inner.autoplay.begin(&facts)
        };
        if let Some(request) = request {
            (self.sink)(PlayerEvent::AutoplayDue(request));
        }
    }

    /// Runs a queue edit, then re-lines up the gapless successor.
    pub fn edit_queue<R>(&self, f: impl FnOnce(&mut Queue) -> R) -> R {
        self.edit_with(true, f)
    }

    /// [`Player::edit_queue`]; `by_owner` says the edit is the owner's, not a mix feeding the
    /// queue (a chip page that turned out empty must not dismiss autoplay).
    fn edit_with<R>(&self, by_owner: bool, f: impl FnOnce(&mut Queue) -> R) -> R {
        let (r, before, after, playing) = {
            let mut inner = self.lock();
            let before = inner.queue.current().map(|i| i.uid);
            let r = f(&mut inner.queue);
            inner.queue_dirty = true;
            // The owner took the whole mix part out while an album track plays: no autoplay
            // for this queue, and the session stops feeding (`top_up` would refill it).
            if by_owner
                && inner.autoplay.phase() == &Phase::Active
                && !matches!(inner.queue.context(), QueueContext::Mix(_))
                && inner.queue.current().is_some_and(|i| i.origin != Origin::Mix)
                && inner.queue.mix_items_ahead() == 0
            {
                inner.mix = None;
                inner.autoplay.dismiss();
            }
            let after = inner.queue.current().map(|i| (i.uid, i.track_id.clone()));
            (r, before, after, matches!(inner.state.status, Status::Playing | Status::Buffering | Status::Loading))
        };
        (self.sink)(PlayerEvent::QueueChanged);
        match (before, after) {
            (None, Some(_)) => self.start_current(0),
            // The current item itself was removed: what is current now has to be loaded,
            // or the old track would go on playing under the new one's name.
            (Some(was), Some((now, id))) if was != now => {
                self.record_end(false);
                self.lock().preview = None;
                if playing {
                    self.start_current(0);
                } else {
                    self.load_track(&id, 0, false);
                }
            }
            (Some(_), None) => {
                self.record_end(false);
                self.lock().preview = None;
                self.stop_idle();
            }
            _ => self.refresh_next(),
        }
        self.save_snapshot(false);
        self.check_autoplay();
        r
    }

    pub fn jump(&self, uid: u64) {
        if self.gated(UserAction::Jump(uid)) {
            return;
        }
        self.record_end(false);
        // The item the user picks is tried even if marked.
        self.flush_skips(false);
        let ok = self.lock().queue.jump(uid).is_some();
        if ok {
            (self.sink)(PlayerEvent::QueueChanged);
            self.start_current(0);
        }
    }

    pub fn queue_view(&self) -> QueueView {
        // The query runs without the lock, so engine events are not held up behind it.
        let ids: Vec<TrackId> = self.lock().queue.items().iter().map(|i| i.track_id.clone()).collect();
        let tracks = self.db.read(|c| repo::tracks_by_ids(c, &ids)).unwrap_or_default();
        let by_id: std::collections::HashMap<&str, &Track> =
            tracks.iter().map(|t| (t.id.as_str(), t)).collect();
        let live = self.db.read(|c| live::live_among(c, &ids)).unwrap_or_default();
        // Items added meanwhile have no row here and are left out until the next refresh.
        let inner = self.lock();
        let items = inner
            .queue
            .items()
            .iter()
            .filter_map(|i| {
                by_id.get(i.track_id.as_str()).map(|t| QueueEntry {
                    uid: i.uid,
                    origin: i.origin,
                    track: (*t).clone(),
                    live: live.contains(&i.track_id),
                })
            })
            .collect();
        QueueView {
            items,
            current: inner.queue.current_index().map(|i| i as u32),
            context: inner.queue.context().clone(),
            chips: inner.mix.as_ref().map(MixSession::chips),
            mix_source: inner.mix.as_ref().and_then(|m| m.source().map(str::to_owned)),
            mix_seed_count: inner.mix.as_ref().map(|m| m.seeds().len() as u32),
            autoplay_seed: inner
                .mix
                .as_ref()
                .filter(|_| !matches!(inner.queue.context(), QueueContext::Mix(_)))
                .map(|m| m.seed.clone()),
        }
    }

    /// Tells the engine what follows the current track (or that nothing does). A remote
    /// successor is lined up once its stream opens.
    fn refresh_next(&self) {
        if self.lock().preview.is_some() {
            // Nothing follows a fragment: the queue's next track must not start under it.
            let mut inner = self.lock();
            inner.pending_next = None;
            inner.next_request = None;
            drop(inner);
            self.engine.set_next(None);
            return;
        }
        // Marked tracks are passed over: the successor is the next one that can play.
        let target = self.pass_next(true).map(|p| p.track_id);
        let next = {
            let inner = self.lock();
            let next = target.filter(|id| inner.failed_next.as_ref() != Some(id));
            successor_for(inner.sleep.blocks_successor(), next)
        };
        let mut src = None;
        if let Some(id) = &next {
            match self.source(id) {
                Ok(s) => src = Some(s),
                Err(e) if e.kind == ErrorKind::NotFound && self.streams.is_some() => {
                    self.request_next(id);
                    self.prefetch();
                    return;
                }
                Err(_) => {}
            }
        }
        // Consecutive tracks of one album stay gapless even with crossfade on.
        if let (Some(s), Some(next_id)) = (src.as_mut(), next.as_ref()) {
            let current = self.lock().state.track_id.clone();
            let same_album = current.is_some_and(|cur| {
                self.db
                    .read(|c| Ok((repo::track_album_id(c, &cur)?, repo::track_album_id(c, next_id)?)))
                    .is_ok_and(|(a, b)| a.is_some() && a == b)
            });
            s.crossfade = !same_album;
        }
        let mut inner = self.lock();
        // «Until end of track» or a fragment may have started while the source was looked up:
        // checked again under the lock that hands it over, or the track would play on.
        let src = successor_for(inner.sleep.blocks_successor() || inner.preview.is_some(), src);
        inner.pending_next = src.as_ref().and(next);
        inner.next_request = None;
        self.engine.set_next(src);
        drop(inner);
        self.prefetch();
    }

    /// Opens the stream of the remote successor and hands it to the engine if it is still next.
    fn request_next(&self, id: &TrackId) {
        let Some(streams) = &self.streams else { return };
        {
            let mut inner = self.lock();
            if inner.next_request.as_ref() == Some(id) || inner.pending_next.as_ref() == Some(id) {
                return;
            }
            inner.next_request = Some(id.clone());
            // Another successor is still lined up from before: it must not play in place of
            // this one, which may never be handed over (a broadcast).
            if inner.pending_next.take().is_some() {
                self.engine.set_next(None);
            }
        }
        let me = self.me.clone();
        let id2 = id.clone();
        streams.open(
            id,
            Box::new(move |res| {
                let Some(p) = me.upgrade() else { return };
                let mut src = match res {
                    // A broadcast is never lined up ahead: it is opened again once current.
                    Ok(src) if src.is_live() => {
                        let mut inner = p.lock();
                        if inner.next_request.as_ref() == Some(&id2) {
                            inner.next_request = None;
                        }
                        return;
                    }
                    Ok(src) => src,
                    // The successor is refused for good: marked now, so the one after it is lined up.
                    Err(OpenError { unplayable: Some(u), .. }) => return p.note_unplayable(&id2, u),
                    Err(_) => return,
                };
                let target = p.pass_next(true).map(|x| x.track_id);
                let mut inner = p.lock();
                let still_next = inner.next_request.as_ref() == Some(&id2)
                    && inner.preview.is_none()
                    && !inner.sleep.blocks_successor()
                    && target.as_ref() == Some(&id2);
                if !still_next {
                    return;
                }
                src.gain_db = p.track_gain(&id2);
                src.analysis = p.track_analysis(&id2);
                inner.next_request = None;
                inner.pending_next = Some(id2);
                p.engine.set_next(Some(src));
            }),
        );
    }

    // ---------- engine events ----------

    fn on_engine(&self, ev: EngineEvent) {
        match ev {
            EngineEvent::Started { id, duration_ms } => {
                let id = TrackId(id);
                // It plays, so whatever YouTube said about it earlier is stale.
                self.clear_mark(&id);
                if self.lock().preview.is_some() {
                    self.preview_started(id, duration_ms);
                    return;
                }
                // The gapless successor may be several items on: it passed over marked ones.
                let lined_up = self.lock().pending_next.as_ref() == Some(&id);
                let gapless_pass = if lined_up { self.pass_next(true) } else { None };
                let mut passed: Vec<TrackId> = Vec::new();
                let (advanced, closed) = {
                    let mut inner = self.lock();
                    inner.skips = 0;
                    inner.failed_next = None;
                    inner.autoplay.clear_waiting();
                    // `load` clears `pending_next`, so a match here can only be the
                    // gapless successor (including the same track under repeat-one).
                    let gapless = inner.pending_next.as_ref() == Some(&id);
                    if gapless {
                        match gapless_pass.filter(|p| p.track_id == id) {
                            Some(pass) if inner.queue.jump(pass.uid).is_some() => passed = pass.skipped,
                            _ => {
                                inner.queue.advance(true);
                            }
                        }
                        inner.pending_next = None;
                        inner.seeked_forward = false;
                        inner.queue_dirty = true;
                        // A broadcast is never lined up, so what follows is a finite track.
                        inner.state.live = false;
                        inner.live_ids.remove(&id);
                        inner.set_position(0);
                        inner.asked_ms = Some(0);
                    }
                    inner.state.track_id = Some(id.clone());
                    if duration_ms > 0 {
                        inner.state.duration_ms = duration_ms;
                    }
                    inner.set_status(Status::Playing);
                    self.emit_state(&mut inner);
                    let at = inner.state.position_ms;
                    let closed = if inner.muted {
                        inner.unlisted = Some(id.clone());
                        Vec::new()
                    } else {
                        inner.listens.start(id.clone(), at, now_ms() as i64)
                    };
                    (gapless, closed)
                };
                self.log_listens(closed);
                self.skip_run_add(&passed, None);
                self.flush_skips(false);
                if advanced {
                    if let Ok(Some(t)) = self.db.read(|c| repo::track(c, &id)) {
                        self.announce(t);
                    }
                    (self.sink)(PlayerEvent::QueueChanged);
                }
                self.refresh_next();
                self.save_snapshot(false);
                self.check_autoplay();
            }
            EngineEvent::Position { id, ms } => {
                if self.preview_position(&id, ms) {
                    return;
                }
                let mut inner = self.lock();
                inner.listens.position(&id, ms);
                if inner.state.track_id.as_ref().map(|t| t.as_str()) == Some(id.as_str()) {
                    inner.set_position(ms);
                    // The engine first repeats what it was asked for.
                    if inner.asked_ms.is_some_and(|asked| asked != ms) {
                        inner.asked_ms = None;
                    }
                    // The UI extrapolates while playing; this only corrects drift.
                    if inner.last_emit.elapsed() >= STATE_EVERY {
                        self.emit_state(&mut inner);
                    }
                }
                drop(inner);
                self.save_snapshot(false);
            }
            EngineEvent::StateChanged { playing } => {
                let mut inner = self.lock();
                // In a room «paused» means that somebody paused: a track that ran out or failed, or
                // the next one still opening, is not that.
                if !playing
                    && inner.guide.is_some()
                    && matches!(inner.state.status, Status::Idle | Status::Loading | Status::Error)
                {
                    return;
                }
                inner.set_status(if playing { Status::Playing } else { Status::Paused });
                self.emit_state(&mut inner);
            }
            EngineEvent::Buffering(on) => {
                let mut inner = self.lock();
                // The end of a wait that a stop or pause cut short (a broadcast paused while
                // joining) is no reason to say it plays.
                if !on && inner.state.status != Status::Buffering {
                    return;
                }
                inner.set_status(if on { Status::Buffering } else { Status::Playing });
                self.emit_state(&mut inner);
            }
            EngineEvent::NeedNext { .. } => self.refresh_next(),
            EngineEvent::Output { device, rate } => {
                (self.sink)(PlayerEvent::Output { device, rate });
            }
            EngineEvent::Ended { id, played_ms, completed } => {
                let id = TrackId(id);
                if self.lock().preview.is_some() {
                    self.preview_track_ended(&id, completed);
                    return;
                }
                // Marked tracks do not count as «something follows».
                let playable_ahead = self.pass_next(true).is_some();
                let (full, last, stalled, stop_on_next, listened, slept) = {
                    let mut inner = self.lock();
                    let listened = inner.listens.end(id.as_str(), Some(played_ms));
                    let dur = inner.state.duration_ms.max(1);
                    let full = !inner.seeked_forward && (completed || played_ms * 10 >= dur * 9);
                    let ahead = playable_ahead;
                    let current = inner.state.track_id.as_ref() == Some(&id);
                    let last = completed && inner.pending_next.is_none() && !ahead;
                    // «Until end of track»: the track ended by itself with nothing lined up.
                    let unqueued = inner.pending_next.is_none();
                    let stop = inner.sleep.on_track_end(completed, current && unqueued) == EndDecision::StopOnNext;
                    if stop {
                        inner.state.sleep = None;
                        inner.stops += 1;
                    }
                    // The successor was still resolving when this track ran out.
                    let stalled = !stop && completed && current && inner.pending_next.is_none() && ahead;
                    (full, last, stalled, stop && ahead, listened, stop)
                };
                self.count_play(&id, full);
                {
                    let mut inner = self.lock();
                    if inner.counted.as_ref() == Some(&id) {
                        inner.counted = None;
                    }
                }
                self.log_listens(listened.into_iter().collect());
                if stop_on_next {
                    self.stop_on_next();
                }
                if stalled {
                    self.advance_playable(true);
                    (self.sink)(PlayerEvent::QueueChanged);
                    self.start_current(0);
                }
                if last && slept {
                    // «Until end of track» on the last track: it stops here, no autoplay.
                    let mut inner = self.lock();
                    inner.set_status(Status::Idle);
                    inner.set_position(0);
                    self.emit_state(&mut inner);
                    drop(inner);
                    self.save_snapshot(true);
                } else if last {
                    self.note_marked_ahead();
                    self.queue_ran_out(true);
                }
            }
            EngineEvent::Error { id, message } => {
                tracing::warn!(%id, %message, "playback error");
                if self.preview_failed(&id, &message) {
                    return;
                }
                // The queued successor failed while the current track still plays: leave the
                // current one alone; the successor is retried (and skipped) when it is due.
                let target = self.pass_next(true).map(|p| p.track_id);
                let successor = {
                    let mut inner = self.lock();
                    let successor = is_successor_error(
                        &id,
                        inner.state.track_id.as_ref(),
                        inner.pending_next.as_ref(),
                        target.as_ref(),
                    );
                    if successor {
                        inner.pending_next = None;
                        inner.failed_next = Some(TrackId(id.clone()));
                    }
                    successor
                };
                if successor {
                    self.refresh_next();
                    return;
                }
                let listened = self.lock().listens.end(&id, None);
                self.log_listens(listened.into_iter().collect());
                if self.is_guided() {
                    self.guided_failed();
                    return;
                }
                (self.sink)(PlayerEvent::Error(trf!(
                    "Playback error: {message}",
                    "Помилка відтворення: {message}",
                    "Ошибка воспроизведения: {message}",
                )));
                // `ran_out`: nothing follows the failed track (not: too many failures in a row).
                let too_many = {
                    let mut inner = self.lock();
                    inner.skips += 1;
                    inner.skips > MAX_SKIPS
                };
                // Tracks YouTube is known to refuse are passed over on the way.
                let (skip, ran_out) = if too_many {
                    (false, false)
                } else {
                    let moved = self.advance_playable(false);
                    (moved, !moved)
                };
                if skip {
                    (self.sink)(PlayerEvent::QueueChanged);
                    self.start_current(0);
                } else if ran_out {
                    self.queue_ran_out(false);
                } else {
                    self.stop_idle();
                }
            }
        }
    }

    /// Counts the current track as played when the user leaves it early.
    fn record_end(&self, full: bool) {
        let (id, pos) = {
            let inner = self.lock();
            if inner.preview.is_some() {
                return;
            }
            (inner.state.track_id.clone(), inner.live_position())
        };
        if let Some(id) = id
            && pos > 30_000
        {
            self.count_play(&id, full);
        }
    }

    /// A broadcast is never counted: it has no end to complete (its listening time is logged).
    fn count_play(&self, id: &TrackId, full: bool) {
        {
            let inner = self.lock();
            if inner.preview.is_some() || inner.live_ids.contains(id) || inner.muted || inner.counted.as_ref() == Some(id)
            {
                return;
            }
        }
        let id2 = id.clone();
        if let Ok(full_plays) = self.db.write(move |t| repo::record_play(t, &id2, full)) {
            (self.sink)(PlayerEvent::Played { track_id: id.clone(), full, full_plays });
        }
    }

    /// Adds finished plays to the listening log.
    fn log_listens(&self, done: Vec<Listen>) {
        for l in done {
            let row = l.clone();
            match self.db.write(move |t| stats::record(t, &row.track_id, row.started_at, row.listened_ms)) {
                Ok(()) => (self.sink)(PlayerEvent::Listened(l)),
                Err(e) => tracing::warn!(error = %e, "logging a play failed"),
            }
        }
    }

    /// Logs the plays in progress; called when the app quits.
    pub fn finish_listens(&self) {
        let done = self.lock().listens.finish();
        self.log_listens(done);
    }

    /// Persists what changed: the queue snapshot when the queue or mix did, the position and
    /// volume every [`POSITION_SAVE_EVERY`] while playing, soon after a seek or volume change,
    /// and always with `force` (pause, stop, exit).
    pub fn save_snapshot(&self, force: bool) {
        let (snapshot, pos) = {
            let mut inner = self.lock();
            // A preview must not overwrite the saved queue or position, so a crash during it
            // brings the old queue back. `queue_dirty` stays set for after it.
            if inner.preview.is_some() || inner.guide.is_some() {
                return;
            }
            let position_ms = inner.kept_position();
            let snapshot = std::mem::take(&mut inner.queue_dirty).then(|| Snapshot {
                queue: inner.queue.clone(),
                position_ms,
                volume: inner.state.volume,
                mix: inner.mix.clone(),
            });
            let since = inner.last_position_save.elapsed();
            let playing = matches!(inner.state.status, Status::Playing | Status::Buffering);
            let due = force
                || snapshot.is_some()
                || (inner.position_dirty && since >= POSITION_SAVE_CHANGED)
                || (playing && since >= POSITION_SAVE_EVERY);
            let pos = due.then(|| {
                inner.last_position_save = Instant::now();
                inner.position_dirty = false;
                let current = inner.queue.current();
                PlaybackPos {
                    uid: current.map(|i| i.uid),
                    track_id: current.map(|i| i.track_id.clone()),
                    position_ms,
                    volume: inner.state.volume,
                }
            });
            (snapshot, pos)
        };
        if let Some(s) = snapshot
            && let Err(e) = settings::set(&self.db, SNAPSHOT_KEY, &s)
        {
            tracing::warn!(error = %e, "saving queue snapshot failed");
        }
        if let Some(p) = pos
            && let Err(e) = settings::set(&self.db, POSITION_KEY, &p)
        {
            tracing::warn!(error = %e, "saving playback position failed");
        }
    }

    // ---------- sleep timer ----------

    /// Arms the sleep timer, replacing a running one. «After N minutes» (1 to 720) fades the
    /// sound out over its last 30 seconds and pauses; «end of track» lets the playing track
    /// finish without blending into the next one and then stops on the next queue item.
    /// Pausing and playing by hand keep the timer; a restart, [`Player::shutdown`] and a
    /// hand-off end it. The new state goes out in `PlaybackState::sleep`.
    pub fn set_sleep(&self, req: SleepRequest) -> AppResult<SleepView> {
        let (view, restore, reline) = {
            let mut inner = self.lock();
            if req == SleepRequest::EndOfTrack && inner.state.live {
                return Err(err(
                    ErrorKind::Invalid,
                    tr("A live broadcast has no end", "Ефір не має кінця", "У эфира нет конца"),
                ));
            }
            let had_block = inner.sleep.blocks_successor();
            let has_track = inner.state.track_id.is_some();
            let (view, restore) = inner.sleep.arm(req, now_ms(), has_track)?;
            inner.state.sleep = Some(view);
            (view, restore, had_block != inner.sleep.blocks_successor())
        };
        if let Some(action) = restore {
            self.apply_sleep(action);
        }
        if reline {
            // Arming clears a lined-up successor; replacing «end of track» lines it up again.
            self.refresh_next();
        }
        {
            let mut inner = self.lock();
            self.emit_state(&mut inner);
        }
        self.sleep_wake.poke();
        Ok(view)
    }

    /// Turns the sleep timer off; a running fade comes back to full volume within a second.
    /// Nothing happens without a timer.
    pub fn cancel_sleep(&self) {
        let (had, restore, reline) = {
            let mut inner = self.lock();
            let had = inner.sleep.is_armed();
            let had_block = inner.sleep.blocks_successor();
            let restore = inner.sleep.cancel();
            inner.state.sleep = None;
            (had, restore, had_block)
        };
        if !had {
            return;
        }
        if let Some(action) = restore {
            self.apply_sleep(action);
        }
        if reline {
            self.refresh_next();
        }
        {
            let mut inner = self.lock();
            self.emit_state(&mut inner);
        }
        self.sleep_wake.poke();
    }

    /// The running sleep timer, if any (also in [`Player::state`]).
    pub fn sleep(&self) -> Option<SleepView> {
        self.lock().sleep.view()
    }

    /// One step of the `player-sleep` thread: ticks the timer, applies what it answers and
    /// returns how long to sleep (`None`: until poked).
    fn sleep_step(&self) -> Option<Duration> {
        let now = now_ms();
        let (actions, wait) = {
            let mut inner = self.lock();
            if !inner.sleep.is_armed() {
                return None;
            }
            let playing = matches!(inner.state.status, Status::Playing | Status::Buffering | Status::Loading);
            let actions = inner.sleep.tick(now, playing);
            if !actions.is_empty() {
                inner.state.sleep = inner.sleep.view();
            }
            (actions, inner.sleep.wait(now))
        };
        for action in actions {
            self.apply_sleep(action);
        }
        wait
    }

    /// Carries out a timer decision. The timer's own state (and `state.sleep`) is already
    /// updated by the caller.
    fn apply_sleep(&self, action: SleepAction) {
        match action {
            SleepAction::StartFade { ms } | SleepAction::Refade { ms } => {
                self.engine.set_fader(0.0, ms);
                let mut inner = self.lock();
                self.emit_state(&mut inner);
            }
            SleepAction::Restore => self.engine.set_fader(1.0, RESTORE_MS),
            // The fader stays down until the next Play puts it back, so the pause ramp never
            // blips at full volume. `pause` emits the state without a timer. In a room only this
            // member falls asleep, which the room reads from the state.
            SleepAction::Pause | SleepAction::PauseNow => self.pause_now(),
            SleepAction::Clear => {
                let mut inner = self.lock();
                inner.stops += 1;
                self.emit_state(&mut inner);
            }
        }
    }

    /// After a play from a pause: a running fade starts again from full over what is left.
    fn refade_after_play(&self) {
        let mut inner = self.lock();
        if let Some(SleepAction::Refade { ms }) = inner.sleep.on_play(now_ms()) {
            self.engine.set_fader(0.0, ms);
            inner.state.sleep = inner.sleep.view();
            self.emit_state(&mut inner);
        }
    }

    /// «Until end of track» fired and a queue item follows: move to it and wait there, paused
    /// at its start, so Play continues the queue. The timer is already cleared.
    fn stop_on_next(&self) {
        let moved = self.advance_playable(true);
        let next = {
            let mut inner = self.lock();
            inner.queue_dirty = true;
            moved.then(|| inner.queue.current().map(|i| i.track_id.clone())).flatten()
        };
        (self.sink)(PlayerEvent::QueueChanged);
        if let Some(id) = &next {
            self.load_track(id, 0, false);
        }
        let mut inner = self.lock();
        self.emit_state(&mut inner);
        drop(inner);
        self.save_snapshot(true);
        if next.is_some() {
            // The timer is gone, so the successor of the new current track can be lined up.
            self.refresh_next();
        }
    }

    // ---------- hand-off and release ----------

    /// The queue, live position, volume and mix, and whether it is playing: what a hand-off
    /// to the other app carries.
    pub fn snapshot(&self) -> (Snapshot, bool) {
        let inner = self.lock();
        // During a preview the queue that was set aside is what the user has.
        if let Some(p) = &inner.preview {
            return (p.stash.clone(), false);
        }
        if let Some(own) = Self::guide_stash(&inner) {
            return (own, false);
        }
        (inner.live_snapshot(), is_active(inner.state.status))
    }

    /// How long ago playback stopped: `None` while Playing, Buffering or Loading, and before
    /// anything played since the player started; else the time since the status left them.
    /// A duration, not a time, so it means the same on the other device.
    pub fn played_ago(&self) -> Option<Duration> {
        self.lock().played_ago()
    }

    /// [`Self::snapshot`] and [`Self::played_ago`] from one lock, so the three agree.
    pub fn carry_status(&self) -> (Snapshot, bool, Option<Duration>) {
        let inner = self.lock();
        if let Some(p) = &inner.preview {
            return (p.stash.clone(), false, inner.played_ago());
        }
        if let Some(own) = Self::guide_stash(&inner) {
            return (own, false, inner.played_ago());
        }
        (inner.live_snapshot(), is_active(inner.state.status), inner.played_ago())
    }

    /// Replaces the queue, mix, volume and position with a hand-off's and loads the current
    /// item there, playing when `play`. Without a current item the player goes idle.
    pub fn restore_snapshot(&self, snapshot: Snapshot, play: bool) {
        let (queue, position_ms, volume, mix) = restore(Some(snapshot), None);
        let current = queue.current().map(|i| i.track_id.clone());
        self.flush_skips(false);
        let left_room;
        {
            let mut inner = self.lock();
            inner.preview = None;
            left_room = inner.guide.take().is_some();
            inner.queue = queue;
            inner.mix = mix;
            inner.autoplay.reset();
            inner.skips = 0;
            inner.queue_dirty = true;
            inner.position_dirty = true;
            inner.state.volume = volume;
            inner.state.repeat = inner.queue.repeat();
            inner.state.shuffle = inner.queue.shuffle();
            inner.state.track_id = current.clone();
            // `load_track` sets it again for the restored item.
            inner.state.live = false;
            inner.set_status(if current.is_some() { Status::Paused } else { Status::Idle });
            inner.set_position(position_ms);
        }
        if left_room {
            self.set_plain_transitions(false);
        }
        self.engine.set_volume(volume);
        (self.sink)(PlayerEvent::QueueChanged);
        match current {
            Some(id) => {
                self.load_track(&id, position_ms, play);
            }
            None => {
                self.engine.stop();
                let mut inner = self.lock();
                self.emit_state(&mut inner);
            }
        }
        self.save_snapshot(true);
    }

    /// Stops and empties the player: no track, no queue, no mix, no sleep timer; the volume and
    /// the repeat mode stay. The next start of the app is empty too. Nothing while a room or a
    /// preview has the player.
    pub fn clear(&self) {
        if self.gated(UserAction::Other) || self.lock().preview.is_some() {
            return;
        }
        // The play ends here like with «next»: counted and logged.
        if is_active(self.lock().state.status) {
            self.record_end(false);
        }
        self.finish_listens();
        self.cancel_sleep();
        let empty = {
            let mut inner = self.lock();
            inner.stops += 1;
            // A stream still being opened is not wanted when it comes.
            inner.load_seq += 1;
            inner.deferred = None;
            inner.next_request = None;
            let mut queue = Queue::new();
            queue.set_repeat(inner.queue.repeat());
            Snapshot { queue, position_ms: 0, volume: inner.state.volume, mix: None }
        };
        self.restore_snapshot(empty, false);
    }

    // ---------- preview ----------

    /// Plays `id` from `from_ms` as a fragment outside the queue, until `until_ms` (the
    /// «discovery game» cards). The queue and what plays now are set aside, not changed;
    /// while a preview runs nothing is logged or saved (see [`Preview`]), and the player
    /// pauses itself at `until_ms` and sends [`PlayerEvent::PreviewEnded`]. A new preview
    /// while one runs replaces it and keeps the first stash. Returns the preview's
    /// generation, which its events carry.
    pub fn preview(&self, id: TrackId, from_ms: u64, until_ms: u64) -> u64 {
        self.begin_preview(id, from_ms, Some(until_ms))
    }

    fn begin_preview(&self, id: TrackId, from_ms: u64, until_ms: Option<u64>) -> u64 {
        if self.gated(UserAction::Other) {
            return self.lock().preview_generation;
        }
        let (entering, active) = {
            let inner = self.lock();
            (inner.preview.is_none(), is_active(inner.state.status))
        };
        if entering {
            // The real play ends here like with «next»: count and log it before logging goes off.
            if active {
                self.record_end(false);
            }
            let done = self.lock().listens.finish();
            self.log_listens(done);
        }
        let generation = {
            let mut inner = self.lock();
            inner.preview_generation += 1;
            let generation = inner.preview_generation;
            let stash = match inner.preview.take() {
                Some(old) => old.stash,
                None => inner.live_snapshot(),
            };
            inner.skips = 0;
            inner.preview = Some(Preview {
                stash,
                track: id.clone(),
                from_ms,
                fragment_until_ms: until_ms,
                until_ms,
                generation,
                started: false,
                ended: false,
            });
            generation
        };
        if !self.load_track(&id, from_ms, true) {
            // `load_track` already reported the error; make sure the old sound is not left running.
            self.engine.stop();
            let mut inner = self.lock();
            inner.set_status(Status::Paused);
            self.emit_state(&mut inner);
        }
        generation
    }

    /// Plays the preview's fragment again from its start. `None` without a preview.
    pub fn preview_replay(&self) -> Option<u64> {
        let (id, from_ms, until_ms) = {
            let inner = self.lock();
            let p = inner.preview.as_ref()?;
            (p.track.clone(), p.from_ms, p.fragment_until_ms)
        };
        // A reload, not a seek: its `Started` tells position reports of the new play from
        // late ones of the old, which could otherwise end it at once.
        Some(self.begin_preview(id, from_ms, until_ms))
    }

    /// Plays the previewed track from its start to its end: the fragment's end no longer
    /// stops it. `None` without a preview.
    pub fn preview_full(&self) -> Option<u64> {
        let generation = {
            let mut inner = self.lock();
            let p = inner.preview.as_mut()?;
            p.until_ms = None;
            // The track's own end reports again.
            p.ended = false;
            p.generation
        };
        self.seek(0);
        self.play();
        Some(generation)
    }

    /// Leaves preview mode. `Restore` puts the queue, current item and position back, paused;
    /// `Drop` forgets what was set aside and leaves the previewed track loaded and paused, for
    /// a caller that starts something else right away.
    pub fn end_preview(&self, how: EndPreview) {
        let Some(preview) = self.lock().preview.take() else { return };
        match how {
            EndPreview::Restore => {
                // The volume is the user's, even if they moved it during the preview.
                let mut stash = preview.stash;
                stash.volume = self.lock().state.volume;
                self.restore_snapshot(stash, false);
            }
            EndPreview::Drop => {
                self.engine.pause();
                let mut inner = self.lock();
                inner.set_status(Status::Paused);
                self.emit_state(&mut inner);
            }
        }
    }

    pub fn is_previewing(&self) -> bool {
        self.lock().preview.is_some()
    }

    /// The engine started the preview's track.
    fn preview_started(&self, id: TrackId, duration_ms: u64) {
        let mut inner = self.lock();
        let Some(p) = inner.preview.as_mut() else { return };
        if p.track != id {
            return;
        }
        p.started = true;
        inner.state.track_id = Some(id);
        if duration_ms > 0 {
            inner.state.duration_ms = duration_ms;
        }
        inner.set_status(Status::Playing);
        self.emit_state(&mut inner);
    }

    /// A position report while previewing; `true` when it was handled here (the player is
    /// previewing). The fragment ends once the report reaches `until`: paused, one event.
    fn preview_position(&self, id: &str, ms: u64) -> bool {
        let ended = {
            let mut inner = self.lock();
            let Some(p) = inner.preview.as_mut() else { return false };
            if p.track.as_str() != id || !p.started {
                return true;
            }
            let due = !p.ended && p.until_ms.is_some_and(|until| ms >= until);
            let ended = due.then(|| {
                p.ended = true;
                (p.track.clone(), p.generation)
            });
            inner.set_position(ms);
            if ended.is_some() {
                self.engine.pause();
                inner.set_status(Status::Paused);
                self.emit_state(&mut inner);
            } else if inner.last_emit.elapsed() >= STATE_EVERY {
                self.emit_state(&mut inner);
            }
            ended
        };
        if let Some((track_id, generation)) = ended {
            (self.sink)(PlayerEvent::PreviewEnded { track_id, generation });
        }
        true
    }

    /// The previewed track played to its own end (a short track, or the full play).
    fn preview_track_ended(&self, id: &TrackId, completed: bool) {
        let ended = {
            let mut inner = self.lock();
            let Some(p) = inner.preview.as_mut() else { return };
            // The end of what played before the preview, or a cut-off, is not the preview's.
            if &p.track != id || !completed {
                return;
            }
            let ended = (!p.ended).then(|| {
                p.ended = true;
                (p.track.clone(), p.generation)
            });
            inner.set_status(Status::Paused);
            self.emit_state(&mut inner);
            ended
        };
        if let Some((track_id, generation)) = ended {
            (self.sink)(PlayerEvent::PreviewEnded { track_id, generation });
        }
    }

    /// An engine error while previewing; `true` when handled here. Only the preview's own
    /// track counts. The queue is not advanced (it is set aside): the host is told through
    /// `PlayerEvent::Error` and picks another card.
    fn preview_failed(&self, id: &str, message: &str) -> bool {
        {
            let mut inner = self.lock();
            let Some(p) = inner.preview.as_ref() else { return false };
            if p.track.as_str() != id {
                return true;
            }
            inner.set_status(Status::Paused);
            self.emit_state(&mut inner);
        }
        self.engine.stop();
        (self.sink)(PlayerEvent::Error(trf!(
            "Playback error: {message}",
            "Помилка відтворення: {message}",
            "Ошибка воспроизведения: {message}",
        )));
        true
    }

    /// Releases the audio: pauses where it is, ends the listens in progress, saves the
    /// snapshot (`save_snapshot(true)`), then stops the engine thread, which closes the
    /// output device. The player ignores commands afterwards (nothing more is saved); a new
    /// [`Player::start`] on the same database continues from the saved position. Not for
    /// event handlers.
    pub fn shutdown(&self) {
        if self.is_shut_down() {
            return;
        }
        {
            let mut inner = self.lock();
            if matches!(inner.state.status, Status::Playing | Status::Buffering | Status::Loading) {
                inner.set_status(Status::Paused);
                inner.position_dirty = true;
            }
            // A parked player keeps no timer.
            inner.sleep.cancel();
            inner.state.sleep = None;
        }
        self.engine.pause();
        self.finish_listens();
        self.save_snapshot(true);
        self.engine.shutdown();
    }

    /// [`Player::shutdown`] ran (or the engine thread ended).
    pub fn is_shut_down(&self) -> bool {
        !self.engine.is_running()
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        self.sleep_wake.close();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn queue(n: usize, current: usize) -> Queue {
        let mut q = Queue::new();
        q.set((0..n).map(|i| TrackId(format!("t{i}"))).collect(), current, QueueContext::None);
        q
    }

    fn snapshot(q: Queue, position_ms: u64) -> Snapshot {
        Snapshot { queue: q, position_ms, volume: 0.5, mix: None }
    }

    fn pos(q: &Queue, position_ms: u64) -> PlaybackPos {
        let current = q.current().unwrap();
        PlaybackPos {
            uid: Some(current.uid),
            track_id: Some(current.track_id.clone()),
            position_ms,
            volume: 0.3,
        }
    }

    #[test]
    fn successor_error_is_told_apart_from_the_current_one() {
        let (cur, next) = (TrackId::from("cur"), TrackId::from("nxt"));
        assert!(is_successor_error("nxt", Some(&cur), Some(&next), Some(&next)));
        assert!(is_successor_error("nxt", Some(&cur), None, Some(&next)));
        assert!(!is_successor_error("cur", Some(&cur), Some(&next), Some(&next)));
        // Repeat-one: the successor is the current track itself — a normal error.
        assert!(!is_successor_error("cur", Some(&cur), Some(&cur), Some(&cur)));
        assert!(!is_successor_error("old", Some(&cur), Some(&next), Some(&next)));
    }

    #[test]
    fn restores_the_position_of_the_same_item() {
        let q = queue(3, 1);
        let p = pos(&q, 95_000);
        let (q2, at, volume, _) = restore(Some(snapshot(q, 10_000)), Some(p));
        assert_eq!(q2.current().unwrap().track_id.as_str(), "t1");
        assert_eq!((at, volume), (95_000, 0.3));
    }

    #[test]
    fn ignores_a_position_of_another_item() {
        let mut q = queue(3, 2);
        let p = pos(&q, 95_000);
        // A new queue of the same tracks: new uids.
        q.set((0..3).map(|i| TrackId(format!("t{i}"))).collect(), 2, QueueContext::None);
        let (_, at, volume, _) = restore(Some(snapshot(q, 10_000)), Some(p));
        assert_eq!((at, volume), (10_000, 0.3));
    }

    #[test]
    fn reads_snapshots_from_before_playback_pos() {
        let json = serde_json::to_string(&snapshot(queue(2, 0), 42_000)).unwrap();
        let s: Snapshot = serde_json::from_str(&json).unwrap();
        let (q, at, volume, mix) = restore(Some(s), None);
        assert_eq!((q.items().len(), at, volume, mix.is_none()), (2, 42_000, 0.5, true));
        assert_eq!(restore(None, None).1, 0);
    }

    // ---------- sleep timer ----------

    use crate::sleep::{SleepKind, SleepTimer};
    use mixtape_library::repo::{self as lib_repo, TrackMeta};

    type Events = Arc<Mutex<Vec<PlayerEvent>>>;

    /// A player over a temporary library of `n` tracks (all with the fixture as audio), the
    /// first loaded paused as current. The audio device is never opened: nothing plays.
    fn library_player(n: usize) -> (tempfile::TempDir, Arc<Player>, Events) {
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open(&dir.path().join("t.db")).unwrap();
        std::fs::create_dir_all(dir.path().join("music")).unwrap();
        let fixture = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../audio/tests/fixtures/sine_opus.webm");
        std::fs::copy(fixture, dir.path().join("music/a.webm")).unwrap();
        let ids: Vec<String> = (0..n).map(|i| format!("t{i}")).collect();
        let rows = ids.clone();
        db.write(move |t| {
            for id in &rows {
                lib_repo::upsert_track(
                    t,
                    &TrackMeta {
                        id: TrackId::from(id.as_str()),
                        title: id.clone(),
                        artists: vec![],
                        album: None,
                        track_no: None,
                        duration_ms: 2000,
                        cover_key: None,
                    },
                )?;
                t.execute(
                    "INSERT INTO media_files(track_id, path, container, size_bytes, last_access, location)
                     VALUES (?1, 'music/a.webm', 'webm', 1, 0, 'library')",
                    [id],
                )?;
            }
            Ok(())
        })
        .unwrap();
        let events: Events = Arc::default();
        let sink: EventSink = {
            let events = events.clone();
            Arc::new(move |e| events.lock().unwrap().push(e))
        };
        let player = Player::start(db, dir.path().to_path_buf(), sink, None).unwrap();
        if n > 0 {
            let ids: Vec<TrackId> = ids.iter().map(|s| TrackId::from(s.as_str())).collect();
            player.lock().queue.set(ids.clone(), 0, QueueContext::None);
            assert!(player.load_track(&ids[0], 0, false));
        }
        // The engine reports the load (Position, ...) from its own thread a moment later; let
        // those events land before the test starts, or they race with what it checks (a late one
        // takes the queue snapshot, or changes the status). More tests on the machine make the
        // engine thread later, so the wait is generous.
        std::thread::sleep(std::time::Duration::from_millis(150));
        events.lock().unwrap().clear();
        (dir, player, events)
    }

    fn states(events: &Events) -> Vec<PlaybackState> {
        events
            .lock()
            .unwrap()
            .iter()
            .filter_map(|e| match e {
                PlayerEvent::State(s) => Some(s.clone()),
                _ => None,
            })
            .collect()
    }

    /// Arms a timer whose "now" was `ago_ms` earlier, as if it ran that long already.
    fn arm_ago(player: &Player, req: SleepRequest, ago_ms: u64) {
        let mut inner = player.lock();
        let mut t = SleepTimer::new();
        let (view, _) = t.arm(req, now_ms() - ago_ms, true).unwrap();
        inner.sleep = t;
        inner.state.sleep = Some(view);
    }

    fn set_status(player: &Player, status: Status) {
        player.lock().state.status = status;
    }

    #[test]
    fn queue_view_carries_the_mix_source_until_another_queue_replaces_it() {
        let (_dir, player, _events) = library_player(3);
        let page = || MixPage {
            tracks: vec![TrackId::from("t1")],
            playlist_id: Some("RDx".into()),
            ..MixPage::default()
        };
        assert_eq!(player.queue_view().mix_source, None);
        player.start_mix(TrackId::from("t0"), page());
        assert_eq!(player.queue_view().mix_source, None);
        player.start_mix_from(TrackId::from("t0"), page(), Some("RDA".into()));
        assert_eq!(player.queue_view().mix_source.as_deref(), Some("RDA"));
        player.start_mix_from(TrackId::from("t0"), page(), Some("RDB".into()));
        assert_eq!(player.queue_view().mix_source.as_deref(), Some("RDB"));
        player.play_tracks(vec![TrackId::from("t2")], 0, QueueContext::None);
        assert_eq!(player.queue_view().mix_source, None);
    }

    #[test]
    fn successor_for_is_none_while_blocked() {
        assert_eq!(successor_for(true, Some("t1")), None);
        assert_eq!(successor_for(false, Some("t1")), Some("t1"));
        assert_eq!(successor_for::<&str>(false, None), None);
        assert_eq!(successor_for::<&str>(true, None), None);
    }

    #[test]
    fn played_ago_is_none_until_something_played_and_while_it_plays() {
        let (_dir, player, _events) = library_player(2);
        assert_eq!(player.played_ago(), None, "nothing played yet");
        for status in [Status::Loading, Status::Buffering, Status::Playing, Status::Buffering] {
            player.lock().set_status(status);
            assert_eq!(player.played_ago(), None, "{status:?}");
        }
        // Moving between the playing states does not count as stopping.
        assert!(player.lock().left_playing.is_none());
    }

    #[test]
    fn played_ago_counts_from_the_moment_the_status_left_playing() {
        let (_dir, player, _events) = library_player(2);
        player.lock().set_status(Status::Playing);
        player.lock().set_status(Status::Paused);
        let first = player.played_ago().expect("paused after playing");
        assert!(first < Duration::from_secs(5));
        // Backdate the stop; the answer grows with it and stays put across other non-playing states.
        let back = Duration::from_secs(90);
        player.lock().left_playing = Instant::now().checked_sub(back);
        let ago = player.played_ago().unwrap();
        assert!(ago >= back && ago < back + Duration::from_secs(5));
        player.lock().set_status(Status::Idle);
        assert!(player.played_ago().unwrap() >= back, "Paused to Idle is not a new stop");
        // Playing again hides it; stopping again starts over.
        player.lock().set_status(Status::Playing);
        assert_eq!(player.played_ago(), None);
        player.lock().set_status(Status::Error);
        assert!(player.played_ago().unwrap() < back);
    }

    #[test]
    fn carry_status_agrees_with_snapshot_and_played_ago() {
        let (_dir, player, _events) = library_player(3);
        player.lock().set_status(Status::Playing);
        let (snap, playing, ago) = player.carry_status();
        assert!(playing);
        assert_eq!(ago, None);
        assert_eq!(snap.queue.items().len(), 3);
        assert_eq!(snap.queue.current().unwrap().track_id.as_str(), "t0");
        player.lock().set_status(Status::Paused);
        let (_, playing, ago) = player.carry_status();
        assert!(!playing);
        assert!(ago.is_some());
        assert_eq!(player.snapshot().1, playing);
    }

    #[test]
    fn the_sleep_thread_ends_when_the_player_is_dropped() {
        let (_dir, player, _events) = library_player(0);
        let wake = player.sleep_wake.clone();
        // The player, the thread and the test hold it; after the drop only the test does.
        assert_eq!(Arc::strong_count(&wake), 3);
        player.set_sleep(SleepRequest::After { minutes: 10 }).unwrap();
        drop(player);
        let deadline = Instant::now() + Duration::from_secs(5);
        while Arc::strong_count(&wake) > 1 && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(Arc::strong_count(&wake), 1, "the player-sleep thread is gone");
    }

    #[test]
    fn set_sleep_refuses_bad_minutes_and_end_of_track_without_a_track() {
        let (_dir, player, events) = library_player(0);
        for minutes in [0, 721] {
            let e = player.set_sleep(SleepRequest::After { minutes }).unwrap_err();
            assert_eq!(e.kind, ErrorKind::Invalid);
        }
        let e = player.set_sleep(SleepRequest::EndOfTrack).unwrap_err();
        assert_eq!(e.kind, ErrorKind::Invalid);
        assert_eq!(player.sleep(), None);
        assert!(states(&events).is_empty(), "a refused request changes nothing");
        // Bounds that are fine.
        assert!(player.set_sleep(SleepRequest::After { minutes: 1 }).is_ok());
        assert!(player.set_sleep(SleepRequest::After { minutes: 720 }).is_ok());
    }

    #[test]
    fn arm_and_cancel_show_in_the_state_and_emit_once_each() {
        let (_dir, player, events) = library_player(2);
        assert_eq!(player.state().sleep, None);
        let view = player.set_sleep(SleepRequest::After { minutes: 30 }).unwrap();
        assert_eq!(player.state().sleep, Some(view));
        assert_eq!(player.sleep(), Some(view));
        let seen = states(&events);
        assert_eq!(seen.len(), 1);
        assert_eq!(seen[0].sleep, Some(view));
        player.cancel_sleep();
        assert_eq!(player.state().sleep, None);
        assert_eq!(states(&events).len(), 2);
        assert_eq!(states(&events)[1].sleep, None);
        // Cancelling without a timer is a no-op, not even an event.
        player.cancel_sleep();
        assert_eq!(states(&events).len(), 2);
        // Replacing emits the new view.
        player.set_sleep(SleepRequest::After { minutes: 15 }).unwrap();
        let v2 = player.set_sleep(SleepRequest::After { minutes: 45 }).unwrap();
        assert_eq!(v2.minutes, Some(45));
        assert_eq!(player.sleep().unwrap().minutes, Some(45));
    }

    #[test]
    fn no_successor_is_lined_up_while_end_of_track_is_armed() {
        let (_dir, player, _events) = library_player(2);
        player.refresh_next();
        assert_eq!(player.lock().pending_next, Some(TrackId::from("t1")));
        let view = player.set_sleep(SleepRequest::EndOfTrack).unwrap();
        assert_eq!(view.kind, SleepKind::EndOfTrack);
        assert_eq!(player.lock().pending_next, None, "arming clears the lined-up successor");
        // The engine asking for the next track gets nothing either.
        player.on_engine(EngineEvent::NeedNext { id: "t0".into() });
        assert_eq!(player.lock().pending_next, None);
        player.refresh_next();
        assert_eq!(player.lock().pending_next, None);
        // A time timer does not block it, and neither does cancelling.
        player.set_sleep(SleepRequest::After { minutes: 10 }).unwrap();
        assert_eq!(player.lock().pending_next, Some(TrackId::from("t1")), "replaced: lined up again");
        player.set_sleep(SleepRequest::EndOfTrack).unwrap();
        assert_eq!(player.lock().pending_next, None);
        player.cancel_sleep();
        assert_eq!(player.lock().pending_next, Some(TrackId::from("t1")));
    }

    #[test]
    fn a_natural_end_under_end_of_track_pauses_on_the_next_item() {
        let (_dir, player, events) = library_player(3);
        set_status(&player, Status::Playing);
        player.set_sleep(SleepRequest::EndOfTrack).unwrap();
        events.lock().unwrap().clear();

        player.on_engine(EngineEvent::Ended { id: "t0".into(), played_ms: 2000, completed: true });
        let st = player.state();
        assert_eq!(st.track_id, Some(TrackId::from("t1")), "moved to the next item");
        assert_eq!(st.status, Status::Paused);
        assert_eq!(st.position_ms, 0);
        assert_eq!(st.sleep, None, "the timer is spent");
        assert_eq!(player.sleep(), None);
        assert_eq!(player.lock().queue.current().unwrap().track_id.as_str(), "t1");
        let queue_changed = events.lock().unwrap().iter().any(|e| matches!(e, PlayerEvent::QueueChanged));
        assert!(queue_changed);
        assert_eq!(states(&events).last().unwrap().sleep, None);
        // The queue is saved at the new position.
        let snap: Snapshot = settings::get(&player.db, SNAPSHOT_KEY).unwrap().unwrap();
        assert_eq!(snap.queue.current().unwrap().track_id.as_str(), "t1");
        // With the timer gone the successor of t1 is lined up again.
        assert_eq!(player.lock().pending_next, Some(TrackId::from("t2")));
    }

    #[test]
    fn a_skip_or_error_end_keeps_end_of_track_armed() {
        let (_dir, player, _events) = library_player(3);
        set_status(&player, Status::Playing);
        player.set_sleep(SleepRequest::EndOfTrack).unwrap();
        player.on_engine(EngineEvent::Ended { id: "t0".into(), played_ms: 700, completed: false });
        assert!(player.sleep().is_some());
        assert_eq!(player.state().track_id, Some(TrackId::from("t0")));
        // An end of a track that is not the current one is not ours either.
        player.on_engine(EngineEvent::Ended { id: "old".into(), played_ms: 2000, completed: true });
        assert!(player.sleep().is_some());
        assert_eq!(player.lock().queue.current().unwrap().track_id.as_str(), "t0");
    }

    #[test]
    fn end_of_track_on_the_last_item_ends_the_queue_as_usual() {
        let (_dir, player, _events) = library_player(1);
        set_status(&player, Status::Playing);
        player.set_sleep(SleepRequest::EndOfTrack).unwrap();
        player.on_engine(EngineEvent::Ended { id: "t0".into(), played_ms: 2000, completed: true });
        let st = player.state();
        assert_eq!(st.status, Status::Idle);
        assert_eq!(st.sleep, None);
        assert_eq!(player.sleep(), None);
    }

    #[test]
    fn end_of_track_with_repeat_one_stops_after_the_current_play() {
        let (_dir, player, _events) = library_player(2);
        player.set_repeat(Repeat::One);
        set_status(&player, Status::Playing);
        player.set_sleep(SleepRequest::EndOfTrack).unwrap();
        player.on_engine(EngineEvent::Ended { id: "t0".into(), played_ms: 2000, completed: true });
        let st = player.state();
        assert_eq!(st.track_id, Some(TrackId::from("t0")), "the same track, waiting at its start");
        assert_eq!(st.status, Status::Paused);
        assert_eq!(st.sleep, None);
    }

    #[test]
    fn a_time_timer_does_not_react_to_a_track_end() {
        let (_dir, player, _events) = library_player(2);
        set_status(&player, Status::Playing);
        player.set_sleep(SleepRequest::After { minutes: 10 }).unwrap();
        player.on_engine(EngineEvent::Ended { id: "t0".into(), played_ms: 2000, completed: true });
        assert!(player.sleep().is_some());
    }

    #[test]
    fn the_tick_starts_the_fade_once_and_pauses_at_the_deadline() {
        let (_dir, player, events) = library_player(2);
        set_status(&player, Status::Playing);
        // A 15 minute timer that ran 14:40: inside the fade window.
        arm_ago(&player, SleepRequest::After { minutes: 15 }, 14 * 60_000 + 40_000);
        let wait = player.sleep_step().unwrap();
        assert!(wait <= crate::sleep::TICK_MAX);
        let fading = states(&events);
        assert_eq!(fading.len(), 1);
        assert!(fading[0].sleep.unwrap().fading);
        assert!(player.sleep_step().is_some());
        assert_eq!(states(&events).len(), 1, "the fade is announced once");
        assert_eq!(player.state().status, Status::Playing);

        // The deadline arrives: paused, timer gone, one state with no timer.
        arm_ago(&player, SleepRequest::After { minutes: 1 }, 61_000);
        assert_eq!(player.sleep_step(), None, "nothing left to wait for");
        let st = player.state();
        assert_eq!(st.status, Status::Paused);
        assert_eq!(st.sleep, None);
        assert_eq!(player.sleep(), None);
        let last = states(&events).pop().unwrap();
        assert_eq!(last.status, Status::Paused);
        assert!(last.sleep.is_none());
        // The volume setting is untouched by all of it.
        assert_eq!(st.volume, 0.8);
    }

    #[test]
    fn a_pc_that_slept_is_paused_at_once() {
        let (_dir, player, _events) = library_player(1);
        set_status(&player, Status::Playing);
        arm_ago(&player, SleepRequest::After { minutes: 15 }, 15 * 60_000 + 6_000);
        assert_eq!(player.sleep_step(), None);
        assert_eq!(player.state().status, Status::Paused);
        assert_eq!(player.sleep(), None);
    }

    #[test]
    fn a_deadline_while_paused_just_clears_the_timer() {
        let (_dir, player, events) = library_player(1);
        assert_eq!(player.state().status, Status::Paused);
        arm_ago(&player, SleepRequest::After { minutes: 15 }, 15 * 60_000 + 100);
        assert_eq!(player.sleep_step(), None);
        assert_eq!(player.state().status, Status::Paused);
        assert_eq!(player.state().sleep, None);
        let seen = states(&events);
        assert_eq!(seen.len(), 1, "one state tells the interface");
        assert_eq!(seen[0].sleep, None);
    }

    #[test]
    fn a_manual_pause_keeps_the_timer_counting() {
        let (_dir, player, _events) = library_player(1);
        set_status(&player, Status::Playing);
        let view = player.set_sleep(SleepRequest::After { minutes: 15 }).unwrap();
        player.pause();
        assert_eq!(player.sleep(), Some(view));
        assert!(player.sleep_step().is_some(), "still ticking");
        assert_eq!(player.state().sleep, Some(view));
    }

    #[test]
    fn no_wakeups_without_a_timer_or_under_end_of_track() {
        let (_dir, player, _events) = library_player(1);
        assert_eq!(player.sleep_step(), None);
        player.set_sleep(SleepRequest::EndOfTrack).unwrap();
        assert_eq!(player.sleep_step(), None);
        player.set_sleep(SleepRequest::After { minutes: 5 }).unwrap();
        assert!(player.sleep_step().is_some());
        player.cancel_sleep();
        assert_eq!(player.sleep_step(), None);
    }

    #[test]
    fn shutdown_drops_the_timer() {
        let (_dir, player, _events) = library_player(1);
        player.set_sleep(SleepRequest::After { minutes: 5 }).unwrap();
        player.shutdown();
        assert_eq!(player.sleep(), None);
        assert_eq!(player.state().sleep, None);
    }

    #[test]
    fn wake_signal_is_not_lost_and_close_ends_the_wait() {
        let wake = SleepWake::default();
        let seen = wake.generation();
        wake.poke();
        // A poke that landed before the wait makes it return at once.
        let t = Instant::now();
        assert!(wake.sleep(seen, None));
        assert!(t.elapsed() < Duration::from_secs(1));
        // A timeout returns true after the wait.
        let seen = wake.generation();
        assert!(wake.sleep(seen, Some(Duration::from_millis(20))));
        wake.close();
        assert!(!wake.sleep(wake.generation(), None));
    }

    // ---------- blends and previews ----------

    use crate::mix::{CursorUpdate, Feed, MixChip};
    use crate::prefetch::Opened;

    /// Streams that never answer: a track without audio on disk waits for its URL, so a play
    /// starts (Loading) and nothing reaches the engine or the audio device. Records what the
    /// player asks the provider for.
    #[derive(Default)]
    struct Silent {
        opened: Mutex<Vec<String>>,
        prefetched: Mutex<Vec<Vec<String>>>,
    }

    impl StreamProvider for Silent {
        fn open(&self, id: &TrackId, _done: Opened) {
            self.opened.lock().unwrap().push(id.as_str().to_owned());
        }

        fn prefetch(&self, _current: Option<&TrackId>, upcoming: &[TrackId]) {
            self.prefetched.lock().unwrap().push(upcoming.iter().map(|t| t.as_str().to_owned()).collect());
        }
    }

    /// A player over `n` library tracks `t0..` that are all remote (no audio on disk), with
    /// an empty queue. Plays only ever reach `Loading`; engine events are fed by hand.
    fn stream_player(n: usize) -> (tempfile::TempDir, Arc<Player>, Events, Arc<Silent>) {
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open(&dir.path().join("t.db")).unwrap();
        db.write(move |t| {
            for i in 0..n {
                lib_repo::upsert_track(
                    t,
                    &TrackMeta {
                        id: TrackId::from(format!("t{i}").as_str()),
                        title: format!("t{i}"),
                        artists: vec![],
                        album: None,
                        track_no: None,
                        duration_ms: 200_000,
                        cover_key: None,
                    },
                )?;
            }
            Ok(())
        })
        .unwrap();
        let events: Events = Arc::default();
        let sink: EventSink = {
            let events = events.clone();
            Arc::new(move |e| events.lock().unwrap().push(e))
        };
        let streams = Arc::new(Silent::default());
        let player =
            Player::start(db, dir.path().to_path_buf(), sink, Some(streams.clone() as Arc<dyn StreamProvider>)).unwrap();
        (dir, player, events, streams)
    }

    fn tid(s: &str) -> TrackId {
        TrackId::from(s)
    }

    fn tids(v: &[&str]) -> Vec<TrackId> {
        v.iter().map(|s| tid(s)).collect()
    }

    /// The engine started `id`.
    fn started(player: &Player, id: &str) {
        player.on_engine(EngineEvent::Started { id: id.into(), duration_ms: 200_000 });
    }

    /// The engine reported a position of `id`.
    fn at(player: &Player, id: &str, ms: u64) {
        player.on_engine(EngineEvent::Position { id: id.into(), ms });
    }

    fn feed(seed: &str) -> Feed {
        Feed { seed: tid(seed), playlist_id: Some(format!("RD{seed}")), continuation: Some(format!("c-{seed}")) }
    }

    /// The first page of a blend whose first radio is `tracks`; `more` are the other seeds' feeds.
    fn blend_page(tracks: &[&str], more: &[&str]) -> MixPage {
        MixPage {
            tracks: tids(tracks),
            playlist_id: Some("RDfirst".into()),
            continuation: Some("c-first".into()),
            more_feeds: more.iter().map(|s| feed(s)).collect(),
            ..MixPage::default()
        }
    }

    fn origins(player: &Player) -> Vec<Origin> {
        player.lock().queue.items().iter().map(|i| i.origin).collect()
    }

    fn preview_ends(events: &Events) -> Vec<(String, u64)> {
        events
            .lock()
            .unwrap()
            .iter()
            .filter_map(|e| match e {
                PlayerEvent::PreviewEnded { track_id, generation } => Some((track_id.as_str().to_owned(), *generation)),
                _ => None,
            })
            .collect()
    }

    fn listened(events: &Events) -> Vec<String> {
        events
            .lock()
            .unwrap()
            .iter()
            .filter_map(|e| match e {
                PlayerEvent::Listened(l) => Some(l.track_id.as_str().to_owned()),
                _ => None,
            })
            .collect()
    }

    fn count(events: &Events, f: impl Fn(&PlayerEvent) -> bool) -> usize {
        events.lock().unwrap().iter().filter(|e| f(e)).count()
    }

    fn play_event_rows(player: &Player) -> i64 {
        player.db.read(|c| Ok(c.query_row("SELECT count(*) FROM play_events", [], |r| r.get(0))?)).unwrap()
    }

    // ----- blends -----

    #[test]
    fn start_blend_while_seed_two_plays_keeps_it_going_at_its_place() {
        let (_dir, player, _events, _streams) = stream_player(12);
        let seeds = tids(&["t0", "t1", "t2"]);
        player.play_seeds(seeds.clone());
        // The user skipped to the second seed while the radios were being fetched.
        player.next();
        started(&player, "t1");
        let load_seq = player.lock().load_seq;

        player.start_blend(seeds, blend_page(&["t5", "t6", "t1"], &["t1", "t2"]));

        assert_eq!(player.queued_ids(), tids(&["t0", "t1", "t2", "t5", "t6"]), "seeds, then the blend, no echo of a seed");
        let view = player.queue_view();
        assert_eq!(view.current, Some(1), "still on seed 2");
        assert_eq!(view.context, QueueContext::Mix(tid("t0")));
        assert_eq!(view.mix_seed_count, Some(3));
        assert!(view.chips.is_some_and(|c| c.is_empty()), "a blend shows no chips");
        assert_eq!(player.lock().load_seq, load_seq, "the track was not loaded again");
        let st = player.state();
        assert_eq!((st.track_id, st.status), (Some(tid("t1")), Status::Playing));
        assert!(player.mix().unwrap().is_blend());
    }

    #[test]
    fn start_blend_starts_the_first_seed_when_nothing_plays_or_it_is_paused() {
        let (_dir, player, _events, _streams) = stream_player(12);
        let seeds = tids(&["t0", "t1", "t2"]);
        // Nothing in the queue at all.
        player.start_blend(seeds.clone(), blend_page(&["t5"], &["t1", "t2"]));
        assert_eq!(player.queue_view().current, Some(0));
        assert_eq!(player.state().track_id, Some(tid("t0")));
        assert_eq!(player.state().status, Status::Loading, "playing from the first seed");

        // Paused on seed 2: the blend starts over from seed 1.
        player.play_seeds(seeds.clone());
        player.next();
        started(&player, "t1");
        player.pause();
        let load_seq = player.lock().load_seq;
        player.start_blend(seeds, blend_page(&["t5"], &["t1", "t2"]));
        assert_eq!(player.queue_view().current, Some(0));
        assert_eq!(player.state().track_id, Some(tid("t0")));
        assert!(player.lock().load_seq > load_seq);
    }

    #[test]
    fn start_blend_restarts_when_the_playing_track_is_not_a_seed() {
        let (_dir, player, _events, _streams) = stream_player(12);
        player.play_tracks(tids(&["t8", "t9"]), 0, QueueContext::None);
        started(&player, "t8");
        let load_seq = player.lock().load_seq;
        player.start_blend(tids(&["t0", "t1"]), blend_page(&["t5"], &["t1"]));
        assert_eq!(player.queued_ids(), tids(&["t0", "t1", "t5"]));
        assert_eq!(player.state().track_id, Some(tid("t0")));
        assert!(player.lock().load_seq > load_seq);
    }

    #[test]
    fn start_blend_with_one_seed_is_start_mix() {
        let (_dir, player, _events, _streams) = stream_player(12);
        let page = || MixPage {
            tracks: tids(&["t1", "t2"]),
            chips: vec![MixChip { id: "all".into(), title: "all".into(), playlist_id: None, params: None, selected: true }],
            playlist_id: Some("RDx".into()),
            continuation: Some("c1".into()),
            ..MixPage::default()
        };
        player.start_mix(tid("t0"), page());
        let via_mix = (player.queued_ids(), player.queue_view().chips.map(|c| c.len()), player.queue_view().context);
        player.start_blend(tids(&["t0"]), page());
        let via_blend = (player.queued_ids(), player.queue_view().chips.map(|c| c.len()), player.queue_view().context);
        assert_eq!(via_blend, via_mix);
        assert_eq!(via_blend.1, Some(1), "a one-seed mix keeps its chips");
        let view = player.queue_view();
        assert_eq!(view.mix_seed_count, Some(1));
        assert!(!player.mix().unwrap().is_blend());
        // Nothing queued, nothing to do.
        player.start_blend(vec![], MixPage::default());
        assert_eq!(player.queued_ids(), tids(&["t0", "t1", "t2"]));
    }

    #[test]
    fn play_seeds_queues_only_the_seeds_and_starts_at_once() {
        let (_dir, player, _events, streams) = stream_player(12);
        player.play_seeds(tids(&["t0", "t1", "t2"]));
        assert_eq!(player.queued_ids(), tids(&["t0", "t1", "t2"]));
        let view = player.queue_view();
        assert_eq!((view.current, view.context), (Some(0), QueueContext::Mix(tid("t0"))));
        assert_eq!(view.mix_seed_count, None, "no mix yet, only the seeds");
        assert!(player.mix().is_none());
        assert_eq!(player.state().status, Status::Loading);
        assert!(streams.opened.lock().unwrap().contains(&"t0".to_owned()));

        // A running mix is replaced.
        player.start_mix(tid("t0"), MixPage { tracks: tids(&["t3"]), ..MixPage::default() });
        player.play_seeds(tids(&["t4"]));
        assert_eq!(player.queued_ids(), tids(&["t4"]), "one seed");
        assert!(player.mix().is_none());
        // And none is a no-op.
        player.play_seeds(vec![]);
        assert_eq!(player.queued_ids(), tids(&["t4"]));
    }

    #[test]
    fn tracks_queued_next_between_play_seeds_and_start_blend_stay_right_after_the_current_one() {
        let (_dir, player, _events, _streams) = stream_player(12);
        let seeds = tids(&["t0", "t1", "t2"]);
        player.play_seeds(seeds.clone());
        started(&player, "t0");
        player.edit_queue(|q| q.play_next(tids(&["t8", "t9"])));
        player.edit_queue(|q| q.add_to_queue(tids(&["t10"])));
        assert_eq!(player.queued_ids(), tids(&["t0", "t8", "t9", "t10", "t1", "t2"]));

        player.start_blend(seeds, blend_page(&["t5", "t6"], &["t1", "t2"]));

        assert_eq!(player.queued_ids(), tids(&["t0", "t8", "t9", "t10", "t1", "t2", "t5", "t6"]));
        assert_eq!(player.queue_view().current, Some(0), "t0 plays on");
        use Origin::{Mix, User};
        assert_eq!(origins(&player), [Mix, User, User, User, Mix, Mix, Mix, Mix]);
    }

    #[test]
    fn mix_accept_more_appends_new_tracks_and_moves_every_cursor() {
        let (_dir, player, _events, _streams) = stream_player(12);
        let seeds = tids(&["t0", "t1", "t2"]);
        player.play_seeds(seeds.clone());
        started(&player, "t0");
        player.start_blend(seeds, blend_page(&["t5"], &["t1", "t2"]));

        let req = player.mix_begin_more().expect("few tracks left: time to continue");
        assert_eq!(req.cursors.iter().map(|c| c.feed).collect::<Vec<_>>(), [0, 1, 2]);
        assert!(player.mix_begin_more().is_none(), "one fetch at a time");
        let page = MorePage {
            tracks: tids(&["t5", "t6", "t0", "t7", "t6"]),
            updates: vec![
                CursorUpdate { feed: 0, playlist_id: None, continuation: Some("c-first-2".into()) },
                CursorUpdate { feed: 1, playlist_id: None, continuation: None },
            ],
        };
        player.mix_accept_more(req.generation, page);

        assert_eq!(player.queued_ids(), tids(&["t0", "t1", "t2", "t5", "t6", "t7"]), "ids already handed out are skipped");
        assert!(origins(&player)[3..].iter().all(|o| *o == Origin::Mix));
        let next = player.mix_begin_more().unwrap();
        let conts: Vec<(usize, &str)> = next.cursors.iter().map(|c| (c.feed, c.continuation.as_str())).collect();
        assert_eq!(conts, [(0, "c-first-2"), (2, "c-t2")], "feed 1 ended, feed 2 kept its cursor");
        // A page for an older generation changes nothing.
        player.mix_accept_more(req.generation + 100, MorePage { tracks: tids(&["t11"]), updates: vec![] });
        assert!(!player.queued_ids().contains(&tid("t11")));
    }

    #[test]
    fn queue_view_counts_the_seeds_of_the_mix() {
        let (_dir, player, _events, _streams) = stream_player(12);
        assert_eq!(player.queue_view().mix_seed_count, None);
        player.start_mix(tid("t0"), MixPage { tracks: tids(&["t1"]), ..MixPage::default() });
        assert_eq!(player.queue_view().mix_seed_count, Some(1));
        let seeds = tids(&["t0", "t1", "t2"]);
        player.start_blend(seeds, blend_page(&["t5"], &["t1", "t2"]));
        assert_eq!(player.queue_view().mix_seed_count, Some(3));
        player.play_tracks(tids(&["t3"]), 0, QueueContext::None);
        assert_eq!(player.queue_view().mix_seed_count, None, "another queue ends the mix");
    }

    // ----- preview -----

    /// A queue `t0 t1 t2` with `t1` playing at 12 s, a mix running over it (a blend of the
    /// three), and the saved state read back for comparison.
    fn busy_player() -> (tempfile::TempDir, Arc<Player>, Events, Arc<Silent>) {
        let (dir, player, events, streams) = stream_player(8);
        let seeds = tids(&["t0", "t1", "t2"]);
        player.play_seeds(seeds.clone());
        player.next();
        started(&player, "t1");
        player.start_blend(seeds, blend_page(&["t5"], &["t1", "t2"]));
        for ms in (1_000..=12_000).step_by(1_000) {
            at(&player, "t1", ms);
        }
        player.save_snapshot(true);
        events.lock().unwrap().clear();
        (dir, player, events, streams)
    }

    fn saved(player: &Player) -> (Snapshot, PlaybackPos) {
        (
            settings::get(&player.db, SNAPSHOT_KEY).unwrap().unwrap(),
            settings::get(&player.db, POSITION_KEY).unwrap().unwrap(),
        )
    }

    #[test]
    fn a_new_start_shows_the_saved_queue_paused_where_it_was() {
        let (dir, player, _events, _streams) = busy_player();
        player.set_repeat(Repeat::All);
        player.set_shuffle(true);
        player.pause();
        player.save_snapshot(true);
        let (snapshot, pos) = saved(&player);
        assert!(pos.position_ms > 0, "the fixture must stand inside the track");
        let db = player.db.clone();
        drop(player);

        let again = Player::start(db, dir.path().to_path_buf(), Arc::new(|_| {}), None).unwrap();
        let state = again.state();
        assert_eq!(state.track_id, snapshot.queue.current().map(|i| i.track_id.clone()));
        assert_eq!(state.status, Status::Paused);
        assert_eq!(state.position_ms, pos.position_ms);
        assert_eq!(state.repeat, Repeat::All);
        assert!(state.shuffle);
        assert!(state.timestamp_ms > 0);
    }

    #[test]
    fn the_state_of_a_playing_track_moves_on_between_the_engine_reports() {
        let (_dir, player, _events, _streams) = stream_player(1);
        player.play_tracks(vec![tid("t0")], 0, QueueContext::Search);
        started(&player, "t0");
        {
            let mut inner = player.lock();
            inner.state.position_ms = 1_000;
            inner.position_at = Instant::now().checked_sub(Duration::from_secs(5)).unwrap();
        }
        let ms = player.state().position_ms;
        assert!((6_000..20_000).contains(&ms), "{ms}");
    }

    #[test]
    fn a_preview_logs_nothing_and_saves_nothing_however_long_it_plays() {
        let (_dir, player, events, streams) = busy_player();
        let before = saved(&player);
        let plays_before = play_event_rows(&player);
        streams.opened.lock().unwrap().clear();
        streams.prefetched.lock().unwrap().clear();

        player.preview(tid("t3"), 10_000, 40_000);
        assert!(player.is_previewing());
        started(&player, "t3");
        // 40 s of the fragment and 15 s more (the host does not have to stop it).
        for ms in (11_000..=65_000).step_by(1_000) {
            at(&player, "t3", ms);
        }
        player.set_volume(0.25);
        player.pause();
        player.save_snapshot(true);

        assert!(listened(&events).is_empty(), "no Listened");
        assert_eq!(count(&events, |e| matches!(e, PlayerEvent::Played { .. })), 0, "no Played");
        assert_eq!(play_event_rows(&player), plays_before, "play_events unchanged");
        let after = saved(&player);
        assert_eq!(after.0, before.0, "the saved queue is the old one");
        assert_eq!(after.1.position_ms, before.1.position_ms);
        assert_eq!(after.1.track_id, before.1.track_id);
        assert_eq!(after.1.volume, before.1.volume, "not even the volume is written");
        let played: i64 = player
            .db
            .read(|c| Ok(c.query_row("SELECT sum(play_count) FROM play_stats", [], |r| r.get::<_, Option<i64>>(0))?.unwrap_or(0)))
            .unwrap();
        assert_eq!(played, 0, "no play counted");
        // Nothing of the queue is lined up or prepared behind the fragment.
        assert_eq!(player.lock().pending_next, None);
        player.on_engine(EngineEvent::NeedNext { id: "t3".into() });
        assert_eq!(player.lock().pending_next, None);
        assert_eq!(*streams.opened.lock().unwrap(), ["t3"], "only the preview's own stream was opened");
        assert!(streams.prefetched.lock().unwrap().is_empty(), "no prefetch for the queue");
    }

    #[test]
    fn the_play_in_progress_when_a_preview_starts_is_logged_once() {
        let (_dir, player, events, _streams) = stream_player(4);
        player.play_tracks(tids(&["t0", "t1"]), 0, QueueContext::None);
        started(&player, "t0");
        for ms in (1_000..=35_000).step_by(1_000) {
            at(&player, "t0", ms);
        }
        assert!(listened(&events).is_empty(), "still playing");
        player.preview(tid("t3"), 0, 30_000);
        assert_eq!(listened(&events), ["t0"], "the real listen was logged when the preview took over");
        started(&player, "t3");
        for ms in (1_000..=60_000).step_by(1_000) {
            at(&player, "t3", ms);
        }
        // The engine reports the replaced track as cut off: not a second log.
        player.on_engine(EngineEvent::Ended { id: "t0".into(), played_ms: 35_000, completed: false });
        assert_eq!(listened(&events), ["t0"]);
    }

    #[test]
    fn preview_ended_comes_once_at_until_and_pauses() {
        let (_dir, player, events, _streams) = busy_player();
        let generation = player.preview(tid("t3"), 20_000, 50_000);
        // A report before the engine started this load may belong to an earlier play.
        at(&player, "t3", 50_000);
        assert!(preview_ends(&events).is_empty(), "not started yet");
        started(&player, "t3");
        assert_eq!(player.state().status, Status::Playing);
        at(&player, "t3", 49_000);
        assert!(preview_ends(&events).is_empty());
        at(&player, "t3", 50_000);
        assert_eq!(preview_ends(&events), [("t3".to_owned(), generation)]);
        assert_eq!(player.state().status, Status::Paused, "the fragment stops by itself");
        at(&player, "t3", 51_000);
        assert_eq!(preview_ends(&events).len(), 1, "once");
        assert!(player.is_previewing(), "the host decides what happens next");
    }

    #[test]
    fn an_opened_output_is_one_event_and_changes_nothing() {
        let (_dir, player, events, _streams) = busy_player();
        player.pause();
        events.lock().unwrap().clear();
        // Without the wall clock of the moment it was asked.
        let state = || PlaybackState { timestamp_ms: 0, ..player.state() };
        let before = (state(), saved(&player), player.queued_ids());
        player.on_engine(EngineEvent::Output { device: "DAC".into(), rate: 96_000 });
        assert!(matches!(
            events.lock().unwrap().as_slice(),
            [PlayerEvent::Output { device, rate: 96_000 }] if device == "DAC"
        ));
        assert_eq!((state(), saved(&player), player.queued_ids()), before);
    }

    #[test]
    fn an_opened_output_is_forwarded_during_a_preview_too() {
        let (_dir, player, events, _streams) = busy_player();
        let outputs = |events: &Events| {
            events
                .lock()
                .unwrap()
                .iter()
                .filter_map(|e| match e {
                    PlayerEvent::Output { device, rate } => Some((device.clone(), *rate)),
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        player.on_engine(EngineEvent::Output { device: "DAC".into(), rate: 96_000 });
        assert_eq!(outputs(&events), [("DAC".to_owned(), 96_000)]);
        player.preview(tid("t3"), 0, 30_000);
        assert!(player.is_previewing());
        player.on_engine(EngineEvent::Output { device: String::new(), rate: 44_100 });
        assert_eq!(outputs(&events), [("DAC".to_owned(), 96_000), (String::new(), 44_100)]);
    }

    #[test]
    fn a_newer_preview_hides_the_end_of_an_older_one() {
        let (_dir, player, events, _streams) = busy_player();
        let first = player.preview(tid("t3"), 0, 30_000);
        started(&player, "t3");
        let second = player.preview(tid("t4"), 0, 30_000);
        assert!(second > first);
        // Late reports of the first load, before and after the second one started.
        at(&player, "t3", 31_000);
        player.on_engine(EngineEvent::Ended { id: "t3".into(), played_ms: 31_000, completed: true });
        started(&player, "t4");
        at(&player, "t3", 32_000);
        assert!(preview_ends(&events).is_empty(), "the first preview's end is not reported");
        at(&player, "t4", 30_000);
        assert_eq!(preview_ends(&events), [("t4".to_owned(), second)]);
        // The first preview's stash survived the second: leaving restores the original queue.
        player.end_preview(EndPreview::Restore);
        assert_eq!(player.state().track_id, Some(tid("t1")));
    }

    #[test]
    fn a_short_track_ends_the_preview_with_its_own_end() {
        let (_dir, player, events, _streams) = busy_player();
        let generation = player.preview(tid("t3"), 0, 60_000);
        started(&player, "t3");
        at(&player, "t3", 58_000);
        player.on_engine(EngineEvent::Ended { id: "t3".into(), played_ms: 59_900, completed: true });
        assert_eq!(preview_ends(&events), [("t3".to_owned(), generation)]);
        assert_eq!(player.state().status, Status::Paused);
        assert_eq!(player.queue_view().current, Some(1), "the queue did not move on");
        assert!(player.is_previewing());
        assert_eq!(count(&events, |e| matches!(e, PlayerEvent::Played { .. })), 0);
    }

    #[test]
    fn preview_replay_plays_the_fragment_again_with_a_new_generation() {
        let (_dir, player, events, _streams) = busy_player();
        let first = player.preview(tid("t3"), 20_000, 50_000);
        started(&player, "t3");
        at(&player, "t3", 50_000);
        assert_eq!(preview_ends(&events).len(), 1);

        let second = player.preview_replay().unwrap();
        assert!(second > first);
        assert_eq!(player.state().status, Status::Loading);
        // The old play's last report arrives after the replay began: not its end.
        at(&player, "t3", 50_000);
        assert_eq!(preview_ends(&events).len(), 1);
        started(&player, "t3");
        at(&player, "t3", 21_000);
        at(&player, "t3", 50_000);
        assert_eq!(preview_ends(&events)[1], ("t3".to_owned(), second));
        // Without a preview there is nothing to replay or play in full.
        player.end_preview(EndPreview::Drop);
        assert_eq!(player.preview_replay(), None);
        assert_eq!(player.preview_full(), None);
    }

    #[test]
    fn preview_full_plays_past_until_and_reports_the_tracks_own_end() {
        let (_dir, player, events, _streams) = busy_player();
        let generation = player.preview(tid("t3"), 20_000, 50_000);
        started(&player, "t3");
        at(&player, "t3", 50_000);
        assert_eq!(preview_ends(&events).len(), 1);

        assert_eq!(player.preview_full(), Some(generation));
        assert!(player.state().position_ms < 1_000, "from the start");
        assert_eq!(player.state().status, Status::Playing);
        for ms in [51_000, 90_000, 120_000] {
            at(&player, "t3", ms);
        }
        assert_eq!(preview_ends(&events).len(), 1, "until no longer applies");
        assert_eq!(player.state().status, Status::Playing);
        player.on_engine(EngineEvent::Ended { id: "t3".into(), played_ms: 199_000, completed: true });
        assert_eq!(preview_ends(&events), [("t3".to_owned(), generation), ("t3".to_owned(), generation)]);
        assert!(listened(&events).is_empty());
    }

    #[test]
    fn end_preview_restore_gives_back_the_queue_paused_at_its_position() {
        let (_dir, player, events, _streams) = busy_player();
        let queue_before = player.queued_ids();
        let mix_before = player.mix();
        player.preview(tid("t3"), 20_000, 50_000);
        started(&player, "t3");
        at(&player, "t3", 30_000);
        // While previewing, a hand-off or carry sees the queue that was set aside.
        let (snap, playing) = player.snapshot();
        assert!(!playing);
        assert_eq!(snap.queue.current().unwrap().track_id.as_str(), "t1");
        assert!(snap.position_ms >= 12_000 && snap.position_ms < 14_000, "{}", snap.position_ms);
        // The user moved the volume meanwhile; it stays theirs.
        player.set_volume(0.25);
        events.lock().unwrap().clear();

        player.end_preview(EndPreview::Restore);

        assert!(!player.is_previewing());
        assert_eq!(player.queued_ids(), queue_before);
        assert_eq!(player.queue_view().current, Some(1));
        assert_eq!(player.mix(), mix_before);
        let st = player.state();
        assert_eq!((st.track_id, st.status), (Some(tid("t1")), Status::Paused));
        assert!(st.position_ms >= 12_000 && st.position_ms < 14_000, "{}", st.position_ms);
        assert_eq!(st.volume, 0.25);
        assert!(events.lock().unwrap().iter().any(|e| matches!(e, PlayerEvent::QueueChanged)));
        // Saved again: the queue the user had.
        let (snap, pos) = saved(&player);
        assert_eq!(snap.queue.current().unwrap().track_id.as_str(), "t1");
        assert_eq!(pos.track_id, Some(tid("t1")));
        // Logging and the mix are back.
        assert!(player.mix_begin_more().is_some());
        // And a second leave has nothing to do.
        player.end_preview(EndPreview::Restore);
        assert_eq!(player.state().track_id, Some(tid("t1")));
    }

    #[test]
    fn clear_leaves_nothing_to_play_now_or_after_a_restart() {
        let (_dir, player, events, streams) = stream_player(4);
        player.set_volume(0.25);
        player.set_repeat(Repeat::All);
        player.play_tracks(tids(&["t0", "t1", "t2"]), 1, QueueContext::Library);
        started(&player, "t1");
        player.set_sleep(SleepRequest::After { minutes: 30 }).unwrap();
        let stops = player.stops();
        events.lock().unwrap().clear();
        player.clear();
        let st = player.state();
        assert_eq!((st.track_id, st.status, st.position_ms), (None, Status::Idle, 0));
        assert_eq!((st.volume, st.repeat, st.sleep.is_none()), (0.25, Repeat::All, true));
        assert!(player.queued_ids().is_empty() && player.mix().is_none());
        assert!(player.stops() > stops);
        assert!(events.lock().unwrap().iter().any(|e| matches!(e, PlayerEvent::QueueChanged)));
        let (snap, _) = saved(&player);
        assert!(snap.queue.current().is_none(), "the next start is empty");
        // It plays again as ever.
        player.play_tracks(tids(&["t3"]), 0, QueueContext::Library);
        assert_eq!(player.state().track_id, Some(tid("t3")));
        assert!(streams.opened.lock().unwrap().contains(&"t3".to_owned()));
    }

    #[test]
    fn a_stream_that_opens_after_clear_starts_nothing() {
        let (_dir, player, _events, _streams) = stream_player(2);
        player.play_tracks(tids(&["t0"]), 0, QueueContext::Library);
        assert!(player.is_opening());
        player.clear();
        assert!(!player.is_opening());
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!((player.state().track_id, player.state().status), (None, Status::Idle));
    }

    #[test]
    fn end_preview_restore_with_an_empty_queue_goes_idle() {
        let (_dir, player, _events, _streams) = stream_player(4);
        player.preview(tid("t3"), 0, 30_000);
        started(&player, "t3");
        player.end_preview(EndPreview::Restore);
        let st = player.state();
        assert_eq!((st.track_id, st.status), (None, Status::Idle));
        assert!(player.queued_ids().is_empty());
    }

    #[test]
    fn end_preview_drop_keeps_nothing_and_normal_playback_logs_again() {
        let (_dir, player, events, _streams) = busy_player();
        player.preview(tid("t3"), 0, 30_000);
        started(&player, "t3");
        player.end_preview(EndPreview::Drop);
        assert!(!player.is_previewing());
        let st = player.state();
        assert_eq!((st.track_id, st.status), (Some(tid("t3")), Status::Paused), "left loaded and stopped");
        // Nothing was set aside: a Restore after it does nothing.
        player.end_preview(EndPreview::Restore);
        assert_eq!(player.state().track_id, Some(tid("t3")));

        // The caller starts the finds; their listens count again.
        player.play_tracks(tids(&["t0", "t1"]), 0, QueueContext::None);
        started(&player, "t0");
        for ms in (1_000..=35_000).step_by(1_000) {
            at(&player, "t0", ms);
        }
        player.on_engine(EngineEvent::Ended { id: "t0".into(), played_ms: 35_000, completed: false });
        assert_eq!(listened(&events), ["t0"]);
        assert_eq!(play_event_rows(&player), 1);
    }

    #[test]
    fn next_and_prev_do_nothing_while_previewing() {
        let (_dir, player, events, _streams) = busy_player();
        player.preview(tid("t3"), 0, 30_000);
        started(&player, "t3");
        events.lock().unwrap().clear();
        player.next();
        player.prev();
        assert!(player.is_previewing());
        assert_eq!(player.queue_view().current, Some(1));
        assert_eq!(player.state().track_id, Some(tid("t3")));
        assert_eq!(count(&events, |e| matches!(e, PlayerEvent::QueueChanged)), 0);
        // Play/pause still reach the preview.
        player.toggle();
        assert_eq!(player.state().status, Status::Paused);
        player.toggle();
        assert_eq!(player.state().status, Status::Playing);
    }

    #[test]
    fn something_else_starting_ends_the_preview() {
        for how in 0..3 {
            let (_dir, player, _events, _streams) = busy_player();
            player.preview(tid("t3"), 0, 30_000);
            started(&player, "t3");
            match how {
                0 => player.play_tracks(tids(&["t4"]), 0, QueueContext::None),
                1 => player.play_seeds(tids(&["t3", "t4"])),
                // A mix seeded with the previewed track starts it properly instead of
                // carrying the fragment on as the queue's first item.
                _ => player.start_blend(tids(&["t3", "t4"]), blend_page(&["t6"], &["t4"])),
            }
            assert!(!player.is_previewing(), "case {how}");
            let st = player.state();
            assert_eq!(st.status, Status::Loading, "case {how}: loaded as the queue's item");
            assert_eq!(player.queue_view().current, Some(0), "case {how}");
        }
    }

    #[test]
    fn an_engine_error_of_the_preview_is_reported_without_touching_the_queue() {
        let (_dir, player, events, _streams) = busy_player();
        player.preview(tid("t3"), 0, 30_000);
        // An error of some other track (the one replaced, a successor) is not the preview's.
        player.on_engine(EngineEvent::Error { id: "t1".into(), message: "old".into() });
        assert_eq!(count(&events, |e| matches!(e, PlayerEvent::Error(_))), 0);

        player.on_engine(EngineEvent::Error { id: "t3".into(), message: "gone".into() });
        assert_eq!(count(&events, |e| matches!(e, PlayerEvent::Error(_))), 1);
        assert!(player.is_previewing(), "the host replaces the card");
        assert_eq!(player.queue_view().current, Some(1), "the queue did not skip ahead");
        assert_eq!(player.state().status, Status::Paused);
    }

    include!("player_autoplay_tests.rs");
    include!("player_unplayable_tests.rs");
    include!("player_live_tests.rs");
    include!("player_guide_tests.rs");
    include!("player_mute_tests.rs");
}
