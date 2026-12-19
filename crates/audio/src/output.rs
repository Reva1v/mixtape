//! Device output: a cpal stream (default WASAPI shared device, its default config, f32) fed from
//! an SPSC ring of interleaved stereo frames.
//!
//! The callback never allocates, locks or logs: it pops frames, ramps pause/volume, maps stereo
//! to the device layout and bumps an atomic counter of consumed frames.
//!
//! While nothing plays the engine suspends the stream ([`Output::suspend`]), so the device
//! stops calling back, and later closes it; see the engine for the schedule.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use rtrb::{Consumer, Producer, RingBuffer};

use crate::gain::volume_curve;
use crate::pipeline::FADE_MS;
use crate::{Error, Result};

/// Ring length: enough to ride out scheduling hiccups, short enough for snappy seeks.
pub(crate) const RING_MS: u32 = 300;

/// State shared between the engine thread and the callback.
#[derive(Debug, Default)]
pub(crate) struct Shared {
    /// Frames popped from the ring (played or discarded by a flush).
    pub consumed: AtomicU64,
    pub paused: AtomicBool,
    /// Linear volume as `f32` bits.
    pub volume: AtomicU32,
    /// Bumped by the engine to drop everything in the ring; the callback echoes it in `flushed`.
    pub flush: AtomicU64,
    pub flushed: AtomicU64,
    /// Callbacks that found the ring empty while playing.
    pub underruns: AtomicU64,
    /// Set by the error callback: the stream must be rebuilt.
    pub failed: AtomicBool,
    /// Sleep fader goal, 0…1, as `f32` bits. Separate from `volume`: the user's setting is
    /// never touched by a fade.
    pub fade_target: AtomicU32,
    /// Frames the fader takes to reach `fade_target`; 0 jumps there.
    pub fade_frames: AtomicU32,
    /// Bumped (Release) after `fade_target` and `fade_frames` are written; the callback starts
    /// a new ramp whenever it differs from the one it last saw.
    pub fade_gen: AtomicU32,
}

impl Shared {
    pub fn new(volume: f32) -> Arc<Self> {
        let s = Self::default();
        s.volume.store(volume.to_bits(), Ordering::Relaxed);
        s.fade_target.store(1.0f32.to_bits(), Ordering::Relaxed);
        Arc::new(s)
    }

    /// Asks the callback to move the sleep fader to `target` (0…1) over `frames` output frames
    /// (0 = at once). Called by the engine thread only.
    pub fn set_fader(&self, target: f32, frames: u32) {
        self.fade_target
            .store(target.clamp(0.0, 1.0).to_bits(), Ordering::Relaxed);
        self.fade_frames.store(frames, Ordering::Relaxed);
        self.fade_gen.fetch_add(1, Ordering::Release);
    }
}

/// The callback's side: everything it touches is preallocated.
pub(crate) struct Renderer {
    ring: Consumer<f32>,
    shared: Arc<Shared>,
    channels: usize,
    /// Per-frame step of the pause/flush ramp.
    step: f32,
    /// Current pause gain, 0 (paused) … 1 (playing).
    level: f32,
    volume: f32,
    flush_seen: u64,
    /// Frames left in a flush fade-out.
    flush_left: u32,
    fade_frames: u32,
    /// Sleep fader, 0…1 (the gain is `volume_curve(fader)`), moved linearly.
    fader: f32,
    fader_goal: f32,
    fader_step: f32,
    /// Frames left in the current fader ramp.
    fader_left: u32,
    fader_gen: u32,
}

impl Renderer {
    pub fn new(ring: Consumer<f32>, shared: Arc<Shared>, channels: usize, rate: u32) -> Self {
        let fade_frames = (rate * FADE_MS / 1000).max(1);
        let paused = shared.paused.load(Ordering::Relaxed);
        let volume = f32::from_bits(shared.volume.load(Ordering::Relaxed));
        let flush_seen = shared.flush.load(Ordering::Relaxed);
        Self {
            ring,
            shared,
            channels: channels.max(1),
            step: 1.0 / fade_frames as f32,
            level: if paused { 0.0 } else { 1.0 },
            volume,
            flush_seen,
            flush_left: 0,
            fade_frames,
            fader: 1.0,
            fader_goal: 1.0,
            fader_step: 0.0,
            fader_left: 0,
            fader_gen: 0,
        }
    }

    /// Picks up a new fader request, if the engine made one since the last callback.
    fn poll_fader(&mut self) {
        let generation = self.shared.fade_gen.load(Ordering::Acquire);
        if generation == self.fader_gen {
            return;
        }
        self.fader_gen = generation;
        let goal =
            f32::from_bits(self.shared.fade_target.load(Ordering::Relaxed)).clamp(0.0, 1.0);
        let frames = self.shared.fade_frames.load(Ordering::Relaxed);
        self.fader_goal = goal;
        if frames == 0 {
            self.fader = goal;
            self.fader_left = 0;
            self.fader_step = 0.0;
        } else {
            self.fader_left = frames;
            self.fader_step = (goal - self.fader) / frames as f32;
        }
    }

    /// Advances the fader by one played frame and returns its gain.
    #[inline]
    fn fader_gain(&mut self) -> f32 {
        if self.fader_left > 0 {
            self.fader_left -= 1;
            self.fader = if self.fader_left == 0 {
                self.fader_goal
            } else {
                self.fader + self.fader_step
            };
        }
        if self.fader >= 1.0 {
            1.0
        } else {
            volume_curve(self.fader)
        }
    }

    pub fn render(&mut self, data: &mut [f32]) {
        self.poll_fader();
        let flush = self.shared.flush.load(Ordering::Acquire);
        if flush != self.flush_seen && self.flush_left == 0 {
            self.flush_seen = flush;
            self.flush_left = self.fade_frames;
        }
        let paused = self.shared.paused.load(Ordering::Relaxed);
        let target_volume = f32::from_bits(self.shared.volume.load(Ordering::Relaxed));
        let volume_step =
            (target_volume - self.volume) / (data.len() / self.channels).max(1) as f32;
        let mut consumed = 0u64;
        let mut starved = false;

        for frame in data.chunks_exact_mut(self.channels) {
            if self.flush_left > 0 {
                self.flush_left -= 1;
                if self.flush_left == 0 || self.level == 0.0 {
                    consumed += self.discard();
                    self.flush_left = 0;
                    self.shared
                        .flushed
                        .store(self.flush_seen, Ordering::Release);
                    frame.fill(0.0);
                    continue;
                }
            }
            let fading_out = paused || self.flush_left > 0;
            if fading_out && self.level == 0.0 {
                frame.fill(0.0);
                continue;
            }
            let (l, r) = match (self.ring.pop(), self.ring.pop()) {
                (Ok(l), Ok(r)) => (l, r),
                _ => {
                    starved = true;
                    frame.fill(0.0);
                    continue;
                }
            };
            consumed += 1;
            let ramp = if self.flush_left > 0 {
                self.flush_left as f32 / self.fade_frames as f32
            } else {
                1.0
            };
            self.level = if fading_out {
                // Snap so rounding never leaves the ramp hovering just above zero.
                let l = self.level - self.step;
                if l < self.step * 0.5 { 0.0 } else { l }
            } else {
                (self.level + self.step).min(1.0)
            };
            self.volume += volume_step;
            let g = self.level * self.volume * ramp * self.fader_gain();
            write_frame(frame, l * g, r * g);
        }
        self.volume = target_volume;
        if consumed > 0 {
            self.shared.consumed.fetch_add(consumed, Ordering::Release);
        }
        if starved && !paused {
            self.shared.underruns.fetch_add(1, Ordering::Relaxed);
        }
    }

    fn discard(&mut self) -> u64 {
        let n = self.ring.slots() & !1;
        if let Ok(chunk) = self.ring.read_chunk(n) {
            chunk.commit_all();
        }
        (n / 2) as u64
    }
}

#[inline]
fn write_frame(frame: &mut [f32], l: f32, r: f32) {
    match frame {
        [m] => *m = 0.5 * (l + r),
        [fl, fr, rest @ ..] => {
            *fl = l;
            *fr = r;
            rest.fill(0.0);
        }
        [] => {}
    }
}

/// A device that took frames before and then stops taking them this long, with data queued,
/// has silently died (a route change that reported no error): rebuild the stream.
/// Callbacks come every 10-40 ms, Bluetooth buffers reach a few hundred.
pub(crate) const STALL_AFTER: Duration = Duration::from_millis(1500);
/// The same for a stream that has not consumed anything since it opened, resumed or since
/// playback started: a Bluetooth sink can take seconds before the first callback.
pub(crate) const STALL_STARTUP: Duration = Duration::from_secs(4);
/// Turns of the engine further apart than this mean the process was frozen, not the device.
const STALL_GAP: Duration = Duration::from_millis(500);

/// Detects a stream whose callbacks stopped without an error ([`Output::stalled`]).
#[derive(Debug)]
struct StallWatch {
    /// `Shared::consumed` at the last look.
    consumed: u64,
    /// Since when `consumed` has not moved (or since the watch was restarted).
    since: Instant,
    /// When the engine last looked.
    last: Instant,
    /// Whether the last look was made while playing; a new run restarts the watch.
    active: bool,
    /// Whether the stream has consumed anything since the restart.
    advanced: bool,
}

impl StallWatch {
    fn new(now: Instant) -> Self {
        Self {
            consumed: 0,
            since: now,
            last: now,
            active: false,
            advanced: false,
        }
    }

    /// Forgets what was seen: the next look starts a new grace period.
    fn restart(&mut self) {
        self.active = false;
    }

    /// One look at the stream. `active`: the engine is playing and the stream is not suspended.
    /// `filled`: frames queued in the ring.
    fn check(&mut self, now: Instant, consumed: u64, filled: u64, active: bool) -> bool {
        let gap = now.saturating_duration_since(self.last);
        self.last = now;
        if !active {
            self.active = false;
            return false;
        }
        if !self.active || gap > STALL_GAP {
            *self = Self {
                consumed,
                since: now,
                last: now,
                active: true,
                advanced: false,
            };
            return false;
        }
        if consumed != self.consumed {
            self.consumed = consumed;
            self.since = now;
            self.advanced = true;
            return false;
        }
        if filled == 0 {
            // Nothing queued (a starved source): nothing for the device to take.
            self.since = now;
            return false;
        }
        let limit = if self.advanced { STALL_AFTER } else { STALL_STARTUP };
        now.saturating_duration_since(self.since) >= limit
    }
}

/// The device side of an [`Output`].
enum Stream {
    Device(cpal::Stream),
    /// Test double: the test runs the [`Renderer`] itself while this reads `true`.
    #[cfg(test)]
    Fake(Arc<AtomicBool>),
}

/// A device stream plus the producer side of its ring.
pub(crate) struct Output {
    stream: Stream,
    pub ring: Producer<f32>,
    pub shared: Arc<Shared>,
    pub rate: u32,
    /// Since when the stream is suspended (no callbacks); `None` while it runs.
    suspended_at: Option<Instant>,
    stall: StallWatch,
}

impl Output {
    /// Opens the default output device. `shared` carries pause/volume across rebuilds; its
    /// counters are reset because the ring is new.
    pub fn open(volume: f32, paused: bool) -> Result<Self> {
        let err = |e: &dyn std::fmt::Display| Error::Output(e.to_string());
        let host = cpal::default_host();
        let device = host
            .default_output_device()
            .ok_or_else(|| Error::Output("no output device".into()))?;
        let config = device
            .default_output_config()
            .map_err(|e| err(&e))?
            .config();
        let rate = config.sample_rate;
        let channels = config.channels as usize;
        let shared = Shared::new(volume);
        shared.paused.store(paused, Ordering::Relaxed);

        let (ring, consumer) = RingBuffer::new(ring_len(rate));
        let mut renderer = Renderer::new(consumer, shared.clone(), channels, rate);
        let on_error = {
            let shared = shared.clone();
            move |e: cpal::Error| {
                tracing::warn!(kind = ?e.kind(), "audio stream error: {e}");
                if !matches!(
                    e.kind(),
                    cpal::ErrorKind::Xrun
                        | cpal::ErrorKind::RealtimeDenied
                        | cpal::ErrorKind::DeviceChanged
                ) {
                    shared.failed.store(true, Ordering::Release);
                }
            }
        };
        let stream = device
            .build_output_stream::<f32, _, _>(
                config,
                move |data: &mut [f32], _: &cpal::OutputCallbackInfo| renderer.render(data),
                on_error,
                None,
            )
            .map_err(|e| err(&e))?;
        stream.play().map_err(|e| err(&e))?;
        tracing::info!(rate, channels, "audio output opened");
        Ok(Self {
            stream: Stream::Device(stream),
            ring,
            shared,
            rate,
            suspended_at: None,
            stall: StallWatch::new(Instant::now()),
        })
    }

    /// A running stereo output without a device, the renderer the test calls in place of the
    /// device, and the flag that says whether the "device" would call back now.
    #[cfg(test)]
    pub fn fake(rate: u32, volume: f32, paused: bool) -> (Self, Renderer, Arc<AtomicBool>) {
        let shared = Shared::new(volume);
        shared.paused.store(paused, Ordering::Relaxed);
        let (ring, consumer) = RingBuffer::new(ring_len(rate));
        let renderer = Renderer::new(consumer, shared.clone(), 2, rate);
        let running = Arc::new(AtomicBool::new(true));
        let out = Self {
            stream: Stream::Fake(running.clone()),
            ring,
            shared,
            rate,
            suspended_at: None,
            stall: StallWatch::new(Instant::now()),
        };
        (out, renderer, running)
    }

    /// Stops the device callbacks; the ring keeps its contents for [`Output::resume`]. A
    /// stream that refuses keeps running (it only plays silence) but counts as suspended.
    pub fn suspend(&mut self) {
        if self.suspended_at.is_some() {
            return;
        }
        match &self.stream {
            Stream::Device(s) => {
                if let Err(e) = s.pause() {
                    tracing::warn!("cannot suspend audio output: {e}");
                }
            }
            #[cfg(test)]
            Stream::Fake(running) => running.store(false, Ordering::Release),
        }
        self.suspended_at = Some(Instant::now());
        tracing::debug!("audio output suspended");
    }

    /// Restarts the callbacks after [`Output::suspend`].
    pub fn resume(&mut self) -> Result<()> {
        if self.suspended_at.is_none() {
            return Ok(());
        }
        match &self.stream {
            Stream::Device(s) => s.play().map_err(|e| Error::Output(e.to_string()))?,
            #[cfg(test)]
            Stream::Fake(running) => running.store(true, Ordering::Release),
        }
        self.suspended_at = None;
        self.stall.restart();
        tracing::debug!("audio output resumed");
        Ok(())
    }

    /// How long the stream has been suspended; `None` while it runs.
    pub fn suspended_for(&self) -> Option<Duration> {
        self.suspended_at.map(|t| t.elapsed())
    }

    /// Whether the device has stopped calling back without an error: `playing` (the engine
    /// wants sound), the stream runs, frames are queued and none were taken for a while.
    pub fn stalled(&mut self, playing: bool, now: Instant) -> bool {
        let active = playing && self.suspended_at.is_none();
        let consumed = self.shared.consumed.load(Ordering::Acquire);
        let (_, filled) = self.fill();
        self.stall.check(now, consumed, filled, active)
    }

    /// Ring capacity and how much of it is filled, in frames.
    pub fn fill(&self) -> (u64, u64) {
        let cap = self.ring.buffer().capacity();
        ((cap / 2) as u64, ((cap - self.ring.slots()) / 2) as u64)
    }

    /// Test hook: pretends the frames stopped coming `ago` earlier than they did.
    #[cfg(test)]
    pub fn backdate_stall(&mut self, ago: Duration) {
        self.stall.since -= ago;
    }

    /// Test hook: pretends the engine last looked `ago` earlier than it did.
    #[cfg(test)]
    pub fn backdate_look(&mut self, ago: Duration) {
        self.stall.last -= ago;
    }

    /// Test hook: pretends the stream was suspended `ago` earlier than it was.
    #[cfg(test)]
    pub fn backdate_suspend(&mut self, ago: Duration) {
        self.suspended_at = self.suspended_at.map(|t| t - ago);
    }
}

/// Ring length in samples (interleaved stereo).
fn ring_len(rate: u32) -> usize {
    (rate * RING_MS / 1000) as usize * 2
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setup(frames: usize) -> (Producer<f32>, Renderer, Arc<Shared>) {
        let (mut tx, rx) = RingBuffer::new(4096);
        for i in 0..frames {
            tx.push(i as f32).unwrap();
            tx.push(-(i as f32)).unwrap();
        }
        let shared = Shared::new(1.0);
        let r = Renderer::new(rx, shared.clone(), 2, 1000);
        (tx, r, shared)
    }

    #[test]
    fn plays_counts_and_maps_channels() {
        let (_tx, mut r, shared) = setup(100);
        let mut out = [9.0f32; 20];
        r.render(&mut out);
        assert_eq!(&out[..4], &[0.0, 0.0, 1.0, -1.0]);
        assert_eq!(shared.consumed.load(Ordering::Relaxed), 10);

        let mut surround = [9.0f32; 12];
        r.channels = 6;
        r.render(&mut surround);
        assert_eq!(&surround[..6], &[10.0, -10.0, 0.0, 0.0, 0.0, 0.0]);
        r.channels = 1;
        let mut mono = [9.0f32; 1];
        r.render(&mut mono);
        assert_eq!(mono, [0.0]);
    }

    #[test]
    fn underrun_writes_silence_without_consuming() {
        let (_tx, mut r, shared) = setup(2);
        let mut out = [9.0f32; 8];
        r.render(&mut out);
        assert_eq!(out[4..], [0.0; 4]);
        assert_eq!(shared.consumed.load(Ordering::Relaxed), 2);
        assert_eq!(shared.underruns.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn pause_fades_out_and_keeps_the_rest() {
        // 1 kHz device: the fade is 10 frames.
        let (_tx, mut r, shared) = setup(100);
        shared.paused.store(true, Ordering::Relaxed);
        let mut out = [9.0f32; 60];
        r.render(&mut out);
        assert_eq!(shared.consumed.load(Ordering::Relaxed), 10);
        assert_eq!(out[20..], [0.0; 40]);
        assert!(out[2].abs() > out[18].abs() || out[18] == 0.0);

        shared.paused.store(false, Ordering::Relaxed);
        r.render(&mut out);
        assert_eq!(shared.consumed.load(Ordering::Relaxed), 40);
        assert!(out[0].abs() < 10.0 * 0.11, "fades back in: {}", out[0]);
    }

    #[test]
    fn flush_fades_then_discards() {
        let (_tx, mut r, shared) = setup(100);
        shared.flush.store(1, Ordering::Release);
        let mut out = [9.0f32; 40];
        r.render(&mut out);
        assert_eq!(shared.flushed.load(Ordering::Acquire), 1);
        assert_eq!(shared.consumed.load(Ordering::Relaxed), 100);
        assert_eq!(out[20..], [0.0; 20]);
    }

    /// A renderer over `frames` frames of constant 1.0 (both channels).
    fn constant(frames: usize) -> (Renderer, Arc<Shared>) {
        let (mut tx, rx) = RingBuffer::new(8192);
        for _ in 0..frames * 2 {
            tx.push(1.0).unwrap();
        }
        let shared = Shared::new(1.0);
        (Renderer::new(rx, shared.clone(), 2, 1000), shared)
    }

    fn left(out: &[f32]) -> Vec<f32> {
        out.iter().step_by(2).copied().collect()
    }

    #[test]
    fn fader_reaches_zero_after_exactly_the_asked_frames() {
        let (mut r, shared) = constant(300);
        shared.set_fader(0.0, 100);
        let mut out = [9.0f32; 400];
        r.render(&mut out);
        let l = left(&out);
        assert!(l[0] > 0.9, "starts near full: {}", l[0]);
        assert!(l[98] > 0.0, "frame 99 still audible: {}", l[98]);
        assert_eq!(l[99], 0.0, "frame 100 is the first silent one");
        assert!(l[100..].iter().all(|v| *v == 0.0));
        // Monotonic fall.
        assert!(l[..100].windows(2).all(|w| w[1] <= w[0]));
        // All 200 frames of the call were consumed even though the tail is silent.
        assert_eq!(shared.consumed.load(Ordering::Relaxed), 200);
    }

    #[test]
    fn fader_follows_the_volume_curve_and_leaves_the_volume_alone() {
        let (mut r, shared) = constant(300);
        shared.set_fader(0.0, 100);
        let mut out = [0.0f32; 100];
        r.render(&mut out);
        let l = left(&out);
        // Halfway through the linear ramp the gain is the curve of 0.5 (cubic: 0.125).
        assert!((l[49] - volume_curve(0.5)).abs() < 0.02, "{}", l[49]);
        assert_eq!(
            f32::from_bits(shared.volume.load(Ordering::Relaxed)),
            1.0,
            "the user volume is untouched"
        );
    }

    #[test]
    fn volume_change_mid_fade_keeps_the_fader_course() {
        let (mut a, sa) = constant(500);
        let (mut b, sb) = constant(500);
        sa.set_fader(0.0, 400);
        sb.set_fader(0.0, 400);
        let (mut oa, mut ob) = ([0.0f32; 200], [0.0f32; 200]);
        a.render(&mut oa);
        b.render(&mut ob);
        // Halve the volume of `b` (the engine already applies its curve) and let it settle.
        sb.volume.store(0.5f32.to_bits(), Ordering::Relaxed);
        a.render(&mut oa);
        b.render(&mut ob);
        let (mut oa, mut ob) = ([0.0f32; 200], [0.0f32; 200]);
        a.render(&mut oa);
        b.render(&mut ob);
        let (la, lb) = (left(&oa), left(&ob));
        for (x, y) in la.iter().zip(&lb) {
            assert!((y - x * 0.5).abs() < 1e-5, "{x} {y}");
        }
        // Frames 200..300 of 400: still falling, not yet silent.
        assert!(la[0] > 0.0 && la.windows(2).all(|w| w[1] < w[0]));
    }

    #[test]
    fn zero_ms_fader_is_instant_and_one_restores_instantly() {
        let (mut r, shared) = constant(300);
        shared.set_fader(0.0, 0);
        let mut out = [9.0f32; 20];
        r.render(&mut out);
        assert!(out.iter().all(|v| *v == 0.0), "silent from the first frame");
        shared.set_fader(1.0, 0);
        r.render(&mut out);
        assert!(out.iter().all(|v| *v == 1.0), "full from the first frame");
    }

    #[test]
    fn fader_ramp_back_up_takes_the_asked_frames() {
        let (mut r, shared) = constant(600);
        shared.set_fader(0.0, 0);
        let mut out = [0.0f32; 20];
        r.render(&mut out);
        shared.set_fader(1.0, 100);
        let mut out = [0.0f32; 300];
        r.render(&mut out);
        let l = left(&out);
        assert!(l[0] < 0.01);
        assert!(l[50] > 0.0 && l[50] < 1.0);
        assert_eq!(l[99], 1.0);
        assert!(l[100..].iter().all(|v| *v == 1.0));
    }

    #[test]
    fn a_repeated_request_with_the_same_goal_restarts_the_ramp() {
        let (mut r, shared) = constant(600);
        shared.set_fader(0.5, 0);
        let mut out = [0.0f32; 4];
        r.render(&mut out);
        shared.set_fader(0.5, 50);
        let mut out = [0.0f32; 200];
        r.render(&mut out);
        let l = left(&out);
        assert!(l.iter().all(|v| (*v - volume_curve(0.5)).abs() < 1e-6));
    }

    #[test]
    fn a_new_renderer_for_a_reopened_output_starts_at_full() {
        // The engine re-applies its target after opening; the renderer itself starts at 1.
        let (mut r, _shared) = constant(10);
        let mut out = [0.0f32; 4];
        r.render(&mut out);
        assert_eq!(out, [1.0; 4]);
    }

    // ---------- stall watch (synthetic time) ----------

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    /// Looks every 100 ms (like the engine) from `from` to `to`; whether any look saw a stall.
    fn watch(w: &mut StallWatch, from: Instant, to: Instant, consumed: u64, filled: u64) -> bool {
        let mut t = from;
        let mut fired = false;
        while t < to {
            t = (t + ms(100)).min(to);
            fired |= w.check(t, consumed, filled, true);
        }
        fired
    }

    #[test]
    fn stall_fires_after_the_limit_only_with_frames_queued() {
        let t0 = Instant::now();
        let mut w = StallWatch::new(t0);
        assert!(!w.check(t0, 0, 100, true), "first look starts the grace");
        // The device takes frames, then stops.
        let t1 = t0 + ms(100);
        assert!(!w.check(t1, 50, 100, true));
        assert!(!watch(&mut w, t1, t1 + STALL_AFTER - ms(100), 50, 100));
        assert!(w.check(t1 + STALL_AFTER, 50, 100, true));
        // Nothing queued: nothing to take, no stall, and the count starts over.
        let t2 = t1 + STALL_AFTER;
        assert!(!w.check(t2 + ms(100), 50, 0, true));
        assert!(!watch(&mut w, t2 + ms(100), t2 + ms(100) + STALL_AFTER - ms(100), 50, 100));
    }

    #[test]
    fn stall_uses_the_startup_limit_until_the_first_frame() {
        let t0 = Instant::now();
        let mut w = StallWatch::new(t0);
        w.check(t0, 0, 100, true);
        assert!(!watch(&mut w, t0, t0 + STALL_STARTUP - ms(100), 0, 100));
        assert!(w.check(t0 + STALL_STARTUP, 0, 100, true));
    }

    #[test]
    fn stall_ignores_inactive_time_and_a_frozen_engine() {
        let t0 = Instant::now();
        let mut w = StallWatch::new(t0);
        w.check(t0, 0, 100, true);
        w.check(t0 + ms(50), 10, 100, true);
        // Paused or suspended for a long time: never a stall, and the count starts anew.
        assert!(!w.check(t0 + ms(100), 10, 100, false));
        let t1 = t0 + ms(100) + STALL_STARTUP * 3;
        assert!(!w.check(t1, 10, 100, false));
        assert!(!w.check(t1 + ms(10), 10, 100, true));
        assert!(!watch(&mut w, t1 + ms(10), t1 + STALL_AFTER, 10, 100));
        // The engine itself was away for a long gap: restart, do not blame the device.
        let t2 = t1 + STALL_STARTUP * 4;
        assert!(!w.check(t2, 10, 100, true));
        assert!(!w.check(t2 + ms(100), 10, 100, true));
        // A restart (resume) also starts a new grace, with the startup limit.
        w.restart();
        let t3 = t2 + ms(200);
        assert!(!w.check(t3, 10, 100, true));
        assert!(!watch(&mut w, t3, t3 + STALL_STARTUP - ms(100), 10, 100));
        assert!(w.check(t3 + STALL_STARTUP, 10, 100, true));
    }
}
