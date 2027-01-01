//! A guest's correction rules (specs/024): up to [`NUDGE_UP_TO_MS`] away he is brought back by a
//! slight change of speed ([`Follow::speed`]), which nobody hears; only further away by a jump,
//! which is a break in the sound.
//!
//! The caller owns the player and the plans:
//! - it keeps the newest plan ([`plan::accept`](crate::plan::accept));
//! - when it loads an item itself (joining, a skip, a track picked), it asks [`Follow::start`]
//!   for the position;
//! - otherwise it calls [`Follow::step`] a few times a second with the position heard of the
//!   plan's item, or `None` while that item is not audible (loading, stalled, not there yet);
//! - when the player moves on to the next item by itself (gapless), `step` sees the plan's item
//!   change and goes on from there;
//! - after each of them it plays at [`Follow::speed`].
//!
//! All times are the guest's monotonic milliseconds; `offset_ms` turns them into common time
//! ([`Estimate::offset_ms`](crate::clock::Estimate::offset_ms)). A difference is positive when
//! the guest is ahead.

use crate::plan::Plan;
use std::collections::VecDeque;

/// Playback before the first check after a start or a jump.
pub const SETTLE_MS: u64 = 1_000;
/// The furthest a guest is brought back without a jump. A command that moves the plan by less is
/// not followed by a jump either: it is a hiccup of the host, not somebody's seek.
pub const NUDGE_UP_TO_MS: u64 = 1_500;
/// The speed changes above this difference, and is back to normal below [`NUDGE_OFF_MS`].
pub const NUDGE_ON_MS: u64 = 80;
pub const NUDGE_OFF_MS: u64 = 30;
/// The largest change of speed: a sixth of a semitone.
pub const MAX_NUDGE: f32 = 0.01;
/// A difference is taken back over this long, when the largest change allows it.
const NUDGE_OVER_MS: f32 = 15_000.0;
/// Samples the speed is judged by.
const NUDGE_SAMPLES: usize = 3;
/// A guest within this is in sync; on a pause and on going on from one he is placed above it.
pub const SETTLE_JUMP_ABOVE_MS: u64 = 250;
pub const SAMPLE_EVERY_MS: u64 = 1_000;
pub const MEDIAN_OF: usize = 5;
/// Between two corrections inside a track; twice as long after each, up to
/// [`MAX_JUMP_SPACING_MS`]: one who cannot keep up is not chased from silence to silence.
pub const JUMP_SPACING_MS: u64 = 10_000;
pub const MAX_JUMP_SPACING_MS: u64 = 160_000;
/// Corrections that did not help before the guest is left alone.
pub const MAX_FAILED: u8 = 3;
/// The longest start delay believed.
pub const MAX_START_DELAY_MS: u64 = 5_000;
/// The same for a jump: a longer one waited for the network, which says nothing of the next.
pub const MAX_JUMP_DELAY_MS: u64 = 500;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Correction {
    Nothing,
    /// Play the plan's item from this position.
    JumpTo(u64),
    /// «Без точной синхронизации»: corrections did not help, no more of them.
    MarkUnsynced,
}

/// Why the player was last told where to be.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Launch {
    /// The caller loads an item.
    Load,
    /// Somebody's seek, or a track border too far away.
    Command,
    Correction,
}

#[derive(Debug, Clone, Copy)]
enum Phase {
    Paused {
        placed: bool,
    },
    /// Waiting for [`SETTLE_MS`] of playback; `launch` holds the delay allowed for.
    Settling {
        launch: Option<(Launch, u64)>,
        since: Option<u64>,
    },
    Steady {
        sampled_at: u64,
    },
}

/// How a guest is brought back. What music bears is little: a change of speed is heard as a change of pitch.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Tuning {
    /// As [`NUDGE_UP_TO_MS`]: further away is a jump.
    pub nudge_up_to_ms: u64,
    /// As [`MAX_NUDGE`].
    pub max_nudge: f32,
    /// A difference is taken back over this long, when [`max_nudge`](Self::max_nudge) allows it.
    pub nudge_over_ms: f32,
    /// As [`MAX_JUMP_DELAY_MS`].
    pub max_jump_delay_ms: u64,
}

impl Tuning {
    pub const MUSIC: Self = Self {
        nudge_up_to_ms: NUDGE_UP_TO_MS,
        max_nudge: MAX_NUDGE,
        nudge_over_ms: NUDGE_OVER_MS,
        max_jump_delay_ms: MAX_JUMP_DELAY_MS,
    };
}

impl Default for Tuning {
    fn default() -> Self {
        Self::MUSIC
    }
}

#[derive(Debug, Clone)]
pub struct Follow {
    tuning: Tuning,
    plan: Option<Plan>,
    phase: Phase,
    window: VecDeque<i64>,
    difference: Option<i64>,
    jumped_at: Option<u64>,
    /// Corrections made in this track.
    corrections: u32,
    failed: u8,
    unsynced: bool,
    load_delay: Option<u64>,
    seek_delay: Option<u64>,
    speed: f32,
}

impl Default for Follow {
    fn default() -> Self {
        Self {
            tuning: Tuning::MUSIC,
            plan: None,
            phase: Phase::Settling {
                launch: None,
                since: None,
            },
            window: VecDeque::new(),
            difference: None,
            jumped_at: None,
            corrections: 0,
            failed: 0,
            unsynced: false,
            load_delay: None,
            seek_delay: None,
            speed: 1.0,
        }
    }
}

impl Follow {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// With other rules than those of music.
    #[must_use]
    pub fn with(tuning: Tuning) -> Self {
        Self { tuning, ..Self::default() }
    }

    /// The caller is about to load `plan`'s item: returns the position to load it at.
    pub fn start(&mut self, now_ms: u64, plan: &Plan, offset_ms: i64) -> u64 {
        self.launch(now_ms, plan, offset_ms, Launch::Load)
    }

    /// The caller is about to play `plan`'s item, loaded already, on from a pause: returns the
    /// position to play it from.
    pub fn resume(&mut self, now_ms: u64, plan: &Plan, offset_ms: i64) -> u64 {
        self.launch(now_ms, plan, offset_ms, Launch::Command)
    }

    fn launch(&mut self, now_ms: u64, plan: &Plan, offset_ms: i64, kind: Launch) -> u64 {
        if self.plan.as_ref().is_none_or(|old| old.item != plan.item) {
            self.corrections = 0;
        }
        self.plan = Some(plan.clone());
        self.forget();
        // A new load is a new chance.
        self.failed = 0;
        self.unsynced = false;
        if !plan.playing {
            self.phase = Phase::Paused { placed: true };
            return plan.anchor_pos_ms;
        }
        let delay = match kind {
            Launch::Load => self.start_delay_ms(),
            Launch::Command | Launch::Correction => self.jump_delay_ms(),
        };
        self.phase = Phase::Settling {
            launch: Some((kind, delay)),
            since: None,
        };
        plan.position(now_ms.saturating_add_signed(offset_ms))
            .saturating_add(delay)
    }

    /// `measured_ms` is the position heard of `plan.item`, `None` while it is not audible.
    pub fn step(
        &mut self,
        now_ms: u64,
        measured_ms: Option<u64>,
        plan: &Plan,
        offset_ms: i64,
    ) -> Correction {
        let common = now_ms.saturating_add_signed(offset_ms);
        let expected = plan.position(common);
        let measured = measured_ms.map(|m| difference(m, expected));
        let fresh = if plan.playing {
            Phase::Settling {
                launch: None,
                since: None,
            }
        } else {
            Phase::Paused { placed: false }
        };
        match self.plan.replace(plan.clone()) {
            None => self.phase = fresh,
            Some(old) if old.item != plan.item => {
                let left = measured.or(self.difference);
                self.corrections = 0;
                self.forget();
                self.phase = fresh;
                if plan.playing
                    && !self.unsynced
                    && left.is_some_and(|d| d.unsigned_abs() > self.tuning.nudge_up_to_ms)
                {
                    return self.jump(now_ms, expected, Launch::Command);
                }
            }
            Some(old)
                if old.playing != plan.playing
                    || old.position(common).abs_diff(expected) > self.tuning.nudge_up_to_ms =>
            {
                // Somebody paused, resumed or moved.
                self.forget();
                self.failed = 0;
                self.unsynced = false;
                self.phase = fresh;
                // A guest who is silent just now is moved too, not left loading the old place.
                if plan.playing && measured.is_none_or(|d| d.unsigned_abs() > SETTLE_JUMP_ABOVE_MS)
                {
                    return self.jump(now_ms, expected, Launch::Command);
                }
            }
            Some(old) => {
                // What was measured against the old place says nothing of the new one.
                if old.position(common).abs_diff(expected) > NUDGE_ON_MS {
                    self.window.clear();
                }
            }
        }

        if !plan.playing {
            if let (Phase::Paused { placed: false }, Some(d)) = (self.phase, measured) {
                self.phase = Phase::Paused { placed: true };
                if d.unsigned_abs() > SETTLE_JUMP_ABOVE_MS {
                    return Correction::JumpTo(plan.anchor_pos_ms);
                }
            }
            return Correction::Nothing;
        }

        let Some(d) = measured else {
            // Silent: measure anew once it is back.
            self.window.clear();
            self.speed = 1.0;
            self.phase = match self.phase {
                Phase::Settling { launch, .. } => Phase::Settling {
                    launch,
                    since: None,
                },
                _ => Phase::Settling {
                    launch: None,
                    since: None,
                },
            };
            return Correction::Nothing;
        };
        match self.phase {
            Phase::Paused { .. } => {
                self.phase = Phase::Settling {
                    launch: None,
                    since: Some(now_ms),
                };
                Correction::Nothing
            }
            Phase::Settling {
                launch,
                since: None,
            } => {
                self.phase = Phase::Settling {
                    launch,
                    since: Some(now_ms),
                };
                Correction::Nothing
            }
            Phase::Settling {
                launch,
                since: Some(since),
            } => {
                if now_ms.saturating_sub(since) < SETTLE_MS {
                    return Correction::Nothing;
                }
                self.first_check(now_ms, d, expected, launch)
            }
            Phase::Steady { sampled_at } => {
                if now_ms.saturating_sub(sampled_at) < SAMPLE_EVERY_MS {
                    return Correction::Nothing;
                }
                self.sample(now_ms, d, expected)
            }
        }
    }

    /// After a change of network: corrections start over.
    pub fn reset(&mut self) {
        self.forget();
        self.failed = 0;
        self.unsynced = false;
        self.jumped_at = None;
        self.corrections = 0;
        if !matches!(self.phase, Phase::Paused { .. }) {
            self.phase = Phase::Settling {
                launch: None,
                since: None,
            };
        }
    }

    #[must_use]
    pub fn is_unsynced(&self) -> bool {
        self.unsynced
    }

    /// How fast to play now: 1, or up to [`Tuning::max_nudge`] away from it.
    #[must_use]
    pub fn speed(&self) -> f32 {
        self.speed
    }

    /// Chooses the speed for a difference; positive is ahead, so slower.
    fn nudge(&mut self, d: i64) {
        let away = d.unsigned_abs();
        let limit = if self.speed == 1.0 { NUDGE_ON_MS } else { NUDGE_OFF_MS };
        if away <= limit {
            self.speed = 1.0;
            return;
        }
        let by = (away as f32 / self.tuning.nudge_over_ms).min(self.tuning.max_nudge);
        self.speed = if d > 0 { 1.0 - by } else { 1.0 + by };
    }

    /// The latest difference (median), for the guest's status.
    #[must_use]
    pub fn difference_ms(&self) -> Option<i64> {
        self.difference
    }

    /// The learned delay between asking for a load and hearing it.
    #[must_use]
    pub fn start_delay_ms(&self) -> u64 {
        self.load_delay.unwrap_or(0)
    }

    /// The learned delay between asking for a jump and hearing it.
    #[must_use]
    pub fn jump_delay_ms(&self) -> u64 {
        self.seek_delay.unwrap_or(0)
    }

    fn forget(&mut self) {
        self.window.clear();
        self.difference = None;
        self.speed = 1.0;
    }

    fn first_check(
        &mut self,
        now_ms: u64,
        d: i64,
        expected: u64,
        launch: Option<(Launch, u64)>,
    ) -> Correction {
        if let Some((kind, allowed)) = launch {
            self.learn(kind, allowed, d);
        }
        self.phase = Phase::Steady { sampled_at: now_ms };
        self.window.clear();
        self.window.push_back(d);
        self.difference = Some(d);
        self.nudge(d);
        if d.unsigned_abs() <= self.tuning.nudge_up_to_ms {
            self.failed = 0;
            self.unsynced = false;
            return Correction::Nothing;
        }
        match launch {
            Some((Launch::Correction, _)) => {
                self.failed = self.failed.saturating_add(1);
                if self.failed >= MAX_FAILED && !self.unsynced {
                    self.unsynced = true;
                    return Correction::MarkUnsynced;
                }
                Correction::Nothing
            }
            _ if self.unsynced => Correction::Nothing,
            // Back from a stall: not more often than any correction inside a track.
            None if !self.may_jump(now_ms) => Correction::Nothing,
            _ => self.jump(now_ms, expected, Launch::Correction),
        }
    }

    fn sample(&mut self, now_ms: u64, d: i64, expected: u64) -> Correction {
        self.phase = Phase::Steady { sampled_at: now_ms };
        if self.window.len() == MEDIAN_OF {
            self.window.pop_front();
        }
        self.window.push_back(d);
        let Some(median) = median(&self.window) else {
            return Correction::Nothing;
        };
        self.difference = Some(median);
        if self.window.len() >= NUDGE_SAMPLES {
            self.nudge(median);
        }
        if self.window.len() < MEDIAN_OF {
            return Correction::Nothing;
        }
        if median.unsigned_abs() <= self.tuning.nudge_up_to_ms {
            self.failed = 0;
            self.unsynced = false;
        } else if !self.unsynced && self.may_jump(now_ms) {
            return self.jump(now_ms, expected, Launch::Correction);
        }
        Correction::Nothing
    }

    fn may_jump(&self, now_ms: u64) -> bool {
        let spacing = JUMP_SPACING_MS
            .saturating_mul(1 << self.corrections.saturating_sub(1).min(8))
            .min(MAX_JUMP_SPACING_MS);
        self.jumped_at.is_none_or(|at| now_ms.saturating_sub(at) >= spacing)
    }

    fn jump(&mut self, now_ms: u64, expected: u64, kind: Launch) -> Correction {
        let delay = self.jump_delay_ms();
        self.forget();
        self.jumped_at = Some(now_ms);
        if kind == Launch::Correction {
            self.corrections = self.corrections.saturating_add(1);
        }
        self.phase = Phase::Settling {
            launch: Some((kind, delay)),
            since: None,
        };
        Correction::JumpTo(expected.saturating_add(delay))
    }

    /// `allowed` was added to the position and `d` came out: the real delay is the difference
    /// of the two. The first value is taken as is, later ones are averaged in by half.
    fn learn(&mut self, kind: Launch, allowed: u64, d: i64) {
        if d.unsigned_abs() > MAX_START_DELAY_MS {
            return;
        }
        let real = allowed
            .saturating_add_signed(d.saturating_neg())
            .min(MAX_START_DELAY_MS);
        if kind != Launch::Load && real > self.tuning.max_jump_delay_ms {
            return;
        }
        let slot = match kind {
            Launch::Load => &mut self.load_delay,
            Launch::Command | Launch::Correction => &mut self.seek_delay,
        };
        *slot = Some(slot.map_or(real, |usual| u64::midpoint(usual, real)));
    }
}

fn difference(measured: u64, expected: u64) -> i64 {
    let d = i128::from(measured) - i128::from(expected);
    i64::try_from(d).unwrap_or(if d < 0 { i64::MIN } else { i64::MAX })
}

fn median(window: &VecDeque<i64>) -> Option<i64> {
    let mut sorted: Vec<i64> = window.iter().copied().collect();
    sorted.sort_unstable();
    sorted.get(sorted.len() / 2).copied()
}

#[cfg(test)]
#[path = "follow_tests.rs"]
mod tests;
