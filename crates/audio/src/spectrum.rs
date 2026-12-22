//! The spectrum behind the equalizer's curve (spec 018): a pure analyser, no thread and no I/O.
//!
//! Contract stubs: no frames are produced until the analyser is filled in.
#![allow(dead_code)] // Stubs; goes away once the engine uses the analyser.

use std::time::{Duration, Instant};

use serde::Serialize;
use ts_rs::TS;

/// Log-spaced bands, 20 Hz to 20 kHz.
pub const SPECTRUM_BANDS: usize = 96;
/// Frames per second of audio.
pub const SPECTRUM_FPS: u32 = 30;
/// At most one message in this time.
pub const SPECTRUM_EVERY: Duration = Duration::from_millis(100);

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

pub(crate) struct SpectrumAnalyser {
    rate: u32,
}

impl SpectrumAnalyser {
    pub fn new(rate: u32) -> Self {
        Self { rate }
    }

    /// Mono samples at `rate`.
    pub fn push(&mut self, _samples: &[f32]) {}

    /// The frames ready to send at `now`, if it is time for a message.
    pub fn take(&mut self, _now: Instant) -> Option<SpectrumFrames> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_have_the_json_the_interface_reads() {
        let f = SpectrumFrames { frames: vec![vec![0, 255], vec![]] };
        assert_eq!(serde_json::to_string(&f).unwrap(), r#"{"frames":[[0,255],[]]}"#);
    }
}
