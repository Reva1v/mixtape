//! The owner machine by the table of data-model.md (T015, T038).

use super::Action::*;
use super::MusicAfterStandalone as After;
use super::Owner::*;
use super::{Action, Event, Owner};

const ALL: [Owner; 6] = [Off, Idle, Playing, Parked, Standalone, Legacy];

fn events() -> Vec<Event> {
    let mut v = vec![
        Event::Enable {
            app_link: true,
            mixtape_seen: false,
        },
        Event::Enable {
            app_link: false,
            mixtape_seen: true,
        },
        Event::Enable {
            app_link: false,
            mixtape_seen: false,
        },
        Event::Play {
            mixtape_running: false,
        },
        Event::Play {
            mixtape_running: true,
        },
        Event::PausedLong,
        Event::Claim,
        Event::LinkLost,
        Event::MixtapeGone,
        Event::Disable,
    ];
    for after in [After::Pause, After::Play, After::Keep] {
        for has_state in [true, false] {
            v.push(Event::Bye { after, has_state });
        }
    }
    v
}

#[test]
fn enable_picks_standalone_legacy_or_idle() {
    assert_eq!(
        Off.on(Event::Enable {
            app_link: true,
            mixtape_seen: true
        }),
        (Standalone, vec![])
    );
    assert_eq!(
        Off.on(Event::Enable {
            app_link: false,
            mixtape_seen: true
        }),
        (Legacy, vec![LegacyCard])
    );
    assert_eq!(
        Off.on(Event::Enable {
            app_link: false,
            mixtape_seen: false
        }),
        (Idle, vec![OpenSession, ServicesOn])
    );
}

#[test]
fn play_starts_the_engine_unless_mixtape_runs() {
    for from in [Idle, Parked, Playing] {
        assert_eq!(
            from.on(Event::Play {
                mixtape_running: false
            }),
            (Playing, vec![Engine]),
            "{from:?}"
        );
    }
    for from in [Idle, Parked] {
        assert_eq!(
            from.on(Event::Play {
                mixtape_running: true
            }),
            (Legacy, vec![ServicesOff, LegacyCard])
        );
    }
}

#[test]
fn a_minute_of_pause_parks() {
    assert_eq!(Playing.on(Event::PausedLong), (Parked, vec![Park]));
    for from in [Off, Idle, Parked, Standalone, Legacy] {
        assert_eq!(from.on(Event::PausedLong), (from, vec![]));
    }
}

#[test]
fn claim_hands_out_with_the_services_off_first() {
    for from in [Idle, Playing, Parked] {
        let (to, actions) = from.on(Event::Claim);
        assert_eq!(to, Standalone);
        let off = actions
            .iter()
            .position(|a| *a == ServicesOff)
            .expect("services off");
        let out = actions
            .iter()
            .position(|a| *a == HandOut)
            .expect("hand out");
        assert!(
            off < out,
            "T038: peer and Discord stop before the hand-off: {actions:?}"
        );
        assert!(!actions.contains(&Engine));
    }
}

#[test]
fn bye_follows_music_after_standalone() {
    let bye = |after, has_state| Standalone.on(Event::Bye { after, has_state });
    assert_eq!(
        bye(After::Pause, true),
        (Parked, vec![OpenSession, ServicesOn, HandoffCard])
    );
    assert_eq!(
        bye(After::Play, true),
        (
            Playing,
            vec![OpenSession, ServicesOn, HandIn { play: true }, HandoffCard]
        )
    );
    assert_eq!(
        bye(After::Keep, true),
        (Idle, vec![OpenSession, ServicesOn])
    );
    for after in [After::Pause, After::Play, After::Keep] {
        assert_eq!(
            bye(after, false),
            (Idle, vec![OpenSession, ServicesOn]),
            "nothing to take: {after:?}"
        );
    }
}

#[test]
fn a_broken_link_parks_without_sound() {
    let (to, actions) = Standalone.on(Event::LinkLost);
    assert_eq!(to, Parked);
    assert!(!actions.contains(&Engine) && !actions.iter().any(|a| matches!(a, HandIn { .. })));
}

#[test]
fn legacy_ends_when_mixtape_goes() {
    assert_eq!(
        Legacy.on(Event::MixtapeGone),
        (Idle, vec![OpenSession, ServicesOn])
    );
    for from in [Off, Idle, Playing, Parked, Standalone] {
        assert_eq!(from.on(Event::MixtapeGone).0, from);
    }
}

#[test]
fn disable_tears_down_from_anywhere() {
    for from in ALL {
        let (to, actions) = from.on(Event::Disable);
        assert_eq!(to, Off);
        assert_eq!(actions, if from == Off { vec![] } else { vec![Teardown] });
    }
}

/// The ban of data-model.md: in `Standalone` and `Legacy` no event starts the engine, and
/// only `Disable` / `Bye` / `LinkLost` / `MixtapeGone` lead out of them.
#[test]
fn no_engine_in_standalone_or_legacy() {
    for from in [Standalone, Legacy] {
        assert!(!from.may_play());
        for ev in events() {
            let (to, actions) = from.on(ev);
            if to == from || !to.may_play() {
                assert!(!actions.contains(&Engine), "{from:?} + {ev:?}: {actions:?}");
                assert!(
                    !actions.iter().any(|a| matches!(a, HandIn { .. })),
                    "{from:?} + {ev:?}"
                );
            }
        }
    }
    assert!(Idle.may_play() && Playing.may_play() && Parked.may_play() && !Off.may_play());
}

/// Every action that makes sound comes with a state that may play.
#[test]
fn every_transition_keeps_the_ban() {
    for from in ALL {
        for ev in events() {
            let (to, actions) = from.on(ev);
            let sound = actions
                .iter()
                .any(|a| matches!(a, Action::Engine | Action::HandIn { .. }));
            if sound {
                assert!(to.may_play(), "{from:?} + {ev:?} → {to:?}");
            }
        }
    }
}
