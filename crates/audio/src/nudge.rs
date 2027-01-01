//! A slight change of speed of the decode head, by which a listening room brings a member back to
//! the common place without a break in the sound (specs/024). At speed 1 the samples go through
//! untouched, bit for bit.

/// The furthest from 1 the speed goes: 1 % is a sixth of a semitone.
pub(crate) const MAX_OFF: f64 = 0.01;

#[derive(Debug)]
pub(crate) struct Nudge {
    target: f64,
    /// Input frames per output frame now.
    speed: f64,
    /// Interleaved stereo input that is not fully read yet, with one frame of history.
    buf: Vec<f32>,
    /// Read position in `buf`, frames.
    pos: f64,
}

impl Nudge {
    pub fn new() -> Self {
        Self { target: 1.0, speed: 1.0, buf: Vec::new(), pos: 0.0 }
    }

    /// The speed asked for, kept within [`MAX_OFF`]; nonsense is 1.
    pub fn set(&mut self, speed: f32) {
        let speed = f64::from(speed);
        self.target = if speed.is_finite() { speed.clamp(1.0 - MAX_OFF, 1.0 + MAX_OFF) } else { 1.0 };
        if self.target != 1.0 {
            self.speed = self.target;
        }
    }

    pub fn target(&self) -> f64 {
        self.target
    }

    /// The next input does not follow the last one (a seek, another track).
    pub fn reset(&mut self) {
        self.buf.clear();
        self.pos = 0.0;
        self.speed = self.target;
    }

    /// Changes the speed of what `pcm` holds from sample `from` on; `last`: nothing follows.
    pub fn process(&mut self, pcm: &mut Vec<f32>, from: usize, last: bool) {
        if self.speed == 1.0 && self.buf.is_empty() {
            return;
        }
        self.buf.extend_from_slice(&pcm[from..]);
        pcm.truncate(from);
        let frames = self.buf.len() / 2;
        loop {
            let i = self.pos as usize;
            if i >= frames || (i + 2 >= frames && !last) {
                break;
            }
            let f = self.pos - i as f64;
            let step = (self.speed - 1.0).abs();
            // Back to 1 only where the read position meets a sample: nothing clicks.
            if self.target == 1.0 && f.min(1.0 - f) <= step {
                pcm.extend_from_slice(&self.buf[(self.pos.round() as usize).min(frames) * 2..]);
                self.reset();
                return;
            }
            for ch in 0..2 {
                pcm.push(self.at(i, f as f32, ch, frames));
            }
            self.pos += self.speed;
        }
        if last {
            self.reset();
            return;
        }
        let drop = (self.pos as usize).saturating_sub(1).min(frames);
        self.buf.drain(..drop * 2);
        self.pos -= drop as f64;
    }

    /// Catmull-Rom between frames `i` and `i + 1`.
    fn at(&self, i: usize, f: f32, ch: usize, frames: usize) -> f32 {
        let y = |i: usize| self.buf[i.min(frames - 1) * 2 + ch];
        let (y0, y1, y2, y3) = (y(i.saturating_sub(1)), y(i), y(i + 1), y(i + 2));
        let c1 = 0.5 * (y2 - y0);
        let c2 = y0 - 2.5 * y1 + 2.0 * y2 - 0.5 * y3;
        let c3 = 0.5 * (y3 - y0) + 1.5 * (y1 - y2);
        ((c3 * f + c2) * f + c1) * f + y1
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: usize = 48_000;

    fn sine(frames: usize) -> Vec<f32> {
        (0..frames)
            .flat_map(|i| {
                let s = (std::f32::consts::TAU * 440.0 * i as f32 / RATE as f32).sin() * 0.5;
                [s, -s]
            })
            .collect()
    }

    /// Runs `input` through in uneven chunks; `at` is called before each with its index.
    fn run(n: &mut Nudge, input: &[f32], mut at: impl FnMut(usize, &mut Nudge)) -> Vec<f32> {
        let mut out = Vec::new();
        let chunks: Vec<&[f32]> = input.chunks(2 * 977).collect();
        for (i, c) in chunks.iter().enumerate() {
            at(i, n);
            let from = out.len();
            out.extend_from_slice(c);
            n.process(&mut out, from, i + 1 == chunks.len());
        }
        out
    }

    fn largest_step(pcm: &[f32]) -> f32 {
        pcm.chunks(2).map(|f| f[0]).collect::<Vec<_>>().windows(2).map(|w| (w[1] - w[0]).abs()).fold(0.0, f32::max)
    }

    #[test]
    fn speed_one_changes_nothing() {
        let input = sine(RATE);
        assert_eq!(run(&mut Nudge::new(), &input, |_, _| {}), input);
    }

    #[test]
    fn the_length_follows_the_speed_and_nothing_clicks() {
        let input = sine(RATE);
        for speed in [0.99f32, 0.997, 1.004, 1.01] {
            let mut n = Nudge::new();
            n.set(speed);
            let out = run(&mut n, &input, |_, _| {});
            let expect = RATE as f64 / f64::from(speed);
            assert!((out.len() as f64 / 2.0 - expect).abs() < 3.0, "{speed}: {}", out.len() / 2);
            assert!(largest_step(&out) < 0.031, "{speed}: {}", largest_step(&out));
        }
    }

    #[test]
    fn back_at_one_the_samples_are_the_originals_again() {
        let input = sine(RATE);
        for speed in [0.99f32, 1.01, 1.0003] {
            let mut n = Nudge::new();
            let out = run(&mut n, &input, |i, n| match i {
                5 => n.set(speed),
                20 => n.set(1.0),
                _ => {}
            });
            assert_eq!(out[out.len() - 2_000..], input[input.len() - 2_000..], "{speed}");
            assert!(largest_step(&out) < 0.031, "{speed}: {}", largest_step(&out));
        }
    }

    #[test]
    fn the_speed_is_kept_within_bounds() {
        let mut n = Nudge::new();
        for (asked, got) in [(2.0, 1.01), (0.0, 0.99), (f32::NAN, 1.0), (1.005, f64::from(1.005f32))] {
            n.set(asked);
            assert_eq!(n.target(), got);
        }
    }

    #[test]
    fn tiny_chunks_and_an_empty_end_lose_nothing() {
        let input = sine(500);
        let mut n = Nudge::new();
        n.set(1.01);
        let mut out = Vec::new();
        for frame in input.chunks(2) {
            let from = out.len();
            out.extend_from_slice(frame);
            n.process(&mut out, from, false);
        }
        let from = out.len();
        n.process(&mut out, from, true);
        assert!((out.len() as f64 / 2.0 - 500.0 / 1.01).abs() < 3.0, "{}", out.len() / 2);
    }
}
