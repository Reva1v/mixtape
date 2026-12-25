//! The common place: what plays, where, and at what common time. The common time is the host's
//! monotonic clock since the room opened, in milliseconds.

use mixtape_core::TrackId;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Plan {
    /// Grows when the host returns; cancels everything before.
    pub epoch: u64,
    pub revision: u64,
    /// The queue item.
    pub item: u64,
    /// The source id every member plays (FR-016).
    pub track: TrackId,
    pub anchor_pos_ms: u64,
    /// Common time of `anchor_pos_ms`.
    pub anchor_at: u64,
    pub playing: bool,
}

impl Plan {
    /// Where the track should be at common time `t`; never below zero.
    #[must_use]
    pub fn position(&self, t: u64) -> u64 {
        if !self.playing {
            self.anchor_pos_ms
        } else if t >= self.anchor_at {
            self.anchor_pos_ms.saturating_add(t - self.anchor_at)
        } else {
            self.anchor_pos_ms.saturating_sub(self.anchor_at - t)
        }
    }

    /// Whether this plan takes the place of `current`: a newer epoch or revision, or the same
    /// ones measured no earlier (the host repeats its plan every 10 seconds).
    #[must_use]
    pub fn replaces(&self, current: &Plan) -> bool {
        let new = (self.epoch, self.revision);
        let old = (current.epoch, current.revision);
        new > old || (new == old && self.anchor_at >= current.anchor_at)
    }
}

/// Keeps the newest plan: `false` when `new` is old and was dropped.
pub fn accept(current: &mut Option<Plan>, new: Plan) -> bool {
    if current.as_ref().is_some_and(|c| !new.replaces(c)) {
        return false;
    }
    *current = Some(new);
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plan(epoch: u64, revision: u64, anchor_at: u64) -> Plan {
        Plan {
            epoch,
            revision,
            item: 1,
            track: TrackId::new("abc"),
            anchor_pos_ms: 5_000,
            anchor_at,
            playing: true,
        }
    }

    #[test]
    fn position_runs_from_the_anchor() {
        let p = plan(1, 1, 10_000);
        assert_eq!(p.position(10_000), 5_000);
        assert_eq!(p.position(12_500), 7_500);
        assert_eq!(p.position(9_000), 4_000);
        assert_eq!(p.position(0), 0, "clamped below zero");
    }

    #[test]
    fn extreme_values_saturate() {
        let p = Plan {
            anchor_pos_ms: u64::MAX,
            anchor_at: 0,
            ..plan(1, 1, 0)
        };
        assert_eq!(p.position(u64::MAX), u64::MAX);
        let p = Plan {
            anchor_pos_ms: 0,
            anchor_at: u64::MAX,
            ..plan(1, 1, 0)
        };
        assert_eq!(p.position(0), 0);
    }

    #[test]
    fn a_paused_plan_stands_still() {
        let p = Plan {
            playing: false,
            ..plan(1, 1, 10_000)
        };
        for t in [0, 10_000, 99_999] {
            assert_eq!(p.position(t), 5_000);
        }
    }

    #[test]
    fn old_epochs_and_revisions_are_dropped() {
        let current = plan(2, 5, 100);
        assert!(plan(3, 0, 0).replaces(&current));
        assert!(plan(2, 6, 0).replaces(&current));
        assert!(plan(2, 5, 101).replaces(&current));
        assert!(plan(2, 5, 100).replaces(&current));
        assert!(!plan(2, 5, 99).replaces(&current));
        assert!(!plan(2, 4, 500).replaces(&current));
        assert!(!plan(1, 99, 500).replaces(&current));
    }

    #[test]
    fn accept_keeps_the_newest() {
        let mut current = None;
        assert!(accept(&mut current, plan(1, 2, 0)));
        assert!(!accept(&mut current, plan(1, 1, 0)));
        assert_eq!(current, Some(plan(1, 2, 0)));
        assert!(accept(&mut current, plan(2, 0, 0)));
        assert_eq!(current, Some(plan(2, 0, 0)));
    }
}
