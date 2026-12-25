//! Playback logic above the audio engine: the queue, mixes and prefetching.

pub mod analyzer;
pub mod autoplay;
pub mod eq_settings;
pub mod listen;
pub mod mix;
pub mod player;
pub mod prefetch;
pub mod queue;
pub mod sleep;
pub mod state;

pub use analyzer::Analyzer;
pub use autoplay::{AUTOPLAY_AHEAD, AUTOPLAY_TIMEOUT, Autoplay, AutoplayRequest};
pub use eq_settings::{EqOutput, EqPreset, EqSettings, OutputCorrection, ProfileRef};
pub use listen::Listen;
pub use mix::{Cursor, CursorUpdate, Feed, MixChip, MixPage, MixSession, MorePage, MoreRequest};
pub use player::{EndPreview, EventSink, Gate, Player, PlayerEvent, Snapshot, Spot, UserAction};
pub use prefetch::{OpenError, Opened, StreamProvider};
pub use queue::{Origin, Pass, Queue, QueueContext, QueueItem, QueueParts, Repeat};
pub use sleep::{
    EndDecision, SleepAction, SleepKind, SleepRequest, SleepTimer, SleepView,
};
pub use state::{Chip, PlaySource, PlaybackState, QueueEntry, QueueView, Status};
