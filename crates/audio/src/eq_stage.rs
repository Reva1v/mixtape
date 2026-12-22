//! What the device callback owns of the equalizer (spec 018): two chains, the crossfade between
//! them and the queue new settings arrive on. Everything is preallocated: nothing here allocates,
//! frees, locks or logs, and what crosses the queue is `Copy`.
//!
//! A change is a linear crossfade of [`EQ_FADE_MS`](crate::eq::EQ_FADE_MS) from the chain in
//! force to a second one that starts from zero state. Settings that arrive during a fade wait, and
//! only the newest of them is faded to next. A flat chain is not run at all: the frame is
//! `x * g`, and the soft limiter belongs to the filtered path, so it fades in and out with it.

use rtrb::Consumer;

use crate::eq::{ChainSpec, EQ_FADE_MS, MAX_BANDS};
use crate::gain::soft_limit;

/// Filter states smaller than this become 0 at the end of a callback, long before they could
/// turn into denormals.
const TINY: f64 = 1e-30;

/// One chain of filters with its states (transposed direct form II, left and right).
#[derive(Clone, Copy)]
struct Chain {
    spec: ChainSpec,
    z: [[[f64; 2]; 2]; MAX_BANDS],
}

#[inline]
fn biquad(c: &[f64; 5], z: &mut [f64; 2], x: f64) -> f64 {
    let y = c[0] * x + z[0];
    z[0] = c[1] * x - c[3] * y + z[1];
    z[1] = c[2] * x - c[4] * y;
    y
}

impl Chain {
    fn new(spec: ChainSpec) -> Self {
        Self { spec, z: [[[0.0; 2]; 2]; MAX_BANDS] }
    }

    fn load(&mut self, spec: ChainSpec) {
        self.spec = spec;
        self.zero();
    }

    fn zero(&mut self) {
        self.z = [[[0.0; 2]; 2]; MAX_BANDS];
    }

    /// One frame through this chain: `soft_limit(filters(x) * gain * g)`, or `x * g` when flat.
    /// `None` when the filtered frame is not finite.
    #[inline]
    fn path(&mut self, l: f32, r: f32, g: f32) -> Option<(f32, f32)> {
        if self.spec.is_flat() {
            return Some((l * g, r * g));
        }
        let n = self.spec.n as usize;
        let (mut x, mut y) = (l as f64, r as f64);
        for (c, z) in self.spec.c[..n].iter().zip(&mut self.z[..n]) {
            x = biquad(c, &mut z[0], x);
            y = biquad(c, &mut z[1], y);
        }
        let k = self.spec.gain * g as f64;
        let (l, r) = ((x * k) as f32, (y * k) as f32);
        // Checked before the limiter: it would turn ∞ into a full-scale sample.
        (l.is_finite() && r.is_finite()).then(|| (soft_limit(l), soft_limit(r)))
    }
}

pub(crate) struct EqStage {
    chains: [Chain; 2],
    /// The chain in force; during a fade, the one being left.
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
            chains: [Chain::new(first); 2],
            cur: 0,
            fade_left: 0,
            fade_len: (rate * EQ_FADE_MS / 1000).max(1),
            waiting: None,
            rx,
        }
    }

    /// Start of every callback: takes the newest settings; `silent` takes them without a fade.
    pub fn poll(&mut self, silent: bool) {
        while let Ok(spec) = self.rx.pop() {
            self.waiting = Some(spec);
        }
        if silent {
            self.take_newest();
        } else if self.fade_left == 0 {
            self.start_fade();
        }
    }

    /// Fades to the waiting settings, if they differ from those in force.
    fn start_fade(&mut self) {
        let Some(spec) = self.waiting.take() else {
            return;
        };
        if spec == self.chains[self.cur].spec {
            return;
        }
        self.chains[self.cur ^ 1].load(spec);
        self.fade_left = self.fade_len;
    }

    /// Puts the newest settings in force at once.
    fn take_newest(&mut self) {
        if self.fade_left > 0 {
            self.cur ^= 1;
            self.fade_left = 0;
        }
        if let Some(spec) = self.waiting.take()
            && spec != self.chains[self.cur].spec
        {
            self.chains[self.cur].load(spec);
        }
    }

    /// Filters × gain × `g`, limiter; flat → `(l * g, r * g)`. A frame that comes out non-finite
    /// resets the stage and is passed as `x * g`.
    #[inline]
    pub fn frame(&mut self, l: f32, r: f32, g: f32) -> (f32, f32) {
        if self.fade_left == 0 {
            return match self.chains[self.cur].path(l, r, g) {
                Some(out) => out,
                None => self.recover(l, r, g),
            };
        }
        let old = self.chains[self.cur].path(l, r, g);
        let new = self.chains[self.cur ^ 1].path(l, r, g);
        let (Some(old), Some(new)) = (old, new) else {
            return self.recover(l, r, g);
        };
        self.fade_left -= 1;
        if self.fade_left == 0 {
            // The last frame is the new path itself; what waits starts with the next one.
            self.cur ^= 1;
            self.start_fade();
            return new;
        }
        let t = 1.0 - self.fade_left as f32 / self.fade_len as f32;
        ((1.0 - t) * old.0 + t * new.0, (1.0 - t) * old.1 + t * new.1)
    }

    fn recover(&mut self, l: f32, r: f32, g: f32) -> (f32, f32) {
        self.reset();
        (l * g, r * g)
    }

    /// Zero state, and a fade is finished on the newest settings.
    pub fn reset(&mut self) {
        self.take_newest();
        for chain in &mut self.chains {
            chain.zero();
        }
    }

    /// End of a callback: tiny filter states become 0.
    pub fn settle(&mut self) {
        for chain in &mut self.chains {
            for z in chain.z.iter_mut().flatten().flatten() {
                if z.abs() < TINY {
                    *z = 0.0;
                }
            }
        }
    }

    /// The settings in force (during a fade, those being left).
    #[cfg(test)]
    pub fn in_force(&self) -> ChainSpec {
        self.chains[self.cur].spec
    }

    #[cfg(test)]
    pub fn fading(&self) -> bool {
        self.fade_left > 0
    }

    #[cfg(test)]
    pub fn has_zero_state(&self) -> bool {
        self.chains.iter().all(|c| c.z.iter().flatten().flatten().all(|z| *z == 0.0))
    }
}

#[cfg(test)]
mod tests {
    use std::f64::consts::PI;

    use rtrb::{Producer, RingBuffer};

    use super::*;
    use crate::eq::{BandKind, EqBand, headroom_db, loudness_db, response_db};
    use crate::eq_presets::PRESETS;

    const RATE: u32 = 48_000;
    /// 20 ms at [`RATE`].
    const FADE: usize = 960;

    fn band(kind: BandKind, hz: f32, gain_db: f32, q: f32) -> EqBand {
        EqBand { kind, hz, gain_db, q, on: true }
    }

    fn peak(hz: f32, gain_db: f32, q: f32) -> EqBand {
        band(BandKind::Peak, hz, gain_db, q)
    }

    /// The chain the engine makes of these bands.
    fn chain(bands: &[EqBand]) -> ChainSpec {
        ChainSpec::new(bands, headroom_db(bands, RATE), RATE)
    }

    fn preset(id: &str) -> ChainSpec {
        chain(&PRESETS.iter().find(|p| p.id == id).unwrap().bands)
    }

    fn stage(first: ChainSpec) -> (Producer<ChainSpec>, EqStage) {
        let (tx, rx) = RingBuffer::new(8);
        (tx, EqStage::new(rx, first, RATE))
    }

    /// A sine of `hz` with amplitude `a`, frame `i`.
    fn sine(i: usize, hz: f64, a: f64) -> f32 {
        (a * (2.0 * PI * hz * i as f64 / RATE as f64).sin()) as f32
    }

    /// The left channel of `x` through a stage in `from`, changed to `to` before frame `at`.
    fn change(x: &[f32], from: ChainSpec, to: ChainSpec, at: usize) -> Vec<f32> {
        let (mut tx, mut st) = stage(from);
        x.iter()
            .enumerate()
            .map(|(i, &v)| {
                if i == at {
                    tx.push(to).unwrap();
                    st.poll(false);
                }
                st.frame(v, v, 1.0).0
            })
            .collect()
    }

    fn peak_of(x: &[f32]) -> f32 {
        x.iter().fold(0.0, |m, v| m.max(v.abs()))
    }

    #[test]
    fn a_flat_stage_only_applies_the_gain() {
        let (_tx, mut st) = stage(ChainSpec::FLAT);
        st.poll(false);
        for (l, r, g) in [(0.5, -1.0, 0.5), (3.0, -3.0, 1.0), (0.1, 0.7, 0.333), (-0.0, 1e-40, 1.0)] {
            let (a, b) = st.frame(l, r, g);
            assert_eq!((a.to_bits(), b.to_bits()), ((l * g).to_bits(), (r * g).to_bits()));
        }
        assert!(st.frame(f32::NAN, 1.0, 1.0).0.is_nan(), "a flat chain passes anything");
        assert!(st.has_zero_state());
    }

    #[test]
    fn the_impulse_response_is_the_computed_response() {
        let bands = [
            band(BandKind::LowShelf, 105.0, 5.0, 0.71),
            peak(45.0, -6.0, 2.0),
            peak(1_000.0, 4.0, 1.41),
            peak(3_200.0, -9.0, 4.0),
            band(BandKind::HighShelf, 9_000.0, 3.0, 0.71),
        ];
        let mut worst = 0.0f64;
        for rate in [44_100u32, 48_000, 96_000, 192_000] {
            let spec = ChainSpec::new(&bands, -3.0, rate);
            let (_tx, rx) = RingBuffer::new(1);
            let mut st = EqStage::new(rx, spec, rate);
            let amplitude = 0.25f32;
            let h: Vec<f64> = (0..rate as usize)
                .map(|i| {
                    let x = if i == 0 { amplitude } else { 0.0 };
                    let (l, r) = st.frame(x, -x, 1.0);
                    assert_eq!(l, -r, "both channels alike");
                    (l / amplitude) as f64
                })
                .collect();
            for k in 0..64 {
                let hz = 20.0 * 1000f64.powf(k as f64 / 63.0);
                let w = 2.0 * PI * hz / rate as f64;
                let (mut re, mut im) = (0.0, 0.0);
                for (i, v) in h.iter().enumerate() {
                    let (s, c) = (w * i as f64).sin_cos();
                    re += v * c;
                    im -= v * s;
                }
                let got = 20.0 * (re * re + im * im).sqrt().log10();
                let want = response_db(&bands, rate, hz) - 3.0;
                worst = worst.max((got - want).abs());
                assert!((got - want).abs() <= 0.01, "{rate} {hz}: {got} {want}");
            }
        }
        println!("impulse response: within {worst:.6} dB of response_db");
    }

    fn random(seed: &mut u64) -> f32 {
        *seed ^= *seed << 13;
        *seed ^= *seed >> 7;
        *seed ^= *seed << 17;
        (*seed >> 40) as f32 / (1u64 << 24) as f32
    }

    #[test]
    fn random_settings_stay_finite_and_die_down_to_exactly_zero() {
        let mut seed = 0x1234_5678_9ABC_DEF1u64;
        for round in 0..3 {
            let bands: Vec<EqBand> = (0..MAX_BANDS)
                .map(|_| EqBand {
                    kind: [BandKind::Peak, BandKind::LowShelf, BandKind::HighShelf]
                        [(random(&mut seed) * 3.0) as usize % 3],
                    hz: 20.0 * 1100f32.powf(random(&mut seed)),
                    gain_db: random(&mut seed) * 48.0 - 24.0,
                    q: 0.1 * 200f32.powf(random(&mut seed)),
                    on: true,
                })
                .collect();
            let (_tx, mut st) = stage(chain(&bands));
            for i in 0..10 * RATE as usize {
                let x = random(&mut seed) - 0.5;
                let (l, r) = st.frame(x, -x, 1.0);
                assert!(l.abs() <= 1.0 && r.abs() <= 1.0, "round {round}, frame {i}: {l} {r}");
                if i % 480 == 0 {
                    st.settle();
                }
            }
            assert!(!st.has_zero_state());
            let mut callbacks = 0;
            while !st.has_zero_state() {
                for _ in 0..480 {
                    st.frame(0.0, 0.0, 1.0);
                }
                st.settle();
                callbacks += 1;
                assert!(callbacks < 100 * 100, "round {round}: never died down");
            }
            assert_eq!(st.frame(0.0, 0.0, 1.0), (0.0, 0.0));
        }
    }

    #[test]
    fn settle_only_zeroes_what_is_tiny() {
        let (_tx, mut st) = stage(preset("bassUp"));
        st.chains[0].z[0] = [[1e-31, -1e-31], [1e-29, -1.0]];
        st.chains[1].z[31] = [[-1e-300, 0.5], [0.0, 2e-30]];
        st.settle();
        assert_eq!(st.chains[0].z[0], [[0.0, 0.0], [1e-29, -1.0]]);
        assert_eq!(st.chains[1].z[31], [[0.0, 0.5], [0.0, 2e-30]]);
    }

    #[test]
    fn a_non_finite_sample_does_not_poison_the_filters() {
        for bad in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            for spec in [preset("vocal"), ChainSpec::new(&[], -3.0, RATE)] {
                let (mut tx, mut st) = stage(spec);
                for i in 0..100 {
                    st.frame(sine(i, 100.0, 0.5), 0.1, 1.0);
                }
                let (l, r) = st.frame(bad, 0.25, 0.5);
                assert_eq!((l.to_bits(), r), ((bad * 0.5).to_bits(), 0.125), "passed as x * g");
                assert!(st.has_zero_state());
                for i in 0..100 {
                    let (l, r) = st.frame(sine(i, 100.0, 0.5), 0.1, 1.0);
                    assert!(l.is_finite() && r.is_finite(), "{bad} {i}");
                }
                // Also in the middle of a fade: it ends on the new settings.
                tx.push(preset("warm")).unwrap();
                st.poll(false);
                st.frame(0.1, 0.1, 1.0);
                st.frame(0.1, bad, 1.0);
                assert!(!st.fading() && st.in_force() == preset("warm"));
                assert!(st.frame(0.1, 0.1, 1.0).0.is_finite());
            }
        }
    }

    #[test]
    fn a_frame_too_loud_for_f32_counts_as_non_finite() {
        // The limiter must not turn an overflow into a full-scale sample.
        let (_tx, mut st) = stage(ChainSpec::new(&[peak(1_000.0, 24.0, 1.0)], 0.0, RATE));
        assert_eq!(st.frame(f32::MAX, 0.0, 4.0).1, 0.0);
        assert_eq!(st.frame(f32::MAX, 0.0, 1.0).0, f32::MAX);
        assert!(st.has_zero_state());
    }

    #[test]
    fn the_limiter_acts_only_on_a_filtered_path() {
        let (_tx, mut flat) = stage(ChainSpec::FLAT);
        assert_eq!(flat.frame(2.0, -0.95, 1.0), (2.0, -0.95));
        // Gain alone (compare) and filters are limited.
        for spec in [
            ChainSpec::new(&[], -0.001, RATE),
            ChainSpec::new(&[peak(1_000.0, 0.01, 1.0)], 0.0, RATE),
        ] {
            let (_tx, mut st) = stage(spec);
            let (l, r) = st.frame(2.0, -2.0, 1.0);
            assert!(l <= 1.0 && l > 0.99 && (-1.0..-0.99).contains(&r), "{l} {r}");
        }
        // Below the knee it is transparent, and it acts after the volume.
        let (_tx, mut st) = stage(ChainSpec::new(&[], -6.0, RATE));
        assert_eq!(st.frame(1.0, -1.0, 1.0).0, 10f64.powf(-6.0 / 20.0) as f32);
        assert!(st.frame(4.0, 0.0, 0.2).0 < 0.41);
    }

    // ---------- changes ----------

    #[test]
    fn a_change_is_a_linear_crossfade_that_ends_on_the_new_path() {
        let (from, to) = (preset("bassUp"), preset("vocal"));
        let x: Vec<f32> = (0..4_000).map(|i| sine(i, 100.0, 0.5)).collect();
        let at = 1_000;
        let got = change(&x, from, to, at);
        let old = change(&x, from, from, at);
        // The new chain starts from zero state at the change.
        let new = change(&x[at..], to, to, 0);
        assert_eq!(got[..at], old[..at]);
        for k in [0, 1, FADE / 2, FADE - 2] {
            let t = (k + 1) as f32 / FADE as f32;
            let want = (1.0 - t) * old[at + k] + t * new[k];
            assert!((got[at + k] - want).abs() < 1e-6, "frame {k}: {} {want}", got[at + k]);
        }
        assert_eq!(got[at + FADE - 1..], new[FADE - 1..], "the last frame is the new path itself");
        assert_ne!(got[at + FADE - 2], new[FADE - 2]);
    }

    #[test]
    fn a_fade_to_flat_ends_bit_exact_also_at_full_scale() {
        let (mut tx, mut st) = stage(ChainSpec::new(&[peak(1_000.0, 6.0, 1.0)], -6.0, RATE));
        tx.push(ChainSpec::FLAT).unwrap();
        st.poll(false);
        for k in 0..FADE - 1 {
            assert_ne!(st.frame(1.0, -1.0, 1.0), (1.0, -1.0), "frame {k}");
        }
        assert_eq!(st.frame(1.0, -1.0, 1.0), (1.0, -1.0));
        assert!(!st.fading());
        assert_eq!(st.frame(1.0, -1.0, 1.0), (1.0, -1.0));
        // And from flat: the old side is the untouched sound.
        tx.push(ChainSpec::new(&[], -6.0, RATE)).unwrap();
        st.poll(false);
        let first = st.frame(1.0, -1.0, 1.0).0;
        assert!((1.0 - first).abs() < 1e-3, "{first}");
    }

    /// RMS above 6 kHz (an 8th-order Butterworth high-pass) of `x` over `at - 480 .. at + FADE + 480`.
    fn above_6k_db(x: &[f32], at: usize) -> f64 {
        let w = 2.0 * PI * 6_000.0 / RATE as f64;
        let mut signal: Vec<f64> = x.iter().map(|&v| v as f64).collect();
        for q in [0.509_8, 0.601_3, 0.899_98, 2.562_9] {
            let (sin, cos) = w.sin_cos();
            let alpha = sin / (2.0 * q);
            let a0 = 1.0 + alpha;
            let c = [
                (1.0 + cos) / 2.0 / a0,
                -(1.0 + cos) / a0,
                (1.0 + cos) / 2.0 / a0,
                -2.0 * cos / a0,
                (1.0 - alpha) / a0,
            ];
            let mut z = [0.0; 2];
            signal.iter_mut().for_each(|v| *v = biquad(&c, &mut z, *v));
        }
        let window = &signal[at - 480..at + FADE + 480];
        10.0 * (window.iter().map(|v| v * v).sum::<f64>() / window.len() as f64).log10()
    }

    /// Every kind of change: `(name, from, to)`.
    fn changes() -> Vec<(&'static str, ChainSpec, ChainSpec)> {
        let bass = &PRESETS.iter().find(|p| p.id == "bassUp").unwrap().bands;
        let compare =
            ChainSpec::new(&[], headroom_db(bass, RATE) + loudness_db(bass, RATE), RATE);
        let twelve: Vec<EqBand> = (0..12)
            .map(|i| peak(30.0 * 1.8f32.powi(i), if i % 2 == 0 { 5.0 } else { -5.0 }, 2.0))
            .collect();
        vec![
            ("gain", chain(&[peak(100.0, 6.0, 1.0)]), chain(&[peak(100.0, -6.0, 1.0)])),
            ("frequency", chain(&[peak(100.0, 9.0, 2.0)]), chain(&[peak(1_000.0, 9.0, 2.0)])),
            ("preset", preset("bassUp"), preset("trebleUp")),
            ("preset 2", preset("warm"), preset("quiet")),
            ("on", ChainSpec::FLAT, preset("bassUp")),
            ("off", preset("bassUp"), ChainSpec::FLAT),
            ("compare", preset("bassUp"), compare),
            ("compare released", compare, preset("bassUp")),
            ("1 to 12 bands", chain(&twelve[..1]), chain(&twelve)),
        ]
    }

    #[test]
    fn no_change_clicks_at_any_phase() {
        let mut worst = f64::MIN;
        // A low sine at −6 dBFS; 24 phases of its period.
        for hz in [50.0, 100.0] {
            let x: Vec<f32> = (0..16_000).map(|i| sine(i, hz, 0.5)).collect();
            let period = (RATE as f64 / hz) as usize;
            for (name, from, to) in changes() {
                for phase in 0..24 {
                    let at = 9_600 + phase * period / 24;
                    let db = above_6k_db(&change(&x, from, to, at), at);
                    worst = worst.max(db);
                    assert!(db < -90.0, "{name} at {hz} Hz, phase {phase}: {db:.1} dBFS");
                }
            }
        }
        // The measure itself hears a change made without the crossfade.
        let x: Vec<f32> = (0..16_000).map(|i| sine(i, 100.0, 0.5)).collect();
        let at = 9_720;
        let (_, from, to) = changes().remove(0);
        let mut hard = change(&x, from, from, at);
        hard[at..].copy_from_slice(&change(&x, to, to, at)[at..]);
        let control = above_6k_db(&hard, at);
        println!("click: worst {worst:.1} dBFS above 6 kHz; a hard switch gives {control:.1}");
        assert!(control > -60.0, "{control}");
    }

    #[test]
    fn no_change_jumps_in_level() {
        let mut worst = f32::MIN;
        for hz in [50.0, 100.0, 1_000.0] {
            let x: Vec<f32> = (0..24_000).map(|i| sine(i, hz, 0.5)).collect();
            for (name, from, to) in changes() {
                for phase in 0..24 {
                    let at = 9_600 + phase * (RATE as f64 / hz) as usize / 24;
                    let louder = peak_of(&change(&x, from, from, at)[at..])
                        .max(peak_of(&change(&x, to, to, at)[at + 4_800..]));
                    let got = peak_of(&change(&x, from, to, at)[at..]);
                    let over = 20.0 * (got / louder).log10();
                    worst = worst.max(over);
                    assert!(over <= 0.5, "{name} at {hz} Hz, phase {phase}: +{over:.2} dB");
                }
            }
        }
        println!("level: at most {worst:+.3} dB over the louder side");
    }

    #[test]
    fn settings_arriving_during_a_fade_wait_and_only_the_newest_is_faded_to() {
        let (mut tx, mut st) = stage(ChainSpec::FLAT);
        let (a, b, c) = (preset("bassUp"), preset("vocal"), preset("warm"));
        tx.push(a).unwrap();
        st.poll(false);
        for spec in [b, c] {
            st.frame(0.1, 0.1, 1.0);
            tx.push(spec).unwrap();
            st.poll(false);
        }
        assert_eq!(st.waiting, Some(c));
        assert_eq!(st.chains[st.cur ^ 1].spec, a, "the running fade keeps its goal");
        for _ in 0..FADE - 2 {
            st.frame(0.1, 0.1, 1.0);
        }
        // The fade to `a` just ended: the next one, to the newest, has begun.
        assert!(st.fading() && st.in_force() == a && st.chains[st.cur ^ 1].spec == c);
        for _ in 0..FADE {
            st.frame(0.1, 0.1, 1.0);
        }
        assert!(!st.fading() && st.in_force() == c);
        // Several in the queue at one poll: the last one.
        for spec in [a, b, ChainSpec::FLAT, b] {
            tx.push(spec).unwrap();
        }
        st.poll(false);
        assert_eq!(st.chains[st.cur ^ 1].spec, b);
    }

    #[test]
    fn many_updates_end_on_the_last() {
        let (mut tx, mut st) = stage(ChainSpec::FLAT);
        let specs: Vec<ChainSpec> =
            (0..500).map(|i| chain(&[peak(100.0, 1.0 + i as f32 * 0.02, 1.0)])).collect();
        let mut n = 0;
        for spec in &specs {
            tx.push(*spec).unwrap();
            st.poll(false);
            for _ in 0..96 {
                st.frame(sine(n, 100.0, 0.5), 0.0, 1.0);
                n += 1;
            }
        }
        for _ in 0..2 * FADE {
            st.frame(0.0, 0.0, 1.0);
        }
        assert!(!st.fading());
        assert_eq!(st.in_force(), specs[499]);
    }

    #[test]
    fn the_same_settings_again_start_no_fade() {
        let (mut tx, mut st) = stage(preset("vocal"));
        st.frame(0.5, 0.5, 1.0);
        tx.push(preset("vocal")).unwrap();
        st.poll(false);
        assert!(!st.fading() && !st.has_zero_state(), "the filters run on");
        // Also when they come back during a fade to something else.
        tx.push(preset("warm")).unwrap();
        st.poll(false);
        tx.push(preset("warm")).unwrap();
        st.poll(false);
        for _ in 0..FADE {
            st.frame(0.1, 0.1, 1.0);
        }
        assert!(!st.fading() && st.in_force() == preset("warm"));
    }

    #[test]
    fn a_silent_poll_takes_the_newest_without_a_fade() {
        let (mut tx, mut st) = stage(preset("bassUp"));
        st.frame(0.5, 0.5, 1.0);
        st.poll(true);
        assert!(!st.has_zero_state(), "nothing new: the state stays");
        tx.push(preset("bassUp")).unwrap();
        st.poll(true);
        assert!(!st.has_zero_state(), "the same settings: the state stays");
        tx.push(preset("vocal")).unwrap();
        st.poll(true);
        assert!(!st.fading() && st.in_force() == preset("vocal") && st.chains[st.cur].z[0] == [[0.0; 2]; 2]);
        // Silence in the middle of a fade: finished on the newest.
        tx.push(preset("warm")).unwrap();
        st.poll(false);
        st.frame(0.5, 0.5, 1.0);
        tx.push(preset("quiet")).unwrap();
        st.poll(true);
        assert!(!st.fading() && st.in_force() == preset("quiet"));
    }

    #[test]
    fn reset_zeroes_the_state_and_finishes_on_the_newest() {
        let (mut tx, mut st) = stage(preset("bassUp"));
        st.frame(0.5, 0.5, 1.0);
        st.reset();
        assert!(st.has_zero_state() && st.in_force() == preset("bassUp"));
        tx.push(preset("vocal")).unwrap();
        st.poll(false);
        tx.push(preset("warm")).unwrap();
        st.poll(false);
        for _ in 0..10 {
            st.frame(0.5, 0.5, 1.0);
        }
        st.reset();
        assert!(!st.fading() && st.has_zero_state() && st.in_force() == preset("warm"));
        // A fade with nothing waiting ends on its goal.
        tx.push(preset("quiet")).unwrap();
        st.poll(false);
        st.reset();
        assert!(!st.fading() && st.in_force() == preset("quiet"));
    }

    // ---------- speed (release, run by hand) ----------

    /// SC-004: 32 bands at 48 kHz at most 1 % of one core, 2 % during a fade.
    #[test]
    #[ignore = "speed: cargo test -p mixtape-audio --release -- --ignored stage_speed --nocapture"]
    fn stage_speed() {
        let many = |gain| {
            let bands: Vec<EqBand> =
                (0..32).map(|i| peak(40.0 * 1.2f32.powi(i), gain, 2.0)).collect();
            chain(&bands)
        };
        let seconds = 20;
        for (name, fading, budget) in [("steady", false, 1.0), ("fading", true, 2.0)] {
            // The coefficients are the engine thread's work, not the callback's.
            let (up, down) = (many(3.0), many(-3.0));
            let (mut tx, mut st) = stage(up);
            let mut sum = 0.0f32;
            let start = std::time::Instant::now();
            for n in 0..seconds * 100 {
                // A new fade every 20 ms keeps both chains busy.
                if fading && n % 2 == 0 {
                    tx.push(if n % 4 == 0 { down } else { up }).unwrap();
                }
                st.poll(false);
                for i in 0..480 {
                    sum += st.frame(sine(i, 100.0, 0.5), sine(i, 200.0, 0.5), 1.0).0;
                }
                st.settle();
            }
            let percent = start.elapsed().as_secs_f64() / seconds as f64 * 100.0;
            println!("32 bands, {name}: {percent:.3} % of one core ({sum})");
            assert!(percent <= budget, "{name}: {percent} %");
        }
    }
}
