//! The equalizer's settings and maths (spec 018): bands, the chain for one output, response and
//! headroom. Pure: no thread, no I/O.
//!
//! Contract stubs: the maths returns neutral values until it is filled in.
#![allow(dead_code)] // Stubs; goes away once the engine uses the chain.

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

/// The summed response of `bands` at `hz` for a stream at `rate`, dB.
pub fn response_db(_bands: &[EqBand], _rate: u32, _hz: f64) -> f64 {
    0.0
}

/// How much the whole sound is lowered so that boosted parts don't clip, dB (≤ 0).
pub fn headroom_db(_bands: &[EqBand], _rate: u32) -> f64 {
    0.0
}

/// Loudness change of `bands` (pink noise × K-weighting), dB; for «compare».
pub(crate) fn loudness_db(_bands: &[EqBand], _rate: u32) -> f64 {
    0.0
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

    pub fn new(_bands: &[EqBand], _gain_db: f64, _rate: u32) -> Self {
        Self::FLAT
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
    pub fn spec(&self, _device: &str, _rate: u32) -> ChainSpec {
        ChainSpec::FLAT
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
}
