//! When the island hears about the music: the rate of `status` and what makes the engine
//! `busy`. Pure rules; [`crate::core`] asks them.

use crate::owner::Owner;
use crate::proto::BusyWhy;
use crate::types::{MusicRepeat, MusicStatus};
use std::time::{Duration, Instant};

/// A status that only moved its position goes at most this often (the page moves it on).
pub const POSITION_EVERY: Duration = Duration::from_secs(1);
/// And nothing faster than 10 a second.
pub const MIN_GAP: Duration = Duration::from_millis(100);

/// What makes a status a different one, to be sent at once.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Key {
    owner: Owner,
    track: Option<(String, bool)>,
    playing: bool,
    volume: u32,
    shuffle: bool,
    repeat: MusicRepeat,
    signed_in: bool,
    can_start_mix: bool,
    last_track: Option<String>,
    app_track: Option<(String, bool)>,
}

impl Key {
    pub fn of(s: &MusicStatus) -> Self {
        Self {
            owner: s.owner,
            track: s.track.as_ref().map(|t| (t.id.clone(), t.liked)),
            playing: s.playing,
            volume: s.volume.to_bits(),
            shuffle: s.shuffle,
            repeat: s.repeat,
            signed_in: s.signed_in,
            can_start_mix: s.can_start_mix,
            last_track: s.last_track.as_ref().map(|t| t.id.clone()),
            app_track: s.app_track.as_ref().map(|t| (t.id.clone(), t.liked)),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Due {
    Send,
    /// Too soon after the last one: ask again after this long ([`Gate::retry`]).
    Later(Duration),
    Skip,
}

/// What was sent last.
#[derive(Debug, Default)]
pub struct Gate {
    last: Option<(Key, Instant)>,
    /// A `Later` is being waited for.
    waiting: bool,
}

impl Gate {
    /// `force`: after an action, so send it even if only the position moved.
    pub fn offer(&mut self, key: Key, force: bool, now: Instant) -> Due {
        if let Some((last, at)) = &self.last {
            let gap = now.saturating_duration_since(*at);
            if force || *last != key {
                if gap < MIN_GAP {
                    // One wait is enough: it looks at the status of that moment.
                    if std::mem::replace(&mut self.waiting, true) {
                        return Due::Skip;
                    }
                    return Due::Later(MIN_GAP - gap);
                }
            } else if gap < POSITION_EVERY {
                return Due::Skip;
            }
        }
        self.last = Some((key, now));
        Due::Send
    }

    /// The wait of a `Later` is over.
    pub fn retry(&mut self) {
        self.waiting = false;
    }
}

/// Busy while the engine plays (a pause under a minute counts: the owner is still `Playing`),
/// downloads tracks or waits for a sign-in: no update or restart then.
pub fn busy(owner: Owner, downloading: bool, signing_in: bool) -> Option<BusyWhy> {
    if owner == Owner::Playing {
        Some(BusyWhy::Playing)
    } else if downloading {
        Some(BusyWhy::Downloads)
    } else if signing_in {
        Some(BusyWhy::SignIn)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::owner::Event;

    fn key(playing: bool) -> Key {
        Key::of(&MusicStatus {
            playing,
            ..Default::default()
        })
    }

    #[test]
    fn a_change_goes_at_once_and_a_position_once_a_second() {
        let t0 = Instant::now();
        let at = |ms| t0 + Duration::from_millis(ms);
        let mut gate = Gate::default();
        assert_eq!(gate.offer(key(true), false, at(0)), Due::Send);
        assert_eq!(gate.offer(key(true), false, at(500)), Due::Skip);
        assert_eq!(gate.offer(key(true), false, at(999)), Due::Skip);
        assert_eq!(gate.offer(key(true), false, at(1000)), Due::Send);
        assert_eq!(
            gate.offer(key(false), false, at(1100)),
            Due::Send,
            "a pause"
        );
        assert_eq!(gate.offer(key(false), true, at(1250)), Due::Send, "a seek");
    }

    #[test]
    fn never_faster_than_ten_a_second_and_no_change_is_lost() {
        let t0 = Instant::now();
        let at = |ms| t0 + Duration::from_millis(ms);
        let mut gate = Gate::default();
        assert_eq!(gate.offer(key(true), false, at(0)), Due::Send);
        assert_eq!(
            gate.offer(key(false), false, at(30)),
            Due::Later(Duration::from_millis(70))
        );
        assert_eq!(gate.offer(key(true), true, at(60)), Due::Skip, "one wait");
        gate.retry();
        assert_eq!(gate.offer(key(false), true, at(100)), Due::Send);
        assert_eq!(
            gate.offer(key(false), true, at(199)),
            Due::Later(Duration::from_millis(1))
        );
    }

    #[test]
    fn what_the_key_sees() {
        let base = MusicStatus::default();
        let same = |change: &dyn Fn(&mut MusicStatus)| {
            let mut s = base.clone();
            change(&mut s);
            Key::of(&s) == Key::of(&base)
        };
        assert!(same(&|s| s.position_ms = 9));
        assert!(same(&|s| s.at_ms = 9));
        assert!(!same(&|s| s.volume = 0.5));
        assert!(!same(&|s| s.shuffle = true));
        assert!(!same(&|s| s.repeat = MusicRepeat::One));
        assert!(!same(&|s| s.signed_in = true));
        assert!(!same(&|s| s.can_start_mix = true));
    }

    #[test]
    fn busy_while_playing_downloading_or_signing_in() {
        assert_eq!(busy(Owner::Playing, false, false), Some(BusyWhy::Playing));
        assert_eq!(busy(Owner::Playing, true, true), Some(BusyWhy::Playing));
        for owner in [
            Owner::Off,
            Owner::Idle,
            Owner::Parked,
            Owner::Standalone,
            Owner::Legacy,
        ] {
            assert_eq!(busy(owner, false, false), None, "{owner:?}");
            assert_eq!(
                busy(owner, true, true),
                Some(BusyWhy::Downloads),
                "{owner:?}"
            );
            assert_eq!(busy(owner, false, true), Some(BusyWhy::SignIn), "{owner:?}");
        }
    }

    /// The minute of pause (59 s still busy, 60 s not) is the owner's `PausedLong`.
    #[test]
    fn the_engine_is_busy_until_the_pause_parks_it() {
        let (parked, _) = Owner::Playing.on(Event::PausedLong);
        assert_eq!(busy(Owner::Playing, false, false), Some(BusyWhy::Playing));
        assert_eq!(busy(parked, false, false), None);
        assert_eq!(crate::core::PARK_AFTER, Duration::from_secs(60));
    }
}
