//! Device output: a cpal stream (default WASAPI shared device, its default config, f32) fed from
//! an SPSC ring of interleaved stereo frames.
//!
//! The callback never allocates, locks or logs: it pops frames, ramps pause/volume, runs the
//! equalizer ([`EqStage`]), maps stereo to the device layout and bumps an atomic counter of
//! consumed frames. While the spectrum is shown it also copies the sound, before the equalizer
//! and the volume, into the tap.
//!
//! While nothing plays the engine suspends the stream ([`Output::suspend`]), so the device
//! stops calling back, and later closes it; see the engine for the schedule.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use rtrb::{Consumer, Producer, RingBuffer};

use crate::eq::{ChainSpec, EqState};
use crate::eq_stage::EqStage;
use crate::gain::{GAIN_RAMP_MS, volume_curve};
use crate::pipeline::FADE_MS;
use crate::{Error, Result};

/// Ring length: enough to ride out scheduling hiccups, short enough for snappy seeks.
pub(crate) const RING_MS: u32 = 300;

/// Settings of the equalizer that can wait for the callback.
const EQ_QUEUE: usize = 8;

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
    /// Whether the callback copies what it plays into the tap.
    pub tap: AtomicBool,
    /// Play on without sound. Separate from `volume` and the fader; stored with Release after
    /// `paused`, so an unmute that follows a pause is never seen without it.
    pub muted: AtomicBool,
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
    /// Mute gain, 0 (muted) … 1.
    gate: f32,
    /// Per-frame step of the mute ramp.
    gate_step: f32,
    /// A frame of the ring was played: until then the gate needs no ramp.
    started: bool,
    stage: EqStage,
    /// Mono copy of the popped frames, for the spectrum; full → dropped.
    tap: Producer<f32>,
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
            gate: 1.0,
            gate_step: 1000.0 / (rate.max(1000) * GAIN_RAMP_MS) as f32,
            started: false,
            // No equalizer and no tap until `with_eq`.
            stage: EqStage::new(RingBuffer::new(0).1, ChainSpec::FLAT, rate),
            tap: RingBuffer::new(0).0,
        }
    }

    /// With the equalizer and the tap the engine holds the other ends of.
    pub fn with_eq(mut self, stage: EqStage, tap: Producer<f32>) -> Self {
        self.stage = stage;
        self.tap = tap;
        self
    }

    #[cfg(test)]
    pub fn stage(&self) -> &EqStage {
        &self.stage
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
        // Silent (paused): new settings need no crossfade.
        self.stage.poll(self.level == 0.0);
        let tap = self.shared.tap.load(Ordering::Relaxed);
        // Read before `paused` (see `Shared::muted`).
        let open = if self.shared.muted.load(Ordering::Acquire) { 0.0 } else { 1.0 };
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
                    self.gate = open;
                    continue;
                }
            }
            let fading_out = paused || self.flush_left > 0;
            if fading_out && self.level == 0.0 {
                frame.fill(0.0);
                self.gate = open;
                continue;
            }
            let (l, r) = match (self.ring.pop(), self.ring.pop()) {
                (Ok(l), Ok(r)) => (l, r),
                _ => {
                    // What follows the gap does not continue what the filters hold (a seek on
                    // an empty ring sends no flush).
                    if !starved {
                        self.stage.reset();
                    }
                    starved = true;
                    if paused {
                        // Nothing sounds, so the pause ramp is done: settings that arrive
                        // from here on need no crossfade, and a resume ramps up from silence.
                        self.level = 0.0;
                    }
                    frame.fill(0.0);
                    self.gate = open;
                    continue;
                }
            };
            consumed += 1;
            if !std::mem::replace(&mut self.started, true) {
                self.gate = open;
            } else if open < self.gate {
                let g = self.gate - self.gate_step;
                self.gate = if g < self.gate_step * 0.5 { 0.0 } else { g };
            } else if open > self.gate && !fading_out {
                // Never opened while a pause fades out: an unmute right after it is not heard.
                self.gate = (self.gate + self.gate_step).min(1.0);
            }
            if tap {
                let _ = self.tap.push(0.5 * (l + r));
            }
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
            let g = self.level * self.volume * ramp * self.fader_gain() * self.gate;
            let (l, r) = self.stage.frame(l, r, g);
            write_frame(frame, l, r);
        }
        self.stage.settle();
        self.volume = target_volume;
        if consumed > 0 {
            self.shared.consumed.fetch_add(consumed, Ordering::Release);
        }
        if starved && !paused {
            self.shared.underruns.fetch_add(1, Ordering::Relaxed);
        }
    }

    fn discard(&mut self) -> u64 {
        self.stage.reset();
        let n = self.ring.slots() & !1;
        if let Ok(chunk) = self.ring.read_chunk(n) {
            chunk.commit_all();
        }
        (n / 2) as u64
    }
}

/// Pushes as many whole stereo frames of `samples` as fit; returns the number of samples. The
/// callback pops left and right one by one, so the free space may be odd for a moment: half a
/// frame pushed then could swap the channels after the next flush.
pub(crate) fn push_frames(ring: &mut Producer<f32>, samples: &[f32]) -> usize {
    let n = samples.len().min(ring.slots()) & !1;
    ring.push_partial_slice(&samples[..n]).0.len()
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
    /// The device's name, `""` when unreadable.
    pub device: String,
    /// New equalizer settings for the callback.
    pub eq: Producer<ChainSpec>,
    /// Mono copy of the sound for the spectrum, filled while `Shared::tap` is set.
    pub tap: Consumer<f32>,
    /// Since when the stream is suspended (no callbacks); `None` while it runs.
    suspended_at: Option<Instant>,
    stall: StallWatch,
}

impl Output {
    /// Opens the default output device. `shared` carries pause/volume across rebuilds; its
    /// counters are reset because the ring is new. The equalizer's chain for this device is
    /// computed before the stream starts, so its first frame is already right.
    pub fn open(volume: f32, paused: bool, eq: &EqState) -> Result<Self> {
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
        // Only asked of a device that answered above: cpal panics on one it cannot open.
        let name = device_name(&device);
        let shared = Shared::new(volume);
        shared.paused.store(paused, Ordering::Relaxed);

        let (ring, consumer) = RingBuffer::new(ring_len(rate));
        let (eq_tx, tap_rx, stage, tap_tx) = eq_ends(eq, &name, rate);
        let mut renderer =
            Renderer::new(consumer, shared.clone(), channels, rate).with_eq(stage, tap_tx);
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
        tracing::info!(rate, channels, device = %name, "audio output opened");
        Ok(Self {
            stream: Stream::Device(stream),
            ring,
            shared,
            rate,
            device: name,
            eq: eq_tx,
            tap: tap_rx,
            suspended_at: None,
            stall: StallWatch::new(Instant::now()),
        })
    }

    /// A running stereo output without a device, the renderer the test calls in place of the
    /// device, and the flag that says whether the "device" would call back now.
    #[cfg(test)]
    pub fn fake(
        rate: u32,
        volume: f32,
        paused: bool,
        device: &str,
        eq: &EqState,
    ) -> (Self, Renderer, Arc<AtomicBool>) {
        let shared = Shared::new(volume);
        shared.paused.store(paused, Ordering::Relaxed);
        let (ring, consumer) = RingBuffer::new(ring_len(rate));
        let (eq_tx, tap_rx, stage, tap_tx) = eq_ends(eq, device, rate);
        let renderer = Renderer::new(consumer, shared.clone(), 2, rate).with_eq(stage, tap_tx);
        let running = Arc::new(AtomicBool::new(true));
        let out = Self {
            stream: Stream::Fake(running.clone()),
            ring,
            shared,
            rate,
            device: device.to_owned(),
            eq: eq_tx,
            tap: tap_rx,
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

/// The equalizer's queue and tap for an output: the engine's ends, then the callback's.
fn eq_ends(
    eq: &EqState,
    device: &str,
    rate: u32,
) -> (Producer<ChainSpec>, Consumer<f32>, EqStage, Producer<f32>) {
    let (eq_tx, eq_rx) = RingBuffer::new(EQ_QUEUE);
    // A quarter of a second of mono: the engine drains it every 100 ms.
    let (tap_tx, tap_rx) = RingBuffer::new(rate as usize / 4);
    let stage = EqStage::new(eq_rx, eq.spec(device, rate), rate);
    (eq_tx, tap_rx, stage, tap_tx)
}

fn device_name(device: &cpal::Device) -> String {
    device.description().map(|d| d.name().to_owned()).unwrap_or_default()
}

/// Name and rate of the default output device, without opening a stream.
pub(crate) fn default_output() -> Option<(String, u32)> {
    let device = cpal::default_host().default_output_device()?;
    let rate = device.default_output_config().ok()?.config().sample_rate;
    Some((device_name(&device), rate))
}

/// Ring length in samples (interleaved stereo).
fn ring_len(rate: u32) -> usize {
    (rate * RING_MS / 1000) as usize * 2
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::eq::{BandKind, Correction, EqBand, EqConfig, headroom_db};
    use std::alloc::{GlobalAlloc, Layout, System};
    use std::cell::Cell;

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

    // ---------- the equalizer in the callback ----------

    fn band(kind: BandKind, hz: f32, gain_db: f32, q: f32) -> EqBand {
        EqBand { kind, hz, gain_db, q, on: true }
    }

    fn chain(bands: &[EqBand], rate: u32) -> ChainSpec {
        ChainSpec::new(bands, headroom_db(bands, rate), rate)
    }

    fn bass(rate: u32) -> ChainSpec {
        chain(&[band(BandKind::LowShelf, 100.0, 9.0, 0.71)], rate)
    }

    fn many(rate: u32) -> ChainSpec {
        let bands: Vec<EqBand> = (0..32)
            .map(|i| band(BandKind::Peak, 40.0 * 1.2f32.powi(i), if i % 2 == 0 { 4.0 } else { -4.0 }, 2.0))
            .collect();
        chain(&bands, rate)
    }

    /// A renderer with everything the engine holds: ring, settings queue and tap.
    struct Rig {
        ring: Producer<f32>,
        r: Renderer,
        shared: Arc<Shared>,
        eq: Producer<ChainSpec>,
        tap: Consumer<f32>,
    }

    const RATE: u32 = 48_000;

    impl Rig {
        fn new(first: ChainSpec, channels: usize, paused: bool) -> Self {
            let (ring, consumer) = RingBuffer::new(1 << 17);
            let (eq, eq_rx) = RingBuffer::new(EQ_QUEUE);
            let (tap_tx, tap) = RingBuffer::new(RATE as usize / 4);
            let shared = Shared::new(1.0);
            shared.paused.store(paused, Ordering::Relaxed);
            let r = Renderer::new(consumer, shared.clone(), channels, RATE)
                .with_eq(EqStage::new(eq_rx, first, RATE), tap_tx);
            Self { ring, r, shared, eq, tap }
        }

        /// Queues `frames` of a tone, the right channel a third as loud, from frame `from`.
        fn tone(&mut self, from: usize, frames: usize, hz: f64) {
            for i in from..from + frames {
                let v = tone_at(i, hz);
                self.ring.push(v).unwrap();
                self.ring.push(v / 3.0).unwrap();
            }
        }

        /// Renders `frames` frames in callbacks of `block`.
        fn render(&mut self, frames: usize, block: usize) -> Vec<f32> {
            let channels = self.r.channels;
            let mut out = vec![9.0; frames * channels];
            for chunk in out.chunks_mut(block * channels) {
                self.r.render(chunk);
            }
            out
        }

        fn tapped(&mut self) -> Vec<f32> {
            std::iter::from_fn(|| self.tap.pop().ok()).collect()
        }
    }

    fn tone_at(i: usize, hz: f64) -> f32 {
        (0.4 * (std::f64::consts::TAU * hz * i as f64 / RATE as f64).sin()) as f32
    }

    /// The callback as it was before the equalizer, to hold the flat path to it bit for bit.
    struct OldRenderer {
        r: Renderer,
    }

    impl OldRenderer {
        fn render(&mut self, data: &mut [f32]) {
            let s = &mut self.r;
            s.poll_fader();
            let flush = s.shared.flush.load(Ordering::Acquire);
            if flush != s.flush_seen && s.flush_left == 0 {
                s.flush_seen = flush;
                s.flush_left = s.fade_frames;
            }
            let paused = s.shared.paused.load(Ordering::Relaxed);
            let target_volume = f32::from_bits(s.shared.volume.load(Ordering::Relaxed));
            let volume_step = (target_volume - s.volume) / (data.len() / s.channels).max(1) as f32;
            let mut consumed = 0u64;
            for frame in data.chunks_exact_mut(s.channels) {
                if s.flush_left > 0 {
                    s.flush_left -= 1;
                    if s.flush_left == 0 || s.level == 0.0 {
                        let n = s.ring.slots() & !1;
                        if let Ok(chunk) = s.ring.read_chunk(n) {
                            chunk.commit_all();
                        }
                        consumed += (n / 2) as u64;
                        s.flush_left = 0;
                        s.shared.flushed.store(s.flush_seen, Ordering::Release);
                        frame.fill(0.0);
                        continue;
                    }
                }
                let fading_out = paused || s.flush_left > 0;
                if fading_out && s.level == 0.0 {
                    frame.fill(0.0);
                    continue;
                }
                let (l, r) = match (s.ring.pop(), s.ring.pop()) {
                    (Ok(l), Ok(r)) => (l, r),
                    _ => {
                        // A pause on a dry ring: fixed together with spec 018, not part of it.
                        if paused {
                            s.level = 0.0;
                        }
                        frame.fill(0.0);
                        continue;
                    }
                };
                consumed += 1;
                let ramp = if s.flush_left > 0 {
                    s.flush_left as f32 / s.fade_frames as f32
                } else {
                    1.0
                };
                s.level = if fading_out {
                    let l = s.level - s.step;
                    if l < s.step * 0.5 { 0.0 } else { l }
                } else {
                    (s.level + s.step).min(1.0)
                };
                s.volume += volume_step;
                let g = s.level * s.volume * ramp * s.fader_gain();
                write_frame(frame, l * g, r * g);
            }
            s.volume = target_volume;
            if consumed > 0 {
                s.shared.consumed.fetch_add(consumed, Ordering::Release);
            }
        }
    }

    #[test]
    fn with_no_equalizer_the_callback_is_bit_exact_as_before() {
        for channels in [1, 2, 6] {
            let mut new = Rig::new(ChainSpec::FLAT, channels, false);
            new.shared.tap.store(true, Ordering::Relaxed);
            let old = Rig::new(ChainSpec::FLAT, channels, false);
            let (mut old_ring, mut old, old_shared) = (old.ring, OldRenderer { r: old.r }, old.shared);
            let mut at = 0;
            for step in 0..200usize {
                // A script of everything the engine does to the callback.
                for shared in [&new.shared, &old_shared] {
                    match step {
                        20 => shared.volume.store(0.3f32.to_bits(), Ordering::Relaxed),
                        35 => shared.paused.store(true, Ordering::Relaxed),
                        50 => shared.paused.store(false, Ordering::Relaxed),
                        70 => shared.set_fader(0.2, 5_000),
                        90 => shared.volume.store(1.0f32.to_bits(), Ordering::Relaxed),
                        100 => shared.flush.store(1, Ordering::Release),
                        120 => shared.paused.store(true, Ordering::Relaxed),
                        125 => shared.flush.store(2, Ordering::Release),
                        130 => shared.paused.store(false, Ordering::Relaxed),
                        140 => shared.set_fader(1.0, 0),
                        _ => {}
                    }
                }
                // Loud samples (above the limiter's knee); steps 150…160 starve.
                if !(150..160).contains(&step) {
                    for i in at..at + 100 {
                        let v = tone_at(i, 300.0) * 3.0;
                        for ring in [&mut new.ring, &mut old_ring] {
                            ring.push(v).unwrap();
                            ring.push(-v * 0.7).unwrap();
                        }
                    }
                    at += 100;
                }
                let frames = [100, 7, 253, 64][step % 4];
                let mut a = vec![9.0f32; frames * channels];
                let mut b = a.clone();
                new.r.render(&mut a);
                old.render(&mut b);
                let same = a.iter().zip(&b).all(|(x, y)| x.to_bits() == y.to_bits());
                assert!(same, "{channels} channels, step {step}");
            }
        }
    }

    #[test]
    fn a_flush_and_a_dry_ring_leave_zero_filter_state() {
        for paused in [false, true] {
            let mut rig = Rig::new(bass(RATE), 2, false);
            rig.tone(0, 2_000, 60.0);
            rig.render(1_000, 100);
            assert!(!rig.r.stage.has_zero_state());
            rig.shared.paused.store(paused, Ordering::Relaxed);
            rig.shared.flush.store(1, Ordering::Release);
            rig.render(1_000, 100);
            assert_eq!(rig.shared.flushed.load(Ordering::Acquire), 1);
            assert!(rig.r.stage.has_zero_state(), "paused {paused}");
        }
        let mut rig = Rig::new(bass(RATE), 2, false);
        rig.tone(0, 500, 60.0);
        rig.render(500, 100);
        assert!(!rig.r.stage.has_zero_state());
        rig.render(1, 1);
        assert!(rig.r.stage.has_zero_state());
    }

    #[test]
    fn a_pause_on_a_dry_ring_is_silent_so_new_settings_need_no_fade() {
        let mut rig = Rig::new(ChainSpec::FLAT, 2, false);
        rig.tone(0, 1_000, 60.0);
        rig.render(1_000, 100);
        assert_eq!(rig.r.level, 1.0);
        rig.render(100, 100);
        assert_eq!(rig.r.level, 1.0, "a gap while playing keeps the level");
        rig.shared.paused.store(true, Ordering::Relaxed);
        rig.render(100, 100);

        // Refilled and changed while paused, then resumed.
        rig.tone(0, 1_000, 60.0);
        rig.eq.push(bass(RATE)).unwrap();
        rig.shared.paused.store(false, Ordering::Relaxed);
        let out = rig.render(100, 100);
        assert!(!rig.r.stage.fading());
        assert!(rig.r.stage.in_force() == bass(RATE));
        assert!(rig.r.level < 1.0, "the resume ramps up from silence");
        assert!(out.iter().any(|v| *v != 0.0));
    }

    #[test]
    fn only_whole_frames_go_into_the_ring() {
        let (mut tx, mut rx) = RingBuffer::new(8);
        assert_eq!(push_frames(&mut tx, &[1.0, -1.0, 2.0, -2.0]), 4);
        assert_eq!(push_frames(&mut tx, &[3.0, -3.0, 4.0, -4.0, 5.0, -5.0]), 4);
        assert_eq!(push_frames(&mut tx, &[5.0, -5.0]), 0, "full");
        // The callback is between left and right: one sample free.
        assert_eq!(rx.pop(), Ok(1.0));
        assert_eq!(push_frames(&mut tx, &[5.0, -5.0]), 0);
        for _ in 0..2 {
            rx.pop().unwrap();
        }
        assert_eq!(push_frames(&mut tx, &[5.0, -5.0, 6.0, -6.0]), 2);
        assert_eq!(push_frames(&mut tx, &[]), 0);
    }

    #[test]
    fn a_bass_tail_does_not_leak_over_a_seek() {
        // The control: without any gap the filters ring on into the silence.
        let silence = |rig: &mut Rig| {
            for _ in 0..1_000 {
                rig.ring.push(0.0).unwrap();
            }
            rig.render(500, 100)
        };
        let loud = || {
            let mut rig = Rig::new(bass(RATE), 2, false);
            rig.tone(0, 2_000, 40.0);
            rig.render(1_999, 100);
            rig
        };
        let mut running = loud();
        running.render(1, 1);
        assert!(silence(&mut running).iter().any(|v| v.abs() > 0.01));

        // A seek on an empty ring: no flush reaches the callback, only a starved one.
        let mut empty = loud();
        empty.render(101, 101);
        assert!(silence(&mut empty).iter().all(|v| *v == 0.0));

        // A seek with frames queued: the flush.
        let mut flushed = loud();
        flushed.tone(2_000, 1_000, 40.0);
        flushed.shared.flush.store(1, Ordering::Release);
        // The callback ends on the frame that discards, and the new position is queued before
        // the next one: no starved frame in between.
        flushed.render(480, 480);
        assert_eq!(flushed.shared.flushed.load(Ordering::Acquire), 1);
        assert!(silence(&mut flushed).iter().all(|v| *v == 0.0));
    }

    #[test]
    fn one_buffer_sounds_like_many_small_ones() {
        for fading in [false, true] {
            let run = |block| {
                let mut rig = Rig::new(bass(RATE), 2, false);
                if fading {
                    rig.eq.push(many(RATE)).unwrap();
                }
                rig.tone(0, 4_000, 80.0);
                rig.render(4_000, block)
            };
            let whole = run(4_000);
            for block in [1, 7, 480] {
                assert!(run(block) == whole, "blocks of {block}, fading {fading}");
            }
        }
    }

    #[test]
    fn mono_and_surround_get_the_filtered_stereo() {
        let render = |channels| {
            let mut rig = Rig::new(many(RATE), channels, false);
            rig.tone(0, 1_000, 200.0);
            rig.render(1_000, 100)
        };
        let stereo = render(2);
        let mono = render(1);
        let surround = render(6);
        assert_ne!(stereo, {
            let mut rig = Rig::new(ChainSpec::FLAT, 2, false);
            rig.tone(0, 1_000, 200.0);
            rig.render(1_000, 100)
        });
        for i in 0..1_000 {
            let (l, r) = (stereo[2 * i], stereo[2 * i + 1]);
            assert_eq!(mono[i], 0.5 * (l + r), "{i}");
            assert_eq!(surround[6 * i..6 * i + 6], [l, r, 0.0, 0.0, 0.0, 0.0], "{i}");
        }
    }

    #[test]
    fn a_callback_ends_with_tiny_states_zeroed() {
        let mut rig = Rig::new(bass(RATE), 2, false);
        rig.tone(0, 1_000, 500.0);
        rig.render(1_000, 100);
        for _ in 0..600 {
            for _ in 0..2_000 {
                rig.ring.push(0.0).unwrap();
            }
            rig.render(1_000, 1_000);
            if rig.r.stage.has_zero_state() {
                return;
            }
        }
        panic!("the states never reached zero");
    }

    #[test]
    fn settings_fade_in_while_playing_and_are_taken_at_once_while_silent() {
        let mut rig = Rig::new(ChainSpec::FLAT, 2, false);
        rig.tone(0, 4_000, 100.0);
        rig.render(1_000, 100);
        rig.eq.push(bass(RATE)).unwrap();
        rig.render(100, 100);
        assert!(rig.r.stage.fading());
        rig.render(1_000, 100);
        assert!(!rig.r.stage.fading() && rig.r.stage.in_force() == bass(RATE));

        rig.shared.paused.store(true, Ordering::Relaxed);
        rig.render(1_000, 100);
        rig.eq.push(many(RATE)).unwrap();
        rig.render(1, 1);
        assert!(!rig.r.stage.fading() && rig.r.stage.in_force() == many(RATE));
    }

    #[test]
    fn a_new_output_has_the_chain_of_its_device_from_the_first_frame() {
        let eq = EqState {
            config: EqConfig {
                on: true,
                curve: vec![band(BandKind::Peak, 100.0, -6.0, 1.0)],
                corrections: vec![Correction {
                    device: "Speakers (DAC)".into(),
                    strength: 1.0,
                    bands: vec![band(BandKind::HighShelf, 100.0, -6.0, 0.71)],
                }],
            },
            compare: false,
        };
        for (name, rate) in [("Speakers (2- DAC)", 96_000), ("Speakers (Other)", 44_100), ("", 48_000)] {
            let (mut out, mut renderer, _) = Output::fake(rate, 1.0, false, name, &eq);
            assert_eq!((out.device.as_str(), out.rate), (name, rate));
            assert_eq!(out.tap.buffer().capacity(), rate as usize / 4);
            assert_eq!(out.eq.slots(), EQ_QUEUE);
            let mut reference = EqStage::new(RingBuffer::new(1).1, eq.spec(name, rate), rate);
            for _ in 0..64 {
                out.ring.push(0.5).unwrap();
                out.ring.push(-0.25).unwrap();
            }
            let mut got = [0.0f32; 128];
            renderer.render(&mut got);
            for frame in got.chunks(2) {
                let (l, r) = reference.frame(0.5, -0.25, 1.0);
                assert_eq!(frame, [l, r], "{name:?}");
            }
            assert_ne!(got[0], 0.5);
        }
        let other = eq.spec("Speakers (Other)", 48_000);
        assert_ne!(eq.spec("Speakers (DAC)", 48_000), other, "the correction is in the chain");
    }

    // ---------- the tap ----------

    #[test]
    fn the_tap_is_silent_until_asked_for() {
        let mut rig = Rig::new(bass(RATE), 2, false);
        rig.tone(0, 500, 100.0);
        rig.render(500, 100);
        assert_eq!(rig.tapped(), Vec::<f32>::new());
    }

    #[test]
    fn the_tap_holds_the_input_whatever_the_volume_and_the_curve() {
        let mut rig = Rig::new(many(RATE), 2, false);
        rig.shared.volume.store(0.1f32.to_bits(), Ordering::Relaxed);
        rig.shared.set_fader(0.0, 0);
        rig.shared.tap.store(true, Ordering::Relaxed);
        rig.tone(0, 1_000, 100.0);
        rig.render(1_000, 64);
        let want: Vec<f32> = (0..1_000)
            .map(|i| {
                let v = tone_at(i, 100.0);
                0.5 * (v + v / 3.0)
            })
            .collect();
        assert_eq!(rig.tapped(), want);
    }

    #[test]
    fn a_full_tap_changes_nothing_in_the_sound() {
        let frames = RATE as usize / 2;
        let run = |tap: bool| {
            let mut rig = Rig::new(bass(RATE), 2, false);
            rig.shared.tap.store(tap, Ordering::Relaxed);
            rig.tone(0, frames, 100.0);
            let out = rig.render(frames, 480);
            (out, rig.tapped().len())
        };
        let (with, tapped) = run(true);
        let (without, _) = run(false);
        assert!(with == without);
        assert_eq!(tapped, RATE as usize / 4, "the rest was dropped");
    }

    #[test]
    fn discarded_and_paused_frames_are_not_tapped() {
        let mut rig = Rig::new(ChainSpec::FLAT, 2, false);
        rig.shared.tap.store(true, Ordering::Relaxed);
        rig.tone(0, 5_000, 100.0);
        rig.shared.flush.store(1, Ordering::Release);
        rig.render(1_000, 100);
        assert_eq!(rig.shared.consumed.load(Ordering::Relaxed), 5_000);
        // Only the 479 frames of the fade-out were heard; the rest went unplayed.
        assert_eq!(rig.tapped().len(), 479);
        // Paused: what the pause ramp plays is heard, what stays in the ring is not.
        rig.tone(0, 2_000, 100.0);
        rig.render(1_000, 100);
        rig.tapped();
        rig.shared.paused.store(true, Ordering::Relaxed);
        rig.render(1_000, 100);
        assert_eq!(rig.tapped().len(), 480);
        rig.render(1_000, 100);
        assert_eq!(rig.tapped().len(), 0);
    }

    // ---------- no allocation in the callback ----------

    thread_local! {
        /// Allocations and frees of this thread while it counts.
        static ALLOCATIONS: Cell<Option<u64>> = const { Cell::new(None) };
    }

    struct Counting;

    fn count() {
        let _ = ALLOCATIONS.try_with(|c| c.set(c.get().map(|n| n + 1)));
    }

    // SAFETY: everything is passed on to the system allocator.
    unsafe impl GlobalAlloc for Counting {
        unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
            count();
            unsafe { System.alloc(layout) }
        }
        unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
            count();
            unsafe { System.alloc_zeroed(layout) }
        }
        unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
            count();
            unsafe { System.realloc(ptr, layout, new_size) }
        }
        unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
            count();
            unsafe { System.dealloc(ptr, layout) }
        }
    }

    #[global_allocator]
    static COUNTING: Counting = Counting;

    fn allocations(f: impl FnOnce()) -> u64 {
        ALLOCATIONS.set(Some(0));
        f();
        ALLOCATIONS.take().expect("counting")
    }

    #[test]
    fn the_callback_never_allocates_or_frees() {
        assert!(allocations(|| drop(std::hint::black_box(vec![1u8; 100]))) >= 2, "the counter counts");

        let mut buf = vec![0.0f32; 2 * 2_000];
        let mut check = |name: &str, rig: &mut Rig| {
            assert_eq!(allocations(|| rig.r.render(&mut buf)), 0, "{name}");
        };
        let playing = |first| {
            let mut rig = Rig::new(first, 2, false);
            rig.tone(0, 20_000, 100.0);
            rig
        };

        check("plain", &mut playing(ChainSpec::FLAT));
        check("32 bands", &mut playing(many(RATE)));

        let mut rig = playing(bass(RATE));
        rig.eq.push(many(RATE)).unwrap();
        check("a whole fade", &mut rig);
        assert_eq!(rig.r.stage.in_force(), many(RATE));
        rig.eq.push(ChainSpec::FLAT).unwrap();
        check("a fade to flat", &mut rig);

        let mut rig = playing(many(RATE));
        rig.shared.flush.store(1, Ordering::Release);
        check("flush", &mut rig);
        assert_eq!(rig.shared.flushed.load(Ordering::Acquire), 1);

        let mut rig = Rig::new(many(RATE), 2, false);
        rig.tone(0, 100, 100.0);
        rig.eq.push(bass(RATE)).unwrap();
        check("starvation in a fade", &mut rig);

        let mut rig = playing(many(RATE));
        rig.shared.tap.store(true, Ordering::Relaxed);
        for _ in 0..8 {
            check("tap on, then full", &mut rig);
        }

        let mut rig = playing(bass(RATE));
        for i in 0..EQ_QUEUE {
            rig.eq.push(if i % 2 == 0 { many(RATE) } else { ChainSpec::FLAT }).unwrap();
        }
        assert!(rig.eq.push(ChainSpec::FLAT).is_err());
        check("queue full", &mut rig);

        let mut rig = playing(many(RATE));
        rig.ring.push(f32::NAN).unwrap();
        rig.ring.push(1.0).unwrap();
        for _ in 0..11 {
            check("a non-finite sample", &mut rig);
        }
    }
}
