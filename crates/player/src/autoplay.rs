//! Autoplay after the queue ends (spec 013): when a finite queue (an album, a playlist, one
//! search result) is about to run out, a radio from its last track is fetched and appended, so
//! the music does not just stop.
//!
//! This file only decides and remembers; the player gathers the [`Facts`] under its own lock and
//! the shell does the fetch (`mixtape_sync::radio_mix::after_queue`). One request goes out per
//! queue (plus at most one retry after a network failure): the phase is the guard, and the
//! generation tells a page for an older queue from the current one.

use crate::mix::next_generation;
use crate::queue::Repeat;
use mixtape_core::TrackId;
use std::time::Duration;

/// Ask for the radio when this many items or fewer are left after the current one: one whole
/// track of slack for the fetch and for opening the successor's stream.
pub const AUTOPLAY_AHEAD: usize = 1;

/// The shell gives up on a fetch after this long; the player then ends as it would have.
pub const AUTOPLAY_TIMEOUT: Duration = Duration::from_secs(20);

/// What the shell is asked to fetch: the radio of `seed`, for the queue of `generation`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AutoplayRequest {
    pub seed: TrackId,
    pub generation: u64,
}

/// What the decision reads, filled by the player under its lock.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Facts {
    /// The queue is a mix already (`QueueContext::Mix`, or a `MixSession` runs): it never ends.
    pub is_mix: bool,
    pub repeat: Repeat,
    /// Playing, Buffering or Loading: nothing is fetched for a queue nobody listens to (a
    /// restored paused queue waits for Play).
    pub active: bool,
    /// Items after the current one, in play order.
    pub remaining: usize,
    /// The last item in play order: the seed.
    pub last: Option<TrackId>,
    /// That last item is a live broadcast (spec 014): it has no end to continue from, and
    /// is no seed for a radio.
    pub last_live: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Phase {
    /// Nothing asked yet.
    Idle,
    /// The radio of `seed` is being fetched.
    Loading { seed: TrackId },
    /// The page was appended; the mix feeds itself from here.
    Active,
    /// The fetch gave nothing. `retry`: a network failure that one more try may cure.
    Failed { retry: bool },
    /// The owner cleared the queue or removed the mix part: not again for this queue.
    Dismissed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Autoplay {
    /// Off by default: a host that never calls `set_enabled(true)` (Droplet Island) sees no change.
    enabled: bool,
    phase: Phase,
    generation: u64,
    /// The queue ran out while the fetch was on its way: the player waits in `Loading` for it.
    waiting: bool,
    /// The one retry of this queue was used.
    retried: bool,
}

impl Default for Autoplay {
    fn default() -> Self {
        Self {
            enabled: false,
            phase: Phase::Idle,
            generation: next_generation(),
            waiting: false,
            retried: false,
        }
    }
}

impl Autoplay {
    pub fn set_enabled(&mut self, on: bool) {
        self.enabled = on;
    }

    pub fn phase(&self) -> &Phase {
        &self.phase
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// The queue was replaced: forget everything about the old one. The new generation makes a
    /// page that is still on its way for the old queue stale.
    pub fn reset(&mut self) {
        self.phase = Phase::Idle;
        self.generation = next_generation();
        self.waiting = false;
        self.retried = false;
    }

    /// Everything but the phase: setting on, a finite queue, nothing repeating, someone
    /// listening, a last item that ends, at most [`AUTOPLAY_AHEAD`] items to go.
    fn wanted(&self, f: &Facts) -> bool {
        self.enabled
            && !f.is_mix
            && f.repeat == Repeat::Off
            && f.active
            && f.remaining <= AUTOPLAY_AHEAD
            && f.last.is_some()
            && !f.last_live
    }

    /// Whether a radio should be asked for now.
    pub fn due(&self, f: &Facts) -> bool {
        self.phase == Phase::Idle && self.wanted(f)
    }

    /// Takes the decision: when [`due`](Self::due), moves to `Loading` and returns the request.
    /// Asking again while it loads (a second `Started`, an edit, a repeat toggle) gives `None`.
    pub fn begin(&mut self, f: &Facts) -> Option<AutoplayRequest> {
        if !self.due(f) {
            return None;
        }
        let seed = f.last.clone()?;
        self.phase = Phase::Loading { seed: seed.clone() };
        Some(AutoplayRequest {
            seed,
            generation: self.generation,
        })
    }

    /// The seed of the request in flight.
    pub fn seed(&self) -> Option<&TrackId> {
        match &self.phase {
            Phase::Loading { seed } => Some(seed),
            _ => None,
        }
    }

    /// A page for `generation` is wanted: it is the request in flight, not an old one.
    pub fn accepts(&self, generation: u64) -> bool {
        matches!(self.phase, Phase::Loading { .. }) && generation == self.generation
    }

    /// The page was appended.
    pub fn appended(&mut self) {
        self.phase = Phase::Active;
    }

    /// The fetch gave nothing (`network`: because the connection was down). `false` for a stale
    /// answer, which changes nothing. A network failure may be retried once.
    pub fn failed(&mut self, generation: u64, network: bool) -> bool {
        if !self.accepts(generation) {
            return false;
        }
        self.phase = Phase::Failed {
            retry: network && !self.retried,
        };
        true
    }

    /// The network is back: asks again, once per queue, if the failure was a network one and
    /// autoplay is still wanted.
    pub fn retry(&mut self, f: &Facts) -> Option<AutoplayRequest> {
        if self.phase != (Phase::Failed { retry: true }) || !self.wanted(f) {
            return None;
        }
        let seed = f.last.clone()?;
        self.retried = true;
        self.phase = Phase::Loading { seed: seed.clone() };
        Some(AutoplayRequest {
            seed,
            generation: self.generation,
        })
    }

    /// The owner cleared the queue or took the mix part out: no autoplay for this queue.
    pub fn dismiss(&mut self) {
        self.phase = Phase::Dismissed;
        self.waiting = false;
    }

    /// The queue ran out. While the radio is loading the player waits for it (returns `true`);
    /// in any other phase there is nothing to wait for.
    pub fn ran_out(&mut self) -> bool {
        let loading = matches!(self.phase, Phase::Loading { .. });
        if loading {
            self.waiting = true;
        }
        loading
    }

    /// Whether the player is waiting at the end; clears the flag.
    pub fn take_waiting(&mut self) -> bool {
        std::mem::take(&mut self.waiting)
    }

    /// Something else started playing: whatever was waited for no longer matters.
    pub fn clear_waiting(&mut self) {
        self.waiting = false;
    }

    pub fn is_waiting(&self) -> bool {
        self.waiting
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tid(s: &str) -> TrackId {
        TrackId(s.into())
    }

    /// A finished-soon album: playing, repeat off, one item left.
    fn facts() -> Facts {
        Facts {
            is_mix: false,
            repeat: Repeat::Off,
            active: true,
            remaining: 1,
            last: Some(tid("t5")),
            last_live: false,
        }
    }

    fn on() -> Autoplay {
        let mut a = Autoplay::default();
        a.set_enabled(true);
        a
    }

    #[test]
    fn it_is_off_until_a_host_turns_it_on() {
        assert!(!Autoplay::default().due(&facts()));
        assert!(on().due(&facts()));
    }

    #[test]
    fn due_truth_table() {
        let a = on();
        let cases: Vec<(&str, Facts, bool)> = vec![
            ("baseline", facts(), true),
            (
                "mix context or session",
                Facts {
                    is_mix: true,
                    ..facts()
                },
                false,
            ),
            (
                "repeat all",
                Facts {
                    repeat: Repeat::All,
                    ..facts()
                },
                false,
            ),
            (
                "repeat one",
                Facts {
                    repeat: Repeat::One,
                    ..facts()
                },
                false,
            ),
            (
                "paused or idle",
                Facts {
                    active: false,
                    ..facts()
                },
                false,
            ),
            (
                "last track itself",
                Facts {
                    remaining: 0,
                    ..facts()
                },
                true,
            ),
            (
                "two left",
                Facts {
                    remaining: 2,
                    ..facts()
                },
                false,
            ),
            (
                "many left",
                Facts {
                    remaining: 40,
                    ..facts()
                },
                false,
            ),
            (
                "the last item is a live broadcast",
                Facts {
                    last_live: true,
                    ..facts()
                },
                false,
            ),
            (
                "a live broadcast as the only item left",
                Facts {
                    remaining: 0,
                    last_live: true,
                    ..facts()
                },
                false,
            ),
            (
                "empty queue",
                Facts {
                    remaining: 0,
                    last: None,
                    ..facts()
                },
                false,
            ),
        ];
        for (what, f, want) in cases {
            assert_eq!(a.due(&f), want, "{what}");
        }
    }

    #[test]
    fn only_the_idle_phase_is_due() {
        let f = facts();
        for (phase, want) in [
            (Phase::Idle, true),
            (Phase::Loading { seed: tid("t5") }, false),
            (Phase::Active, false),
            (Phase::Failed { retry: false }, false),
            (Phase::Failed { retry: true }, false),
            (Phase::Dismissed, false),
        ] {
            let mut a = on();
            a.phase = phase.clone();
            assert_eq!(a.due(&f), want, "{phase:?}");
        }
    }

    #[test]
    fn begin_asks_for_the_last_track_once() {
        let mut a = on();
        let req = a.begin(&facts()).expect("due");
        assert_eq!(
            req,
            AutoplayRequest {
                seed: tid("t5"),
                generation: a.generation()
            }
        );
        assert_eq!(a.phase(), &Phase::Loading { seed: tid("t5") });
        assert_eq!(a.seed(), Some(&tid("t5")));
        assert_eq!(
            a.begin(&facts()),
            None,
            "a second trigger is no second request"
        );
    }

    #[test]
    fn begin_does_nothing_when_not_due() {
        let mut a = on();
        assert_eq!(
            a.begin(&Facts {
                remaining: 2,
                ..facts()
            }),
            None
        );
        assert_eq!(a.phase(), &Phase::Idle);
        assert_eq!(a.seed(), None);
    }

    #[test]
    fn reset_makes_the_old_page_stale() {
        let mut a = on();
        let old = a.begin(&facts()).unwrap();
        assert!(a.accepts(old.generation));
        a.reset();
        assert_ne!(a.generation(), old.generation);
        assert!(!a.accepts(old.generation));
        assert_eq!(a.phase(), &Phase::Idle);
        // Even the old generation of the same phase is not taken: the new queue asks afresh.
        let new = a.begin(&facts()).unwrap();
        assert!(!a.accepts(old.generation));
        assert!(a.accepts(new.generation));
    }

    #[test]
    fn reset_keeps_the_setting_and_forgets_waiting_and_the_retry() {
        let mut a = on();
        let r = a.begin(&facts()).unwrap();
        a.ran_out();
        a.failed(r.generation, true);
        a.retry(&facts()).unwrap();
        a.ran_out();
        a.reset();
        assert!(!a.is_waiting());
        assert!(a.due(&facts()), "still enabled");
        // The retry is per queue: a new queue gets its own.
        let r = a.begin(&facts()).unwrap();
        a.failed(r.generation, true);
        assert!(a.retry(&facts()).is_some());
    }

    #[test]
    fn a_network_failure_is_retried_once_then_never() {
        let mut a = on();
        let r = a.begin(&facts()).unwrap();
        assert!(a.failed(r.generation, true));
        assert_eq!(a.phase(), &Phase::Failed { retry: true });
        let again = a.retry(&facts()).expect("one retry");
        assert_eq!(again, r, "same queue, same seed, same generation");
        assert_eq!(a.phase(), &Phase::Loading { seed: tid("t5") });
        assert!(a.failed(again.generation, true));
        assert_eq!(a.phase(), &Phase::Failed { retry: false });
        assert_eq!(a.retry(&facts()), None);
    }

    #[test]
    fn another_failure_is_not_retried() {
        let mut a = on();
        let r = a.begin(&facts()).unwrap();
        assert!(a.failed(r.generation, false));
        assert_eq!(a.phase(), &Phase::Failed { retry: false });
        assert_eq!(a.retry(&facts()), None);
    }

    #[test]
    fn a_retry_needs_autoplay_to_be_wanted_still() {
        let mut a = on();
        let r = a.begin(&facts()).unwrap();
        a.failed(r.generation, true);
        // The album was switched to repeat all meanwhile, or paused.
        assert_eq!(
            a.retry(&Facts {
                repeat: Repeat::All,
                ..facts()
            }),
            None
        );
        assert_eq!(
            a.retry(&Facts {
                active: false,
                ..facts()
            }),
            None
        );
        assert_eq!(a.phase(), &Phase::Failed { retry: true }, "kept for later");
        assert!(a.retry(&facts()).is_some());
    }

    #[test]
    fn a_retry_only_follows_a_retryable_failure() {
        let mut a = on();
        assert_eq!(a.retry(&facts()), None, "nothing failed");
        a.begin(&facts()).unwrap();
        assert_eq!(a.retry(&facts()), None, "still loading");
    }

    #[test]
    fn a_stale_answer_changes_nothing() {
        let mut a = on();
        let r = a.begin(&facts()).unwrap();
        assert!(!a.failed(r.generation + 1, true));
        assert_eq!(a.phase(), &Phase::Loading { seed: tid("t5") });
        a.reset();
        assert!(!a.failed(r.generation, true), "the old queue's answer");
        assert_eq!(a.phase(), &Phase::Idle);
        // Not in flight at all.
        assert!(!a.failed(a.generation(), true));
    }

    #[test]
    fn appended_ends_the_request() {
        let mut a = on();
        let r = a.begin(&facts()).unwrap();
        a.appended();
        assert_eq!(a.phase(), &Phase::Active);
        assert!(
            !a.accepts(r.generation),
            "a second page for the same request is not wanted"
        );
        assert!(!a.due(&facts()));
    }

    #[test]
    fn dismiss_stops_everything_until_reset() {
        let mut a = on();
        let r = a.begin(&facts()).unwrap();
        a.ran_out();
        a.dismiss();
        assert_eq!(a.phase(), &Phase::Dismissed);
        assert!(!a.is_waiting());
        assert!(!a.accepts(r.generation), "a late page is dropped");
        assert!(!a.due(&facts()));
        a.reset();
        assert!(a.due(&facts()));
    }

    #[test]
    fn ran_out_waits_only_while_loading() {
        let mut a = on();
        assert!(!a.ran_out(), "idle");
        assert!(!a.is_waiting());
        let r = a.begin(&facts()).unwrap();
        assert!(a.ran_out());
        assert!(a.is_waiting());
        a.failed(r.generation, false);
        assert!(!a.ran_out(), "failed");
        let mut b = on();
        b.phase = Phase::Active;
        assert!(!b.ran_out(), "active");
        b.phase = Phase::Dismissed;
        assert!(!b.ran_out(), "dismissed");
    }

    #[test]
    fn take_waiting_gives_true_once() {
        let mut a = on();
        a.begin(&facts()).unwrap();
        a.ran_out();
        assert!(a.take_waiting());
        assert!(!a.take_waiting());
    }

    #[test]
    fn clear_waiting_drops_the_flag() {
        let mut a = on();
        a.begin(&facts()).unwrap();
        a.ran_out();
        a.clear_waiting();
        assert!(!a.take_waiting());
    }

    #[test]
    fn turning_it_off_stops_new_requests_only() {
        let mut a = on();
        a.set_enabled(false);
        assert_eq!(a.begin(&facts()), None);
        a.set_enabled(true);
        assert!(a.begin(&facts()).is_some());
        a.set_enabled(false);
        assert!(a.seed().is_some(), "a request in flight is not recalled");
    }
}
