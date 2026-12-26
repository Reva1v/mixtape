//! A guest's estimate of the common time, from pings with four timestamps: `t1` the guest sends,
//! `t2` the host receives, `t3` the host sends, `t4` the guest receives. All in milliseconds;
//! `t1`, `t4` on the guest's clock, `t2`, `t3` on the host's.

use std::collections::VecDeque;

/// Samples kept, the last four minutes; the one with the smallest round trip is used.
pub const KEPT_SAMPLES: usize = 24;
/// Until this many samples, pings go every [`QUICK_PING_MS`].
pub const QUICK_SAMPLES: usize = 3;
pub const QUICK_PING_MS: u64 = 1_000;
/// Also how a guest shows the host that his link lives ([`crate::SILENCE_MS`]).
pub const PING_MS: u64 = 10_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Estimate {
    /// Host's clock minus guest's clock.
    pub offset_ms: i64,
    /// The offset is wrong by at most this much: half of the round trip.
    pub error_ms: u64,
    pub rtt_ms: u64,
}

#[derive(Debug, Clone, Default)]
pub struct ClockFilter {
    /// `(t1, estimate)`, oldest first.
    samples: VecDeque<(u64, Estimate)>,
    last_ping: Option<u64>,
    /// Pings sent before this moment took another path.
    since: u64,
}

impl ClockFilter {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Forgets everything, after a change of network or of relay and direct path.
    pub fn reset(&mut self, now_ms: u64) {
        self.samples.clear();
        self.last_ping = None;
        self.since = now_ms;
    }

    /// Whether to send a ping now.
    #[must_use]
    pub fn ping_due(&self, now_ms: u64) -> bool {
        now_ms >= self.ping_due_at()
    }

    /// The guest's time of the next ping.
    #[must_use]
    pub fn ping_due_at(&self) -> u64 {
        let every = if self.samples.len() < QUICK_SAMPLES {
            QUICK_PING_MS
        } else {
            PING_MS
        };
        self.last_ping
            .map_or(self.since, |sent| sent.saturating_add(every))
    }

    pub fn ping_sent(&mut self, now_ms: u64) {
        self.last_ping = Some(now_ms);
    }

    /// Adds the answer to a ping. `false` when it is dropped: impossible timestamps, a ping from
    /// before the last [`reset`](Self::reset), or one already counted.
    pub fn add(&mut self, t1: u64, t2: u64, t3: u64, t4: u64) -> bool {
        let (Some(total), Some(held)) = (t4.checked_sub(t1), t3.checked_sub(t2)) else {
            return false;
        };
        let Some(rtt_ms) = total.checked_sub(held) else {
            return false;
        };
        if t1 < self.since || self.samples.iter().any(|(sent, _)| *sent == t1) {
            return false;
        }
        let offset = (i128::from(t2) - i128::from(t1) + i128::from(t3) - i128::from(t4)) / 2;
        let Ok(offset_ms) = i64::try_from(offset) else {
            return false;
        };
        if self.samples.len() == KEPT_SAMPLES {
            self.samples.pop_front();
        }
        let estimate = Estimate {
            offset_ms,
            error_ms: rtt_ms.div_ceil(2),
            rtt_ms,
        };
        self.samples.push_back((t1, estimate));
        true
    }

    /// The sample with the smallest round trip; of equal ones the newest.
    #[must_use]
    pub fn estimate(&self) -> Option<Estimate> {
        self.samples
            .iter()
            .rev()
            .map(|(_, e)| *e)
            .min_by_key(|e| e.rtt_ms)
    }

    /// The common time at the guest's `local_ms`.
    #[must_use]
    pub fn to_host(&self, local_ms: u64) -> Option<u64> {
        self.estimate()
            .map(|e| local_ms.saturating_add_signed(e.offset_ms))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A ping at guest time `t1`, the host `offset` ahead, `up`/`down` one-way delays.
    fn ping(f: &mut ClockFilter, t1: u64, offset: i64, up: u64, down: u64) -> bool {
        let t2 = (t1 + up).saturating_add_signed(offset);
        f.add(t1, t2, t2 + 2, t1 + up + 2 + down)
    }

    #[test]
    fn symmetric_delays_give_the_exact_offset() {
        for offset in [0, 5_000, -5_000] {
            let mut f = ClockFilter::new();
            assert!(ping(&mut f, 10_000, offset, 40, 40));
            let e = f.estimate().unwrap();
            assert_eq!(
                e,
                Estimate {
                    offset_ms: offset,
                    error_ms: 40,
                    rtt_ms: 80
                }
            );
            assert_eq!(
                f.to_host(20_000),
                Some(20_000u64.saturating_add_signed(offset))
            );
        }
    }

    #[test]
    fn unequal_delays_stay_within_the_error_bound() {
        let mut f = ClockFilter::new();
        assert!(ping(&mut f, 0, 1_000, 10, 191));
        let e = f.estimate().unwrap();
        assert_eq!(e.rtt_ms, 201);
        assert_eq!(e.error_ms, 101, "half, rounded up");
        assert!((e.offset_ms - 1_000).unsigned_abs() <= e.error_ms);
    }

    #[test]
    fn the_smallest_round_trip_wins() {
        let mut f = ClockFilter::new();
        ping(&mut f, 0, 100, 50, 50);
        ping(&mut f, 1_000, 200, 10, 10);
        ping(&mut f, 2_000, 300, 90, 90);
        assert_eq!(f.estimate().unwrap().offset_ms, 200);
        // Of equal round trips the newest.
        ping(&mut f, 3_000, 400, 10, 10);
        assert_eq!(f.estimate().unwrap().offset_ms, 400);
    }

    #[test]
    fn only_the_newest_samples_are_kept() {
        let mut f = ClockFilter::new();
        ping(&mut f, 0, 111, 1, 1);
        for i in 1..KEPT_SAMPLES as u64 {
            ping(&mut f, i * 1_000, 222, 50, 50);
        }
        assert_eq!(
            f.estimate().unwrap().offset_ms,
            111,
            "the last that fits: the best one still there"
        );
        ping(&mut f, KEPT_SAMPLES as u64 * 1_000, 222, 50, 50);
        assert_eq!(f.estimate().unwrap().offset_ms, 222, "one more pushes it out");
    }

    #[test]
    fn impossible_answers_are_dropped() {
        let mut f = ClockFilter::new();
        assert!(!f.add(100, 0, 0, 99), "back before it left");
        assert!(!f.add(0, 50, 49, 100), "sent before it arrived");
        assert!(!f.add(0, 0, 101, 100), "held longer than the whole trip");
        assert!(!f.add(0, u64::MAX, u64::MAX, 0), "offset out of range");
        assert_eq!(f.estimate(), None);
        assert_eq!(f.to_host(5), None);
        assert!(f.add(0, 0, 100, 100), "a round trip of zero is possible");
        assert!(!f.add(0, 0, 100, 100), "the same ping twice");
    }

    #[test]
    fn three_quick_pings_then_every_thirty_seconds() {
        let mut f = ClockFilter::new();
        assert!(f.ping_due(0));
        for i in 0..3u64 {
            let at = i * QUICK_PING_MS;
            assert!(f.ping_due(at), "{i}");
            f.ping_sent(at);
            assert!(!f.ping_due(at + QUICK_PING_MS - 1));
            ping(&mut f, at, 0, 20, 20);
        }
        assert_eq!(f.ping_due_at(), 2_000 + PING_MS);
        assert!(!f.ping_due(2_000 + PING_MS - 1));
        assert!(f.ping_due(2_000 + PING_MS));
    }

    #[test]
    fn a_lost_answer_keeps_the_pings_quick() {
        let mut f = ClockFilter::new();
        f.ping_sent(0);
        f.ping_sent(1_000);
        f.ping_sent(2_000);
        assert_eq!(f.ping_due_at(), 3_000, "three sent, none answered");
    }

    #[test]
    fn reset_starts_over_and_refuses_late_answers() {
        let mut f = ClockFilter::new();
        for i in 0..4u64 {
            f.ping_sent(i * 1_000);
            ping(&mut f, i * 1_000, 500, 20, 20);
        }
        f.reset(10_000);
        assert_eq!(f.estimate(), None);
        assert!(f.ping_due(10_000));
        assert!(!ping(&mut f, 9_999, 500, 20, 20), "sent over the old path");
        assert!(ping(&mut f, 10_000, 700, 80, 80));
        assert_eq!(f.estimate().unwrap().offset_ms, 700);
        f.ping_sent(10_000);
        assert_eq!(f.ping_due_at(), 11_000);
    }
}
