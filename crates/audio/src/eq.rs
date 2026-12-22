//! The equalizer's settings and maths (spec 018): bands, the chain for one output, response and
//! headroom. Pure: no thread, no I/O.
//!
//! The filters are the RBJ «Audio EQ Cookbook» peak and shelves (shelves by Q). A band that is
//! off, or at or above [`TOP_OF_RATE`] of the rate, is not there; every band is taken through
//! [`EqBand::sane`] first.

use std::f64::consts::PI;

use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// Bands of his own curve.
pub const MAX_CURVE_BANDS: usize = 12;
/// Bands of a headphone correction.
pub const MAX_CORRECTION_BANDS: usize = 20;
pub(crate) const MAX_BANDS: usize = 32;
/// Length of the crossfade between two chains.
pub const EQ_FADE_MS: u32 = 20;
/// Bands at or above this share of the rate are left out.
pub const TOP_OF_RATE: f32 = 0.45;

/// Limits of [`EqBand::sane`].
const HZ: (f32, f32) = (5.0, 22_000.0);
const GAIN_DB: (f32, f32) = (-24.0, 24.0);
const Q: (f32, f32) = (0.1, 20.0);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum BandKind {
    Peak,
    LowShelf,
    HighShelf,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct EqBand {
    pub kind: BandKind,
    pub hz: f32,
    pub gain_db: f32,
    pub q: f32,
    pub on: bool,
}

impl EqBand {
    /// The band with every number inside its limits (hz 5…22 000, gain ±24 dB, q 0.1…20);
    /// `None` when one of them is not finite.
    pub fn sane(self) -> Option<Self> {
        if !(self.hz.is_finite() && self.gain_db.is_finite() && self.q.is_finite()) {
            return None;
        }
        Some(Self {
            hz: self.hz.clamp(HZ.0, HZ.1),
            gain_db: self.gain_db.clamp(GAIN_DB.0, GAIN_DB.1),
            q: self.q.clamp(Q.0, Q.1),
            ..self
        })
    }
}

/// What the engine needs, for every output at once.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct EqConfig {
    pub on: bool,
    pub curve: Vec<EqBand>,
    pub corrections: Vec<Correction>,
}

/// A headphone correction, applied on the output whose [`device_key`] is `device`.
#[derive(Debug, Clone, PartialEq)]
pub struct Correction {
    /// The output's [`device_key`].
    pub device: String,
    /// 0…1, scales `gain_db`.
    pub strength: f32,
    pub bands: Vec<EqBand>,
}

/// The name an output's correction is stored under: trimmed, without the «N- » Windows puts
/// after «(» or at the start of the name of a re-plugged device.
pub fn device_key(name: &str) -> String {
    /// `s` without a leading «N- ».
    fn strip_number(s: &str) -> &str {
        let digits = s.len() - s.trim_start_matches(|c: char| c.is_ascii_digit()).len();
        match s[digits..].strip_prefix("- ") {
            Some(rest) if digits > 0 => rest,
            _ => s,
        }
    }
    let mut key = name.trim().to_owned();
    loop {
        let next = key
            .split('(')
            .map(strip_number)
            .collect::<Vec<_>>()
            .join("(")
            .trim()
            .to_owned();
        if next == key {
            return key;
        }
        key = next;
    }
}

/// Log-spaced points of the automatic headroom, 20 Hz to 20 kHz, both ends included.
const HEADROOM_POINTS: usize = 512;
/// Log-spaced points of the loudness sum, 20 Hz to 20 kHz (or Nyquist).
const LOUDNESS_POINTS: usize = 512;
/// The K-weighting of ITU-R BS.1770 as its 48 kHz filters `[b0, b1, b2, a1, a2]`: the high
/// shelf and the high-pass.
const K_WEIGHTING: [[f64; 5]; 2] = [
    [
        1.535_124_859_586_97,
        -2.691_696_189_406_38,
        1.198_392_810_852_85,
        -1.690_659_293_182_41,
        0.732_480_774_215_85,
    ],
    [1.0, -2.0, 1.0, -1.990_047_454_833_98, 0.990_072_250_366_21],
];
const K_RATE: f64 = 48_000.0;

/// The bands that are part of the sound at `rate`: sane, on and below [`TOP_OF_RATE`].
fn audible(bands: &[EqBand], rate: u32) -> impl Iterator<Item = EqBand> + '_ {
    let top = TOP_OF_RATE * rate as f32;
    bands.iter().filter_map(|b| b.sane()).filter(move |b| b.on && b.hz < top)
}

/// The filters of a chain: audible bands that change something, at most [`MAX_BANDS`].
fn filters(bands: &[EqBand], rate: u32) -> impl Iterator<Item = [f64; 5]> + '_ {
    audible(bands, rate)
        .filter(|b| b.gain_db != 0.0)
        .take(MAX_BANDS)
        .map(move |b| coefficients(b, rate))
}

/// RBJ coefficients `[b0, b1, b2, a1, a2]`, normalised by `a0`.
fn coefficients(band: EqBand, rate: u32) -> [f64; 5] {
    let a = 10f64.powf(band.gain_db as f64 / 40.0);
    let w0 = 2.0 * PI * band.hz as f64 / rate as f64;
    let (sin, cos) = w0.sin_cos();
    let alpha = sin / (2.0 * band.q as f64);
    let k = 2.0 * a.sqrt() * alpha;
    let (b, den) = match band.kind {
        BandKind::Peak => (
            [1.0 + alpha * a, -2.0 * cos, 1.0 - alpha * a],
            [1.0 + alpha / a, -2.0 * cos, 1.0 - alpha / a],
        ),
        BandKind::LowShelf => (
            [
                a * ((a + 1.0) - (a - 1.0) * cos + k),
                2.0 * a * ((a - 1.0) - (a + 1.0) * cos),
                a * ((a + 1.0) - (a - 1.0) * cos - k),
            ],
            [
                (a + 1.0) + (a - 1.0) * cos + k,
                -2.0 * ((a - 1.0) + (a + 1.0) * cos),
                (a + 1.0) + (a - 1.0) * cos - k,
            ],
        ),
        BandKind::HighShelf => (
            [
                a * ((a + 1.0) + (a - 1.0) * cos + k),
                -2.0 * a * ((a - 1.0) + (a + 1.0) * cos),
                a * ((a + 1.0) + (a - 1.0) * cos - k),
            ],
            [
                (a + 1.0) - (a - 1.0) * cos + k,
                2.0 * ((a - 1.0) - (a + 1.0) * cos),
                (a + 1.0) - (a - 1.0) * cos - k,
            ],
        ),
    };
    let a0 = den[0];
    [b[0] / a0, b[1] / a0, b[2] / a0, den[1] / a0, den[2] / a0]
}

/// A point of the unit circle: `z⁻¹` and `z⁻²` at one frequency, computed once for all filters.
#[derive(Clone, Copy)]
struct Point {
    z1: (f64, f64),
    z2: (f64, f64),
}

impl Point {
    fn new(hz: f64, rate: f64) -> Self {
        let w = 2.0 * PI * hz / rate;
        let (s1, c1) = w.sin_cos();
        let (s2, c2) = (2.0 * w).sin_cos();
        Self { z1: (c1, -s1), z2: (c2, -s2) }
    }

    /// `|H|²` of one filter here.
    fn power(&self, c: &[f64; 5]) -> f64 {
        let num = (
            c[0] + c[1] * self.z1.0 + c[2] * self.z2.0,
            c[1] * self.z1.1 + c[2] * self.z2.1,
        );
        let den = (
            1.0 + c[3] * self.z1.0 + c[4] * self.z2.0,
            c[3] * self.z1.1 + c[4] * self.z2.1,
        );
        (num.0 * num.0 + num.1 * num.1) / (den.0 * den.0 + den.1 * den.1)
    }

    /// The sum of the filters' responses here, dB.
    fn db(&self, filters: &[[f64; 5]]) -> f64 {
        filters.iter().map(|c| 10.0 * self.power(c).log10()).sum()
    }
}

/// `n` log-spaced frequencies from 20 Hz to `top`.
fn log_points(n: usize, top: f64) -> impl Iterator<Item = f64> {
    (0..n).map(move |i| 20.0 * (top / 20.0).powf(i as f64 / (n - 1) as f64))
}

/// The summed response of `bands` at `hz` for a stream at `rate`, dB.
pub fn response_db(bands: &[EqBand], rate: u32, hz: f64) -> f64 {
    let point = Point::new(hz, rate as f64);
    filters(bands, rate).map(|c| point.db(&[c])).sum()
}

/// How much the whole sound is lowered so that boosted parts don't clip, dB (≤ 0): the peak of
/// the summed response over [`HEADROOM_POINTS`] points and every band's centre.
pub fn headroom_db(bands: &[EqBand], rate: u32) -> f64 {
    let filters: Vec<_> = filters(bands, rate).collect();
    if filters.is_empty() {
        return 0.0;
    }
    let peak = log_points(HEADROOM_POINTS, 20_000.0)
        .chain(audible(bands, rate).map(|b| b.hz as f64))
        .map(|hz| Point::new(hz, rate as f64).db(&filters))
        .fold(0.0, f64::max);
    0.0 - peak
}

/// Loudness change of `bands` (pink noise × K-weighting), dB; for «compare».
pub(crate) fn loudness_db(bands: &[EqBand], rate: u32) -> f64 {
    let filters: Vec<_> = filters(bands, rate).collect();
    if filters.is_empty() {
        return 0.0;
    }
    // Pink noise: the same power in every step of a logarithmic axis.
    let (mut sum, mut flat) = (0.0, 0.0);
    for hz in log_points(LOUDNESS_POINTS, (rate as f64 / 2.0).min(20_000.0)) {
        let k_point = Point::new(hz, K_RATE);
        let k = K_WEIGHTING.iter().map(|c| k_point.power(c)).product::<f64>();
        let point = Point::new(hz, rate as f64);
        sum += k * filters.iter().map(|c| point.power(c)).product::<f64>();
        flat += k;
    }
    10.0 * (sum / flat).log10()
}

/// The coefficients of one chain: fixed size and `Copy`, so it crosses to the audio callback.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct ChainSpec {
    pub(crate) n: u8,
    pub(crate) c: [[f64; 5]; MAX_BANDS],
    /// Linear gain after the filters.
    pub(crate) gain: f64,
}

impl ChainSpec {
    pub const FLAT: Self = Self { n: 0, c: [[0.0; 5]; MAX_BANDS], gain: 1.0 };

    /// The filters of `bands` at `rate`, then `gain_db` (0 when not finite).
    pub fn new(bands: &[EqBand], gain_db: f64, rate: u32) -> Self {
        let mut spec = Self::FLAT;
        if rate == 0 {
            return spec;
        }
        for (slot, c) in spec.c.iter_mut().zip(filters(bands, rate)) {
            *slot = c;
            spec.n += 1;
        }
        if gain_db.is_finite() && gain_db != 0.0 {
            spec.gain = 10f64.powf(gain_db / 20.0);
        }
        spec
    }

    pub(crate) fn is_flat(&self) -> bool {
        self.n == 0 && self.gain == 1.0
    }
}

/// Settings plus «compare» → the chain for one output. Off → flat. Compare → no bands,
/// gain = headroom + loudness (≤ 0).
#[derive(Debug, Default)]
pub(crate) struct EqState {
    pub config: EqConfig,
    pub compare: bool,
}

impl EqState {
    /// The chain for the output named `device` running at `rate`.
    pub fn spec(&self, device: &str, rate: u32) -> ChainSpec {
        if !self.config.on {
            return ChainSpec::FLAT;
        }
        let bands = self.bands(device);
        let headroom = headroom_db(&bands, rate);
        if self.compare {
            let gain = (headroom + loudness_db(&bands, rate)).min(0.0);
            ChainSpec::new(&[], gain, rate)
        } else {
            ChainSpec::new(&bands, headroom, rate)
        }
    }

    /// His curve, plus the correction stored for this output (the last one, if two are).
    fn bands(&self, device: &str) -> Vec<EqBand> {
        let mut bands: Vec<EqBand> =
            self.config.curve.iter().take(MAX_CURVE_BANDS).copied().collect();
        let key = device_key(device);
        let correction = self
            .config
            .corrections
            .iter()
            .rev()
            .find(|c| !key.is_empty() && c.device == key);
        if let Some(c) = correction {
            let strength = if c.strength.is_finite() { c.strength.clamp(0.0, 1.0) } else { 0.0 };
            bands.extend(
                c.bands
                    .iter()
                    .take(MAX_CORRECTION_BANDS)
                    .filter_map(|b| b.sane())
                    .map(|b| EqBand { gain_db: b.gain_db * strength, ..b }),
            );
        }
        bands
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn band(hz: f32, gain_db: f32, q: f32) -> EqBand {
        EqBand { kind: BandKind::Peak, hz, gain_db, q, on: true }
    }

    #[test]
    fn band_kinds_and_bands_have_the_json_the_interface_reads() {
        for (kind, json) in [
            (BandKind::Peak, r#""peak""#),
            (BandKind::LowShelf, r#""lowShelf""#),
            (BandKind::HighShelf, r#""highShelf""#),
        ] {
            assert_eq!(serde_json::to_string(&kind).unwrap(), json);
            assert_eq!(serde_json::from_str::<BandKind>(json).unwrap(), kind);
        }
        let b = EqBand { kind: BandKind::LowShelf, hz: 80.0, gain_db: -4.5, q: 0.5, on: false };
        let json = r#"{"kind":"lowShelf","hz":80.0,"gainDb":-4.5,"q":0.5,"on":false}"#;
        assert_eq!(serde_json::to_string(&b).unwrap(), json);
        assert_eq!(serde_json::from_str::<EqBand>(json).unwrap(), b);
    }

    #[test]
    fn a_band_inside_the_limits_is_untouched() {
        for b in [band(5.0, -24.0, 0.1), band(22_000.0, 24.0, 20.0), band(1_000.0, 0.0, 1.0)] {
            assert_eq!(b.sane(), Some(b));
        }
        let off = EqBand { kind: BandKind::HighShelf, on: false, ..band(100.0, 1.0, 1.0) };
        assert_eq!(off.sane(), Some(off));
    }

    #[test]
    fn a_band_outside_a_limit_is_brought_to_it() {
        assert_eq!(band(4.9, 0.0, 1.0).sane(), Some(band(5.0, 0.0, 1.0)));
        assert_eq!(band(-100.0, 0.0, 1.0).sane(), Some(band(5.0, 0.0, 1.0)));
        assert_eq!(band(22_001.0, 0.0, 1.0).sane(), Some(band(22_000.0, 0.0, 1.0)));
        assert_eq!(band(100.0, -24.5, 1.0).sane(), Some(band(100.0, -24.0, 1.0)));
        assert_eq!(band(100.0, 24.5, 1.0).sane(), Some(band(100.0, 24.0, 1.0)));
        assert_eq!(band(100.0, 0.0, 0.0).sane(), Some(band(100.0, 0.0, 0.1)));
        assert_eq!(band(100.0, 0.0, 21.0).sane(), Some(band(100.0, 0.0, 20.0)));
    }

    #[test]
    fn a_band_with_a_number_that_is_not_finite_is_refused() {
        for x in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            assert_eq!(band(x, 0.0, 1.0).sane(), None, "hz {x}");
            assert_eq!(band(100.0, x, 1.0).sane(), None, "gain {x}");
            assert_eq!(band(100.0, 0.0, x).sane(), None, "q {x}");
        }
    }

    #[test]
    fn device_key_ignores_the_number_windows_adds() {
        for (name, key) in [
            ("Speakers (FiiO K11)", "Speakers (FiiO K11)"),
            ("Speakers (2- FiiO K11)", "Speakers (FiiO K11)"),
            ("Speakers (12- FiiO K11)", "Speakers (FiiO K11)"),
            ("2- X", "X"),
            ("  2- Speakers (3- DAC)  ", "Speakers (DAC)"),
            ("(2- A) (3- B)", "(A) (B)"),
            ("2- 3- X", "X"),
            ("", ""),
            ("   ", ""),
            // A «2-» that is not Windows' prefix stays.
            ("Model 2- X", "Model 2- X"),
            ("DAC (USB 2- Audio)", "DAC (USB 2- Audio)"),
            ("Speakers (2-Way)", "Speakers (2-Way)"),
            ("- X", "- X"),
            ("Наушники (2- ЦАП)", "Наушники (ЦАП)"),
        ] {
            assert_eq!(device_key(name), key, "{name:?}");
            assert_eq!(device_key(key), key, "a key is its own key: {key:?}");
        }
    }

    #[test]
    fn the_flat_chain_is_flat_and_a_gain_or_a_band_is_not() {
        assert!(ChainSpec::FLAT.is_flat());
        assert!(!ChainSpec { gain: 0.5, ..ChainSpec::FLAT }.is_flat());
        assert!(!ChainSpec { n: 1, ..ChainSpec::FLAT }.is_flat());
    }

    // ---------- the maths ----------

    #[derive(serde::Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Golden {
        rates: Vec<u32>,
        frequencies: std::collections::HashMap<String, Vec<f64>>,
        sets: Vec<GoldenSet>,
    }

    #[derive(serde::Deserialize)]
    struct GoldenSet {
        name: String,
        bands: Vec<EqBand>,
        expected: Vec<Expected>,
    }

    #[derive(serde::Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Expected {
        rate: u32,
        headroom_db: f64,
        response_db: Vec<f64>,
    }

    #[test]
    fn response_and_headroom_match_the_golden_file() {
        let golden: Golden =
            serde_json::from_str(include_str!("../tests/fixtures/eq_golden.json")).unwrap();
        assert_eq!(golden.sets.len(), 12);
        let (mut worst, mut worst_headroom) = (0.0f64, 0.0f64);
        for set in &golden.sets {
            assert_eq!(set.expected.len(), golden.rates.len(), "{}", set.name);
            for e in &set.expected {
                let at = &golden.frequencies[&e.rate.to_string()];
                assert_eq!(e.response_db.len(), at.len());
                for (&hz, &want) in at.iter().zip(&e.response_db) {
                    let got = response_db(&set.bands, e.rate, hz);
                    worst = worst.max((got - want).abs());
                    assert!((got - want).abs() <= 1e-4, "{} {} {hz}: {got} {want}", set.name, e.rate);
                }
                let got = headroom_db(&set.bands, e.rate);
                worst_headroom = worst_headroom.max((got - e.headroom_db).abs());
                assert!(
                    (got - e.headroom_db).abs() <= 1e-4,
                    "{} {}: headroom {got} {}",
                    set.name,
                    e.rate,
                    e.headroom_db
                );
            }
        }
        println!("golden: response within {worst:e} dB, headroom within {worst_headroom:e} dB");
    }

    #[test]
    fn a_band_that_is_off_too_high_or_at_zero_does_not_count() {
        let used = band(1_000.0, 6.0, 1.0);
        let alone = ChainSpec::new(&[used], 0.0, 16_000);
        assert_eq!(alone.n, 1);
        for unused in [
            EqBand { on: false, ..band(500.0, 9.0, 1.0) },
            band(7_200.0, 9.0, 1.0), // exactly 0.45 of 16 kHz
            band(9_000.0, 9.0, 1.0),
            band(500.0, 0.0, 1.0),
            band(f32::NAN, 9.0, 1.0),
        ] {
            let bands = [used, unused];
            assert_eq!(ChainSpec::new(&bands, 0.0, 16_000), alone, "{unused:?}");
            assert_eq!(response_db(&bands, 16_000, 500.0), response_db(&[used], 16_000, 500.0));
            assert_eq!(headroom_db(&bands, 16_000), headroom_db(&[used], 16_000));
        }
        // Just under the limit it counts.
        assert_eq!(ChainSpec::new(&[band(7_199.0, 9.0, 1.0)], 0.0, 16_000).n, 1);
    }

    #[test]
    fn every_band_is_made_sane_before_it_is_used() {
        assert_eq!(
            ChainSpec::new(&[band(1.0, 100.0, 0.0)], 0.0, 48_000),
            ChainSpec::new(&[band(5.0, 24.0, 0.1)], 0.0, 48_000)
        );
    }

    #[test]
    fn a_chain_holds_at_most_32_bands() {
        let bands: Vec<EqBand> = (0..40).map(|i| band(100.0 + 10.0 * i as f32, 1.0, 1.0)).collect();
        let spec = ChainSpec::new(&bands, 0.0, 48_000);
        assert_eq!(spec.n as usize, MAX_BANDS);
        assert_eq!(spec, ChainSpec::new(&bands[..32], 0.0, 48_000));
        assert_eq!(response_db(&bands, 48_000, 300.0), response_db(&bands[..32], 48_000, 300.0));
        assert_eq!(headroom_db(&bands, 48_000), headroom_db(&bands[..32], 48_000));
    }

    #[test]
    fn nothing_to_do_is_the_flat_chain() {
        let off: Vec<EqBand> = (0..5).map(|_| EqBand { on: false, ..band(1_000.0, 6.0, 1.0) }).collect();
        for bands in [&off[..], &[], &[band(1_000.0, 0.0, 1.0)]] {
            assert!(ChainSpec::new(bands, 0.0, 48_000).is_flat());
            assert!(ChainSpec::new(bands, -0.0, 48_000).is_flat());
            assert!(ChainSpec::new(bands, f64::NAN, 48_000).is_flat());
            assert_eq!(headroom_db(bands, 48_000).to_bits(), 0.0f64.to_bits());
            assert_eq!(loudness_db(bands, 48_000), 0.0);
        }
        assert!(ChainSpec::new(&[band(1_000.0, 6.0, 1.0)], 0.0, 0).is_flat());
        assert!(!ChainSpec::new(&[], -3.0, 48_000).is_flat());
        assert!((ChainSpec::new(&[], -6.0, 48_000).gain - 0.501_187).abs() < 1e-5);
    }

    #[test]
    fn headroom_is_never_positive_and_stays_finite() {
        assert_eq!(headroom_db(&[band(1_000.0, -12.0, 1.0)], 48_000), 0.0);
        let wall: Vec<EqBand> = (0..12).map(|_| band(1_000.0, 24.0, 1.0)).collect();
        let h = headroom_db(&wall, 48_000);
        assert!(h.is_finite() && (h + 288.0).abs() < 0.01, "{h}");
        let spec = ChainSpec::new(&wall, h, 48_000);
        assert!(spec.gain > 0.0 && spec.c.iter().flatten().all(|c| c.is_finite()));
        for rate in [16_000, 44_100, 192_000] {
            assert!(headroom_db(&wall, rate) <= 0.0);
        }
    }

    #[test]
    fn headroom_looks_at_the_centre_of_a_narrow_band() {
        // Narrower than the step of the 512 points: only its centre finds the full height.
        let narrow = [band(1_000.0, 24.0, 20.0)];
        let h = headroom_db(&narrow, 192_000);
        assert!((h + 24.0).abs() < 1e-3, "{h}");
    }

    // ---------- the chain for an output ----------

    fn state(curve: Vec<EqBand>) -> EqState {
        EqState { config: EqConfig { on: true, curve, corrections: Vec::new() }, compare: false }
    }

    #[test]
    fn loudness_of_the_presets_matches_the_plan() {
        let plan = [0.0, 0.3, -0.2, 1.1, -0.8, 0.9, -0.4, 1.2];
        for (preset, want) in crate::eq_presets::PRESETS.iter().zip(plan) {
            let got = loudness_db(&preset.bands, 48_000);
            println!("{}: loudness {got:.3} dB, headroom {:.3} dB", preset.id, headroom_db(&preset.bands, 48_000));
            assert!((got - want).abs() <= 0.1, "{}: {got} {want}", preset.id);
        }
    }

    /// A deterministic generator for the random cases.
    fn random(seed: &mut u64) -> f32 {
        *seed ^= *seed << 13;
        *seed ^= *seed >> 7;
        *seed ^= *seed << 17;
        (*seed >> 40) as f32 / (1u64 << 24) as f32
    }

    #[test]
    fn compare_never_makes_the_sound_louder() {
        let mut seed = 0x9E37_79B9_7F4A_7C15u64;
        for i in 0..1_000 {
            let n = 1 + (random(&mut seed) * 12.0) as usize;
            let curve: Vec<EqBand> = (0..n)
                .map(|_| EqBand {
                    kind: [BandKind::Peak, BandKind::LowShelf, BandKind::HighShelf]
                        [(random(&mut seed) * 3.0) as usize % 3],
                    hz: 20.0 * 1000f32.powf(random(&mut seed)),
                    gain_db: random(&mut seed) * 48.0 - 24.0,
                    q: 0.1 * 200f32.powf(random(&mut seed)),
                    on: random(&mut seed) > 0.1,
                })
                .collect();
            let mut st = state(curve);
            st.compare = true;
            let spec = st.spec("", 48_000);
            assert_eq!(spec.n, 0, "{i}: no filters in compare");
            assert!(spec.gain <= 1.0 && spec.gain > 0.0, "{i}: {}", spec.gain);
        }
    }

    #[test]
    fn compare_plays_flat_at_the_loudness_of_the_curve() {
        let curve = crate::eq_presets::PRESETS[1].bands.to_vec();
        let mut st = state(curve.clone());
        st.compare = true;
        let want = headroom_db(&curve, 48_000) + loudness_db(&curve, 48_000);
        assert!(want < -3.0, "{want}");
        assert_eq!(st.spec("", 48_000), ChainSpec::new(&[], want, 48_000));
        st.compare = false;
        assert_eq!(st.spec("", 48_000), ChainSpec::new(&curve, headroom_db(&curve, 48_000), 48_000));
    }

    #[test]
    fn switched_off_is_flat_also_in_compare() {
        let mut st = state(vec![band(1_000.0, 6.0, 1.0)]);
        st.config.on = false;
        for compare in [false, true] {
            st.compare = compare;
            assert!(st.spec("Speakers", 48_000).is_flat());
        }
        // Flat curve: compare changes nothing.
        let mut st = state(Vec::new());
        st.compare = true;
        assert!(st.spec("Speakers", 48_000).is_flat());
    }

    fn corrected(strength: f32) -> EqState {
        let mut st = state(vec![band(100.0, 3.0, 1.0)]);
        st.config.corrections = vec![Correction {
            device: "Speakers (FiiO K11)".into(),
            strength,
            bands: vec![band(3_000.0, -8.0, 2.0)],
        }];
        st
    }

    /// The chain of these bands as the engine would make it.
    fn chain_of(bands: &[EqBand]) -> ChainSpec {
        ChainSpec::new(bands, headroom_db(bands, 48_000), 48_000)
    }

    #[test]
    fn a_correction_follows_its_output() {
        let st = corrected(1.0);
        let both = chain_of(&[band(100.0, 3.0, 1.0), band(3_000.0, -8.0, 2.0)]);
        let curve = chain_of(&[band(100.0, 3.0, 1.0)]);
        for name in ["Speakers (FiiO K11)", "Speakers (2- FiiO K11)"] {
            assert_eq!(st.spec(name, 48_000), both, "{name}");
        }
        for name in ["Speakers (Realtek)", "", "  "] {
            assert_eq!(st.spec(name, 48_000), curve, "{name:?}");
        }
        // A correction without a device name never matches an unreadable one.
        let mut nameless = corrected(1.0);
        nameless.config.corrections[0].device = String::new();
        assert_eq!(nameless.spec("", 48_000), curve);
        // Two for one output: the last wins.
        let mut twice = corrected(1.0);
        let mut second = twice.config.corrections[0].clone();
        second.bands = vec![band(5_000.0, -2.0, 1.0)];
        twice.config.corrections.push(second);
        assert_eq!(
            twice.spec("Speakers (FiiO K11)", 48_000),
            chain_of(&[band(100.0, 3.0, 1.0), band(5_000.0, -2.0, 1.0)])
        );
    }

    #[test]
    fn strength_scales_the_correction_only() {
        let name = "Speakers (FiiO K11)";
        let curve = band(100.0, 3.0, 1.0);
        for (strength, gain) in [(1.0, -8.0), (0.5, -4.0), (7.0, -8.0)] {
            assert_eq!(
                corrected(strength).spec(name, 48_000),
                chain_of(&[curve, band(3_000.0, gain, 2.0)]),
                "{strength}"
            );
        }
        for strength in [0.0, -1.0, f32::NAN, f32::INFINITY] {
            assert_eq!(corrected(strength).spec(name, 48_000), chain_of(&[curve]), "{strength}");
        }
    }

    #[test]
    fn a_long_curve_leaves_the_correction_its_places() {
        let mut st = corrected(1.0);
        st.config.curve = (0..40).map(|i| band(100.0 + 10.0 * i as f32, 1.0, 1.0)).collect();
        st.config.corrections[0].bands = (0..30).map(|_| band(3_000.0, -1.0, 2.0)).collect();
        let spec = st.spec("Speakers (FiiO K11)", 48_000);
        assert_eq!(spec.n as usize, MAX_CURVE_BANDS + MAX_CORRECTION_BANDS);
        // Not merely full: the last places are the correction's.
        let its = coefficients(band(3_000.0, -1.0, 2.0), 48_000);
        assert!(spec.c[MAX_CURVE_BANDS..].iter().all(|c| *c == its));
    }
}
