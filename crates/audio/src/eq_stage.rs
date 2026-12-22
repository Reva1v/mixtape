//! What the device callback owns of the equalizer (spec 018): two chains, the crossfade between
//! them and the queue new settings arrive on. Everything is preallocated.
//!
//! Contract stubs: sound passes unfiltered until the stage is filled in.
#![allow(dead_code)] // Stubs; goes away once the renderer uses the stage.

use rtrb::Consumer;

use crate::eq::{ChainSpec, EQ_FADE_MS};

/// One chain of filters.
#[derive(Clone, Copy)]
struct Chain {
    spec: ChainSpec,
}

pub(crate) struct EqStage {
    chains: [Chain; 2],
    cur: usize,
    fade_left: u32,
    fade_len: u32,
    /// The newest settings not yet faded to.
    waiting: Option<ChainSpec>,
    rx: Consumer<ChainSpec>,
}

impl EqStage {
    /// `first` is in force from the first frame, without a fade.
    pub fn new(rx: Consumer<ChainSpec>, first: ChainSpec, rate: u32) -> Self {
        Self {
            chains: [Chain { spec: first }; 2],
            cur: 0,
            fade_left: 0,
            fade_len: (rate * EQ_FADE_MS / 1000).max(1),
            waiting: None,
            rx,
        }
    }

    /// Start of every callback: takes the newest settings; `silent` takes them without a fade.
    pub fn poll(&mut self, _silent: bool) {}

    /// Filters × gain × `g`, limiter; flat → `(l * g, r * g)`.
    pub fn frame(&mut self, l: f32, r: f32, g: f32) -> (f32, f32) {
        (l * g, r * g)
    }

    /// Zero state, and a fade is finished on the newest settings.
    pub fn reset(&mut self) {}

    /// End of a callback: tiny filter states become 0.
    pub fn settle(&mut self) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_flat_stage_only_applies_the_gain() {
        let (_tx, rx) = rtrb::RingBuffer::new(8);
        let mut stage = EqStage::new(rx, ChainSpec::FLAT, 48_000);
        stage.poll(false);
        assert_eq!(stage.frame(0.5, -1.0, 0.5), (0.25, -0.5));
    }
}
