//! What a room needs of the player. The app implements it over the real one, tests over a
//! simulated one.

use crate::wire::TrackInfo;
use mixtape_core::TrackId;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Playing {
    /// Nothing loaded, or the queue ended.
    #[default]
    Idle,
    /// An item is being opened.
    Loading,
    /// The sound ran dry; it goes on by itself.
    Stalled,
    Playing,
    Paused,
    /// The item cannot be played here.
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Spot {
    pub item: Option<u64>,
    pub state: Playing,
    pub pos_ms: u64,
    /// 0 when unknown.
    pub duration_ms: u64,
    /// The position is from sound that was played, not from what was asked for.
    pub heard: bool,
    pub live: bool,
}

/// The host's player: the room's source of truth. Commands act at once or are ignored.
pub trait HostDeck {
    fn spot(&self) -> Spot;
    /// The current item and those after it, at most
    /// [`MAX_ITEMS_PER_MESSAGE`](crate::wire::MAX_ITEMS_PER_MESSAGE).
    fn queue(&self) -> Vec<(u64, TrackInfo)>;
    /// Every item of the queue, also those beyond [`queue`](Self::queue).
    fn all_items(&self) -> std::collections::HashSet<u64>;
    fn play(&self);
    fn pause(&self);
    fn seek(&self, ms: u64);
    fn next(&self);
    fn jump(&self, item: u64);
    fn remove(&self, item: u64);
    /// Puts the item after `after`, or right after the current one.
    fn place(&self, item: u64, after: Option<u64>);
    /// Adds the tracks and returns their items.
    fn add(&self, tracks: Vec<TrackInfo>, next: bool) -> Vec<u64>;
}

/// A guest's player, moved by the room only.
pub trait GuestDeck {
    fn spot(&self) -> Spot;
    /// The queue of the room; the playing item goes on when it is still there.
    fn set_queue(&self, items: Vec<(u64, TrackInfo)>);
    /// `false` when there is no such item.
    fn load(&self, item: u64, ms: u64, play: bool) -> bool;
    fn play(&self);
    fn pause(&self);
    fn seek(&self, ms: u64);
    /// Plays slightly faster or slower, 1 being as it is.
    fn set_speed(&self, speed: f32);
    fn describe(&self, tracks: &[TrackId]) -> Vec<TrackInfo>;
}

/// Something worth a short message on the screen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Note {
    /// Somebody wants to come in.
    Knock(String),
    Joined(String),
    Left(String),
    Paused(String),
    Resumed(String),
    Moved(String),
    Skipped(String),
    Picked(String),
    Added(String, usize),
    /// A guest asked for what only the host may do.
    HostOnly,
    /// Not possible in a room.
    NotHere,
    /// The host's queue is full.
    QueueFull,
}
