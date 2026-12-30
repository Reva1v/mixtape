//! Who plays mixtape's music (data-model.md, «Владелец воспроизведения»): a pure state machine,
//! no Tauri. The module feeds it events and carries out the actions it returns, in order.
//!
//! The one rule it guards: in `Standalone` and `Legacy` the island has no engine and starts
//! none (FR-008, FR-010) — [`Owner::may_play`] is false there and no event yields
//! [`Action::Engine`].

pub use crate::proto::After as MusicAfterStandalone;
use serde::Serialize;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Owner {
    /// The module is off.
    #[default]
    Off,
    /// On, nothing played yet: the session is open, no engine.
    Idle,
    /// The island's engine runs (playing, or paused for at most a minute).
    Playing,
    /// Paused for over a minute: the engine is let go, the last track stays on screen.
    Parked,
    /// The standalone mixtape plays and the channel is up.
    Standalone,
    /// An old mixtape (no channel, or it did not answer) runs: SMTC only.
    Legacy,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    /// The module was switched on: `app_link` when the `-app` pipe answered, `mixtape_seen`
    /// when mixtape's SMTC session or `mixtape.exe` is there without it.
    Enable { app_link: bool, mixtape_seen: bool },
    /// ▶, «Start mix» or a track from the window: `mixtape_running` is the check of
    /// `mixtape.exe` made before the engine starts.
    Play { mixtape_running: bool },
    /// A minute of pause.
    PausedLong,
    /// The standalone app asked for the playback.
    Claim,
    /// The standalone app quit with `bye`; `has_state` when it sent one.
    Bye {
        after: MusicAfterStandalone,
        has_state: bool,
    },
    /// The link to the standalone app broke without `bye`.
    LinkLost,
    /// The old mixtape is gone (its SMTC session vanished).
    MixtapeGone,
    /// The module was switched off.
    Disable,
}

/// What the module does on a transition, in this order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    /// Open the session (database, covers; no engine) if it is not open.
    OpenSession,
    /// Start the engine (or keep it).
    Engine,
    /// Let the engine go: snapshot saved, audio closed.
    Park,
    /// Phone server, mDNS, Discord and Last.fm on (by mixtape's own settings).
    ServicesOn,
    /// Discord cleared, phone server and mDNS closed: before the playback leaves.
    ServicesOff,
    /// Answer the claim: pause and `handoff` (then park after `ack`), or `idle` with nothing.
    HandOut,
    /// Take the standalone app's state: play on when `play`.
    HandIn { play: bool },
    /// Show «Mixtape играет сам — управление через систему».
    LegacyCard,
    /// Show the hand-off card (`liveMusicHandoffCard`).
    HandoffCard,
    /// Snapshot, park, the window closed, the session's services off.
    Teardown,
}

impl Owner {
    /// The island may start its engine (and so make sound).
    pub fn may_play(self) -> bool {
        matches!(self, Owner::Idle | Owner::Playing | Owner::Parked)
    }

    /// The island's own session serves the commands (otherwise SMTC and `cmd`).
    pub fn is_island(self) -> bool {
        self.may_play()
    }

    /// The next state and what to do on the way.
    pub fn on(self, ev: Event) -> (Owner, Vec<Action>) {
        use Action::*;
        use Owner::*;
        match (self, ev) {
            (_, Event::Disable) if self != Off => (Off, vec![Teardown]),
            (_, Event::Disable) => (Off, vec![]),

            (Off, Event::Enable { app_link: true, .. }) => (Standalone, vec![]),
            (
                Off,
                Event::Enable {
                    mixtape_seen: true, ..
                },
            ) => (Legacy, vec![LegacyCard]),
            (Off, Event::Enable { .. }) => (Idle, vec![OpenSession, ServicesOn]),
            (_, Event::Enable { .. }) => (self, vec![]),

            (
                Idle | Parked,
                Event::Play {
                    mixtape_running: true,
                },
            ) => (Legacy, vec![ServicesOff, LegacyCard]),
            (Idle | Parked | Playing, Event::Play { .. }) => (Playing, vec![Engine]),
            (Standalone | Legacy | Off, Event::Play { .. }) => (self, vec![]),

            (Playing, Event::PausedLong) => (Parked, vec![Park]),
            (_, Event::PausedLong) => (self, vec![]),

            (Idle | Playing | Parked, Event::Claim) => {
                (Standalone, vec![ServicesOff, HandOut, HandoffCard])
            }
            (_, Event::Claim) => (self, vec![]),

            (Standalone, Event::Bye { after, has_state }) => match (after, has_state) {
                (MusicAfterStandalone::Play, true) => (
                    Playing,
                    vec![OpenSession, ServicesOn, HandIn { play: true }, HandoffCard],
                ),
                (MusicAfterStandalone::Keep, _) | (_, false) => {
                    (Idle, vec![OpenSession, ServicesOn])
                }
                (MusicAfterStandalone::Pause, true) => {
                    (Parked, vec![OpenSession, ServicesOn, HandoffCard])
                }
            },
            (_, Event::Bye { .. }) => (self, vec![]),

            (Standalone, Event::LinkLost) => (Parked, vec![OpenSession, ServicesOn]),
            (_, Event::LinkLost) => (self, vec![]),

            (Legacy, Event::MixtapeGone) => (Idle, vec![OpenSession, ServicesOn]),
            (_, Event::MixtapeGone) => (self, vec![]),
        }
    }
}

#[cfg(test)]
#[path = "owner_tests.rs"]
mod tests;
