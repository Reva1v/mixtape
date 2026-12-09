//! The sleep timer's state machine: pure, on an injected clock (unix ms passed in), so the
//! logic is tested without time or audio. The player owns one [`SleepTimer`], a thread
//! ticks it ([`SleepTimer::tick`]) and applies the [`SleepAction`]s it answers.
//!
//! Two kinds: «after N minutes» fades the sound out over its last [`FADE_MS`] and then
//! pauses; «until end of track» lets the playing track end by itself (no crossfade, no
//! successor lined up) and then stops on the next queue item. Pause and Play by hand never
//! cancel a timer; it is not saved anywhere.

use mixtape_core::{AppError, AppResult, ErrorKind, tr};
use serde::{Deserialize, Serialize};
use std::time::Duration;
use ts_rs::TS;

/// Length of the fade before the pause (half the timer if it is shorter than a minute).
pub const FADE_MS: u64 = 30_000;
/// The longest custom timer, minutes.
pub const MAX_MINUTES: u32 = 720;
/// Past the deadline by more than this the PC slept through it: pause at once, no fade.
pub const LATE_MS: u64 = 5_000;
/// The timer thread wakes at least this often while a time-based timer runs.
pub const TICK_MAX: Duration = Duration::from_secs(1);
/// How fast the volume comes back when a running fade is cancelled or replaced.
pub const RESTORE_MS: u32 = 1_000;

/// What the user asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", tag = "kind")]
#[ts(export)]
pub enum SleepRequest {
    /// Pause after this many minutes (1 to [`MAX_MINUTES`]).
    After { minutes: u32 },
    /// Stop when the playing track ends.
    EndOfTrack,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum SleepKind {
    After,
    EndOfTrack,
}

/// The timer as the UI sees it (part of `PlaybackState`). It changes only when the timer is
/// armed, cancelled, starts fading or ends; the interface counts the time left itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct SleepView {
    pub kind: SleepKind,
    /// The minutes asked for ([`SleepKind::After`] only).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub minutes: Option<u32>,
    /// Unix ms when playback pauses ([`SleepKind::After`] only).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub deadline_ms: Option<u64>,
    /// Unix ms when the fade starts ([`SleepKind::After`] only).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub fade_start_ms: Option<u64>,
    /// The sound is fading out now.
    pub fading: bool,
}

/// What the player must do after a timer step.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SleepAction {
    /// Fade the sleep fader to silence over `ms` (the time left to the deadline).
    StartFade { ms: u32 },
    /// Play was pressed inside the fade window: the fader is back at full, fade again over
    /// the `ms` that are left.
    Refade { ms: u32 },
    /// A fade was cancelled or replaced: bring the fader back to full over [`RESTORE_MS`].
    Restore,
    /// The deadline came (the fade is done): pause. The timer is cleared.
    Pause,
    /// The deadline passed long ago (the PC slept): pause now, without a fade. Cleared.
    PauseNow,
    /// The deadline came while nothing played: the timer is just cleared.
    Clear,
}

/// What a natural end of a track means for the timer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EndDecision {
    /// Go on as usual.
    Continue,
    /// «Until end of track» fired: stop on the next queue item, paused at its start. The
    /// timer is cleared.
    StopOnNext,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Armed {
    request: SleepRequest,
    /// Unix ms; `None` for «end of track».
    deadline_ms: Option<u64>,
    fade_start_ms: Option<u64>,
    fading: bool,
}

/// At most one timer; arming replaces it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SleepTimer {
    armed: Option<Armed>,
}

fn invalid(msg: &'static str) -> AppError {
    AppError::new(ErrorKind::Invalid, msg)
}

impl SleepTimer {
    pub fn new() -> Self {
        Self::default()
    }

    /// Arms `req` at `now_ms` (unix ms), replacing any running timer. `has_track` says whether
    /// a track is loaded («end of track» needs one). A refused request leaves the running
    /// timer alone. The second value is [`SleepAction::Restore`] when the replaced timer was
    /// fading.
    pub fn arm(
        &mut self,
        req: SleepRequest,
        now_ms: u64,
        has_track: bool,
    ) -> AppResult<(SleepView, Option<SleepAction>)> {
        let next = match req {
            SleepRequest::After { minutes } => {
                if !(1..=MAX_MINUTES).contains(&minutes) {
                    return Err(invalid(tr(
                        "The timer is 1 to 720 minutes",
                        "Таймер — від 1 до 720 хвилин",
                        "Таймер — от 1 до 720 минут",
                    )));
                }
                let total = minutes as u64 * 60_000;
                let deadline = now_ms + total;
                Armed {
                    request: req,
                    deadline_ms: Some(deadline),
                    fade_start_ms: Some(deadline - FADE_MS.min(total / 2)),
                    fading: false,
                }
            }
            SleepRequest::EndOfTrack => {
                if !has_track {
                    return Err(invalid(tr(
                        "Nothing is playing",
                        "Нічого не відтворюється",
                        "Ничего не играет",
                    )));
                }
                Armed {
                    request: req,
                    deadline_ms: None,
                    fade_start_ms: None,
                    fading: false,
                }
            }
        };
        let restore = self.restore_action();
        self.armed = Some(next);
        Ok((Self::view_of(&next), restore))
    }

    /// Turns the timer off; [`SleepAction::Restore`] if it was fading.
    pub fn cancel(&mut self) -> Option<SleepAction> {
        let restore = self.restore_action();
        self.armed = None;
        restore
    }

    fn restore_action(&self) -> Option<SleepAction> {
        self.armed
            .filter(|a| a.fading)
            .map(|_| SleepAction::Restore)
    }

    pub fn is_armed(&self) -> bool {
        self.armed.is_some()
    }

    pub fn view(&self) -> Option<SleepView> {
        self.armed.as_ref().map(Self::view_of)
    }

    fn view_of(a: &Armed) -> SleepView {
        match a.request {
            SleepRequest::After { minutes } => SleepView {
                kind: SleepKind::After,
                minutes: Some(minutes),
                deadline_ms: a.deadline_ms,
                fade_start_ms: a.fade_start_ms,
                fading: a.fading,
            },
            SleepRequest::EndOfTrack => SleepView {
                kind: SleepKind::EndOfTrack,
                minutes: None,
                deadline_ms: None,
                fade_start_ms: None,
                fading: false,
            },
        }
    }

    /// One step at `now_ms`; `playing` says whether sound is (about to be) playing. Answers
    /// what to do, if anything:
    /// - at fade start, while playing: [`SleepAction::StartFade`] once (a timer that only
    ///   reaches the fade window while paused fades when playback resumes);
    /// - at the deadline: [`SleepAction::Pause`] while playing, [`SleepAction::PauseNow`] when
    ///   it is more than [`LATE_MS`] late, [`SleepAction::Clear`] while paused; the timer is
    ///   cleared in each case.
    pub fn tick(&mut self, now_ms: u64, playing: bool) -> Vec<SleepAction> {
        let Some(a) = &mut self.armed else {
            return Vec::new();
        };
        let (Some(deadline), Some(fade_start)) = (a.deadline_ms, a.fade_start_ms) else {
            return Vec::new();
        };
        if now_ms >= deadline {
            let late = now_ms - deadline > LATE_MS;
            self.armed = None;
            return vec![match (playing, late) {
                (false, _) => SleepAction::Clear,
                (true, true) => SleepAction::PauseNow,
                (true, false) => SleepAction::Pause,
            }];
        }
        if now_ms >= fade_start && !a.fading && playing {
            a.fading = true;
            return vec![SleepAction::StartFade {
                ms: (deadline - now_ms) as u32,
            }];
        }
        Vec::new()
    }

    /// Unix ms of the next moment the timer needs a [`SleepTimer::tick`]: the fade start while
    /// it is ahead, else the deadline. `None` when there is nothing to wait for (no timer, or
    /// «end of track», which only reacts to the track ending). The thread waits for the
    /// smaller of this and [`TICK_MAX`].
    pub fn next_wake(&self, now_ms: u64) -> Option<u64> {
        let a = self.armed.as_ref()?;
        let (deadline, fade_start) = (a.deadline_ms?, a.fade_start_ms?);
        Some(if !a.fading && now_ms < fade_start {
            fade_start
        } else {
            deadline
        })
    }

    /// How long the timer thread may sleep at `now_ms`: until [`SleepTimer::next_wake`], at
    /// most [`TICK_MAX`]; `None` (sleep until poked) when no tick is needed.
    pub fn wait(&self, now_ms: u64) -> Option<Duration> {
        self.next_wake(now_ms)
            .map(|at| Duration::from_millis(at.saturating_sub(now_ms)).min(TICK_MAX))
    }

    /// «Until end of track» is armed: no successor may be lined up (no gapless, crossfade or
    /// smart transition), so the track ends by itself.
    pub fn blocks_successor(&self) -> bool {
        self.armed
            .is_some_and(|a| a.request == SleepRequest::EndOfTrack)
    }

    /// A track ended: `completed` is a natural end (not a skip, stop or error), `is_current`
    /// says it was the track the player considers current. A natural end of the current track
    /// under «end of track» answers [`EndDecision::StopOnNext`] and clears the timer.
    pub fn on_track_end(&mut self, completed: bool, is_current: bool) -> EndDecision {
        if completed && is_current && self.blocks_successor() {
            self.armed = None;
            EndDecision::StopOnNext
        } else {
            EndDecision::Continue
        }
    }

    /// Play was pressed (the audio fader is back at full): inside the fade window answers
    /// [`SleepAction::Refade`] with the time that is left, and marks the timer as fading.
    pub fn on_play(&mut self, now_ms: u64) -> Option<SleepAction> {
        let a = self.armed.as_mut()?;
        let (deadline, fade_start) = (a.deadline_ms?, a.fade_start_ms?);
        if now_ms >= fade_start && now_ms < deadline {
            a.fading = true;
            Some(SleepAction::Refade {
                ms: (deadline - now_ms) as u32,
            })
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const T0: u64 = 1_800_000_000_000;
    const MIN: u64 = 60_000;

    fn armed(minutes: u32) -> SleepTimer {
        let mut t = SleepTimer::new();
        t.arm(SleepRequest::After { minutes }, T0, true).unwrap();
        t
    }

    fn after(minutes: u32) -> SleepRequest {
        SleepRequest::After { minutes }
    }

    #[test]
    fn each_preset_sets_deadline_and_fade_start() {
        for minutes in [15u32, 30, 45, 60] {
            let mut t = SleepTimer::new();
            let (view, restore) = t.arm(after(minutes), T0, true).unwrap();
            let deadline = T0 + minutes as u64 * MIN;
            assert_eq!(view.kind, SleepKind::After);
            assert_eq!(view.minutes, Some(minutes));
            assert_eq!(view.deadline_ms, Some(deadline));
            assert_eq!(view.fade_start_ms, Some(deadline - 30_000), "{minutes} min");
            assert!(!view.fading);
            assert_eq!(restore, None);
            assert_eq!(t.view(), Some(view));
        }
    }

    #[test]
    fn fifteen_minutes_fade_at_14_30_and_pause_at_15_00() {
        let mut t = armed(15);
        assert!(t.tick(T0 + 14 * MIN + 29_900, true).is_empty());
        assert_eq!(
            t.tick(T0 + 14 * MIN + 30_000, true),
            [SleepAction::StartFade { ms: 30_000 }]
        );
        assert_eq!(t.tick(T0 + 15 * MIN, true), [SleepAction::Pause]);
        assert_eq!(t.view(), None, "cleared after the pause");
    }

    #[test]
    fn custom_bounds_one_and_720_accepted_zero_and_721_refused() {
        for minutes in [1, 720] {
            assert!(
                SleepTimer::new().arm(after(minutes), T0, true).is_ok(),
                "{minutes}"
            );
        }
        for minutes in [0, 721, u32::MAX] {
            let mut t = armed(10);
            let before = t.view();
            let err = t.arm(after(minutes), T0, true).unwrap_err();
            assert_eq!(err.kind, ErrorKind::Invalid, "{minutes}");
            assert!(!err.message.is_empty());
            assert_eq!(
                t.view(),
                before,
                "a refused request keeps the running timer"
            );
        }
    }

    #[test]
    fn a_one_minute_timer_fades_over_30_seconds() {
        let mut t = SleepTimer::new();
        let (v, _) = t.arm(after(1), T0, true).unwrap();
        assert_eq!(v.fade_start_ms, Some(T0 + 30_000));
        assert_eq!(
            t.tick(T0 + 30_000, true),
            [SleepAction::StartFade { ms: 30_000 }]
        );
    }

    #[test]
    fn a_720_minute_timer_works_to_the_end() {
        let mut t = SleepTimer::new();
        let (v, _) = t.arm(after(720), T0, true).unwrap();
        assert_eq!(v.deadline_ms, Some(T0 + 720 * MIN));
        assert_eq!(t.tick(T0 + 720 * MIN, true), [SleepAction::Pause]);
    }

    #[test]
    fn end_of_track_needs_a_track() {
        let mut t = SleepTimer::new();
        let err = t.arm(SleepRequest::EndOfTrack, T0, false).unwrap_err();
        assert_eq!(err.kind, ErrorKind::Invalid);
        assert!(!t.is_armed());
        let (v, _) = t.arm(SleepRequest::EndOfTrack, T0, true).unwrap();
        assert_eq!(v.kind, SleepKind::EndOfTrack);
        assert_eq!(
            (v.minutes, v.deadline_ms, v.fade_start_ms, v.fading),
            (None, None, None, false)
        );
    }

    #[test]
    fn start_fade_comes_once() {
        let mut t = armed(15);
        let fade = T0 + 14 * MIN + 30_000;
        assert_eq!(t.tick(fade, true).len(), 1);
        assert!(t.tick(fade + 1_000, true).is_empty());
        assert!(t.tick(fade + 29_000, true).is_empty());
        assert!(t.view().unwrap().fading);
    }

    #[test]
    fn a_late_tick_inside_the_window_fades_over_the_time_left() {
        let mut t = armed(15);
        assert_eq!(
            t.tick(T0 + 14 * MIN + 40_000, true),
            [SleepAction::StartFade { ms: 20_000 }]
        );
    }

    #[test]
    fn paused_at_the_deadline_only_clears() {
        let mut t = armed(15);
        assert_eq!(t.tick(T0 + 15 * MIN, false), [SleepAction::Clear]);
        assert_eq!(t.view(), None);
        // And no fade starts while paused, early in the window or later.
        let mut t = armed(15);
        assert!(t.tick(T0 + 14 * MIN + 31_000, false).is_empty());
        assert!(!t.view().unwrap().fading);
    }

    #[test]
    fn manual_pause_keeps_the_timer_counting() {
        let mut t = armed(15);
        for step in [1, 5, 10, 14] {
            assert!(t.tick(T0 + step * MIN, false).is_empty());
            assert!(t.is_armed());
        }
        // Resumed in the fade window by anything other than `on_play`: it fades over the rest.
        assert_eq!(
            t.tick(T0 + 14 * MIN + 45_000, true),
            [SleepAction::StartFade { ms: 15_000 }]
        );
    }

    #[test]
    fn deadline_plus_four_seconds_pauses_with_a_fade_done() {
        let mut t = armed(15);
        assert_eq!(t.tick(T0 + 15 * MIN + 4_000, true), [SleepAction::Pause]);
        let mut t = armed(15);
        assert_eq!(t.tick(T0 + 15 * MIN + LATE_MS, true), [SleepAction::Pause]);
    }

    #[test]
    fn a_pc_that_slept_past_the_deadline_pauses_at_once() {
        let mut t = armed(15);
        assert_eq!(t.tick(T0 + 15 * MIN + 6_000, true), [SleepAction::PauseNow]);
        assert_eq!(t.view(), None);
        let mut t = armed(15);
        assert_eq!(
            t.tick(T0 + 15 * MIN + LATE_MS + 1, true),
            [SleepAction::PauseNow]
        );
        // Slept through the whole fade window and more: still one action, no fade first.
        let mut t = armed(15);
        assert_eq!(t.tick(T0 + 5 * 3_600_000, true), [SleepAction::PauseNow]);
        // Waking up paused: nothing to pause.
        let mut t = armed(15);
        assert_eq!(t.tick(T0 + 15 * MIN + 60_000, false), [SleepAction::Clear]);
    }

    #[test]
    fn cancel_restores_only_a_running_fade() {
        let mut t = armed(15);
        assert_eq!(
            t.cancel(),
            None,
            "before the fade there is nothing to restore"
        );
        assert!(!t.is_armed());
        assert_eq!(t.cancel(), None, "no timer: a no-op");

        let mut t = armed(15);
        t.tick(T0 + 14 * MIN + 30_000, true);
        assert_eq!(t.cancel(), Some(SleepAction::Restore));
        assert_eq!(t.view(), None);
        assert!(
            t.tick(T0 + 15 * MIN, true).is_empty(),
            "nothing fires after a cancel"
        );
    }

    #[test]
    fn replace_restores_only_a_running_fade_and_starts_over() {
        let mut t = armed(15);
        let (_, restore) = t.arm(after(30), T0 + 1_000, true).unwrap();
        assert_eq!(restore, None);

        let mut t = armed(15);
        t.tick(T0 + 14 * MIN + 30_000, true);
        let now = T0 + 14 * MIN + 40_000;
        let (view, restore) = t.arm(after(30), now, true).unwrap();
        assert_eq!(restore, Some(SleepAction::Restore));
        assert!(!view.fading);
        assert_eq!(view.deadline_ms, Some(now + 30 * MIN));
        // The new timer fades only at its own time.
        assert!(t.tick(now + 20 * MIN, true).is_empty());

        // End of track replaces a fading timer too.
        let mut t = armed(15);
        t.tick(T0 + 14 * MIN + 30_000, true);
        let (_, restore) = t
            .arm(SleepRequest::EndOfTrack, T0 + 14 * MIN + 31_000, true)
            .unwrap();
        assert_eq!(restore, Some(SleepAction::Restore));
        assert!(t.blocks_successor());
    }

    #[test]
    fn on_play_in_the_fade_window_fades_again_over_the_time_left() {
        let mut t = armed(15);
        assert_eq!(t.on_play(T0 + MIN), None, "before the window");
        assert!(!t.view().unwrap().fading);
        assert_eq!(
            t.on_play(T0 + 14 * MIN + 30_000),
            Some(SleepAction::Refade { ms: 30_000 })
        );
        assert!(t.view().unwrap().fading);
        // Paused by hand mid-fade and played again: from full over what is left.
        assert_eq!(
            t.on_play(T0 + 14 * MIN + 50_000),
            Some(SleepAction::Refade { ms: 10_000 })
        );
        assert_eq!(t.on_play(T0 + 15 * MIN), None, "at the deadline");
        assert_eq!(t.on_play(T0 + 15 * MIN + 1), None, "after it");
    }

    #[test]
    fn on_play_without_a_time_timer_does_nothing() {
        let mut t = SleepTimer::new();
        assert_eq!(t.on_play(T0), None);
        t.arm(SleepRequest::EndOfTrack, T0, true).unwrap();
        assert_eq!(t.on_play(T0 + 99 * MIN), None);
        assert!(t.is_armed());
    }

    #[test]
    fn only_end_of_track_blocks_a_successor() {
        let mut t = SleepTimer::new();
        assert!(!t.blocks_successor());
        t.arm(after(15), T0, true).unwrap();
        assert!(!t.blocks_successor());
        t.arm(SleepRequest::EndOfTrack, T0, true).unwrap();
        assert!(t.blocks_successor());
        t.cancel();
        assert!(!t.blocks_successor());
    }

    #[test]
    fn a_natural_end_of_the_current_track_stops_on_the_next() {
        let mut t = SleepTimer::new();
        t.arm(SleepRequest::EndOfTrack, T0, true).unwrap();
        assert_eq!(t.on_track_end(true, true), EndDecision::StopOnNext);
        assert_eq!(t.view(), None, "the timer is spent");
        assert_eq!(t.on_track_end(true, true), EndDecision::Continue);
    }

    #[test]
    fn a_skip_stop_error_or_foreign_end_keeps_it_armed() {
        for (completed, current) in [(false, true), (true, false), (false, false)] {
            let mut t = SleepTimer::new();
            t.arm(SleepRequest::EndOfTrack, T0, true).unwrap();
            assert_eq!(t.on_track_end(completed, current), EndDecision::Continue);
            assert!(t.is_armed(), "{completed} {current}");
        }
    }

    #[test]
    fn a_track_end_does_not_touch_a_time_timer_or_no_timer() {
        let mut t = armed(15);
        assert_eq!(t.on_track_end(true, true), EndDecision::Continue);
        assert!(t.is_armed());
        assert_eq!(
            SleepTimer::new().on_track_end(true, true),
            EndDecision::Continue
        );
    }

    #[test]
    fn end_of_track_ignores_ticks() {
        let mut t = SleepTimer::new();
        t.arm(SleepRequest::EndOfTrack, T0, true).unwrap();
        for hours in [0u64, 1, 12, 100] {
            assert!(t.tick(T0 + hours * 3_600_000, true).is_empty());
        }
        assert!(t.is_armed());
    }

    #[test]
    fn next_wake_is_never_later_than_fade_start_or_deadline() {
        let mut t = armed(15);
        let fade = T0 + 14 * MIN + 30_000;
        let deadline = T0 + 15 * MIN;
        assert_eq!(t.next_wake(T0), Some(fade));
        assert_eq!(t.next_wake(fade - 1), Some(fade));
        // From the fade start on, the deadline.
        assert_eq!(t.next_wake(fade), Some(deadline));
        t.tick(fade, true);
        assert_eq!(t.next_wake(fade + 1), Some(deadline));
        // Never past the deadline, at any moment of the run.
        for now in [T0, T0 + MIN, fade - 1, fade, deadline - 1] {
            assert!(t.next_wake(now).unwrap() <= deadline);
        }
        t.tick(deadline, true);
        assert_eq!(t.next_wake(deadline), None, "no timer, nothing to wait for");
    }

    #[test]
    fn next_wake_is_none_for_end_of_track_and_unarmed() {
        let mut t = SleepTimer::new();
        assert_eq!(t.next_wake(T0), None);
        assert_eq!(t.wait(T0), None);
        t.arm(SleepRequest::EndOfTrack, T0, true).unwrap();
        assert_eq!(t.next_wake(T0), None);
        assert_eq!(t.wait(T0), None, "no wake-ups at all");
    }

    #[test]
    fn wait_is_at_most_one_second_and_at_most_the_time_to_the_event() {
        let t = armed(15);
        assert_eq!(t.wait(T0), Some(TICK_MAX));
        let fade = T0 + 14 * MIN + 30_000;
        assert_eq!(t.wait(fade - 300), Some(Duration::from_millis(300)));
        assert_eq!(t.wait(fade + 5), Some(TICK_MAX));
        // Past the event already: wake at once.
        let mut t = armed(1);
        t.tick(T0 + 30_000, true);
        assert_eq!(t.wait(T0 + MIN + 10), Some(Duration::ZERO));
    }

    #[test]
    fn views_for_armed_fading_and_end_of_track() {
        let mut t = armed(30);
        let v = t.view().unwrap();
        assert_eq!(
            (v.kind, v.minutes, v.fading),
            (SleepKind::After, Some(30), false)
        );
        t.tick(T0 + 30 * MIN - 30_000, true);
        let v = t.view().unwrap();
        assert!(v.fading);
        assert_eq!(v.deadline_ms, Some(T0 + 30 * MIN));
        assert_eq!(v.fade_start_ms, Some(T0 + 30 * MIN - 30_000));
        t.arm(SleepRequest::EndOfTrack, T0, true).unwrap();
        let v = t.view().unwrap();
        assert_eq!(v.kind, SleepKind::EndOfTrack);
        assert!(!v.fading);
    }

    #[test]
    fn json_shapes_match_the_contract() {
        let req = |r: SleepRequest| serde_json::to_string(&r).unwrap();
        assert_eq!(req(after(45)), r#"{"kind":"after","minutes":45}"#);
        assert_eq!(req(SleepRequest::EndOfTrack), r#"{"kind":"endOfTrack"}"#);
        assert_eq!(
            serde_json::from_str::<SleepRequest>(r#"{"kind":"after","minutes":7}"#).unwrap(),
            after(7)
        );
        assert!(serde_json::from_str::<SleepRequest>(r#"{"kind":"after"}"#).is_err());

        let v = armed(15).view().unwrap();
        let json: serde_json::Value = serde_json::to_value(v).unwrap();
        assert_eq!(json["kind"], "after");
        assert_eq!(json["minutes"], 15);
        assert_eq!(json["deadlineMs"], T0 + 15 * MIN);
        assert_eq!(json["fadeStartMs"], T0 + 15 * MIN - 30_000);
        assert_eq!(json["fading"], false);
        let mut eot = SleepTimer::new();
        eot.arm(SleepRequest::EndOfTrack, T0, true).unwrap();
        let json = serde_json::to_string(&eot.view().unwrap()).unwrap();
        assert_eq!(json, r#"{"kind":"endOfTrack","fading":false}"#);
        let back: SleepView = serde_json::from_str(&json).unwrap();
        assert_eq!(Some(back), eot.view());
    }
}
