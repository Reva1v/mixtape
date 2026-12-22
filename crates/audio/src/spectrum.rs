//! The spectrum behind the equalizer's curve (spec 018): a pure analyser, no thread and no I/O.
// Only the engine calls the analyser; without this line a build with the engine not yet using it
// fails on dead code. Remove it once it does.
#![cfg_attr(not(test), allow(dead_code))]

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use serde::Serialize;
use ts_rs::TS;

use crate::fft::Fft;

/// Log-spaced bands, 20 Hz to 20 kHz.
pub const SPECTRUM_BANDS: usize = 96;
/// Frames per second of audio.
pub const SPECTRUM_FPS: u32 = 30;
/// At most one message in this time.
pub const SPECTRUM_EVERY: Duration = Duration::from_millis(100);

/// Most frames in one message; older ones are dropped.
const MAX_FRAMES: usize = 4;
const LOW_HZ: f32 = 20.0;
const HIGH_HZ: f32 = 20_000.0;
/// The level that reads 0, and the one that reads 255.
const FLOOR_DB: f32 = -84.0;
const TOP_DB: f32 = -12.0;
/// Added per octave above 1 kHz (taken away below), so pink noise reads flat.
const TILT_DB_PER_OCTAVE: f32 = 3.0;

/// Up to 4 frames, oldest first; each 96 log-spaced bands 20 Hz–20 kHz, 0 = −84 dB or less,
/// 255 = −12 dB or more, after a +3 dB/octave tilt around 1 kHz.
#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct SpectrumFrames {
    pub frames: Vec<Vec<u8>>,
}

/// Where the engine sends the frames.
pub type SpectrumSink = Box<dyn Fn(SpectrumFrames) + Send>;

/// How a band reads the FFT bins.
#[derive(Debug, Clone, Copy)]
enum Read {
    /// The mean power of the bins `from..to`: the band is at least a bin wide.
    Mean { from: usize, to: usize },
    /// Between the bins, at this position: the band is narrower than one.
    At(f32),
}

pub(crate) struct SpectrumAnalyser {
    rate: u32,
    fft: Fft,
    /// The last `fft.len()` samples; `pos` is the oldest. Starts silent, so the first frames are
    /// zero-padded.
    history: Vec<f32>,
    pos: usize,
    /// Counts in units of `1 / rate`: a frame is due each time it reaches `rate`.
    phase: u32,
    bands: [(Read, f32); SPECTRUM_BANDS],
    frames: VecDeque<Vec<u8>>,
    sent: Option<Instant>,
    ordered: Vec<f32>,
    mag: Vec<f32>,
}

/// The FFT is as long as it takes to keep the same bass detail at every rate.
fn fft_len(rate: u32) -> usize {
    match rate {
        0..=50_000 => 4096,
        50_001..=100_000 => 8192,
        _ => 16384,
    }
}

/// The lower edge of band `i`, Hz.
fn edge(i: usize) -> f32 {
    LOW_HZ * (HIGH_HZ / LOW_HZ).powf(i as f32 / SPECTRUM_BANDS as f32)
}

fn level_byte(db: f32) -> u8 {
    // `as u8` saturates, and turns NaN into 0.
    ((db - FLOOR_DB) / (TOP_DB - FLOOR_DB) * 255.0).round() as u8
}

impl SpectrumAnalyser {
    pub fn new(rate: u32) -> Self {
        let rate = rate.max(SPECTRUM_FPS);
        let n = fft_len(rate);
        let bin_hz = rate as f32 / n as f32;
        let bands = std::array::from_fn(|i| {
            let (lo, hi) = (edge(i), edge(i + 1));
            let centre = (lo * hi).sqrt();
            let read = if hi - lo < bin_hz {
                Read::At(centre / bin_hz)
            } else {
                // Both stop at the last bin: a band above half the rate is empty and reads 0.
                let to = ((hi / bin_hz).ceil() as usize).min(n / 2 + 1);
                let from = ((lo / bin_hz).ceil() as usize).min(to);
                Read::Mean { from, to }
            };
            (read, TILT_DB_PER_OCTAVE * (centre / 1_000.0).log2())
        });
        Self {
            rate,
            fft: Fft::new(n),
            history: vec![0.0; n],
            pos: 0,
            phase: 0,
            bands,
            frames: VecDeque::with_capacity(MAX_FRAMES + 1),
            sent: None,
            ordered: vec![0.0; n],
            mag: Vec::with_capacity(n / 2 + 1),
        }
    }

    /// Mono samples at `rate`.
    pub fn push(&mut self, samples: &[f32]) {
        // Frames that would be dropped again before this call ends are not computed.
        let due = (u64::from(self.phase) + samples.len() as u64 * u64::from(SPECTRUM_FPS))
            / u64::from(self.rate);
        let mut skip = due.saturating_sub(MAX_FRAMES as u64);
        for &s in samples {
            self.history[self.pos] = if s.is_finite() { s } else { 0.0 };
            self.pos = (self.pos + 1) % self.history.len();
            self.phase += SPECTRUM_FPS;
            if self.phase >= self.rate {
                self.phase -= self.rate;
                if skip > 0 {
                    skip -= 1;
                } else {
                    self.analyse();
                }
            }
        }
    }

    fn analyse(&mut self) {
        let (newer, older) = self.history.split_at(self.pos);
        self.ordered[..older.len()].copy_from_slice(older);
        self.ordered[older.len()..].copy_from_slice(newer);
        self.fft.magnitudes(&self.ordered, &mut self.mag);
        // A full-scale sine on a bin of a Hann window reads n/4; that is 0 dB.
        let full = self.fft.len() as f32 / 4.0;
        let frame = self
            .bands
            .iter()
            .map(|&(read, tilt)| {
                let db = match read {
                    Read::Mean { from, to } => {
                        let bins = &self.mag[from..to];
                        let power: f32 = bins.iter().map(|m| (m / full).powi(2)).sum();
                        10.0 * (power / bins.len() as f32).log10()
                    }
                    Read::At(x) => between(&self.mag, x, full),
                };
                level_byte(db + tilt)
            })
            .collect();
        if self.frames.len() == MAX_FRAMES {
            self.frames.pop_front();
        }
        self.frames.push_back(frame);
    }

    /// The frames ready to send at `now`, if it is time for a message.
    pub fn take(&mut self, now: Instant) -> Option<SpectrumFrames> {
        if self.frames.is_empty() {
            return None;
        }
        if self
            .sent
            .is_some_and(|t| now.saturating_duration_since(t) < SPECTRUM_EVERY)
        {
            return None;
        }
        self.sent = Some(now);
        Some(SpectrumFrames {
            frames: self.frames.drain(..).collect(),
        })
    }
}

/// The level at bin position `x`, dB: a parabola through the three nearest bins in dB, which
/// follows the main lobe of the Hann window closely enough to place a tone between two bins.
fn between(mag: &[f32], x: f32, full: f32) -> f32 {
    let k = (x.round() as usize).clamp(1, mag.len() - 2);
    // The floor keeps the logarithm of an empty bin finite.
    let db = |i: usize| 20.0 * (mag[i] / full).max(1e-9).log10();
    let (a, b, c) = (db(k - 1), db(k), db(k + 1));
    let d = x - k as f32;
    b + 0.5 * d * (c - a) + 0.5 * d * d * (a - 2.0 * b + c)
}

#[cfg(test)]
mod tests {
    use std::f64::consts::TAU;

    use super::*;

    const RATES: [u32; 4] = [44_100, 48_000, 96_000, 192_000];

    fn sine(rate: u32, hz: f64, amp: f64, len: usize) -> Vec<f32> {
        (0..len)
            .map(|i| (amp * (TAU * hz * i as f64 / f64::from(rate)).sin()) as f32)
            .collect()
    }

    /// The last frame after half a second of `x`, from a fresh analyser.
    fn last_frame(rate: u32, x: &[f32]) -> Vec<u8> {
        let mut a = SpectrumAnalyser::new(rate);
        a.push(x);
        a.take(Instant::now()).unwrap().frames.pop().unwrap()
    }

    /// The band that holds `hz`.
    fn band_of(hz: f32) -> usize {
        (0..SPECTRUM_BANDS).find(|&i| hz < edge(i + 1)).unwrap()
    }

    fn loudest(frame: &[u8]) -> usize {
        // The first of equal values.
        (0..frame.len()).rev().max_by_key(|&i| frame[i]).unwrap()
    }

    #[test]
    fn a_frame_has_one_byte_a_band_and_the_bands_span_20_to_20k() {
        assert_eq!(edge(0), 20.0);
        assert!((edge(SPECTRUM_BANDS) - 20_000.0).abs() < 1.0);
        let frame = last_frame(48_000, &vec![0.0; 48_000]);
        assert_eq!(frame.len(), SPECTRUM_BANDS);
    }

    #[test]
    fn the_fft_grows_with_the_rate() {
        for (rate, n) in [
            (8_000, 4096),
            (50_000, 4096),
            (50_001, 8192),
            (100_000, 8192),
            (100_001, 16384),
            (384_000, 16384),
        ] {
            assert_eq!(SpectrumAnalyser::new(rate).history.len(), n, "{rate}");
        }
    }

    #[test]
    fn a_sine_peaks_in_its_band_at_every_rate() {
        for rate in RATES {
            for hz in [30.0, 100.0, 1_000.0, 10_000.0] {
                // Low enough that no band saturates.
                let x = sine(rate, hz, 0.05, rate as usize / 2);
                let frame = last_frame(rate, &x);
                let (got, want) = (loudest(&frame), band_of(hz as f32));
                assert!(
                    got.abs_diff(want) <= 1,
                    "{hz} Hz at {rate}: band {got}, not {want}"
                );
                assert!(frame[got] > 100 && frame[got] < 255, "{}", frame[got]);
                // Far from the tone there is nothing.
                assert_eq!(frame[(want + 48) % SPECTRUM_BANDS], 0, "{hz} at {rate}");
            }
        }
    }

    #[test]
    fn silence_reads_zero_everywhere() {
        for rate in RATES {
            let frame = last_frame(rate, &vec![0.0; rate as usize / 2]);
            assert_eq!(frame, vec![0; SPECTRUM_BANDS], "{rate}");
        }
    }

    #[test]
    fn bands_above_half_the_rate_read_zero() {
        for rate in [8_000, 22_050] {
            let x = sine(rate, 1_000.0, 0.05, rate as usize / 2);
            let frame = last_frame(rate, &x);
            assert!(loudest(&frame).abs_diff(band_of(1_000.0)) <= 1, "{rate}");
            assert_eq!(frame[band_of(19_000.0)], 0, "{rate}");
        }
    }

    #[test]
    fn the_scale_is_minus_84_to_minus_12_and_stops_at_its_ends() {
        assert_eq!(level_byte(-84.0), 0);
        assert_eq!(level_byte(-48.0), 128);
        assert_eq!(level_byte(-12.0), 255);
        assert_eq!(level_byte(-200.0), 0);
        assert_eq!(level_byte(20.0), 255);
        assert_eq!(level_byte(f32::NEG_INFINITY), 0);
        assert_eq!(level_byte(f32::NAN), 0);
        // Full scale and beyond stays at the top instead of wrapping.
        for amp in [1.0, 40.0] {
            let frame = last_frame(48_000, &sine(48_000, 10_000.0, amp, 24_000));
            assert_eq!(frame[band_of(10_000.0)], 255, "amplitude {amp}");
        }
    }

    #[test]
    fn samples_that_are_not_finite_count_as_silence() {
        let mut x = sine(48_000, 1_000.0, 0.05, 24_000);
        let clean = last_frame(48_000, &x);
        let at = x.len() - 100;
        x[at] = f32::NAN;
        x[at + 1] = f32::INFINITY;
        let dirty = last_frame(48_000, &x);
        let peak = band_of(1_000.0);
        assert!(dirty[peak].abs_diff(clean[peak]) <= 2, "{}", dirty[peak]);
    }

    /// Pink noise from a fixed generator (Paul Kellet's filter over white noise).
    fn pink(len: usize) -> Vec<f32> {
        let mut seed = 0x2545_f491_u32;
        let mut b = [0.0f32; 7];
        (0..len)
            .map(|_| {
                seed ^= seed << 13;
                seed ^= seed >> 17;
                seed ^= seed << 5;
                let w = (seed as f32 / u32::MAX as f32) * 2.0 - 1.0;
                b[0] = 0.99886 * b[0] + w * 0.055_517_9;
                b[1] = 0.99332 * b[1] + w * 0.075_075_9;
                b[2] = 0.96900 * b[2] + w * 0.153_852;
                b[3] = 0.86650 * b[3] + w * 0.310_485_6;
                b[4] = 0.55000 * b[4] + w * 0.532_952_2;
                b[5] = -0.7616 * b[5] - w * 0.016_898;
                let out = b.iter().sum::<f32>() + w * 0.5362;
                b[6] = w * 0.115_926;
                out * 0.05
            })
            .collect()
    }

    #[test]
    fn pink_noise_reads_level_from_50_hz_to_10_khz() {
        // The filter is made for 44.1 kHz; its slope holds well enough at 48 kHz.
        let rate = 48_000u32;
        let x = pink(rate as usize * 30);
        let mut a = SpectrumAnalyser::new(rate);
        let mut power = [0.0f64; SPECTRUM_BANDS];
        let mut count = 0;
        let start = Instant::now();
        for (i, chunk) in x.chunks(rate as usize / 10).enumerate() {
            a.push(chunk);
            let Some(m) = a.take(start + SPECTRUM_EVERY * i as u32) else {
                continue;
            };
            for f in m.frames {
                for (p, &v) in power.iter_mut().zip(&f) {
                    assert!(i < 1 || v < 255, "saturated");
                    let db = f64::from(v) / 255.0 * f64::from(TOP_DB - FLOOR_DB);
                    *p += 10f64.powf(db / 10.0);
                }
                count += 1;
            }
        }
        assert!(count > 800, "{count}");
        let bands = band_of(50.0)..=band_of(10_000.0);
        let db: Vec<f64> = bands
            .map(|i| 10.0 * (power[i] / f64::from(count)).log10())
            .collect();
        let mean = db.iter().sum::<f64>() / db.len() as f64;
        for (i, d) in db.iter().enumerate() {
            assert!(
                (d - mean).abs() <= 3.0,
                "band {i}: {} dB from the mean",
                d - mean
            );
        }
    }

    /// Pushes `chunk` samples every `step` of simulated time for `total`, taking after each push;
    /// returns when each message came and how many frames it had.
    fn run(rate: u32, step: Duration, total: Duration) -> Vec<(Duration, usize)> {
        let mut a = SpectrumAnalyser::new(rate);
        let start = Instant::now();
        let mut out = Vec::new();
        let (mut t, mut pushed) = (Duration::ZERO, 0u64);
        while t < total {
            t += step;
            let upto = (t.as_secs_f64() * f64::from(rate)).round() as u64;
            a.push(&vec![0.1; (upto - pushed) as usize]);
            pushed = upto;
            if let Some(m) = a.take(start + t) {
                out.push((t, m.frames.len()));
            }
        }
        out
    }

    #[test]
    fn messages_are_100_ms_apart_and_carry_30_frames_a_second() {
        for rate in [44_100, 48_000, 11_025] {
            for step in [10, 33, 100, 110] {
                let got = run(rate, Duration::from_millis(step), Duration::from_secs(10));
                for pair in got.windows(2) {
                    assert!(pair[1].0 - pair[0].0 >= SPECTRUM_EVERY, "{pair:?}");
                }
                assert!(got.iter().all(|&(_, n)| (1..=4).contains(&n)));
                let frames: usize = got.iter().map(|&(_, n)| n).sum();
                assert!((295..=300).contains(&frames), "{rate}, {step} ms: {frames}");
            }
        }
    }

    #[test]
    fn a_long_gap_keeps_only_the_newest_four_frames() {
        let rate = 48_000usize;
        let hop = rate / 30;
        let tone = sine(48_000, 1_000.0, 0.5, rate);
        // Silent, then a tone over the last 4 hops: every frame kept has it.
        let mut x = vec![0.0; rate];
        x[rate - 4 * hop..].copy_from_slice(&tone[..4 * hop]);
        let mut a = SpectrumAnalyser::new(48_000);
        a.push(&x);
        let m = a.take(Instant::now()).unwrap();
        assert_eq!(m.frames.len(), 4);
        assert!(m.frames.iter().all(|f| f[band_of(1_000.0)] > 100));
        // A tone, then silence longer than the window: nothing of it is kept.
        let mut x = vec![0.0; rate];
        x[..rate / 2].copy_from_slice(&tone[..rate / 2]);
        let mut a = SpectrumAnalyser::new(48_000);
        a.push(&x);
        let m = a.take(Instant::now()).unwrap();
        assert!(m.frames.iter().all(|f| f == &vec![0; SPECTRUM_BANDS]));
        // Oldest first: a tone that starts inside the last four hops gets louder.
        let mut x = vec![0.0; rate];
        x[rate - 2 * hop..].copy_from_slice(&tone[..2 * hop]);
        let mut a = SpectrumAnalyser::new(48_000);
        // In small pieces, so the oldest are dropped one at a time.
        x.chunks(100).for_each(|c| a.push(c));
        let m = a.take(Instant::now()).unwrap();
        assert_eq!(m.frames.len(), 4);
        let at: Vec<u8> = m.frames.iter().map(|f| f[band_of(1_000.0)]).collect();
        assert!(at[0] == 0 && at[3] > at[2] && at[2] > at[1], "{at:?}");
    }

    #[test]
    fn nothing_is_sent_without_a_frame_and_the_first_is_zero_padded() {
        let mut a = SpectrumAnalyser::new(48_000);
        let now = Instant::now();
        assert_eq!(a.take(now), None);
        a.push(&[]);
        a.push(&vec![0.1; 1599]);
        assert_eq!(a.take(now), None, "one sample short of the first frame");
        a.push(&[0.1]);
        // Far less than the window, yet a frame: the rest of the window is silence.
        assert_eq!(a.take(now).unwrap().frames.len(), 1);
        // Nothing new: no empty message, however long it has been.
        assert_eq!(a.take(now + Duration::from_secs(1)), None);
    }

    #[test]
    fn a_message_waits_for_its_time_and_keeps_the_frames() {
        let mut a = SpectrumAnalyser::new(48_000);
        let now = Instant::now();
        a.push(&vec![0.0; 1600]);
        assert!(a.take(now).is_some());
        a.push(&vec![0.0; 3200]);
        assert_eq!(a.take(now + Duration::from_millis(99)), None);
        assert_eq!(a.take(now + SPECTRUM_EVERY).unwrap().frames.len(), 2);
    }

    #[test]
    fn frames_have_the_json_the_interface_reads() {
        let f = SpectrumFrames {
            frames: vec![vec![0, 255], vec![]],
        };
        assert_eq!(
            serde_json::to_string(&f).unwrap(),
            r#"{"frames":[[0,255],[]]}"#
        );
    }
}
