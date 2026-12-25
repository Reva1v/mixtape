//! How often a guest may ask: 5 requests a second, bursts of 10; above it they are dropped,
//! and a guest who keeps on is disconnected (design.md, section 5).

pub const REQUESTS_PER_SECOND: u64 = 5;
pub const BURST: u64 = 10;
/// Requests dropped before the bucket is full again that end the connection.
pub const DROPS_BEFORE_DISCONNECT: u32 = 20;

/// One request, in thousandths of a token; a millisecond refills [`REQUESTS_PER_SECOND`] of them.
const COST: u64 = 1_000;
const CAPACITY: u64 = BURST * COST;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    Allow,
    Drop,
    Disconnect,
}

/// A token bucket for one guest.
#[derive(Debug, Clone)]
pub struct TokenBucket {
    tokens: u64,
    last_ms: u64,
    dropped: u32,
}

impl TokenBucket {
    /// A full bucket.
    #[must_use]
    pub fn new(now_ms: u64) -> Self {
        Self {
            tokens: CAPACITY,
            last_ms: now_ms,
            dropped: 0,
        }
    }

    /// Takes one request at `now_ms`. After [`Verdict::Disconnect`] every answer is the same.
    pub fn take(&mut self, now_ms: u64) -> Verdict {
        if self.dropped >= DROPS_BEFORE_DISCONNECT {
            return Verdict::Disconnect;
        }
        // A time that goes backwards refills nothing.
        let elapsed = now_ms.saturating_sub(self.last_ms);
        self.last_ms = self.last_ms.max(now_ms);
        self.tokens = self
            .tokens
            .saturating_add(elapsed.saturating_mul(REQUESTS_PER_SECOND))
            .min(CAPACITY);
        if self.tokens == CAPACITY {
            self.dropped = 0;
        }
        if self.tokens >= COST {
            self.tokens -= COST;
            return Verdict::Allow;
        }
        self.dropped += 1;
        if self.dropped >= DROPS_BEFORE_DISCONNECT {
            Verdict::Disconnect
        } else {
            Verdict::Drop
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn allowed(bucket: &mut TokenBucket, now: u64, asks: u32) -> u32 {
        (0..asks)
            .filter(|_| bucket.take(now) == Verdict::Allow)
            .count() as u32
    }

    #[test]
    fn a_burst_of_ten_then_nothing() {
        let mut b = TokenBucket::new(1_000);
        assert_eq!(allowed(&mut b, 1_000, 10), 10);
        assert_eq!(b.take(1_000), Verdict::Drop);
    }

    #[test]
    fn one_more_every_200_ms() {
        let mut b = TokenBucket::new(0);
        assert_eq!(allowed(&mut b, 0, 10), 10);
        assert_eq!(b.take(199), Verdict::Drop);
        assert_eq!(b.take(200), Verdict::Allow);
        assert_eq!(b.take(200), Verdict::Drop);
    }

    #[test]
    fn five_a_second_is_never_dropped() {
        let mut b = TokenBucket::new(0);
        assert_eq!(allowed(&mut b, 0, 10), 10);
        for i in 1..=1_000u64 {
            assert_eq!(b.take(i * 200), Verdict::Allow, "{i}");
        }
    }

    #[test]
    fn the_refill_stops_at_the_burst() {
        let mut b = TokenBucket::new(0);
        assert_eq!(allowed(&mut b, u64::MAX, 100), 10);
    }

    #[test]
    fn time_going_backwards_gives_nothing() {
        let mut b = TokenBucket::new(10_000);
        assert_eq!(allowed(&mut b, 10_000, 10), 10);
        assert_eq!(b.take(0), Verdict::Drop);
        assert_eq!(
            b.take(10_000),
            Verdict::Drop,
            "the clock did not move forward"
        );
    }

    #[test]
    fn keeping_on_ends_the_connection() {
        let mut b = TokenBucket::new(0);
        assert_eq!(allowed(&mut b, 0, 10), 10);
        for i in 1..DROPS_BEFORE_DISCONNECT {
            assert_eq!(b.take(0), Verdict::Drop, "{i}");
        }
        assert_eq!(b.take(0), Verdict::Disconnect);
        assert_eq!(b.take(1_000_000), Verdict::Disconnect, "for good");
    }

    #[test]
    fn a_flood_is_cut_off_despite_the_refill() {
        let mut b = TokenBucket::new(0);
        // 100 requests a second.
        let cut = (0..1_000u64).find(|i| b.take(i * 10) == Verdict::Disconnect);
        assert!(cut.is_some_and(|i| i < 50), "{cut:?}");
    }

    #[test]
    fn a_full_bucket_forgives_earlier_drops() {
        let mut b = TokenBucket::new(0);
        for round in 0..10u64 {
            let now = round * 2_000;
            assert_eq!(allowed(&mut b, now, 10), 10);
            for _ in 0..DROPS_BEFORE_DISCONNECT - 1 {
                assert_eq!(b.take(now), Verdict::Drop, "round {round}");
            }
        }
    }
}
