//! The engine thread: owns the decoders and the output, turns commands into ring contents and
//! the device's consumed-frame counter into events.
//!
//! Tracks are pushed back to back into one ring (gapless); the [`Timeline`] remembers where
//! each starts so Started/Position/Ended describe what is audible, not what is decoded.
//!
//! A crossfade is done before the ring: when the decode head reaches the start of the overlap,
//! the successor becomes the head and a [`Fade`] keeps decoding the outgoing track into a
//! [`Mixer`] alongside it, so the ring only ever holds one already-mixed stream.
//!
//! Smart transitions ([`crate::smart`]) use the same path: the overlap starts on a planned
//! downbeat instead of a fixed time before the end, the successor is decoded through a
//! [`Varispeed`] into the mixer, and the mixer works faders, EQ and the echo ([`Fx`]).
//!
//! Streamed sources ([`crate::SourceOpener::Sparse`]) never block this thread: their decoder
//! answers [`Error::Buffering`] instead of waiting for bytes, and the engine skips that decode
//! step (commands and events keep flowing) and tries again on the next turn. A load whose header
//! is not downloaded yet waits in `waiting`, a successor in `next_src`. While the head starves
//! and the ring is nearly empty, Buffering(true) is reported.
//!
//! The equalizer runs in the device callback ([`crate::eq_stage`]); this thread keeps its
//! settings, turns them into the chain of the open output and hands it over once per turn (see
//! [`State::sync_eq`]). The spectrum is computed here from the callback's tap, only while someone
//! listens and something plays.
//!
//! Power: the thread sleeps as long as it can. While playing it refills the ring in bursts once
//! a third of it is free and sleeps until that is true again (≤ 10 wakeups/s); a starved stream
//! is polled every 50 ms. The device is opened on the first Play, not on a paused load; once
//! playback stops the stream is suspended (no device callbacks) and after a while closed, and
//! the thread blocks on its command channel until something arrives.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::sync::atomic::Ordering;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, RecvTimeoutError, Sender};

use crate::analysis::TrackAnalysis;
use crate::crossfade::Mixer;
use crate::eq::{EqConfig, EqState};
use crate::gain::volume_curve;
use crate::nudge::Nudge;
use crate::output::{Output, RING_MS, push_frames};
use crate::pipeline::Pipeline;
use crate::smart::{self, Fx, SmartPlan, Varispeed};
use crate::spectrum::{SPECTRUM_EVERY, SpectrumAnalyser, SpectrumSink};
use crate::timeline::{Handover, Timeline, Transition};
use crate::{Error, Result, Source};

/// Open the successor and ask for one this long (plus the crossfade) before the head ends.
const NEXT_LEAD_MS: u64 = 10_000;
const POSITION_EVERY: Duration = Duration::from_secs(1);
/// Positions come this often for [`SOON`] after a start or a seek.
const POSITION_SOON: Duration = Duration::from_millis(200);
const SOON: Duration = Duration::from_secs(1);
/// Bounds of the sleep between refills while playing.
const MIN_WAIT: Duration = Duration::from_millis(20);
const MAX_WAIT: Duration = Duration::from_millis(100);
/// Retry period of a streamed source waiting for its download.
const STARVED_WAIT: Duration = Duration::from_millis(50);
/// The same while paused (only until the stream is closed).
const PAUSED_POLL: Duration = Duration::from_millis(250);
/// Suspend the stream this long after playback stopped: the pause ramp and what the device
/// had buffered have played out by then.
const SUSPEND_AFTER: Duration = Duration::from_millis(50);
/// Close a stream that stayed suspended this long.
const CLOSE_AFTER: Duration = Duration::from_secs(30);
/// Packets decoded between command checks.
const PACKETS_PER_TURN: usize = 16;
/// A flush the callback does not acknowledge in time means the stream is stuck.
const FLUSH_TIMEOUT: Duration = Duration::from_millis(250);
const REOPEN_EVERY: Duration = Duration::from_secs(1);
/// Underruns right after (re)priming are expected and not reported as buffering.
const PRIME_GRACE: Duration = Duration::from_millis(300);
const FALLBACK_RATE: u32 = 48_000;

#[derive(Debug, Clone, PartialEq)]
pub enum EngineEvent {
    /// The first sample of `id` reached the device (the start of the overlap when crossfading).
    Started {
        id: String,
        duration_ms: u64,
    },
    /// ~1 Hz while playing (and after loads and seeks), from frames the device actually
    /// consumed.
    Position {
        id: String,
        ms: u64,
    },
    StateChanged {
        playing: bool,
    },
    /// `id` is about 10 s plus the crossfade length (with smart transitions: plus its outro and
    /// the longest smart overlap) from its end and nothing is queued after it.
    NeedNext {
        id: String,
    },
    /// `id` finished (`completed`) or was replaced/stopped. A crossfaded-out track reports this
    /// when its last sample has played, after the successor's Started.
    Ended {
        id: String,
        played_ms: u64,
        completed: bool,
    },
    /// Playback waits for data: the device ran dry, or a streamed source's bytes are not
    /// downloaded yet (also right after a load or seek into a missing region); `false` once
    /// audio flows again.
    Buffering(bool),
    /// `id` could not be opened or decoded; the engine moves on to the queued next if any.
    Error {
        id: String,
        message: String,
    },
    /// An output opened: its name (`""` when unreadable) and rate (spec 018).
    Output {
        device: String,
        rate: u32,
    },
}

/// Name and rate of the default output, without opening a stream; `None` without a device,
/// and always in tests.
pub fn default_output() -> Option<(String, u32)> {
    if cfg!(any(test, feature = "no-device")) {
        return None;
    }
    crate::output::default_output()
}

enum Command {
    Load {
        src: Source,
        start_ms: u64,
        play: bool,
    },
    CrossfadeTo {
        src: Source,
        ms: u32,
    },
    SetNext(Option<Source>),
    Crossfade(u32),
    Smart(bool),
    Analysis {
        id: String,
        analysis: Option<Arc<TrackAnalysis>>,
    },
    Play,
    Pause,
    Toggle,
    Seek(u64),
    Volume(f32),
    Mute(bool),
    Fader {
        level: f32,
        ms: u32,
    },
    Gain {
        id: String,
        db: f32,
    },
    Normalize(bool),
    Speed(f32),
    Eq(EqConfig),
    EqCompare(bool),
    Spectrum(Option<SpectrumSink>),
    Stop,
}

/// Handle to the engine thread; dropping it stops playback and joins the thread.
pub struct Engine {
    tx: Mutex<Option<Sender<Command>>>,
    thread: Mutex<Option<JoinHandle<()>>>,
}

impl Engine {
    /// Spawns the engine thread. The output device is opened when something first plays and
    /// reopened after device errors, so this succeeds without a device.
    pub fn start() -> Result<(Engine, Receiver<EngineEvent>)> {
        let (tx, rx) = crossbeam_channel::unbounded();
        let (events, events_rx) = crossbeam_channel::unbounded();
        let thread = std::thread::Builder::new()
            .name("mixtape-audio".into())
            .spawn(move || State::new(events).run(rx))?;
        Ok((
            Engine {
                tx: Mutex::new(Some(tx)),
                thread: Mutex::new(Some(thread)),
            },
            events_rx,
        ))
    }

    /// Replaces whatever plays now (and the queued next) with `src` from `start_ms`.
    pub fn load(&self, src: Source, start_ms: u64, play: bool) {
        self.send(Command::Load {
            src,
            start_ms,
            play,
        });
    }

    /// Like `load(src, 0, true)`, but fades what is audible out and `src` in over `ms`
    /// (equal-power) instead of cutting. Paused or idle, it is exactly `load(src, 0, true)`.
    pub fn crossfade_to(&self, src: Source, ms: u32) {
        self.send(Command::CrossfadeTo { src, ms });
    }

    /// Queues the successor of the current track: gapless, or crossfaded when
    /// [`Engine::set_crossfade`] is on and `src.crossfade` allows it. `None` clears it and
    /// means "nothing follows": NeedNext is not sent again until another track becomes the
    /// decode head.
    pub fn set_next(&self, src: Option<Source>) {
        self.send(Command::SetNext(src));
    }

    /// Length of automatic crossfades between tracks; 0 (the default) is gapless. The overlap
    /// is clamped to half of either track.
    pub fn set_crossfade(&self, ms: u32) {
        self.send(Command::Crossfade(ms));
    }

    /// Smart transitions on or off. On, an automatic transition between two analysed tracks
    /// that may crossfade is planned from their beats, keys and structure; otherwise (and
    /// when off) [`Engine::set_crossfade`] applies as before.
    pub fn set_smart(&self, on: bool) {
        self.send(Command::Smart(on));
    }

    /// Hands over the analysis of every source with this id (playing, queued): it finished
    /// after the source was built.
    pub fn set_analysis(&self, id: impl Into<String>, analysis: Option<Arc<TrackAnalysis>>) {
        self.send(Command::Analysis {
            id: id.into(),
            analysis,
        });
    }

    pub fn play(&self) {
        self.send(Command::Play);
    }

    pub fn pause(&self) {
        self.send(Command::Pause);
    }

    pub fn toggle(&self) {
        self.send(Command::Toggle);
    }

    /// Seeks within the audible track. During a crossfade that is the incoming track; the
    /// outgoing one is dropped.
    pub fn seek(&self, ms: u64) {
        self.send(Command::Seek(ms));
    }

    /// User volume 0…1 (perceptual curve applied here).
    pub fn set_volume(&self, v: f32) {
        self.send(Command::Volume(v));
    }

    /// Plays on without sound (50 ms ramp) or with it again. Apart from the volume and the
    /// sleep fader, and kept over loads and new devices.
    pub fn set_muted(&self, muted: bool) {
        self.send(Command::Mute(muted));
    }

    /// The sleep fader: moves an output level, separate from [`Engine::set_volume`] and never
    /// changing it, to `level` (0…1, the perceptual curve applies) over `ms` milliseconds;
    /// `ms = 0` is instant. Track changes, crossfades and gapless transitions leave it alone.
    /// Resuming from a pause with [`Engine::play`] (and loading a track to play while paused)
    /// puts it back to 1.0 instantly. The engine keeps the target and re-applies it when the
    /// output device is reopened.
    pub fn set_fader(&self, level: f32, ms: u32) {
        self.send(Command::Fader { level, ms });
    }

    /// Replaces the normalisation gain of every source with this id (playing, fading out,
    /// queued): its loudness became known after it was handed over. A playing track glides
    /// to it over ~50 ms; what is already in the ring (≤ 300 ms) keeps the old gain.
    pub fn set_gain(&self, id: impl Into<String>, gain_db: f32) {
        self.send(Command::Gain {
            id: id.into(),
            db: gain_db,
        });
    }

    /// Loudness normalisation on (the default) or off: off plays every source at unity
    /// instead of its [`Source::gain_db`]. Playing tracks glide to the new gain.
    pub fn set_normalization(&self, on: bool) {
        self.send(Command::Normalize(on));
    }

    /// Plays slightly faster or slower (0.99…1.01, pitch included), to bring a member of a
    /// listening room back to the common place without a break. Kept over tracks until set back
    /// to 1; not applied under a crossfade. Positions stay those of the track.
    pub fn set_speed(&self, speed: f32) {
        self.send(Command::Speed(speed));
    }

    pub fn stop(&self) {
        self.send(Command::Stop);
    }

    /// The equalizer's settings for all outputs; each output takes its own correction.
    pub fn set_eq(&self, config: EqConfig) {
        self.send(Command::Eq(config));
    }

    /// «Compare»: the flat sound at the loudness of the curve.
    pub fn set_eq_compare(&self, on: bool) {
        self.send(Command::EqCompare(on));
    }

    /// Sends the spectrum of what plays to `sink`, replacing an earlier one; `None` stops it.
    pub fn set_spectrum(&self, sink: Option<SpectrumSink>) {
        self.send(Command::Spectrum(sink));
    }

    /// Stops playback, closes the output device and joins the engine thread; later commands
    /// are ignored. Must not be called from an engine event handler (it waits for the thread).
    pub fn shutdown(&self) {
        self.tx.lock().unwrap_or_else(|e| e.into_inner()).take();
        let thread = self.thread.lock().unwrap_or_else(|e| e.into_inner()).take();
        if let Some(t) = thread {
            let _ = t.join();
        }
    }

    /// The engine thread is alive: [`Engine::shutdown`] was not called and it did not end.
    pub fn is_running(&self) -> bool {
        self.thread.lock().unwrap_or_else(|e| e.into_inner()).as_ref().is_some_and(|t| !t.is_finished())
    }

    fn send(&self, cmd: Command) {
        if let Some(tx) = self.tx.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
            let _ = tx.send(cmd);
        }
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// The outgoing track of a crossfade, decoded under the head into the mixer.
struct Fade {
    /// Its pipeline stays in `slots` while it is the audible track, then moves to `a`.
    a_seq: u64,
    a: Option<Pipeline>,
    mix: Mixer,
    /// Smart transition at another tempo: the head is decoded into this, not the mixer.
    stretch: Option<Varispeed>,
}

/// An automatic transition the head is heading for (output frames of the head).
struct AutoFade {
    start: u64,
    len: u64,
    smart: Option<SmartPlan>,
    /// Plain crossfade: where the successor starts (its leading silence skipped).
    b_start_ms: u64,
}

/// Opens the output device: `(volume, paused, equalizer)`. Tests swap in a fake.
type Opener = Box<dyn FnMut(f32, bool, &EqState) -> Result<Output> + Send>;

/// Who listens to the spectrum, and the analyser of the open output.
#[derive(Default)]
struct Spectrum {
    sink: Option<SpectrumSink>,
    analyser: Option<SpectrumAnalyser>,
    /// When the next message may go out.
    due: Option<Instant>,
}

impl Spectrum {
    /// One turn: switches the callback's tap, takes what it copied and sends the frames that
    /// are due, at most one message per [`SPECTRUM_EVERY`]. Not listening, not playing or
    /// without a running output: the tap is off and there is no analyser.
    fn turn(&mut self, out: Option<&mut Output>, playing: bool, now: Instant) {
        let listening = playing && self.sink.is_some();
        let Some(out) = out else {
            return self.rest();
        };
        let on = listening && out.suspended_for().is_none();
        out.shared.tap.store(on, Ordering::Relaxed);
        if !on {
            return self.rest();
        }
        let analyser = self.analyser.get_or_insert_with(|| {
            // What is left in the tap from before is old sound.
            let stale = out.tap.slots();
            if let Ok(chunk) = out.tap.read_chunk(stale) {
                chunk.commit_all();
            }
            SpectrumAnalyser::new(out.rate)
        });
        if let Ok(chunk) = out.tap.read_chunk(out.tap.slots()) {
            let (first, second) = chunk.as_slices();
            analyser.push(first);
            analyser.push(second);
            chunk.commit_all();
        }
        let due = *self.due.get_or_insert(now + SPECTRUM_EVERY);
        if now >= due {
            self.due = Some(now + SPECTRUM_EVERY);
            if let (Some(frames), Some(sink)) = (analyser.take(now), &self.sink) {
                sink(frames);
            }
        }
    }

    /// Forgets the analyser: nothing is analysed, or the output is another one.
    fn rest(&mut self) {
        self.analyser = None;
        self.due = None;
    }
}

struct State {
    events: Sender<EngineEvent>,
    open_output: Opener,
    out: Option<Output>,
    reopen_at: Instant,
    /// Rate of the last opened device: pipelines opened without a device use it, so they
    /// rarely need a new resampler when it opens.
    dev_rate: u32,
    /// When playback last stopped; `None` while playing.
    quiet_since: Option<Instant>,
    /// Decoding until the ring is full (see [`State::pump`]).
    refilling: bool,
    /// The last turn stopped decoding at [`PACKETS_PER_TURN`] with more to do.
    busy: bool,
    timeline: Timeline,
    /// The audible track first, the decode head last.
    slots: VecDeque<Pipeline>,
    /// Successor opened ahead of time.
    next: Option<Pipeline>,
    next_src: Option<Source>,
    /// A crossfade into the head being decoded.
    fade: Option<Fade>,
    crossfade_ms: u32,
    /// Smart transitions between analysed tracks.
    smart: bool,
    /// Decoded audio waiting for room in the ring.
    pending: Vec<f32>,
    pending_at: usize,
    /// Frames pushed into the current ring.
    written: u64,
    head_done: bool,
    playing: bool,
    volume: f32,
    /// Where the sleep fader is heading (0…1); the callback owns the actual level.
    fader: f32,
    /// Every output plays without sound ([`Engine::set_muted`]).
    muted: bool,
    /// Sources play at their `gain_db` (else at unity).
    normalize: bool,
    seq: u64,
    need_next_sent: bool,
    last_position: Instant,
    primed_at: Instant,
    underruns_seen: u64,
    buffering: bool,
    /// A loaded streamed source (and its start) whose header is not downloaded yet.
    waiting: Option<(Source, u64)>,
    /// The last decode step had to wait for a download.
    starved: bool,
    transitions: Vec<Transition>,
    /// Where the user last sought to: `(seq, out_pos)` of that head. A seek into the tail
    /// that would already be in the automatic transition plays the track to its end instead.
    seek_mark: Option<(u64, u64)>,
    /// The equalizer's settings, for every output this engine opens.
    eq: EqState,
    /// The settings changed and the open output's callback has not got them yet.
    eq_dirty: bool,
    spectrum: Spectrum,
    /// The head's speed ([`Engine::set_speed`]).
    nudge: Nudge,
}

impl State {
    fn new(events: Sender<EngineEvent>) -> Self {
        let now = Instant::now();
        let open_output: Opener = if cfg!(any(test, feature = "no-device")) {
            // Unit tests never touch the real device.
            Box::new(|_, _, _| Err(Error::Output("no device in tests".into())))
        } else {
            Box::new(Output::open)
        };
        Self {
            events,
            open_output,
            out: None,
            reopen_at: now,
            dev_rate: FALLBACK_RATE,
            quiet_since: Some(now),
            refilling: false,
            busy: false,
            timeline: Timeline::new(FALLBACK_RATE),
            slots: VecDeque::new(),
            next: None,
            next_src: None,
            fade: None,
            crossfade_ms: 0,
            smart: false,
            pending: Vec::new(),
            pending_at: 0,
            written: 0,
            head_done: false,
            playing: false,
            volume: 1.0,
            fader: 1.0,
            muted: false,
            normalize: true,
            seq: 0,
            need_next_sent: false,
            last_position: now,
            primed_at: now,
            underruns_seen: 0,
            buffering: false,
            waiting: None,
            starved: false,
            transitions: Vec::new(),
            seek_mark: None,
            eq: EqState::default(),
            eq_dirty: false,
            spectrum: Spectrum::default(),
            nudge: Nudge::new(),
        }
    }

    fn run(mut self, rx: Receiver<Command>) {
        loop {
            let got = match self.next_wait() {
                Some(wait) => rx.recv_timeout(wait),
                None => rx.recv().map_err(|_| RecvTimeoutError::Disconnected),
            };
            match got {
                Ok(cmd) => {
                    self.handle(cmd);
                    while let Ok(cmd) = rx.try_recv() {
                        self.handle(cmd);
                    }
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => break,
            }
            self.turn();
        }
    }

    /// One pass after the commands: device upkeep, decoding, events.
    fn turn(&mut self) {
        self.open_waiting();
        self.check_output();
        self.sync_eq();
        self.busy = false;
        let mut steps = 0;
        while self.pump() {
            steps += 1;
            if steps == PACKETS_PER_TURN {
                self.busy = true;
                break;
            }
        }
        self.tick();
        self.idle_output();
        self.spectrum.turn(self.out.as_mut(), self.playing, Instant::now());
    }

    /// How long the thread may sleep before the next turn; `None` until a command arrives.
    fn next_wait(&self) -> Option<Duration> {
        let mut wait = self.playback_wait()?;
        if self.playing && self.out.is_some() {
            // The callback's queue was full: try again soon.
            if self.eq_dirty {
                wait = wait.min(MIN_WAIT);
            }
            if let Some(due) = self.spectrum.due {
                let left = due.saturating_duration_since(Instant::now());
                wait = wait.min(left.max(MIN_WAIT));
            }
        }
        Some(wait)
    }

    /// [`State::next_wait`] as far as playback and the device are concerned.
    fn playback_wait(&self) -> Option<Duration> {
        if self.busy {
            return Some(Duration::ZERO);
        }
        if self.playing {
            let Some(out) = &self.out else {
                if self.starved {
                    return Some(STARVED_WAIT);
                }
                // The device failed to open: retry when allowed.
                let retry = self.reopen_at.saturating_duration_since(Instant::now());
                return Some(retry.clamp(MIN_WAIT, REOPEN_EVERY));
            };
            if self.starved {
                return Some(STARVED_WAIT);
            }
            // Sleep until a third of the ring is free again (the refill threshold), or until it
            // runs dry when nothing more will be decoded.
            let (cap, filled) = out.fill();
            let more = !self.head_done || self.next.is_some() || self.next_src.is_some();
            let target = if more { cap - cap / 3 } else { 0 };
            let ms = filled.saturating_sub(target) * 1000 / out.rate.max(1) as u64;
            return Some(Duration::from_millis(ms).clamp(MIN_WAIT, MAX_WAIT));
        }
        let out = self.out.as_ref()?;
        let starving = self.starved || self.waiting.is_some();
        match out.suspended_for() {
            None => {
                let quiet = self.quiet_since.map_or(SUSPEND_AFTER, |t| t.elapsed());
                Some(SUSPEND_AFTER.saturating_sub(quiet).max(Duration::from_millis(1)))
            }
            // Paused on a stream still downloading: keep filling the ring for the resume, slowly.
            Some(_) if starving => Some(PAUSED_POLL),
            Some(t) => Some(CLOSE_AFTER.saturating_sub(t).max(Duration::from_millis(1))),
        }
    }

    fn emit(&self, e: EngineEvent) {
        let _ = self.events.send(e);
    }

    fn emit_transition(&self, t: Transition) {
        self.emit(match t {
            Transition::Started {
                id, duration_ms, ..
            } => EngineEvent::Started { id, duration_ms },
            Transition::Ended {
                id,
                played_ms,
                completed,
            } => EngineEvent::Ended {
                id,
                played_ms,
                completed,
            },
        });
    }

    fn emit_error(&self, id: String, e: impl ToString) {
        self.emit(EngineEvent::Error {
            id,
            message: e.to_string(),
        });
    }

    fn rate(&self) -> u32 {
        self.out.as_ref().map_or(self.dev_rate, |o| o.rate)
    }

    fn consumed(&self) -> u64 {
        self.out
            .as_ref()
            .map_or(self.written, |o| o.shared.consumed.load(Ordering::Acquire))
    }

    /// Ring frame at which the next decoded frame will land.
    fn queued_end(&self) -> u64 {
        self.written + ((self.pending.len() - self.pending_at) / 2) as u64
    }

    fn handle(&mut self, cmd: Command) {
        match cmd {
            Command::Load {
                src,
                start_ms,
                play,
            } => self.load(src, start_ms, play),
            Command::CrossfadeTo { src, ms } => self.crossfade_to(src, ms),
            Command::SetNext(src) => self.set_next(src),
            Command::Crossfade(ms) => {
                self.crossfade_ms = ms;
                self.measure_all();
            }
            Command::Smart(on) => {
                self.smart = on;
                self.measure_all();
            }
            Command::Analysis { id, analysis } => self.set_analysis(&id, analysis),
            Command::Play => self.play(),
            Command::Pause => self.set_playing(false),
            Command::Toggle if self.playing => self.set_playing(false),
            Command::Toggle => self.play(),
            Command::Seek(ms) => self.seek(ms),
            Command::Volume(v) => {
                self.volume = volume_curve(v);
                if let Some(o) = &self.out {
                    o.shared
                        .volume
                        .store(self.volume.to_bits(), Ordering::Relaxed);
                }
            }
            Command::Mute(on) => {
                self.muted = on;
                if let Some(o) = &self.out {
                    o.shared.muted.store(on, Ordering::Release);
                }
            }
            Command::Fader { level, ms } => self.set_fader(level, ms),
            Command::Gain { id, db } => self.set_gain(&id, db),
            Command::Normalize(on) => {
                self.normalize = on;
                self.pipelines_mut()
                    .for_each(|p| p.set_normalize(on, true));
            }
            Command::Speed(speed) => {
                let before = self.nudge.target();
                self.nudge.set(speed);
                if self.nudge.target() != before {
                    self.timeline.bend(self.queued_end(), self.nudge.target());
                }
            }
            Command::Eq(config) => {
                self.eq.config = config;
                self.eq_dirty = true;
            }
            Command::EqCompare(on) => {
                self.eq.compare = on;
                self.eq_dirty = true;
            }
            Command::Spectrum(sink) => self.spectrum.sink = sink,
            Command::Stop => self.stop(),
        }
    }

    /// Hands the changed equalizer settings to the running callback; once per turn, so that
    /// many commands become one chain. A suspended stream has no callback to take them: they
    /// stay here until it runs again.
    fn sync_eq(&mut self) {
        if self.out.as_ref().is_some_and(|o| o.suspended_for().is_none()) {
            self.push_eq();
        }
    }

    /// Queues the chain of the open output, if it changed; stays dirty while the queue is full.
    fn push_eq(&mut self) {
        if !self.eq_dirty {
            return;
        }
        let Some(out) = &mut self.out else {
            return;
        };
        let spec = self.eq.spec(&out.device, out.rate);
        if out.eq.push(spec).is_ok() {
            self.eq_dirty = false;
        }
    }

    /// Every open pipeline: the audible and decoding ones, a crossfaded-out one, the successor.
    fn pipelines_mut(&mut self) -> impl Iterator<Item = &mut Pipeline> {
        self.slots
            .iter_mut()
            .chain(&mut self.next)
            .chain(self.fade.as_mut().and_then(|f| f.a.as_mut()))
    }

    /// Transitions overlap, so track lengths are needed up front.
    fn fades(&self) -> bool {
        self.crossfade_ms > 0 || self.smart
    }

    fn measure_all(&mut self) {
        if self.fades() {
            self.slots
                .iter_mut()
                .chain(&mut self.next)
                .for_each(Pipeline::measure);
        }
    }

    fn set_analysis(&mut self, id: &str, analysis: Option<Arc<TrackAnalysis>>) {
        self.pipelines_mut()
            .filter(|p| p.id == id)
            .for_each(|p| p.analysis = analysis.clone());
        let waiting = self.waiting.as_mut().map(|(s, _)| s);
        for src in waiting.into_iter().chain(&mut self.next_src) {
            if src.id == id {
                src.analysis = analysis.clone();
            }
        }
    }

    fn set_gain(&mut self, id: &str, db: f32) {
        self.pipelines_mut()
            .filter(|p| p.id == id)
            .for_each(|p| p.set_gain_db(db, true));
        let waiting = self.waiting.as_mut().map(|(s, _)| s);
        for src in waiting.into_iter().chain(&mut self.next_src) {
            if src.id == id {
                src.gain_db = db;
            }
        }
    }

    fn set_fader(&mut self, level: f32, ms: u32) {
        self.fader = if level.is_finite() {
            level.clamp(0.0, 1.0)
        } else {
            1.0
        };
        if let Some(o) = &self.out {
            let frames = (o.rate as u64 * ms as u64 / 1000).min(u32::MAX as u64) as u32;
            o.shared.set_fader(self.fader, frames);
        }
    }

    /// Back to full level at once, before audio flows again.
    fn reset_fader(&mut self) {
        self.set_fader(1.0, 0);
    }

    /// Opens `src` at the current rate, with the normalisation setting applied.
    fn open_pipeline(&self, src: Source) -> Result<Pipeline> {
        let mut p = Pipeline::open(src, self.rate())?;
        p.set_normalize(self.normalize, false);
        Ok(p)
    }

    fn load(&mut self, src: Source, start_ms: u64, play: bool) {
        // A paused load (e.g. restoring the last track at startup) leaves the device closed
        // until the first Play.
        if play {
            // Playing from a pause is a resume: it starts at the full level. A load while
            // already playing (a skip during a sleep fade) leaves the fader alone.
            if !self.playing {
                self.reset_fader();
            }
            self.ensure_output();
        }
        self.reset();
        let id = src.id.clone();
        if !src.open.ready() {
            return self.wait_for(src, start_ms, play);
        }
        match self.open_pipeline(src.clone()) {
            Ok(p) => self.start_fresh(p, start_ms, play),
            Err(Error::Buffering) => self.wait_for(src, start_ms, play),
            Err(e) => {
                self.emit_error(id, e);
                self.set_playing(false);
            }
        }
    }

    /// Holds a streamed source until its header is downloaded (see [`State::open_waiting`]).
    fn wait_for(&mut self, src: Source, start_ms: u64, play: bool) {
        let id = src.id.clone();
        self.waiting = Some((src, start_ms));
        self.starved = true;
        self.emit(EngineEvent::Position { id, ms: start_ms });
        self.set_playing(play);
    }

    /// Opens the waiting source once its header is there.
    fn open_waiting(&mut self) {
        let Some((src, start_ms)) = self.waiting.take_if(|(s, _)| s.open.ready()) else {
            return;
        };
        let id = src.id.clone();
        match self.open_pipeline(src.clone()) {
            Ok(p) => self.start_fresh(p, start_ms, self.playing),
            Err(Error::Buffering) => self.waiting = Some((src, start_ms)),
            Err(e) => {
                self.emit_error(id, e);
                self.set_playing(false);
            }
        }
    }

    /// Plays `p` from `start_ms` into an empty ring.
    fn start_fresh(&mut self, mut p: Pipeline, start_ms: u64, play: bool) {
        let id = p.id.clone();
        if start_ms > 0
            && let Err(e) = p.seek(start_ms)
        {
            self.emit_error(id.clone(), e);
        }
        p.fade_in();
        self.start_head(p, start_ms, false);
        self.emit(EngineEvent::Position { id, ms: start_ms });
        self.primed_at = Instant::now();
        self.set_playing(play);
    }

    /// Manual crossfade. When the decode head is the audible track the fade starts where
    /// decoding is (at most a ring length ahead of the device), seamlessly. Otherwise (a
    /// successor or a fade already in the ring) the audible track is re-primed at the device
    /// position first, which costs the usual 10 ms flush dip before the fade.
    fn crossfade_to(&mut self, src: Source, ms: u32) {
        let cut = ms == 0 || !self.playing || self.slots.is_empty() || self.timeline.ended();
        // A stream that is not downloaded yet has nothing to fade in: cut and buffer.
        if cut || !src.open.ready() {
            return self.load(src, 0, true);
        }
        let id = src.id.clone();
        let b = match self.open_pipeline(src.clone()) {
            Ok(p) => p,
            Err(Error::Buffering) => return self.load(src, 0, true),
            Err(e) => {
                self.reset();
                self.emit_error(id, e);
                self.set_playing(false);
                return;
            }
        };
        let direct = self.fade.is_none() && self.slots.len() == 1 && !self.head_done;
        if !direct && !self.reprime_here() {
            self.reset();
            return self.start_fresh(b, 0, true);
        }
        self.next = None;
        self.next_src = None;
        let mut len = self.rate() as u64 * ms as u64 / 1000;
        if let Some(lb) = b.out_len() {
            len = len.min(lb / 2);
        }
        self.begin_fade(b, len, Vec::new(), false, 0, None);
    }

    /// Makes `p` the decode head; its first frame lands at the current end of the queue.
    fn start_head(&mut self, mut p: Pipeline, start_ms: u64, started: bool) {
        self.seq += 1;
        p.seq = self.seq;
        if self.fades() {
            // Crossfades and an early NeedNext need the length up front.
            p.measure();
        }
        let duration = p.duration_ms().unwrap_or(0);
        self.timeline
            .push_track(self.queued_end(), p.seq, &p.id, start_ms, duration, started);
        self.nudge.reset();
        if self.nudge.target() != 1.0 {
            self.timeline.bend(self.queued_end(), self.nudge.target());
        }
        self.slots.push_back(p);
        self.head_done = false;
        self.need_next_sent = false;
    }

    /// Starts mixing `b` in under the head over `len` frames: `b` becomes the head, the old
    /// head keeps decoding into the fade. `a_tail` is old-head audio already decoded past the
    /// start of the overlap; `b_ms` is where `b`'s positions count from. A smart plan adds
    /// its faders and effects and the tempo match.
    fn begin_fade(
        &mut self,
        b: Pipeline,
        len: u64,
        a_tail: Vec<f32>,
        completed: bool,
        b_ms: u64,
        smart: Option<SmartPlan>,
    ) {
        let Some(a_seq) = self.slots.back().map(|p| p.seq) else {
            return;
        };
        let mut mix = Mixer::new(len);
        mix.a.buf = a_tail;
        mix.a.ended = self.head_done;
        let mut stretch = None;
        if let Some(plan) = smart {
            mix.fx = Some(Fx::new(&plan, self.rate()));
            if plan.speed != 1.0 {
                stretch = Some(Varispeed::new(plan));
            }
        }
        self.fade = Some(Fade {
            a_seq,
            a: None,
            mix,
            stretch,
        });
        self.start_head(b, b_ms, false);
        self.timeline.set_handover(Handover::Overlap {
            frames: len.max(1),
            completed,
        });
    }

    fn set_next(&mut self, src: Option<Source>) {
        let same = |p: &Pipeline| src.as_ref().is_some_and(|s| s.id == p.id);
        if self.slots.len() > 1 {
            // The old successor is already in the ring: keep it if unchanged, else re-prime.
            if self.slots.back().is_some_and(same) {
                return;
            }
            self.reprime_here();
            self.next = None;
        }
        if self.next.as_ref().is_some_and(same) {
            return;
        }
        self.next = None;
        // `None` means "nothing follows": do not ask again until the head changes.
        self.need_next_sent = true;
        self.next_src = src;
    }

    /// Resumes; after the last track ended, plays it again from the start.
    fn play(&mut self) {
        if !self.playing {
            self.reset_fader();
        }
        if self.timeline.ended() && !self.slots.is_empty() {
            self.seek(0);
        }
        self.set_playing(true);
    }

    fn set_playing(&mut self, playing: bool) {
        let playing = playing && (!self.slots.is_empty() || self.waiting.is_some());
        // Before the stream resumes: the callback is silent then and takes them without a fade,
        // so they are in force from the first frame.
        if playing && !self.playing {
            self.push_eq();
        }
        if let Some(o) = &mut self.out {
            o.shared.paused.store(!playing, Ordering::Relaxed);
            if playing && let Err(e) = o.resume() {
                tracing::warn!("cannot resume audio output: {e}");
                o.shared.failed.store(true, Ordering::Release);
            }
        }
        // Without a device, the turn after this opens one (see `check_output`).
        if playing {
            self.quiet_since = None;
        } else if self.quiet_since.is_none() {
            self.quiet_since = Some(Instant::now());
        }
        if self.playing && !playing {
            // Positions are sparse: say exactly where it paused.
            if let Some((id, ms)) = self.timeline.position(self.consumed()) {
                let id = id.to_string();
                self.emit(EngineEvent::Position { id, ms });
            }
        }
        if playing != self.playing {
            self.playing = playing;
            self.emit(EngineEvent::StateChanged { playing });
        }
    }

    fn seek(&mut self, ms: u64) {
        if let Some((src, start_ms)) = &mut self.waiting {
            *start_ms = ms;
            let id = src.id.clone();
            return self.emit(EngineEvent::Position { id, ms });
        }
        let Some(id) = self.slots.front().map(|p| p.id.clone()) else {
            return;
        };
        let started = self.timeline.started();
        self.flush();
        self.reprime(ms, started);
        self.mark_seek();
        self.primed_at = Instant::now();
        self.emit(EngineEvent::Position { id, ms });
    }

    fn stop(&mut self) {
        self.reset();
        self.set_playing(false);
    }

    /// Ends what is audible and forgets every track.
    fn reset(&mut self) {
        self.interrupt();
        self.flush();
        self.slots.clear();
        self.next = None;
        self.next_src = None;
        self.fade = None;
        self.timeline.clear(self.rate());
        self.head_done = false;
        self.waiting = None;
        self.starved = false;
    }

    /// Reports the audible track (and one fading out under it) as cut short.
    fn interrupt(&mut self) {
        let mut ended = Vec::new();
        self.timeline.interrupt(self.consumed(), &mut ended);
        for t in ended {
            self.emit_transition(t);
        }
    }

    /// Drops everything queued for the device (with a short fade) and waits until it is gone.
    fn flush(&mut self) {
        self.pending.clear();
        self.pending_at = 0;
        let Some(out) = &mut self.out else {
            return;
        };
        let (_, filled) = out.fill();
        if filled == 0 {
            // Nothing queued for the device, so nothing to fade or drop (and a suspended
            // stream can stay suspended).
            return;
        }
        // A suspended stream has no callback to drop the ring and acknowledge. Paused, the
        // callback only discards and plays silence; `idle_output` suspends it again.
        if let Err(e) = out.resume() {
            tracing::warn!("cannot resume audio output, reopening the device: {e}");
            self.out = None;
            self.written = 0;
            return;
        }
        let shared = out.shared.clone();
        let generation = shared.flush.load(Ordering::Relaxed) + 1;
        shared.flush.store(generation, Ordering::Release);
        let deadline = Instant::now() + FLUSH_TIMEOUT;
        while shared.flushed.load(Ordering::Acquire) != generation {
            if Instant::now() > deadline {
                tracing::warn!("audio callback stalled, reopening the device");
                self.out = None;
                self.written = 0;
                return;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    /// Flushes and restarts the audible track where the device is now. Returns whether there
    /// was an audible track.
    fn reprime_here(&mut self) -> bool {
        let consumed = self.consumed();
        let Some(ms) = self.timeline.position(consumed).map(|(_, ms)| ms) else {
            return false;
        };
        let started = self.timeline.started();
        // Restarting the track the user sought in keeps it out of the transition.
        let marked = self
            .seek_mark
            .is_some_and(|(seq, _)| self.slots.front().is_some_and(|p| p.seq == seq));
        self.flush();
        self.reprime(ms, started);
        if marked {
            self.mark_seek();
        }
        true
    }

    /// Remembers that the user sought to where the head is now.
    fn mark_seek(&mut self) {
        self.seek_mark = self.slots.back().map(|p| (p.seq, p.out_pos()));
    }

    /// Restarts decoding of the audible track at `ms` into an empty ring. A successor that was
    /// already decoding goes back to being the queued next; a crossfade is cancelled (a track
    /// fading out is dropped).
    fn reprime(&mut self, ms: u64, started: bool) {
        if let Some(t) = self.timeline.take_outgoing(self.consumed()) {
            self.emit_transition(t);
        }
        self.fade = None;
        self.pending.clear();
        self.pending_at = 0;
        let rate = self.rate();
        self.timeline.clear(rate);
        while self.slots.len() > 1 {
            let mut p = self.slots.pop_back().expect("len > 1");
            if self.slots.len() == 1 {
                match p.seek(0) {
                    Ok(()) => self.next = Some(p),
                    Err(e) => self.emit_error(p.id, e),
                }
            }
        }
        let Some(mut p) = self.slots.pop_front() else {
            return;
        };
        let res = p.set_out_rate(rate).and_then(|()| p.seek(ms));
        if let Err(e) = res {
            self.emit_error(p.id.clone(), e);
        }
        if let Some(mut n) = self.next.take() {
            match n.set_out_rate(rate) {
                Ok(()) => self.next = Some(n),
                Err(e) => self.emit_error(n.id, e),
            }
        }
        let asked = self.need_next_sent;
        self.start_head(p, ms, started);
        self.need_next_sent = asked;
    }

    fn ensure_output(&mut self) {
        if self.out.is_some() || Instant::now() < self.reopen_at {
            return;
        }
        match (self.open_output)(self.volume, !self.playing, &self.eq) {
            Ok(out) => {
                // It was opened with the settings as they are now.
                self.eq_dirty = false;
                // Another output: the spectrum starts anew.
                self.spectrum.rest();
                self.emit(EngineEvent::Output {
                    device: out.device.clone(),
                    rate: out.rate,
                });
                self.dev_rate = out.rate;
                if self.fader != 1.0 {
                    // A new device starts at full level: bring it to where the old one was.
                    out.shared.set_fader(self.fader, 0);
                }
                // Before anything is pushed to it: nothing is heard from a muted player.
                out.shared.muted.store(self.muted, Ordering::Release);
                self.out = Some(out);
                self.written = 0;
                self.underruns_seen = 0;
                self.refilling = false;
            }
            Err(e) => {
                tracing::warn!("cannot open audio output: {e}");
                self.reopen_at = Instant::now() + REOPEN_EVERY;
            }
        }
    }

    /// Rebuilds a failed stream (device error, default device changed) and resumes the audible
    /// track where the old device stopped. Opens the device when something should play and
    /// there is none (the first Play, after a failure, after an idle close).
    fn check_output(&mut self) {
        let failed = self
            .out
            .as_ref()
            .is_some_and(|o| o.shared.failed.load(Ordering::Acquire));
        let playing = self.playing;
        let stalled = self
            .out
            .as_mut()
            .is_some_and(|o| o.stalled(playing, Instant::now()));
        if stalled {
            tracing::warn!("audio callbacks stopped without an error, reopening the device");
        }
        if failed || stalled {
            self.close_output();
            self.reopen_at = Instant::now();
        }
        if self.out.is_some() || self.slots.is_empty() || !self.playing {
            return;
        }
        self.ensure_output();
        if self.out.is_some() {
            // Without a device nothing was consumed, so the position is where decoding restarts.
            let resume = self.timeline.position(0).map(|(_, ms)| ms);
            let started = self.timeline.started();
            match resume {
                Some(ms) => self.reprime(ms, started),
                None => self.timeline.clear(self.rate()),
            }
            self.primed_at = Instant::now();
        }
    }

    /// Drops the device, keeping the audible track (re-primed at its audible position) for
    /// the next one.
    fn close_output(&mut self) {
        if self.out.is_none() {
            return;
        }
        // The audible position is only known through the old ring.
        let resume = self.timeline.position(self.consumed()).map(|(_, ms)| ms);
        let started = self.timeline.started();
        self.out = None;
        self.written = 0;
        self.refilling = false;
        if let Some(ms) = resume {
            self.reprime(ms, started);
        }
    }

    /// While nothing plays: suspends the stream once the pause ramp has played out, and
    /// closes it after it stayed suspended for a while.
    fn idle_output(&mut self) {
        if self.playing {
            return;
        }
        let Some(out) = &mut self.out else {
            return;
        };
        match out.suspended_for() {
            None if self.quiet_since.is_none_or(|t| t.elapsed() >= SUSPEND_AFTER) => {
                out.suspend()
            }
            Some(t) if t >= CLOSE_AFTER => {
                tracing::debug!("closing the idle audio output");
                self.close_output();
            }
            _ => {}
        }
    }

    /// Moves one step of audio towards the ring. Returns whether anything happened.
    ///
    /// Decoding runs in bursts: it starts once a third of the ring is free and goes on until
    /// the ring is full (or the source has nothing yet), so the thread can sleep in between.
    fn pump(&mut self) -> bool {
        let Some(out) = &mut self.out else {
            return false;
        };
        let free = out.ring.slots();
        if !self.refilling && free >= out.ring.buffer().capacity() / 3 {
            self.refilling = true;
        }
        if !self.refilling || free == 0 {
            self.refilling = false;
            return false;
        }
        if self.pending_at < self.pending.len() {
            let n = push_frames(&mut out.ring, &self.pending[self.pending_at..]);
            self.pending_at += n;
            let done = self.pending_at == self.pending.len();
            self.written += (n / 2) as u64;
            if done {
                self.pending.clear();
                self.pending_at = 0;
            } else {
                // Full: wait for the device to drain it.
                self.refilling = false;
            }
            return n > 0;
        }
        let progressed = self.produce();
        if !progressed {
            self.refilling = false;
        }
        progressed
    }

    /// Decodes one step into `pending`, which must be empty. Returns whether anything happened.
    fn produce(&mut self) -> bool {
        if self.slots.is_empty() {
            return false;
        }
        if self.fade.is_some() {
            return self.fade_step();
        }
        if self.head_done {
            return self.advance_head();
        }
        let plan = self.auto_fade();
        let from = self.pending.len();
        let Some(head) = self.slots.back_mut() else {
            return false;
        };
        let before = head.out_pos();
        match head.fill(&mut self.pending) {
            Ok(more) => {
                // A crossfade counts in the head's own frames.
                if plan.is_none() {
                    self.nudge.process(&mut self.pending, from, !more);
                }
                self.head_done = !more;
                self.starved = false;
            }
            Err(Error::Buffering) => {
                self.starved = true;
                return false;
            }
            Err(e) => {
                let (id, message) = (head.id.clone(), e.to_string());
                tracing::warn!(%id, "decode failed: {message}");
                self.emit(EngineEvent::Error { id, message });
                self.head_done = true;
            }
        }
        // This chunk crossed into the overlap (or the successor arrived late, after its start:
        // then the overlap is what is left of the head).
        if let Some(fade) = plan
            && before < fade.start + fade.len
        {
            let start = fade.start.max(before);
            let after = before + ((self.pending.len() - from) / 2) as u64;
            if after > start {
                let tail = self.pending.split_off(from + 2 * (start - before) as usize);
                let b = self.next.take().expect("planned with a successor");
                match fade.smart {
                    Some(plan) => self.begin_smart(b, plan, tail),
                    None => {
                        let len = fade.start + fade.len - start;
                        self.begin_plain(b, len, tail, fade.b_start_ms)
                    }
                }
            }
        }
        true
    }

    /// The transition into the opened successor, when they overlap: a smart one while it can
    /// still start where planned, else the plain crossfade.
    fn auto_fade(&self) -> Option<AutoFade> {
        let (a, b) = (self.slots.back()?, self.next.as_ref()?);
        if !b.crossfade {
            return None;
        }
        // Sought past where the transition starts: play to the end, then gapless.
        let sought = self
            .seek_mark
            .and_then(|(seq, at)| (seq == a.seq).then_some(at));
        if let Some(plan) = self.smart_plan(a, b)
            && a.out_pos() <= plan.start
        {
            return Some(AutoFade {
                start: plan.start,
                len: plan.len,
                smart: Some(plan),
                b_start_ms: 0,
            });
        }
        if self.crossfade_ms == 0 {
            return None;
        }
        // Analysed tracks: the fade ends where the outgoing track goes silent, and the
        // incoming one starts where its sound does.
        let rate = self.rate() as u64;
        let (mut la, mut lb) = (a.out_len()?, b.out_len()?);
        let a_end = a.analysis.as_deref().filter(|x| x.usable()).map(|x| x.end_ms);
        let b_start_ms = b
            .analysis
            .as_deref()
            .filter(|x| x.usable())
            .map_or(0, |x| x.start_ms);
        // (Not for less silence than the analysis resolves: its 250 ms blocks.)
        if let Some(end) = a_end.map(|ms| ms * rate / 1000)
            && la > end + rate / 4
        {
            la = end;
        }
        lb = lb.saturating_sub(b_start_ms * rate / 1000);
        let len = (rate * self.crossfade_ms as u64 / 1000)
            .min(la / 2)
            .min(lb / 2);
        (len > 0 && sought.is_none_or(|at| at < la - len)).then_some(AutoFade {
            start: la - len,
            len,
            smart: None,
            b_start_ms,
        })
    }

    fn smart_plan(&self, a: &Pipeline, b: &Pipeline) -> Option<SmartPlan> {
        if !self.smart {
            return None;
        }
        let (aa, ba) = (a.analysis.as_deref()?, b.analysis.as_deref()?);
        smart::plan(aa, ba, a.duration_ms()?, b.duration_ms()?, self.rate())
    }

    /// Starts a planned smart transition: `b` from its first beat, positions corrected for
    /// the tempo change of the overlap.
    fn begin_smart(&mut self, mut b: Pipeline, plan: SmartPlan, a_tail: Vec<f32>) {
        if plan.b_start_ms > 0
            && let Err(e) = b.seek(plan.b_start_ms)
        {
            self.emit_error(b.id.clone(), e);
        }
        let b_ms = plan.timeline_start_ms(self.rate());
        self.begin_fade(b, plan.len, a_tail, true, b_ms, Some(plan));
    }

    /// Starts the plain crossfade into `b`, from `b_start_ms` (its leading silence skipped).
    fn begin_plain(&mut self, mut b: Pipeline, len: u64, a_tail: Vec<f32>, b_start_ms: u64) {
        if b_start_ms > 0
            && let Err(e) = b.seek(b_start_ms)
        {
            self.emit_error(b.id.clone(), e);
        }
        self.begin_fade(b, len, a_tail, true, b_start_ms, None);
    }

    /// Feeds the mixer from whichever side it waits for, or mixes. Returns whether anything
    /// happened (not while a side waits for its download).
    fn fade_step(&mut self) -> bool {
        let Some(fade) = &mut self.fade else {
            return false;
        };
        let mut failed = None;
        if fade.mix.needs_a() {
            let a = match &mut fade.a {
                Some(a) => Some(a),
                None => self.slots.iter_mut().find(|p| p.seq == fade.a_seq),
            };
            let res = match a {
                Some(a) => a.fill(&mut fade.mix.a.buf).map_err(|e| (a.id.clone(), e)),
                None => Ok(false),
            };
            fade.mix.a.ended = match res {
                Ok(more) => !more,
                Err((_, Error::Buffering)) => {
                    self.starved = true;
                    return false;
                }
                Err(f) => {
                    failed = Some(f);
                    true
                }
            };
        } else if fade.mix.needs_b() {
            let Some(head) = self.slots.back_mut() else {
                return false;
            };
            match &mut fade.stretch {
                Some(vs) => {
                    if vs.wants_input() {
                        vs.input_ended = match head.fill(&mut vs.raw) {
                            Ok(more) => !more,
                            Err(Error::Buffering) => {
                                self.starved = true;
                                return false;
                            }
                            Err(e) => {
                                failed = Some((head.id.clone(), e));
                                true
                            }
                        };
                        self.head_done = vs.input_ended;
                    }
                    vs.produce(&mut fade.mix.b.buf);
                    fade.mix.b.ended = vs.dry();
                }
                None => {
                    fade.mix.b.ended = match head.fill(&mut fade.mix.b.buf) {
                        Ok(more) => !more,
                        Err(Error::Buffering) => {
                            self.starved = true;
                            return false;
                        }
                        Err(e) => {
                            failed = Some((head.id.clone(), e));
                            true
                        }
                    };
                    self.head_done = fade.mix.b.ended;
                }
            }
        } else {
            fade.mix.mix(&mut self.pending);
            if fade.mix.finished() {
                let fade = self.fade.take().expect("fading");
                self.pending.extend_from_slice(&fade.mix.into_rest());
                if let Some(vs) = fade.stretch {
                    self.pending.extend_from_slice(&vs.into_rest());
                }
            }
        }
        self.starved = false;
        if let Some((id, e)) = failed {
            tracing::warn!(%id, "decode failed: {e}");
            self.emit_error(id, e);
        }
        true
    }

    /// The head is fully in the ring: continue with the successor, or mark the end.
    fn advance_head(&mut self) -> bool {
        if self.next.is_none() {
            self.open_next();
        }
        match self.next.take() {
            Some(p) => {
                self.start_head(p, 0, false);
                true
            }
            // A streamed successor whose header is still downloading.
            None if self.next_src.is_some() => {
                self.starved = true;
                false
            }
            None => {
                self.timeline.push_end(self.written);
                false
            }
        }
    }

    /// Opens the queued successor, unless it is a stream whose header is not there yet.
    fn open_next(&mut self) {
        let Some(src) = self.next_src.take_if(|s| s.open.ready()) else {
            return;
        };
        let id = src.id.clone();
        match self.open_pipeline(src.clone()) {
            Ok(mut p) => {
                if self.fades() && p.crossfade {
                    p.measure();
                }
                self.next = Some(p);
            }
            Err(Error::Buffering) => self.next_src = Some(src),
            Err(e) => {
                self.emit_error(id, e);
                self.need_next_sent = false;
            }
        }
    }

    fn tick(&mut self) {
        let consumed = self.consumed();
        self.timeline.advance(consumed, &mut self.transitions);
        for t in std::mem::take(&mut self.transitions) {
            if let Transition::Started { seq, .. } = &t {
                while self.slots.len() > 1 && self.slots.front().is_some_and(|p| p.seq != *seq) {
                    let p = self.slots.pop_front().expect("len > 1");
                    // A track fading out is no longer audible-first but still feeds the mixer.
                    if let Some(f) = &mut self.fade
                        && f.a_seq == p.seq
                    {
                        f.a = Some(p);
                    }
                }
            }
            self.emit_transition(t);
        }
        if self.timeline.ended() && self.playing {
            self.set_playing(false);
        }

        let lead = NEXT_LEAD_MS + self.crossfade_ms as u64;
        let near_end = self.slots.back().is_some_and(|head| {
            self.head_done
                || head.duration_ms().is_some_and(|d| {
                    // A smart transition may start in the outro, well before the end.
                    let (smart, silence) = match head.analysis.as_deref() {
                        Some(a) if self.smart => (NEXT_LEAD_MS + smart::lead_ms(a, d), 0),
                        // The plain crossfade ends where the sound does.
                        Some(a) if a.usable() => (0, d.saturating_sub(a.end_ms)),
                        _ => (0, 0),
                    };
                    d.saturating_sub(head.position_ms()) <= (lead + silence).max(smart)
                })
        });
        if near_end && self.next.is_none() {
            self.open_next();
            if self.next.is_none() && self.next_src.is_none() && !self.need_next_sent {
                self.need_next_sent = true;
                let id = self.slots.back().map(|p| p.id.clone()).unwrap_or_default();
                self.emit(EngineEvent::NeedNext { id });
            }
        }

        // Right after a start or a seek the true place is wanted sooner: a room waits for it.
        let every = if self.primed_at.elapsed() < SOON { POSITION_SOON } else { POSITION_EVERY };
        if self.playing && self.last_position.elapsed() >= every {
            self.last_position = Instant::now();
            if let Some((id, ms)) = self.timeline.position(consumed) {
                self.emit(EngineEvent::Position {
                    id: id.to_string(),
                    ms,
                });
            }
        }
        self.check_buffering();
    }

    /// Buffering(true) on an underrun of a slow source, or as soon as a starved stream has let
    /// the queue run nearly dry (at once after a load or seek); `false` once refilled.
    fn check_buffering(&mut self) {
        let mut underrun = false;
        // Without a device (tests) there is no ring to refill.
        let mut refilled = !self.starved;
        if let Some(out) = &self.out {
            let underruns = out.shared.underruns.load(Ordering::Relaxed);
            underrun = underruns > self.underruns_seen;
            self.underruns_seen = underruns;
            let filled = out.ring.buffer().capacity() - out.ring.slots();
            refilled &= filled >= out.ring.buffer().capacity() / 3;
        }
        let low = self.rate() as u64 * RING_MS as u64 / 3000;
        let dry = self.queued_end().saturating_sub(self.consumed()) < low;
        let active = self.playing && !self.timeline.ended();
        let starving = active
            && (self.starved && dry
                || underrun && !self.head_done && self.primed_at.elapsed() > PRIME_GRACE);
        if starving && !self.buffering {
            self.buffering = true;
            self.emit(EngineEvent::Buffering(true));
        } else if self.buffering && (!active || refilled) {
            self.buffering = false;
            self.emit(EngineEvent::Buffering(false));
        }
    }
}

/// Listening bench (`tools/mixbench`): renders an automatic transition offline through the
/// engine's own decode/mix path, without an output device.
#[cfg(feature = "bench")]
#[doc(hidden)]
pub mod bench {
    use super::*;

    /// A smart plan as the engine would run it (frames at [`RATE`]).
    #[derive(Debug, Clone, PartialEq)]
    pub struct BenchPlan {
        /// Frame of the outgoing track where the overlap starts.
        pub start: u64,
        pub len: u64,
        pub b_start_ms: u64,
        pub speed: f64,
        pub ramp: u64,
        /// "blend" or "echo".
        pub style: &'static str,
        /// Blend: frames over which B rises; echo: the cut.
        pub rise: u64,
        pub swap_at: u64,
        pub swap_len: u64,
        /// Echo delay, frames.
        pub delay: u64,
    }

    impl From<SmartPlan> for BenchPlan {
        fn from(p: SmartPlan) -> Self {
            Self {
                start: p.start,
                len: p.len,
                b_start_ms: p.b_start_ms,
                speed: p.speed,
                ramp: p.ramp,
                style: match p.style {
                    smart::Style::Blend => "blend",
                    smart::Style::Echo => "echo",
                },
                rise: p.rise,
                swap_at: p.swap_at,
                swap_len: p.swap_len,
                delay: p.delay,
            }
        }
    }

    /// The engine's output rate without a device.
    pub const RATE: u32 = FALLBACK_RATE;

    /// [`smart::plan`] for two analyses at [`RATE`].
    pub fn plan(a: &TrackAnalysis, b: &TrackAnalysis, a_ms: u64, b_ms: u64) -> Option<BenchPlan> {
        smart::plan(a, b, a_ms, b_ms, RATE).map(Into::into)
    }

    pub struct Rendered {
        pub rate: u32,
        /// Interleaved stereo.
        pub pcm: Vec<f32>,
        /// Where in the outgoing track the clip starts.
        pub a_from_ms: u64,
        /// Clip frame where the overlap starts, and its length (0: a gapless join).
        pub transition_at: u64,
        pub overlap: u64,
        /// The smart plan the engine ran, `None` for the plain crossfade.
        pub smart: Option<BenchPlan>,
    }

    fn state(smart: bool, crossfade_ms: u32) -> (State, Receiver<EngineEvent>) {
        let (tx, rx) = crossbeam_channel::unbounded();
        let mut st = State::new(tx);
        // Never a device: everything decoded counts as played at once.
        st.open_output = Box::new(|_, _, _| Err(Error::Output("offline bench".into())));
        st.smart = smart;
        st.crossfade_ms = crossfade_ms;
        (st, rx)
    }

    /// Plays `a` into `b` the way the engine does at the end of `a` (smart transitions on or
    /// off, `crossfade_ms` for the plain crossfade), keeping `pre_ms` before the overlap and
    /// `post_ms` after it.
    pub fn render_transition(
        a: Source,
        b: Source,
        smart: bool,
        crossfade_ms: u32,
        pre_ms: u64,
        post_ms: u64,
    ) -> Result<Rendered> {
        // Where the transition starts, planned with both tracks open.
        let (mut st, _rx) = state(smart, crossfade_ms);
        let p = st.open_pipeline(a.clone())?;
        st.start_head(p, 0, false);
        st.next_src = Some(b.clone());
        st.open_next();
        let rate = st.rate();
        let (start, len, plan) = match st.auto_fade() {
            Some(f) => (f.start, f.len, f.smart),
            None => {
                let end = st.slots.back().and_then(|p| p.out_len()).unwrap_or(0);
                (end, 0, None)
            }
        };

        // The same again from shortly before it.
        let (mut st, rx) = state(smart, crossfade_ms);
        let mut p = st.open_pipeline(a)?;
        let a_from_ms = (start * 1000 / rate as u64).saturating_sub(pre_ms);
        if a_from_ms > 0 {
            p.seek(a_from_ms)?;
        }
        let clip_start = p.out_pos();
        st.start_head(p, a_from_ms, false);
        st.next_src = Some(b);
        st.open_next();
        let transition_at = start.saturating_sub(clip_start);
        let until = transition_at + len + post_ms * rate as u64 / 1000;
        let mut pcm = Vec::new();
        while ((pcm.len() / 2) as u64) < until {
            st.tick();
            let more = st.produce();
            st.written += (st.pending.len() / 2) as u64;
            pcm.append(&mut st.pending);
            rx.try_iter().for_each(drop);
            if !more && st.fade.is_none() && st.head_done && st.next.is_none() {
                break;
            }
        }
        pcm.truncate(until as usize * 2);
        Ok(Rendered {
            rate,
            pcm,
            a_from_ms,
            transition_at,
            overlap: len,
            smart: plan.map(Into::into),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::SparseCacheFile;
    use crate::decoder::tests::fixture;

    const RATE: u64 = FALLBACK_RATE as u64;
    /// One Opus frame (20 ms) at the output rate: the granularity of a decode step.
    const FRAME: u64 = RATE / 50;
    /// 2 s at 440 Hz and 1 s at 660 Hz.
    const A: &str = "sine_opus.webm";
    const B: &str = "sine2_opus.webm";

    fn src(name: &str, crossfade: bool) -> Source {
        let mut s = Source::file(name, fixture(name), 0.0);
        s.crossfade = crossfade;
        s
    }

    #[derive(Default)]
    struct Played {
        pcm: Vec<f32>,
        /// Events with the number of frames played when they were emitted.
        events: Vec<(u64, EngineEvent)>,
    }

    impl Played {
        fn frames(&self) -> u64 {
            self.pcm.len() as u64 / 2
        }

        fn at(&self, f: impl Fn(&EngineEvent) -> bool) -> u64 {
            let mut hits = self.events.iter().filter(|(_, e)| f(e));
            let (at, _) = hits.next().expect("event emitted");
            assert!(hits.next().is_none(), "emitted once");
            *at
        }

        fn ended_ms(&self, name: &str) -> u64 {
            self.events
                .iter()
                .find_map(|(_, e)| match e {
                    EngineEvent::Ended { id, played_ms, .. } if id == name => Some(*played_ms),
                    _ => None,
                })
                .expect("ended")
        }

        /// Started (`+id`) and Ended (`-id`, `-id!` when cut short) in order.
        fn story(&self) -> Vec<String> {
            let name = |id: &str| if id == A { "a" } else { "b" };
            self.events
                .iter()
                .filter_map(|(_, e)| match e {
                    EngineEvent::Started { id, .. } => Some(format!("+{}", name(id))),
                    EngineEvent::Ended { id, completed, .. } => Some(format!(
                        "-{}{}",
                        name(id),
                        if *completed { "" } else { "!" }
                    )),
                    _ => None,
                })
                .collect()
        }

        fn rms(&self, from: u64, frames: u64) -> f32 {
            let s = &self.pcm[from as usize * 2..(from + frames) as usize * 2];
            (s.iter().map(|x| x * x).sum::<f32>() / s.len() as f32).sqrt()
        }
    }

    /// An engine state without a device, `a` as the head and `b` queued after it. Without a
    /// device `consumed` follows `written`: everything decoded counts as played at once.
    fn start(crossfade_ms: u32, a: &str, b: Option<Source>) -> (State, Receiver<EngineEvent>) {
        let (tx, rx) = crossbeam_channel::unbounded();
        let mut st = State::new(tx);
        st.crossfade_ms = crossfade_ms;
        let p = Pipeline::open(src(a, true), st.rate()).unwrap();
        st.start_head(p, 0, false);
        st.next_src = b;
        (st, rx)
    }

    /// Decodes until `until` frames were played or everything ended.
    fn play(st: &mut State, rx: &Receiver<EngineEvent>, out: &mut Played, until: u64) {
        let mut more = true;
        while more && st.written < until {
            st.tick();
            out.events.extend(rx.try_iter().map(|e| (st.written, e)));
            more = st.produce();
            st.written += (st.pending.len() / 2) as u64;
            out.pcm.append(&mut st.pending);
        }
        st.tick();
        out.events.extend(rx.try_iter().map(|e| (st.written, e)));
    }

    fn run(crossfade_ms: u32, a: &str, b: Source) -> Played {
        let (mut st, rx) = start(crossfade_ms, a, Some(b));
        let mut p = Played::default();
        play(&mut st, &rx, &mut p, u64::MAX);
        p
    }

    #[test]
    fn crossfade_overlaps_the_tracks() {
        let x = 300 * RATE / 1000;
        let p = run(300, A, src(B, true));
        assert!(p.frames().abs_diff(3 * RATE - x) <= FRAME, "{}", p.frames());
        assert_eq!(p.story(), ["+a", "+b", "-a", "-b"]);
        let start_b = p.at(|e| matches!(e, EngineEvent::Started { id, .. } if id == B));
        let end_a = p.at(|e| matches!(e, EngineEvent::Ended { id, .. } if id == A));
        assert!(
            start_b.abs_diff(2 * RATE - x) <= 2 * FRAME,
            "B starts at {start_b}"
        );
        assert!(end_a.abs_diff(2 * RATE) <= 2 * FRAME, "A ends at {end_a}");
        assert!((end_a - start_b).abs_diff(x) <= FRAME);
        assert!(p.ended_ms(A).abs_diff(2000) <= 20);
        assert!(p.ended_ms(B).abs_diff(1000) <= 20);

        // Equal power: mid-overlap loudness matches a single track (the cross term of two
        // sines averages out over 50 ms).
        let w = RATE / 20;
        let ratio = p.rms(2 * RATE - x / 2 - w / 2, w) / p.rms(RATE / 2, w);
        assert!((ratio - 1.0).abs() < 0.05, "power ratio {ratio}");

        // Resampled fragmented AAC, whose length is only known by counting packets (it keeps up
        // to one AAC frame of padding).
        let p = run(300, "sine_aac.m4a", src("sine2_aac.m4a", true));
        let tolerance = RATE * 24 / 1000;
        assert!(
            p.frames().abs_diff(3 * RATE - x) <= tolerance,
            "{}",
            p.frames()
        );
    }

    #[test]
    fn crossfade_is_clamped_to_half_a_track() {
        let x = RATE / 2;
        let p = run(5000, A, src(B, true));
        assert!(p.frames().abs_diff(3 * RATE - x) <= FRAME, "{}", p.frames());
        let start_b = p.at(|e| matches!(e, EngineEvent::Started { id, .. } if id == B));
        assert!(
            start_b.abs_diff(2 * RATE - x) <= 2 * FRAME,
            "B starts at {start_b}"
        );
    }

    /// A beat grid: bars of `4 · 60 / bpm` s, audible from 0 to `end_ms`.
    fn grid(bpm: f32, beat_ms: f32, end_ms: u64, outro_start_ms: u64) -> TrackAnalysis {
        TrackAnalysis {
            bpm,
            beat_ms,
            key: None,
            start_ms: 0,
            end_ms,
            intro_end_ms: 0,
            outro_start_ms,
        }
    }

    fn analysed(name: &str, a: TrackAnalysis, crossfade: bool) -> Source {
        let mut s = src(name, crossfade);
        s.analysis = Some(Arc::new(a));
        s
    }

    /// A (2 s) at "480 BPM" — bars of 500 ms, no outro — into B (1 s) at "500 BPM" with its
    /// first beat at 20 ms.
    fn smart_run(crossfade_ms: u32, b: Source) -> Played {
        let (mut st, rx) = smart_start(crossfade_ms, b);
        let mut p = Played::default();
        play(&mut st, &rx, &mut p, u64::MAX);
        p
    }

    fn smart_start(crossfade_ms: u32, b: Source) -> (State, Receiver<EngineEvent>) {
        let (tx, rx) = crossbeam_channel::unbounded();
        let mut st = State::new(tx);
        st.crossfade_ms = crossfade_ms;
        st.smart = true;
        let a = st
            .open_pipeline(analysed(A, grid(480.0, 0.0, 2000, 2000), true))
            .unwrap();
        st.start_head(a, 0, false);
        st.next_src = Some(b);
        (st, rx)
    }

    fn b_grid() -> TrackAnalysis {
        grid(500.0, 20.0, 1000, 900)
    }

    /// Frequency of a sine from its zero crossings.
    fn frequency(pcm: &[f32], from: u64, frames: u64) -> f64 {
        let s: Vec<f32> = (from..from + frames).map(|f| pcm[2 * f as usize]).collect();
        let crossings = s.windows(2).filter(|w| (w[0] < 0.0) != (w[1] < 0.0)).count();
        crossings as f64 / 2.0 / (frames as f64 / RATE as f64)
    }

    #[test]
    fn smart_transition_starts_on_the_planned_downbeat() {
        let p = smart_run(0, analysed(B, b_grid(), true));
        // The plan: one bar (500 ms) from A's downbeat at 1.5 s; B from 20 ms at 0.96× speed
        // (120 ms beats stretched to A's 125 ms), gliding back to 1× over the last 250 ms.
        let (start, len) = (3 * RATE / 2, RATE / 2);
        let drift = (0.96 - 1.0) * (RATE as f64 / 4.0 + RATE as f64 / 8.0);
        let b_rest = (RATE as f64 * 0.98 - len as f64 - drift) as u64;
        assert_eq!(p.story(), ["+a", "+b", "-a", "-b"]);
        let start_b = p.at(|e| matches!(e, EngineEvent::Started { id, .. } if id == B));
        let end_a = p.at(|e| matches!(e, EngineEvent::Ended { id, .. } if id == A));
        assert!(start_b.abs_diff(start) <= 2 * FRAME, "B starts at {start_b}");
        assert!(end_a.abs_diff(start + len) <= 2 * FRAME, "A ends at {end_a}");
        assert!(
            p.frames().abs_diff(start + len + b_rest) <= 2 * FRAME,
            "{} frames",
            p.frames()
        );
        assert!(p.ended_ms(A).abs_diff(2000) <= 20);
        // B's positions count from where its tempo-matched start puts them.
        assert!(p.ended_ms(B).abs_diff(1000) <= 25, "{}", p.ended_ms(B));
        // After the overlap B plays at its own speed and pitch.
        let f = frequency(&p.pcm, start + len + RATE / 20, RATE / 5);
        assert!((f - 660.0).abs() < 10.0, "{f} Hz");
        // Before it, A alone.
        let f = frequency(&p.pcm, RATE / 2, RATE / 5);
        assert!((f - 440.0).abs() < 10.0, "{f} Hz");
    }

    #[test]
    fn smart_transitions_fall_back_without_analysis_and_keep_albums_gapless() {
        // Not analysed yet: the plain crossfade, exactly.
        let plain = run(300, A, src(B, true));
        let p = smart_run(300, src(B, true));
        assert!(p.pcm == plain.pcm, "plain crossfade");
        // Same album: gapless even with both analysed.
        let mut reference = Vec::new();
        for name in [A, B] {
            let mut p = Pipeline::open(src(name, true), FALLBACK_RATE).unwrap();
            while p.fill(&mut reference).unwrap() {}
        }
        let p = smart_run(300, analysed(B, b_grid(), false));
        assert!(p.pcm == reference, "gapless");
    }

    #[test]
    fn analysis_arriving_late_reaches_the_queued_successor() {
        let (tx, rx) = crossbeam_channel::unbounded();
        let mut st = State::new(tx);
        st.handle(Command::Smart(true));
        let a = st
            .open_pipeline(analysed(A, grid(480.0, 0.0, 2000, 2000), true))
            .unwrap();
        st.start_head(a, 0, false);
        st.next_src = Some(src(B, true));
        st.handle(Command::Analysis {
            id: B.into(),
            analysis: Some(Arc::new(b_grid())),
        });
        let mut p = Played::default();
        play(&mut st, &rx, &mut p, u64::MAX);
        let start_b = p.at(|e| matches!(e, EngineEvent::Started { id, .. } if id == B));
        assert!(start_b.abs_diff(3 * RATE / 2) <= 2 * FRAME, "B starts at {start_b}");
    }

    #[test]
    fn plain_crossfade_skips_analysed_silence() {
        // Smart transitions off. A's analysis has its sound end at 1.25 s (the rest of its 2 s
        // counts as silence), B's start at 250 ms: the 300 ms fade ends where A's sound does
        // and B enters where its sound starts.
        let (tx, rx) = crossbeam_channel::unbounded();
        let mut st = State::new(tx);
        st.crossfade_ms = 300;
        let a = st
            .open_pipeline(analysed(A, grid(0.0, 0.0, 1250, 1250), true))
            .unwrap();
        st.start_head(a, 0, false);
        let mut b = grid(0.0, 0.0, 1000, 1000);
        b.start_ms = 250;
        st.next_src = Some(analysed(B, b, true));
        let mut p = Played::default();
        play(&mut st, &rx, &mut p, u64::MAX);
        assert_eq!(p.story(), ["+a", "+b", "-a", "-b"]);
        let start_b = p.at(|e| matches!(e, EngineEvent::Started { id, .. } if id == B));
        assert!(start_b.abs_diff(RATE * 95 / 100) <= 2 * FRAME, "B starts at {start_b}");
        // 0.95 s of A, the 0.3 s fade, then B's 0.45 s from 0.55 s on.
        assert!(p.frames().abs_diff(RATE * 170 / 100) <= 2 * FRAME, "{}", p.frames());
        assert!(p.ended_ms(B).abs_diff(1000) <= 25, "{}", p.ended_ms(B));
    }

    /// The place the engine names after `st.written` frames were played.
    fn place(st: &State) -> u64 {
        st.timeline.position(st.written).unwrap().1
    }

    #[test]
    fn a_nudged_track_keeps_its_own_positions_and_hands_over_gapless() {
        for (speed, frames) in [(1.01f32, 2.0 * RATE as f64 / 1.01), (0.99, 2.0 * RATE as f64 / 0.99)] {
            let (mut st, rx) = start(0, A, Some(src(B, false)));
            let mut p = Played::default();
            st.handle(Command::Speed(speed));
            play(&mut st, &rx, &mut p, RATE);
            let truth = st.written as f64 * f64::from(speed) * 1000.0 / RATE as f64;
            assert!((place(&st) as f64 - truth).abs() <= 1.0, "{speed}: {} and {truth}", place(&st));
            // The decoder and the named place agree.
            assert!(st.slots.back().unwrap().position_ms().abs_diff(place(&st)) <= 1, "{speed}");
            play(&mut st, &rx, &mut p, u64::MAX);
            assert_eq!(p.story(), ["+a", "-a", "+b", "-b"]);
            let start_b = p.at(|e| matches!(e, EngineEvent::Started { id, .. } if id == B));
            assert!((start_b as f64 - frames).abs() <= 2.0 * FRAME as f64, "{speed}: {start_b}");
            assert!(p.ended_ms(A).abs_diff(2_000) <= 2, "{speed}: {}", p.ended_ms(A));
            assert!(p.ended_ms(B).abs_diff(1_000) <= 2, "the next one too: {}", p.ended_ms(B));
        }
    }

    #[test]
    fn a_nudge_taken_back_keeps_what_it_gained() {
        let (mut st, rx) = start(0, A, None);
        let mut p = Played::default();
        play(&mut st, &rx, &mut p, RATE / 4);
        st.handle(Command::Speed(1.01));
        play(&mut st, &rx, &mut p, RATE / 4 + RATE / 2);
        st.handle(Command::Speed(1.0));
        play(&mut st, &rx, &mut p, RATE * 3 / 2);
        let gained = place(&st) as i64 - (st.written * 1000 / RATE) as i64;
        assert!((4..=6).contains(&gained), "{gained} ms");
        assert!(st.slots.back().unwrap().position_ms().abs_diff(place(&st)) <= 1);
        // A seek starts from the place asked for.
        st.handle(Command::Speed(0.99));
        st.handle(Command::Seek(500));
        assert_eq!(place(&st), 500);
    }

    #[test]
    fn no_crossfade_stays_bit_exact_gapless() {
        let mut reference = Vec::new();
        for name in [A, B] {
            let mut p = Pipeline::open(src(name, true), FALLBACK_RATE).unwrap();
            while p.fill(&mut reference).unwrap() {}
        }
        for (crossfade_ms, allowed) in [(0, true), (3000, false)] {
            let p = run(crossfade_ms, A, src(B, allowed));
            assert!(
                p.pcm == reference,
                "{crossfade_ms} ms, {allowed}: not gapless"
            );
            assert_eq!(p.story(), ["+a", "-a", "+b", "-b"]);
        }
    }

    #[test]
    fn each_side_of_a_crossfade_keeps_its_own_gain() {
        let unity = run(300, A, src(B, true));
        let (mut st, rx) = start(300, A, Some(src(B, true)));
        let mut p = Played::default();
        play(&mut st, &rx, &mut p, RATE / 2);
        // A's loudness arrives while it plays, B's while it waits as the successor.
        st.handle(Command::Gain {
            id: A.into(),
            db: -6.0,
        });
        st.handle(Command::Gain {
            id: B.into(),
            db: -12.0,
        });
        play(&mut st, &rx, &mut p, u64::MAX);
        assert_eq!(p.frames(), unity.frames());

        let w = RATE / 20;
        let ratio = |at: u64| p.rms(at, w) / unity.rms(at, w);
        assert!((ratio(RATE / 4) - 1.0).abs() < 1e-3, "before: unity");
        assert!((ratio(RATE) - 0.501).abs() < 0.01, "A: {}", ratio(RATE));
        let end = p.frames();
        let b = ratio(end - RATE / 4);
        assert!((b - 0.251).abs() < 0.01, "B: {b}");
        // Mid-overlap the mix lies between the two gains.
        let x = 300 * RATE / 1000;
        let mid = ratio(2 * RATE - x / 2 - w / 2);
        assert!(mid < 0.5 && mid > 0.25, "overlap: {mid}");
    }

    #[test]
    fn normalization_toggles_on_the_playing_track() {
        let (tx, rx) = crossbeam_channel::unbounded();
        let mut st = State::new(tx);
        let quiet = Source::file(A, fixture(A), -6.0);
        let head = st.open_pipeline(quiet).unwrap();
        st.start_head(head, 0, false);
        let mut p = Played::default();
        play(&mut st, &rx, &mut p, RATE / 2);
        st.handle(Command::Normalize(false));
        play(&mut st, &rx, &mut p, RATE);
        st.handle(Command::Normalize(true));
        play(&mut st, &rx, &mut p, u64::MAX);

        let unity = run(0, A, src(B, true));
        let w = RATE / 20;
        let ratio = |at: u64| p.rms(at, w) / unity.rms(at, w);
        assert!((ratio(RATE / 4) - 0.501).abs() < 0.01, "on: {}", ratio(RATE / 4));
        assert!((ratio(3 * RATE / 4) - 1.0).abs() < 0.01, "off: {}", ratio(3 * RATE / 4));
        assert!((ratio(3 * RATE / 2) - 0.501).abs() < 0.01, "on again");
        // A new track opens with the setting as it is now.
        st.handle(Command::Normalize(false));
        let p2 = st.open_pipeline(Source::file(B, fixture(B), -6.0)).unwrap();
        st.start_head(p2, 0, false);
        let mut q = Played::default();
        play(&mut st, &rx, &mut q, RATE / 4);
        let mut reference = Vec::new();
        let mut r = Pipeline::open(src(B, true), FALLBACK_RATE).unwrap();
        while reference.len() < q.pcm.len() && r.fill(&mut reference).unwrap() {}
        assert_eq!(q.pcm[..], reference[..q.pcm.len()]);
    }

    #[test]
    fn manual_crossfade_from_the_playing_position() {
        let (mut st, rx) = start(0, A, None);
        st.set_playing(true);
        let mut p = Played::default();
        play(&mut st, &rx, &mut p, RATE / 2);
        let from = st.written;
        st.crossfade_to(src(B, true), 400);
        play(&mut st, &rx, &mut p, u64::MAX);

        let x = 400 * RATE / 1000;
        assert!(p.frames().abs_diff(from + RATE) <= FRAME, "{}", p.frames());
        assert_eq!(p.story(), ["+a", "+b", "-a!", "-b"]);
        let start_b = p.at(|e| matches!(e, EngineEvent::Started { id, .. } if id == B));
        let end_a = p.at(|e| matches!(e, EngineEvent::Ended { id, .. } if id == A));
        assert!(
            start_b - from <= FRAME,
            "B starts at {start_b}, faded from {from}"
        );
        assert!(end_a.abs_diff(from + x) <= 2 * FRAME, "A ends at {end_a}");
        assert!(p.ended_ms(A).abs_diff((from + x) * 1000 / RATE) <= 20);
    }

    #[test]
    fn seek_during_overlap_keeps_the_incoming_track() {
        let x = 400 * RATE / 1000;
        let (mut st, rx) = start(400, A, Some(src(B, true)));
        let mut p = Played::default();
        play(&mut st, &rx, &mut p, 2 * RATE - x / 2);
        assert!(
            st.fade.as_ref().is_some_and(|f| f.a.is_some()),
            "mid-overlap, A only feeds the mixer"
        );
        assert_eq!(st.slots.len(), 1);

        st.seek(200);
        p.events.extend(rx.try_iter().map(|e| (st.written, e)));
        assert!(st.fade.is_none());
        assert_eq!(st.timeline.position(st.written), Some((B, 200)));
        assert_eq!(p.story(), ["+a", "+b", "-a"]);
        assert!(
            p.events
                .iter()
                .any(|(_, e)| matches!(e, EngineEvent::Position { id, ms: 200 } if id == B))
        );

        let seeked = st.written;
        play(&mut st, &rx, &mut p, u64::MAX);
        assert_eq!(p.story(), ["+a", "+b", "-a", "-b"]);
        assert!((p.frames() - seeked).abs_diff(RATE * 8 / 10) <= FRAME);
    }

    /// Plays `st` to `RATE / 2`, seeks A to `ms` and plays the rest: frames played after the
    /// seek.
    fn seek_and_play(st: &mut State, rx: &Receiver<EngineEvent>, p: &mut Played, ms: u64) -> u64 {
        play(st, rx, p, RATE / 2);
        st.seek(ms);
        let seeked = st.written;
        play(st, rx, p, u64::MAX);
        p.frames() - seeked
    }

    #[test]
    fn seek_into_the_crossfade_tail_plays_to_the_end() {
        // The 400 ms crossfade would start at 1.6 s: sought past it, A ends, then B, gapless.
        let (mut st, rx) = start(400, A, Some(src(B, true)));
        let mut p = Played::default();
        let after = seek_and_play(&mut st, &rx, &mut p, 1800);
        assert_eq!(p.story(), ["+a", "-a", "+b", "-b"]);
        assert!(after.abs_diff(RATE * 12 / 10) <= FRAME, "{after}");
        assert!(p.ended_ms(A).abs_diff(2000) <= 20);

        // Before the tail: the crossfade as usual.
        let (mut st, rx) = start(400, A, Some(src(B, true)));
        let mut p = Played::default();
        let after = seek_and_play(&mut st, &rx, &mut p, 1000);
        assert_eq!(p.story(), ["+a", "+b", "-a", "-b"]);
        assert!(after.abs_diff(RATE * 16 / 10) <= FRAME, "{after}");
    }

    #[test]
    fn seek_into_the_smart_transition_plays_to_the_end() {
        // The smart transition would start at 1.5 s, the 300 ms crossfade at 1.7 s.
        let (mut st, rx) = smart_start(300, analysed(B, b_grid(), true));
        let mut p = Played::default();
        let after = seek_and_play(&mut st, &rx, &mut p, 1800);
        assert_eq!(p.story(), ["+a", "-a", "+b", "-b"]);
        assert!(after.abs_diff(RATE * 12 / 10) <= FRAME, "{after}");

        // Before the smart start: the planned transition on its downbeat.
        let (mut st, rx) = smart_start(300, analysed(B, b_grid(), true));
        let mut p = Played::default();
        seek_and_play(&mut st, &rx, &mut p, 1000);
        assert_eq!(p.story(), ["+a", "+b", "-a", "-b"]);
        let start_b = p.at(|e| matches!(e, EngineEvent::Started { id, .. } if id == B));
        // Sought at 0.5 s played: 1 s → 1.5 s of A is another 0.5 s.
        assert!(start_b.abs_diff(RATE) <= 2 * FRAME, "B starts at {start_b}");
    }

    /// A sparse file for fixture `name` with nothing downloaded, and the bytes to download.
    fn sparse(name: &str) -> (tempfile::TempDir, Arc<SparseCacheFile>, Arc<Vec<u8>>) {
        let data = Arc::new(std::fs::read(fixture(name)).unwrap());
        let dir = tempfile::tempdir().unwrap();
        let file = SparseCacheFile::create(dir.path().join(name), data.len() as u64).unwrap();
        (dir, file, data)
    }

    /// A downloader thread that follows the reader: `piece` bytes of the next hole every 1 ms.
    fn download(
        file: &Arc<SparseCacheFile>,
        data: &Arc<Vec<u8>>,
        piece: u64,
    ) -> std::thread::JoinHandle<()> {
        let (file, data) = (file.clone(), data.clone());
        std::thread::spawn(move || {
            while let Some(gap) = file.next_gap(file.wanted()) {
                let end = gap.end.min(gap.start + piece);
                let bytes = &data[gap.start as usize..end as usize];
                file.write_at(gap.start, bytes).unwrap();
                std::thread::sleep(Duration::from_millis(1));
            }
        })
    }

    /// Runs the engine loop's steps until `done`. No step may wait for the download.
    fn stream(
        st: &mut State,
        rx: &Receiver<EngineEvent>,
        out: &mut Played,
        done: impl Fn(&State) -> bool,
    ) {
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            st.tick();
            out.events.extend(rx.try_iter().map(|e| (st.written, e)));
            if done(st) {
                return;
            }
            assert!(Instant::now() < deadline, "stuck");
            st.open_waiting();
            let t = Instant::now();
            let more = st.produce();
            let took = t.elapsed();
            assert!(
                took < Duration::from_millis(100),
                "a step blocked: {took:?}"
            );
            st.written += (st.pending.len() / 2) as u64;
            out.pcm.append(&mut st.pending);
            if !more {
                std::thread::sleep(Duration::from_millis(1));
            }
        }
    }

    fn buffering(p: &Played) -> Vec<bool> {
        let mut v: Vec<bool> = p
            .events
            .iter()
            .filter_map(|(_, e)| match e {
                EngineEvent::Buffering(b) => Some(*b),
                _ => None,
            })
            .collect();
        v.dedup();
        v
    }

    fn errors(p: &Played) -> Vec<&EngineEvent> {
        let err = |e: &&EngineEvent| matches!(e, EngineEvent::Error { .. });
        p.events.iter().map(|(_, e)| e).filter(err).collect()
    }

    #[test]
    fn streams_while_downloading() {
        for (name, ext) in [(A, "webm"), ("sine_aac.m4a", "m4a")] {
            let mut reference = Vec::new();
            let mut p = Pipeline::open(src(name, true), FALLBACK_RATE).unwrap();
            while p.fill(&mut reference).unwrap() {}

            let (_dir, file, data) = sparse(name);
            let (tx, rx) = crossbeam_channel::unbounded();
            let mut st = State::new(tx);
            st.load(Source::stream(name, file.clone(), ext, 0.0), 0, true);
            assert!(
                st.waiting.is_some() && st.playing,
                "{name}: waits for the header"
            );
            let mut out = Played::default();
            stream(&mut st, &rx, &mut out, |_| true);
            assert_eq!(buffering(&out), [true], "{name}: buffering before any data");

            let dl = download(&file, &data, 512);
            stream(&mut st, &rx, &mut out, |st| st.timeline.ended());
            dl.join().unwrap();
            assert!(file.is_complete());
            assert!(errors(&out).is_empty(), "{name}: {:?}", errors(&out));
            // The download is slower than decoding: it rebuffers along the way.
            assert_eq!(buffering(&out).last(), Some(&false), "{name}");
            let first = |f: fn(&EngineEvent) -> bool| out.events.iter().position(|(_, e)| f(e));
            let started = first(|e| matches!(e, EngineEvent::Started { .. }));
            assert!(first(|e| *e == EngineEvent::Buffering(true)) < started);
            assert!(out.events.iter().any(|(_, e)| matches!(
                e,
                EngineEvent::Ended {
                    completed: true,
                    ..
                }
            )));
            let fade = (2 * RATE / 100) as usize;
            let diff: Vec<usize> = (fade..out.pcm.len().min(reference.len()))
                .filter(|&i| (out.pcm[i] - reference[i]).abs() > 1e-6)
                .collect();
            assert!(
                out.pcm.len() == reference.len() && diff.is_empty(),
                "{name}: {} frames streamed, {} from the file, {} differ from {:?}",
                out.frames(),
                reference.len() / 2,
                diff.len(),
                diff.first().map(|i| i / 2)
            );
        }
    }

    #[test]
    fn seek_into_a_missing_region_buffers() {
        let (_dir, file, data) = sparse(A);
        // The head, the first ~0.6 s and the cues at the end are there.
        file.write_at(0, &data[..7000]).unwrap();
        let tail = data.len() - 100;
        file.write_at(tail as u64, &data[tail..]).unwrap();
        let (tx, rx) = crossbeam_channel::unbounded();
        let mut st = State::new(tx);
        st.load(Source::stream(A, file.clone(), "webm", 0.0), 0, true);
        assert!(st.waiting.is_none(), "opens at once");
        let mut out = Played::default();
        stream(&mut st, &rx, &mut out, |st| st.written >= RATE / 4);
        assert!(buffering(&out).is_empty());

        st.seek(1500);
        stream(&mut st, &rx, &mut out, |st| st.starved);
        let seeked = st.written;
        stream(&mut st, &rx, &mut out, |_| true);
        assert_eq!(buffering(&out), [true]);
        assert!(
            out.events
                .iter()
                .any(|(_, e)| matches!(e, EngineEvent::Position { ms: 1500, .. }))
        );

        // Commands still work while it waits.
        st.set_playing(false);
        stream(&mut st, &rx, &mut out, |_| true);
        assert_eq!(buffering(&out), [true, false]);
        st.play();

        let dl = download(&file, &data, 1024);
        stream(&mut st, &rx, &mut out, |st| st.timeline.ended());
        dl.join().unwrap();
        assert!(errors(&out).is_empty(), "{:?}", errors(&out));
        let b = buffering(&out);
        assert!(b.starts_with(&[true, false, true]) && b.last() == Some(&false));
        let after = out.frames() - seeked;
        assert!(
            after.abs_diff(RATE / 2) <= FRAME,
            "{after} frames after the seek"
        );
        assert!(out.ended_ms(A).abs_diff(2000) <= 20);
    }

    // ---------- a fake device: the test plays the callback's part ----------

    use crate::output::{Renderer, STALL_AFTER, STALL_STARTUP};
    use crate::eq::{BandKind, ChainSpec, Correction, EqBand};
    use crate::eq_stage::EqStage;
    use std::sync::atomic::{AtomicBool, AtomicUsize};
    use std::sync::{Arc, Mutex};

    type Slot = Arc<Mutex<Option<(Renderer, Arc<AtomicBool>)>>>;

    struct Device {
        slot: Slot,
        opened: Arc<AtomicUsize>,
        /// Name and rate of the output opened next.
        next: Arc<Mutex<(String, u32)>>,
    }

    impl Device {
        /// Makes `st` open fake outputs at [`RATE`].
        fn install(st: &mut State) -> Self {
            let slot: Slot = Arc::default();
            let opened = Arc::new(AtomicUsize::new(0));
            let next = Arc::new(Mutex::new((SPEAKERS.to_owned(), RATE as u32)));
            let (s, o, n) = (slot.clone(), opened.clone(), next.clone());
            st.open_output = Box::new(move |volume, paused, eq: &EqState| {
                let (name, rate) = n.lock().unwrap().clone();
                let (out, renderer, running) = Output::fake(rate, volume, paused, &name, eq);
                *s.lock().unwrap() = Some((renderer, running));
                o.fetch_add(1, Ordering::Relaxed);
                Ok(out)
            });
            Self { slot, opened, next }
        }

        fn opened(&self) -> usize {
            self.opened.load(Ordering::Relaxed)
        }

        fn running(&self) -> bool {
            let slot = self.slot.lock().unwrap();
            slot.as_ref().is_some_and(|(_, r)| r.load(Ordering::Acquire))
        }

        /// The device asks for `frames` in 10 ms callbacks, unless the stream is suspended.
        fn render(&self, frames: u64, pcm: &mut Vec<f32>) {
            let mut slot = self.slot.lock().unwrap();
            let Some((renderer, running)) = slot.as_mut() else {
                return;
            };
            let mut left = frames as usize;
            let mut buf = vec![0.0f32; RATE as usize / 100 * 2];
            while left > 0 && running.load(Ordering::Acquire) {
                let n = left.min(buf.len() / 2);
                renderer.render(&mut buf[..n * 2]);
                pcm.extend_from_slice(&buf[..n * 2]);
                left -= n;
            }
        }

        /// A device thread: 1 ms callbacks whenever the stream runs, until it is finished.
        fn spawn(&self) -> Callbacks {
            let stop = Arc::new(AtomicBool::new(false));
            let dev = Device {
                slot: self.slot.clone(),
                opened: Arc::default(),
                next: self.next.clone(),
            };
            let s = stop.clone();
            let thread = std::thread::spawn(move || {
                let mut pcm = Vec::new();
                while !s.load(Ordering::Acquire) {
                    dev.render(RATE / 1000, &mut pcm);
                    std::thread::sleep(Duration::from_millis(1));
                }
                pcm
            });
            Callbacks { stop, thread }
        }
    }

    struct Callbacks {
        stop: Arc<AtomicBool>,
        thread: std::thread::JoinHandle<Vec<f32>>,
    }

    impl Callbacks {
        /// Stops the thread and returns what it played.
        fn finish(self) -> Vec<f32> {
            self.stop.store(true, Ordering::Release);
            self.thread.join().unwrap()
        }
    }

    fn engine() -> (State, Receiver<EngineEvent>, Device) {
        let (tx, rx) = crossbeam_channel::unbounded();
        let mut st = State::new(tx);
        let dev = Device::install(&mut st);
        (st, rx, dev)
    }

    fn load(st: &mut State, name: &str, start_ms: u64, play: bool) {
        st.handle(Command::Load {
            src: src(name, true),
            start_ms,
            play,
        });
    }

    /// Lets the "device" run for `wait` (simulated time), then runs a turn.
    fn step(st: &mut State, dev: &Device, wait: Duration, pcm: &mut Vec<f32>) {
        dev.render(RATE * wait.as_micros() as u64 / 1_000_000, pcm);
        st.turn();
    }

    /// Pretends playback stopped longer ago than the suspend delay.
    fn quiet_for_a_while(st: &mut State) {
        st.quiet_since = Some(Instant::now() - SUSPEND_AFTER);
    }

    fn position(st: &State) -> Option<(String, u64)> {
        let p = st.timeline.position(st.consumed());
        p.map(|(id, ms)| (id.to_string(), ms))
    }

    #[test]
    fn paused_load_opens_the_device_only_on_play() {
        let (mut st, _rx, dev) = engine();
        load(&mut st, A, 500, false);
        st.turn();
        assert_eq!(dev.opened(), 0);
        assert!(st.out.is_none());
        assert_eq!(st.next_wait(), None, "blocks until a command");

        st.handle(Command::Play);
        st.turn();
        assert_eq!(dev.opened(), 1);
        assert!(dev.running());
        assert_eq!(position(&st), Some((A.into(), 500)));
        assert!(st.written > 0, "primes the ring at once");
        assert!(st.next_wait().is_some_and(|w| w <= MAX_WAIT));
    }

    #[test]
    fn wakes_rarely_while_playing_and_stays_gapless() {
        let mut reference = Vec::new();
        for name in [A, B] {
            let mut p = Pipeline::open(src(name, true), FALLBACK_RATE).unwrap();
            while p.fill(&mut reference).unwrap() {}
        }
        let (mut st, rx, dev) = engine();
        load(&mut st, A, 0, true);
        st.handle(Command::SetNext(Some(src(B, true))));
        st.turn();
        let mut pcm = Vec::new();
        let (mut wakes, mut sim) = (0u32, Duration::ZERO);
        while st.playing {
            let wait = st.next_wait().expect("never blocks while playing");
            if !wait.is_zero() {
                assert!(wait >= MIN_WAIT, "{wait:?}");
                wakes += 1;
                sim += wait;
            }
            step(&mut st, &dev, wait, &mut pcm);
            if sim < Duration::from_millis(2800) {
                let shared = &st.out.as_ref().unwrap().shared;
                let underruns = shared.underruns.load(Ordering::Relaxed);
                assert_eq!(underruns, 0, "ran dry at {sim:?}");
            }
            assert!(sim < Duration::from_secs(5), "never ended");
        }
        // 3 s of audio at ≤ 10 wakeups/s, plus the last drain.
        assert!(wakes <= 33, "{wakes} wakeups");
        let events: Vec<EngineEvent> = rx.try_iter().collect();
        let story: Vec<String> = events
            .iter()
            .filter_map(|e| match e {
                EngineEvent::Started { id, .. } => Some(format!("+{id}")),
                EngineEvent::Ended { id, completed, .. } => Some(format!("-{id} {completed}")),
                _ => None,
            })
            .collect();
        let expected = [
            format!("+{A}"),
            format!("-{A} true"),
            format!("+{B}"),
            format!("-{B} true"),
        ];
        assert_eq!(story, expected);
        // Bit-exact after the start ramps, up to where the device ran past the end.
        let fade = RATE as usize / 100 * 2;
        let n = reference.len();
        assert!(pcm.len() >= n);
        let diff = (fade..n).filter(|&i| pcm[i] != reference[i]).count();
        assert_eq!(diff, 0, "{diff} samples differ");

        // Ended: suspended shortly after, closed after a while; then nothing wakes the thread.
        assert!(st.next_wait().is_some_and(|w| w <= SUSPEND_AFTER));
        quiet_for_a_while(&mut st);
        st.turn();
        assert!(!dev.running());
        let close_soon = CLOSE_AFTER - Duration::from_secs(1);
        assert!(st.next_wait().is_some_and(|w| w > close_soon));
        st.out.as_mut().unwrap().backdate_suspend(CLOSE_AFTER);
        st.turn();
        assert!(st.out.is_none());
        assert_eq!(st.next_wait(), None);

        // Play after the end starts the last track over, on a new device.
        st.handle(Command::Play);
        st.turn();
        assert_eq!(dev.opened(), 2);
        assert_eq!(position(&st), Some((B.into(), 0)));
    }

    #[test]
    fn pause_suspends_and_a_seek_while_suspended_still_flushes() {
        let (mut st, _rx, dev) = engine();
        load(&mut st, A, 0, true);
        st.turn();
        let mut pcm = Vec::new();
        for _ in 0..5 {
            let wait = st.next_wait().unwrap();
            step(&mut st, &dev, wait, &mut pcm);
        }
        st.handle(Command::Pause);
        st.turn();
        assert!(dev.running(), "the pause ramp still plays");
        assert!(st.next_wait().is_some_and(|w| !w.is_zero() && w <= SUSPEND_AFTER));
        step(&mut st, &dev, Duration::from_millis(30), &mut pcm);
        quiet_for_a_while(&mut st);
        st.turn();
        assert!(!dev.running());
        let (_, paused_at) = position(&st).unwrap();
        assert!(paused_at > 0);

        // The seek needs the callback to drop the ring: it resumes the stream for that.
        let callbacks = dev.spawn();
        st.handle(Command::Seek(1500));
        st.turn();
        let played = callbacks.finish();
        assert!(st.out.is_some(), "the flush was acknowledged");
        assert!(played.iter().all(|s| *s == 0.0), "silent while paused");
        assert_eq!(position(&st), Some((A.into(), 1500)));
        assert!(!dev.running(), "suspended again");

        st.handle(Command::Play);
        st.turn();
        assert!(dev.running());
        assert_eq!(dev.opened(), 1);
    }

    #[test]
    fn closing_an_idle_device_keeps_the_position() {
        let (mut st, rx, dev) = engine();
        load(&mut st, A, 0, true);
        st.turn();
        let mut pcm = Vec::new();
        while pcm.len() < RATE as usize {
            let wait = st.next_wait().unwrap();
            step(&mut st, &dev, wait, &mut pcm);
        }
        st.handle(Command::Pause);
        st.turn();
        step(&mut st, &dev, Duration::from_millis(30), &mut pcm);
        quiet_for_a_while(&mut st);
        st.turn();
        let at = position(&st).unwrap();
        st.out.as_mut().unwrap().backdate_suspend(CLOSE_AFTER);
        st.turn();
        assert!(st.out.is_none());
        assert_eq!(position(&st), Some(at.clone()));

        st.handle(Command::Play);
        st.turn();
        assert_eq!(dev.opened(), 2);
        assert_eq!(position(&st), Some(at));
        // Closing is not an end: the track did not report Ended.
        assert!(!rx.try_iter().any(|e| matches!(e, EngineEvent::Ended { .. })));
    }

    // ---------- the sleep fader ----------

    fn peak(pcm: &[f32]) -> f32 {
        pcm.iter().fold(0.0f32, |m, v| m.max(v.abs()))
    }

    /// Plays `ms` of audio through the fake device and returns it.
    fn play_ms(st: &mut State, dev: &Device, ms: u64) -> Vec<f32> {
        let mut pcm = Vec::new();
        let want = (RATE * ms / 1000) as usize * 2;
        while pcm.len() < want {
            let wait = st.next_wait().unwrap().max(MIN_WAIT);
            step(st, dev, wait, &mut pcm);
        }
        pcm
    }

    #[test]
    fn fader_ramps_to_silence_and_leaves_the_volume_setting() {
        let (mut st, _rx, dev) = engine();
        load(&mut st, A, 0, true);
        st.turn();
        let before = play_ms(&mut st, &dev, 100);
        assert!(peak(&before) > 0.05, "the fixture is audible");
        st.handle(Command::Fader { level: 0.0, ms: 200 });
        let during = play_ms(&mut st, &dev, 400);
        let split = (RATE as usize * 200 / 1000) * 2;
        let (fading, after) = during.split_at(split);
        assert!(peak(&fading[..split / 4]) > peak(&fading[split * 3 / 4..]));
        assert!(
            peak(&after[RATE as usize / 100 * 2..]) < 1e-6,
            "silent once the ramp is over"
        );
        let volume = st.out.as_ref().unwrap().shared.volume.load(Ordering::Relaxed);
        assert_eq!(f32::from_bits(volume), 1.0, "the user volume is untouched");
        assert_eq!(st.volume, 1.0);
    }

    #[test]
    fn zero_ms_fader_is_instant() {
        let (mut st, _rx, dev) = engine();
        load(&mut st, A, 0, true);
        st.turn();
        play_ms(&mut st, &dev, 50);
        st.handle(Command::Fader { level: 0.0, ms: 0 });
        let mut pcm = Vec::new();
        dev.render(RATE / 100, &mut pcm);
        assert!(peak(&pcm) < 1e-6);
        st.handle(Command::Fader { level: 1.0, ms: 0 });
        let mut pcm = Vec::new();
        dev.render(RATE / 100, &mut pcm);
        assert!(peak(&pcm) > 0.05);
    }

    #[test]
    fn volume_change_during_the_fade_is_respected() {
        let (mut st, _rx, dev) = engine();
        load(&mut st, A, 0, true);
        st.turn();
        play_ms(&mut st, &dev, 50);
        st.handle(Command::Fader { level: 0.5, ms: 0 });
        let full = peak(&play_ms(&mut st, &dev, 100));
        st.handle(Command::Volume(0.5));
        play_ms(&mut st, &dev, 50);
        let half = peak(&play_ms(&mut st, &dev, 100));
        let want = volume_curve(0.5);
        assert!((half / full - want).abs() < 0.05, "{half} / {full} vs {want}");
        assert_eq!(st.fader, 0.5, "the fader target kept its course");
    }

    #[test]
    fn play_from_pause_resets_the_fader_but_a_paused_load_does_not() {
        let (mut st, _rx, dev) = engine();
        load(&mut st, A, 0, true);
        st.turn();
        play_ms(&mut st, &dev, 50);
        st.handle(Command::Fader { level: 0.0, ms: 0 });
        st.handle(Command::Pause);
        st.turn();
        let mut pcm = Vec::new();
        step(&mut st, &dev, Duration::from_millis(30), &mut pcm);
        assert_eq!(st.fader, 0.0, "pausing keeps the fader down");

        // A load that stays paused does not touch it either.
        load(&mut st, B, 0, false);
        assert_eq!(st.fader, 0.0);

        st.handle(Command::Play);
        st.turn();
        assert_eq!(st.fader, 1.0);
        let heard = play_ms(&mut st, &dev, 150);
        assert!(peak(&heard[RATE as usize / 100 * 2..]) > 0.05, "audible again");
    }

    #[test]
    fn toggle_from_pause_resets_the_fader_too() {
        let (mut st, _rx, dev) = engine();
        load(&mut st, A, 0, true);
        st.turn();
        play_ms(&mut st, &dev, 50);
        st.handle(Command::Fader { level: 0.0, ms: 0 });
        st.handle(Command::Pause);
        st.turn();
        st.handle(Command::Toggle);
        st.turn();
        assert_eq!(st.fader, 1.0);
        assert!(peak(&play_ms(&mut st, &dev, 100)[RATE as usize / 50 * 2..]) > 0.05);
    }

    #[test]
    fn load_while_playing_leaves_the_fader_alone() {
        let (mut st, _rx, dev) = engine();
        load(&mut st, A, 0, true);
        st.turn();
        play_ms(&mut st, &dev, 50);
        st.handle(Command::Fader { level: 0.0, ms: 5000 });
        load(&mut st, B, 0, true);
        assert_eq!(st.fader, 0.0, "a skip during the fade keeps the fade");
        st.turn();
        // CrossfadeTo and a queued successor do not reset it either.
        st.handle(Command::SetNext(Some(src(A, true))));
        st.handle(Command::CrossfadeTo { src: src(A, true), ms: 100 });
        assert_eq!(st.fader, 0.0);
    }

    #[test]
    fn a_reopened_output_keeps_the_fader_target() {
        let (mut st, _rx, dev) = engine();
        load(&mut st, A, 0, true);
        st.turn();
        play_ms(&mut st, &dev, 50);
        st.handle(Command::Fader { level: 0.0, ms: 0 });
        assert_eq!(dev.opened(), 1);
        st.out
            .as_ref()
            .unwrap()
            .shared
            .failed
            .store(true, Ordering::Release);
        st.turn();
        assert_eq!(dev.opened(), 2, "rebuilt after the device error");
        let heard = play_ms(&mut st, &dev, 100);
        assert!(peak(&heard) < 1e-6, "the new device starts at the old target");
    }

    // ----- mute (a pause the system made for a room's host) -----

    /// Frames of the 50 ms mute ramp, as samples.
    const MUTE_RAMP: usize = RATE as usize / 20 * 2;

    #[test]
    fn muting_ramps_to_silence_while_the_position_goes_on() {
        let (mut st, _rx, dev) = engine();
        load(&mut st, A, 0, true);
        st.turn();
        assert!(peak(&play_ms(&mut st, &dev, 100)) > 0.05, "the fixture is audible");
        let before = position(&st).unwrap().1;
        st.handle(Command::Mute(true));
        let during = play_ms(&mut st, &dev, 200);
        assert!(peak(&during[..MUTE_RAMP / 2]) > 0.02, "a ramp, not a cut");
        assert!(peak(&during[MUTE_RAMP + 2..]) == 0.0, "silent once the ramp is over");
        let at = position(&st).unwrap().1;
        assert!(at >= before + 190, "{before} -> {at}");
        st.handle(Command::Mute(false));
        let after = play_ms(&mut st, &dev, 200);
        assert!(peak(&after[..200]) < 0.01, "back over a ramp");
        assert!(peak(&after[MUTE_RAMP..]) > 0.05);
    }

    #[test]
    fn mute_outlasts_a_seek_the_next_track_and_a_new_device() {
        let (mut st, _rx, dev) = engine();
        load(&mut st, A, 0, true);
        st.handle(Command::SetNext(Some(src(B, true))));
        st.turn();
        play_ms(&mut st, &dev, 50);
        st.handle(Command::Mute(true));
        play_ms(&mut st, &dev, 100);

        flushing(&mut st, &dev, |st| st.handle(Command::Seek(500)));
        assert!(peak(&play_ms(&mut st, &dev, 200)) == 0.0, "after a seek");

        // Over the gapless border.
        assert!(peak(&play_ms(&mut st, &dev, 1_500)) == 0.0, "the next track");
        assert_eq!(position(&st).unwrap().0, B);

        st.out.as_ref().unwrap().shared.failed.store(true, Ordering::Release);
        st.turn();
        assert_eq!(dev.opened(), 2, "rebuilt after the device error");
        assert!(peak(&play_ms(&mut st, &dev, 200)) == 0.0, "not even the start of the new device");

        flushing(&mut st, &dev, |st| load(st, A, 0, true));
        assert!(peak(&play_ms(&mut st, &dev, 200)) == 0.0, "a new load");
    }

    #[test]
    fn muting_before_the_device_exists_lets_nothing_out() {
        let (mut st, _rx, dev) = engine();
        load(&mut st, A, 0, false);
        st.handle(Command::Mute(true));
        st.handle(Command::Play);
        st.turn();
        assert!(peak(&play_ms(&mut st, &dev, 200)) == 0.0);
        assert!(position(&st).unwrap().1 >= 190);
    }

    #[test]
    fn mute_leaves_volume_and_the_sleep_fader_alone() {
        let (mut st, _rx, dev) = engine();
        load(&mut st, A, 0, true);
        st.turn();
        play_ms(&mut st, &dev, 50);
        st.handle(Command::Volume(0.5));
        play_ms(&mut st, &dev, 50);
        // A fade that runs meanwhile goes on to its end.
        st.handle(Command::Mute(true));
        st.handle(Command::Fader { level: 0.5, ms: 300 });
        assert!(peak(&play_ms(&mut st, &dev, 500)[MUTE_RAMP + 2..]) == 0.0);
        assert_eq!((st.volume, st.fader), (volume_curve(0.5), 0.5));
        let shared = &st.out.as_ref().unwrap().shared;
        assert_eq!(f32::from_bits(shared.volume.load(Ordering::Relaxed)), volume_curve(0.5));
        st.handle(Command::Mute(false));
        play_ms(&mut st, &dev, 100);
        let half = peak(&play_ms(&mut st, &dev, 100));
        st.handle(Command::Fader { level: 1.0, ms: 0 });
        play_ms(&mut st, &dev, 50);
        let full = peak(&play_ms(&mut st, &dev, 100));
        let want = volume_curve(0.5);
        assert!((half / full - want).abs() < 0.05, "{half} / {full} vs {want}");
    }

    #[test]
    fn an_unmute_right_after_a_pause_is_never_heard() {
        let (mut st, _rx, dev) = engine();
        load(&mut st, A, 0, true);
        st.turn();
        play_ms(&mut st, &dev, 50);
        st.handle(Command::Mute(true));
        play_ms(&mut st, &dev, 100);
        // Both before the device asks again: the pause still has its ramp to run.
        st.handle(Command::Pause);
        st.handle(Command::Mute(false));
        let mut pcm = Vec::new();
        step(&mut st, &dev, Duration::from_millis(200), &mut pcm);
        assert!(peak(&pcm) == 0.0, "{}", peak(&pcm));
        st.handle(Command::Play);
        st.turn();
        assert!(peak(&play_ms(&mut st, &dev, 200)) > 0.05, "play brings the sound back");
    }

    #[test]
    fn fader_level_is_clamped_and_nan_means_full() {
        let (mut st, _rx, _dev) = engine();
        st.handle(Command::Fader { level: -3.0, ms: 0 });
        assert_eq!(st.fader, 0.0);
        st.handle(Command::Fader { level: 7.0, ms: 0 });
        assert_eq!(st.fader, 1.0);
        st.handle(Command::Fader { level: f32::NAN, ms: 0 });
        assert_eq!(st.fader, 1.0);
    }
    // ---------- the device goes silent without an error ----------

    impl Device {
        /// The device stops calling back, reports nothing and keeps its stream open.
        fn go_silent(&self) {
            let slot = self.slot.lock().unwrap();
            let (_, running) = slot.as_ref().expect("an open device");
            running.store(false, Ordering::Release);
        }
    }

    fn backdate(st: &mut State, ago: Duration) {
        st.out.as_mut().unwrap().backdate_stall(ago);
    }

    /// An engine playing A for 200 ms with a healthy device.
    fn playing_engine() -> (State, Receiver<EngineEvent>, Device) {
        let (mut st, rx, dev) = engine();
        load(&mut st, A, 0, true);
        st.turn();
        play_ms(&mut st, &dev, 200);
        (st, rx, dev)
    }

    #[test]
    fn a_silent_device_is_reopened_where_it_stopped() {
        let (mut st, _rx, dev) = playing_engine();
        let before = position(&st).unwrap();
        assert!(before.1 >= 150, "{before:?}");
        dev.go_silent();
        st.turn();
        assert_eq!(dev.opened(), 1);

        backdate(&mut st, STALL_AFTER - Duration::from_millis(100));
        st.turn();
        assert_eq!(dev.opened(), 1, "not stalled long enough");

        backdate(&mut st, Duration::from_millis(200));
        st.turn();
        assert_eq!(dev.opened(), 2, "rebuilt after the stall");
        assert!(dev.running());
        let at = position(&st).unwrap();
        assert_eq!(at.0, A);
        assert!(at.1.abs_diff(before.1) <= 40, "{at:?} vs {before:?}");

        let heard = play_ms(&mut st, &dev, 200);
        assert!(peak(&heard[RATE as usize / 50 * 2..]) > 0.05, "sound is back");
        let after = position(&st).unwrap();
        assert!(after.1 > at.1 + 100, "{after:?}");
        assert!(st.playing);
    }

    #[test]
    fn a_stall_is_noticed_in_time_by_the_sleeping_thread() {
        let (mut st, _rx, dev) = playing_engine();
        dev.go_silent();
        st.turn();
        let wait = st.next_wait().unwrap();
        assert!(wait <= MAX_WAIT, "{wait:?}");
        assert!(STALL_AFTER > MAX_WAIT * 10);
    }

    #[test]
    fn no_stall_while_paused_or_suspended() {
        let (mut st, _rx, dev) = playing_engine();
        st.handle(Command::Pause);
        st.turn();
        dev.go_silent();
        backdate(&mut st, STALL_STARTUP * 2);
        st.turn();
        quiet_for_a_while(&mut st);
        st.turn();
        assert!(st.out.as_ref().unwrap().suspended_for().is_some());
        backdate(&mut st, STALL_STARTUP * 2);
        st.turn();
        assert_eq!(dev.opened(), 1, "a paused stream is allowed to be quiet");

        // A long pause does not count against the resume: the grace starts at the Play.
        backdate(&mut st, Duration::from_secs(10));
        st.handle(Command::Play);
        st.turn();
        assert_eq!(dev.opened(), 1);
        assert!(dev.running(), "resumed");
        play_ms(&mut st, &dev, 100);
        assert_eq!(dev.opened(), 1);
    }

    #[test]
    fn a_new_run_after_a_pause_gets_the_grace_period() {
        // Paused without suspending (the thread slept), then Play: the old counters are stale.
        let (mut st, _rx, dev) = playing_engine();
        st.handle(Command::Pause);
        st.turn();
        backdate(&mut st, Duration::from_secs(30));
        st.handle(Command::Play);
        st.turn();
        assert_eq!(dev.opened(), 1, "the grace starts at the Play");
        backdate(&mut st, STALL_AFTER * 2);
        dev.go_silent();
        st.turn();
        assert_eq!(dev.opened(), 1, "a silent start is judged by the startup limit");
        backdate(&mut st, STALL_STARTUP);
        st.turn();
        assert_eq!(dev.opened(), 2);
    }

    #[test]
    fn the_first_moments_after_open_are_a_grace_period() {
        let (mut st, _rx, dev) = engine();
        load(&mut st, A, 0, true);
        st.turn();
        // The device has not called back yet (Bluetooth sink waking up).
        dev.go_silent();
        st.turn();
        backdate(&mut st, STALL_AFTER + Duration::from_millis(500));
        st.turn();
        assert_eq!(dev.opened(), 1, "still within the startup grace");
        backdate(&mut st, STALL_STARTUP);
        st.turn();
        assert_eq!(dev.opened(), 2, "a stream that never calls back is rebuilt");
    }

    #[test]
    fn a_drained_ring_is_not_a_stall() {
        let (mut st, _rx, dev) = playing_engine();
        // The device plays the ring dry and goes quiet before the engine refills it.
        let mut pcm = Vec::new();
        dev.render(RATE * 4 / 10, &mut pcm);
        dev.go_silent();
        assert_eq!(st.out.as_ref().unwrap().fill().1, 0, "ring is empty");
        backdate(&mut st, STALL_STARTUP * 2);
        st.turn();
        assert_eq!(dev.opened(), 1);
    }

    #[test]
    fn a_device_that_stays_dead_is_not_reopened_faster_than_the_startup_limit() {
        let (mut st, _rx, dev) = playing_engine();
        dev.go_silent();
        st.turn();
        backdate(&mut st, STALL_AFTER + Duration::from_millis(100));
        st.turn();
        assert_eq!(dev.opened(), 2);
        // The replacement is dead too: many turns in a short time change nothing.
        dev.go_silent();
        for _ in 0..50 {
            st.turn();
        }
        assert_eq!(dev.opened(), 2);
        backdate(&mut st, STALL_AFTER + Duration::from_millis(100));
        for _ in 0..10 {
            st.turn();
        }
        assert_eq!(dev.opened(), 2, "the old limit does not apply to a stream that never ran");
        backdate(&mut st, STALL_STARTUP);
        st.turn();
        assert_eq!(dev.opened(), 3);
        assert!(STALL_STARTUP > REOPEN_EVERY);
    }

    #[test]
    fn a_frozen_process_is_not_a_stalled_device() {
        let (mut st, _rx, dev) = playing_engine();
        dev.go_silent();
        st.turn();
        // The engine thread itself did not run for a long time.
        st.out.as_mut().unwrap().backdate_look(Duration::from_secs(5));
        backdate(&mut st, STALL_STARTUP * 2);
        st.turn();
        assert_eq!(dev.opened(), 1);
    }

    // ---------- the equalizer ----------

    const SPEAKERS: &str = "Speakers (DAC A)";

    fn shelf(hz: f32, gain_db: f32) -> EqBand {
        EqBand { kind: BandKind::LowShelf, hz, gain_db, q: 0.71, on: true }
    }

    /// Bass down by `db`, switched on: heard on both test tones.
    fn bass_cut(db: f32) -> EqConfig {
        EqConfig { on: true, curve: vec![shelf(800.0, -db)], corrections: Vec::new() }
    }

    /// The chain the engine should have made of `config` for this output.
    fn spec_of(config: &EqConfig, device: &str, rate: u32) -> ChainSpec {
        EqState { config: config.clone(), compare: false }.spec(device, rate)
    }

    /// The renderer's gain over the first frames after it was silent: the 10 ms start ramp.
    fn start_ramp(rate: u32) -> impl FnMut() -> f32 {
        let step = 1.0 / (rate * crate::pipeline::FADE_MS / 1000) as f32;
        let mut level = 0.0f32;
        move || {
            level = (level + step).min(1.0);
            level
        }
    }

    /// `x` through a chain that starts from zero state, each frame at the gain `g` gives.
    fn through(spec: ChainSpec, rate: u32, x: &[f32], mut g: impl FnMut() -> f32) -> Vec<f32> {
        let mut stage = EqStage::new(rtrb::RingBuffer::new(1).1, spec, rate);
        x.chunks(2)
            .flat_map(|f| {
                let (l, r) = stage.frame(f[0], f[1], g());
                [l, r]
            })
            .collect()
    }

    /// What a head pipeline gives for `name`: from the start, faded in as the engine does, or
    /// re-primed at `start_ms` for a new output (which the engine does twice: when the old one
    /// is closed and when the new one is there).
    fn decoded(name: &str, rate: u32, start_ms: Option<u64>) -> Vec<f32> {
        let mut p = Pipeline::open(src(name, true), 48_000).unwrap();
        p.set_out_rate(rate).unwrap();
        match start_ms {
            Some(ms) => (0..2).for_each(|_| p.seek(ms).unwrap()),
            None => p.fade_in(),
        }
        let mut x = Vec::new();
        while p.fill(&mut x).unwrap() {}
        x
    }

    /// Runs a command that flushes the ring (it waits for the callbacks), then a turn.
    fn flushing(st: &mut State, dev: &Device, command: impl FnOnce(&mut State)) {
        let callbacks = dev.spawn();
        command(st);
        st.turn();
        callbacks.finish();
    }

    /// Turns until decoding has nothing left to do at once.
    fn primed(st: &mut State) {
        st.turn();
        while st.busy {
            st.turn();
        }
    }

    fn outputs(rx: &Receiver<EngineEvent>) -> Vec<(String, u32)> {
        rx.try_iter()
            .filter_map(|e| match e {
                EngineEvent::Output { device, rate } => Some((device, rate)),
                _ => None,
            })
            .collect()
    }

    fn queued(st: &State) -> usize {
        let eq = &st.out.as_ref().unwrap().eq;
        eq.buffer().capacity() - eq.slots()
    }

    fn in_force(dev: &Device) -> (ChainSpec, bool) {
        let slot = dev.slot.lock().unwrap();
        let stage = slot.as_ref().unwrap().0.stage();
        (stage.in_force(), stage.fading())
    }

    #[test]
    fn each_output_has_its_own_correction_from_its_first_frame() {
        let mut config = bass_cut(3.0);
        for (device, gain) in [(SPEAKERS, -9.0), ("Speakers (DAC B)", -15.0)] {
            config.corrections.push(Correction {
                device: device.into(),
                strength: 1.0,
                bands: vec![shelf(2_000.0, gain)],
            });
        }
        let (mut st, rx, dev) = engine();
        st.handle(Command::Eq(config.clone()));
        load(&mut st, A, 0, true);
        st.turn();
        let mut pcm = Vec::new();
        for _ in 0..30 {
            step(&mut st, &dev, Duration::from_millis(10), &mut pcm);
        }
        let x = decoded(A, 48_000, None);
        let spec = spec_of(&config, SPEAKERS, 48_000);
        assert_ne!(spec, spec_of(&config, "", 48_000));
        let want = through(spec, 48_000, &x[..pcm.len()], start_ramp(48_000));
        assert!(pcm == want, "the first output");

        // The default device changes: another name (with Windows' number) and another rate.
        let (_, at) = position(&st).unwrap();
        *dev.next.lock().unwrap() = ("Speakers (2- DAC B)".into(), 44_100);
        st.out.as_ref().unwrap().shared.failed.store(true, Ordering::Release);
        st.turn();
        assert_eq!(dev.opened(), 2);
        let mut pcm = Vec::new();
        for _ in 0..20 {
            dev.render(441, &mut pcm);
            st.turn();
        }
        let x = decoded(A, 44_100, Some(at));
        let spec = spec_of(&config, "Speakers (DAC B)", 44_100);
        assert_ne!(spec, spec_of(&config, SPEAKERS, 44_100));
        let want = through(spec, 44_100, &x[..pcm.len()], || 1.0);
        assert!(pcm == want, "the second output");
        assert_eq!(
            outputs(&rx),
            [(SPEAKERS.to_string(), 48_000), ("Speakers (2- DAC B)".to_string(), 44_100)]
        );
    }

    #[test]
    fn a_change_while_nothing_plays_is_in_force_from_the_first_resumed_frame() {
        for case in ["paused", "suspended", "closed"] {
            let (mut st, _rx, dev) = engine();
            load(&mut st, A, 0, true);
            st.turn();
            let mut pcm = Vec::new();
            for _ in 0..20 {
                step(&mut st, &dev, Duration::from_millis(10), &mut pcm);
            }
            st.handle(Command::Pause);
            st.turn();
            step(&mut st, &dev, Duration::from_millis(30), &mut pcm);
            if case != "paused" {
                quiet_for_a_while(&mut st);
                st.turn();
                assert!(!dev.running());
            }
            if case == "closed" {
                st.out.as_mut().unwrap().backdate_suspend(CLOSE_AFTER);
                st.turn();
                assert!(st.out.is_none());
            }
            let config = bass_cut(12.0);
            st.handle(Command::Eq(config.clone()));
            st.turn();
            if case == "suspended" {
                // No callbacks to take it: it waits here, not in the queue.
                assert!(st.eq_dirty);
                assert_eq!(queued(&st), 0);
                assert!(st.next_wait().is_some_and(|w| w > Duration::from_secs(1)));
            }
            let from = st.out.as_ref().map(|o| o.shared.consumed.load(Ordering::Relaxed));
            let (_, at) = position(&st).unwrap();
            st.handle(Command::Play);
            st.turn();
            let mut pcm = Vec::new();
            for _ in 0..10 {
                dev.render(480, &mut pcm);
                st.turn();
            }
            let spec = spec_of(&config, SPEAKERS, 48_000);
            let want = match from {
                // The same output goes on where it stopped, ramping up from silence.
                Some(n) => {
                    let x = decoded(A, 48_000, None);
                    let x = &x[2 * n as usize..][..pcm.len()];
                    through(spec, 48_000, x, start_ramp(48_000))
                }
                // A new one, opened playing.
                None => {
                    let x = decoded(A, 48_000, Some(at));
                    through(spec, 48_000, &x[..pcm.len()], || 1.0)
                }
            };
            assert!(pcm == want, "{case}");
            assert!(!st.eq_dirty, "{case}");
        }
    }

    #[test]
    fn a_play_and_a_change_together_start_with_the_change() {
        let (mut st, _rx, dev) = engine();
        load(&mut st, A, 0, true);
        st.turn();
        st.handle(Command::Pause);
        st.turn();
        step(&mut st, &dev, Duration::from_millis(30), &mut Vec::new());
        quiet_for_a_while(&mut st);
        st.turn();
        // Changed while suspended, then played: in the queue before the callbacks start.
        st.handle(Command::Eq(bass_cut(6.0)));
        st.handle(Command::Play);
        assert_eq!(queued(&st), 1);
        assert!(dev.running());
    }

    #[test]
    fn many_changes_between_two_turns_become_one_chain() {
        let (mut st, _rx, dev) = engine();
        load(&mut st, A, 0, true);
        st.turn();
        step(&mut st, &dev, Duration::from_millis(20), &mut Vec::new());
        for db in [1.0, 2.0, 3.0, 4.0, 5.0] {
            st.handle(Command::Eq(bass_cut(db)));
        }
        st.handle(Command::EqCompare(true));
        st.handle(Command::EqCompare(false));
        assert_eq!(queued(&st), 0, "nothing is sent between two commands");
        st.turn();
        assert_eq!(queued(&st), 1);
        step(&mut st, &dev, Duration::from_millis(40), &mut Vec::new());
        assert_eq!(in_force(&dev), (spec_of(&bass_cut(5.0), SPEAKERS, 48_000), false));
        st.turn();
        assert_eq!(queued(&st), 0, "sent once");

        // Compare sends the flat sound at the curve's loudness.
        st.handle(Command::EqCompare(true));
        st.turn();
        step(&mut st, &dev, Duration::from_millis(40), &mut Vec::new());
        let compare = EqState { config: bass_cut(5.0), compare: true }.spec(SPEAKERS, 48_000);
        assert_ne!(compare, ChainSpec::FLAT);
        assert_eq!(in_force(&dev), (compare, false));
    }

    #[test]
    fn a_change_that_does_not_fit_the_queue_is_tried_again() {
        let (mut st, _rx, dev) = engine();
        load(&mut st, A, 0, true);
        st.turn();
        // A device that takes nothing for a while.
        for db in 1..=8 {
            st.handle(Command::Eq(bass_cut(db as f32)));
            st.turn();
        }
        assert_eq!(queued(&st), 8);
        assert!(!st.eq_dirty);
        assert!(st.next_wait().is_some_and(|w| w > MIN_WAIT), "a full ring: a long sleep");
        st.handle(Command::Eq(bass_cut(9.0)));
        st.turn();
        assert!(st.eq_dirty);
        assert!(st.next_wait().is_some_and(|w| w <= MIN_WAIT), "it comes back soon");
        step(&mut st, &dev, Duration::from_millis(10), &mut Vec::new());
        assert!(!st.eq_dirty);
        assert_eq!(queued(&st), 1);
        for _ in 0..10 {
            step(&mut st, &dev, Duration::from_millis(10), &mut Vec::new());
        }
        assert_eq!(in_force(&dev), (spec_of(&bass_cut(9.0), SPEAKERS, 48_000), false));
    }

    #[test]
    fn an_output_is_reported_once_per_open() {
        let (mut st, rx, dev) = engine();
        load(&mut st, A, 0, false);
        st.turn();
        assert_eq!(outputs(&rx), []);
        st.handle(Command::Play);
        st.turn();
        assert_eq!(outputs(&rx), [(SPEAKERS.to_string(), 48_000)]);
        st.handle(Command::Pause);
        st.turn();
        st.handle(Command::Play);
        st.handle(Command::Eq(bass_cut(3.0)));
        st.turn();
        flushing(&mut st, &dev, |st| load(st, B, 0, true));
        assert_eq!(outputs(&rx), []);
        assert_eq!(dev.opened(), 1);
    }

    #[test]
    fn the_engine_handle_passes_the_equalizer_on() {
        let (tx, rx) = crossbeam_channel::unbounded();
        let engine = Engine { tx: Mutex::new(Some(tx)), thread: Mutex::new(None) };
        engine.set_eq(bass_cut(2.0));
        engine.set_eq_compare(true);
        engine.set_spectrum(Some(Box::new(|_| {})));
        engine.set_spectrum(None);
        assert!(matches!(rx.try_recv(), Ok(Command::Eq(c)) if c == bass_cut(2.0)));
        assert!(matches!(rx.try_recv(), Ok(Command::EqCompare(true))));
        assert!(matches!(rx.try_recv(), Ok(Command::Spectrum(Some(_)))));
        assert!(matches!(rx.try_recv(), Ok(Command::Spectrum(None))));
        assert_eq!(default_output(), None, "tests never ask a device");
    }

    // ---------- the equalizer over what the engine mixes ----------

    /// Everything the device took of these commands, to the end, through the engine thread's
    /// own schedule.
    fn play_to_the_end(commands: Vec<Command>) -> (Vec<f32>, Receiver<EngineEvent>) {
        let (mut st, rx, dev) = engine();
        for c in commands {
            st.handle(c);
        }
        st.turn();
        let mut pcm = Vec::new();
        let mut sim = Duration::ZERO;
        let mut consumed = 0;
        while st.playing {
            let wait = st.next_wait().expect("never blocks while playing");
            sim += wait;
            step(&mut st, &dev, wait, &mut pcm);
            consumed = st.out.as_ref().unwrap().shared.consumed.load(Ordering::Relaxed);
            assert!(sim < Duration::from_secs(10), "never ended");
        }
        pcm.truncate(2 * consumed as usize);
        (pcm, rx)
    }

    /// Plays the commands with and without the equalizer: with it, the device gets exactly the
    /// flat stream run through one chain from end to end.
    fn equalized_like_one_stream(name: &str, commands: impl Fn() -> Vec<Command>) -> Vec<f32> {
        let config = bass_cut(9.0);
        let (flat, _) = play_to_the_end(commands());
        let mut with = vec![Command::Eq(config.clone())];
        with.extend(commands());
        let (got, _) = play_to_the_end(with);
        assert_eq!(got.len(), flat.len(), "{name}");
        // Undo the start ramp to get what the filters were fed.
        let mut ramp = start_ramp(48_000);
        let raw: Vec<f32> = flat
            .chunks(2)
            .flat_map(|f| {
                let g = ramp();
                [f[0] / g, f[1] / g]
            })
            .collect();
        let want = through(spec_of(&config, SPEAKERS, 48_000), 48_000, &raw, start_ramp(48_000));
        let worst = got.iter().zip(&want).fold(0.0f32, |m, (a, b)| m.max((a - b).abs()));
        assert!(worst < 1e-5, "{name}: off by {worst}");
        assert!(got != flat, "{name}: the equalizer is heard");
        flat
    }

    fn start_with(a: Source, b: Source) -> Vec<Command> {
        vec![
            Command::Load { src: a, start_ms: 0, play: true },
            Command::SetNext(Some(b)),
        ]
    }

    #[test]
    fn the_equalizer_runs_over_gapless_and_crossfade_as_over_one_stream() {
        let gapless = equalized_like_one_stream("gapless", || start_with(src(A, true), src(B, true)));
        assert!((gapless.len() as u64 / 2).abs_diff(3 * RATE) <= FRAME, "{}", gapless.len() / 2);
        let crossfaded = equalized_like_one_stream("crossfade", || {
            let mut c = vec![Command::Crossfade(300)];
            c.extend(start_with(src(A, true), src(B, true)));
            c
        });
        assert!(crossfaded.len() < gapless.len() - RATE as usize / 2, "they overlapped");
        let smart = equalized_like_one_stream("smart", || {
            let mut c = vec![Command::Smart(true)];
            c.extend(start_with(
                analysed(A, grid(480.0, 0.0, 2000, 2000), true),
                analysed(B, b_grid(), true),
            ));
            c
        });
        assert!(smart.len() < gapless.len() - RATE as usize / 2, "they overlapped");
    }

    #[test]
    fn the_equalizer_runs_over_a_live_broadcast() {
        let live = || {
            let buffer = crate::LiveBuffer::new();
            buffer.push_segment(&std::fs::read(fixture("live_sine.aac")).unwrap());
            buffer.finish();
            vec![Command::Load {
                src: Source::live("live", buffer, 0.0),
                start_ms: 0,
                play: true,
            }]
        };
        let flat = equalized_like_one_stream("live", live);
        assert!(flat.len() as u64 > RATE, "{} samples", flat.len());
    }

    // ---------- the spectrum ----------

    /// A sink that counts its messages.
    fn counting() -> (SpectrumSink, Arc<AtomicUsize>) {
        let n = Arc::new(AtomicUsize::new(0));
        let m = n.clone();
        let sink = move |_| {
            m.fetch_add(1, Ordering::Relaxed);
        };
        (Box::new(sink), n)
    }

    fn tap_on(st: &State) -> bool {
        st.out.as_ref().unwrap().shared.tap.load(Ordering::Relaxed)
    }

    #[test]
    fn the_tap_is_on_only_while_someone_listens_and_something_plays() {
        let (mut st, _rx, dev) = engine();
        load(&mut st, A, 0, true);
        st.turn();
        assert!(!tap_on(&st) && st.spectrum.analyser.is_none());
        st.handle(Command::Spectrum(Some(counting().0)));
        st.turn();
        assert!(tap_on(&st) && st.spectrum.analyser.is_some());

        st.handle(Command::Pause);
        st.turn();
        assert!(!tap_on(&st) && st.spectrum.analyser.is_none() && st.spectrum.due.is_none());
        quiet_for_a_while(&mut st);
        st.turn();
        assert!(!tap_on(&st));
        assert!(st.next_wait().is_some_and(|w| w > Duration::from_secs(1)), "no wakeups for it");
        st.handle(Command::Play);
        st.turn();
        assert!(tap_on(&st) && st.spectrum.analyser.is_some(), "it comes back by itself");

        st.handle(Command::Spectrum(None));
        st.turn();
        assert!(!tap_on(&st) && st.spectrum.analyser.is_none());
        st.handle(Command::Spectrum(Some(counting().0)));
        st.turn();
        assert!(tap_on(&st));
        flushing(&mut st, &dev, |st| st.handle(Command::Stop));
        assert!(!tap_on(&st) && st.spectrum.analyser.is_none());

        // Closed: no output, no analyser.
        step(&mut st, &dev, Duration::from_millis(30), &mut Vec::new());
        quiet_for_a_while(&mut st);
        st.turn();
        st.out.as_mut().unwrap().backdate_suspend(CLOSE_AFTER);
        st.turn();
        assert!(st.out.is_none() && st.spectrum.analyser.is_none());
        assert_eq!(st.next_wait(), None);
    }

    #[test]
    fn the_tap_is_drained_every_turn_and_old_sound_is_thrown_away() {
        let (mut st, _rx, dev) = engine();
        load(&mut st, A, 0, true);
        st.handle(Command::Spectrum(Some(counting().0)));
        st.turn();
        let filled = |st: &State| st.out.as_ref().unwrap().tap.slots();
        dev.render(4_800, &mut Vec::new());
        assert_eq!(filled(&st), 4_800);
        st.turn();
        assert_eq!(filled(&st), 0);
        // Unsubscribed with sound left in the tap: the next listener does not get it.
        dev.render(4_800, &mut Vec::new());
        st.handle(Command::Spectrum(None));
        st.turn();
        assert_eq!(filled(&st), 4_800);
        st.handle(Command::Spectrum(Some(counting().0)));
        st.turn();
        assert_eq!(filled(&st), 0);
    }

    #[test]
    fn another_output_starts_the_spectrum_anew() {
        let (mut st, _rx, dev) = engine();
        load(&mut st, A, 0, true);
        st.handle(Command::Spectrum(Some(counting().0)));
        st.turn();
        // Stands for what the old analyser has gathered: its pacing.
        let old = Instant::now() + Duration::from_secs(60);
        st.spectrum.due = Some(old);
        *dev.next.lock().unwrap() = (SPEAKERS.into(), 96_000);
        st.out.as_ref().unwrap().shared.failed.store(true, Ordering::Release);
        st.turn();
        assert_eq!(dev.opened(), 2);
        assert!(tap_on(&st) && st.spectrum.analyser.is_some());
        assert!(st.spectrum.due.is_some_and(|due| due < old), "a new analyser for the new rate");
    }

    #[test]
    fn the_spectrum_is_due_at_most_ten_times_a_second() {
        let (mut st, _rx, dev) = engine();
        load(&mut st, A, 0, true);
        primed(&mut st);
        let without = st.next_wait().unwrap();
        let (sink, sent) = counting();
        st.handle(Command::Spectrum(Some(sink)));
        st.turn();
        let wait = st.next_wait().unwrap();
        assert!(wait >= MIN_WAIT && wait <= without.min(SPECTRUM_EVERY), "{wait:?}");
        // A turn that is nearly due wakes for it, not after it.
        st.spectrum.due = Some(Instant::now() + Duration::from_millis(30));
        assert!(st.next_wait().is_some_and(|w| w <= Duration::from_millis(30)));

        // Ten seconds of turns every 10 ms.
        st.spectrum.rest();
        let t0 = Instant::now();
        let (mut dues, mut last) = (0, None);
        for i in 0..1_000u64 {
            dev.render(480, &mut Vec::new());
            let out = st.out.as_mut();
            st.spectrum.turn(out, true, t0 + Duration::from_millis(10 * i));
            if st.spectrum.due != last {
                if let (Some(was), Some(is)) = (last, st.spectrum.due) {
                    assert!(is - was >= SPECTRUM_EVERY, "{:?}", is - was);
                }
                last = st.spectrum.due;
                dues += 1;
            }
        }
        assert!((90..=100).contains(&dues), "{dues}");
        assert!(sent.load(Ordering::Relaxed) <= 100);
    }

    #[test]
    fn the_spectrum_reaches_the_sink_while_playing() {
        let (mut st, _rx, dev) = engine();
        load(&mut st, A, 0, true);
        st.turn();
        let (sink, sent) = counting();
        st.handle(Command::Spectrum(Some(sink)));
        let t0 = Instant::now();
        // A second of turns every 10 ms; the ring is refilled, the device plays it.
        for i in 0..100u64 {
            while st.pump() {}
            dev.render(480, &mut Vec::new());
            let out = st.out.as_mut();
            st.spectrum.turn(out, true, t0 + Duration::from_millis(10 * i));
        }
        let n = sent.load(Ordering::Relaxed);
        assert!((7..=10).contains(&n), "{n} messages in a second");
    }
}
