//! Continue playback on the other device (specs 010): the payload of peer revision 2.
//!
//! The wire types of `contracts/protocol.md` that `wire::Msg` carries, their conversions to and
//! from the player's [`Snapshot`], the remembered state of the other device with the rule for
//! the "continue here?" hint, and [`drive`], the loop that runs a live connection.
//!
//! Everything but [`drive`] is pure (or touches only the settings table), so the apps' hosts
//! and the tests share one implementation.

use super::PeerError;
use super::exchange::Live;
use super::wire::{Msg, Stream};
use crate::radio_mix::MAX_SEEDS;
use mixtape_core::TrackId;
use mixtape_library::peer_store::{self, PeerTrack};
use mixtape_library::{Db, settings};
use mixtape_player::{MixSession, Origin, Queue, QueueContext, QueueParts, Repeat, Snapshot};
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{mpsc, oneshot};
use tokio::time::Instant;

/// Most queue items a state carries.
pub const MAX_ITEMS: usize = 1000;
/// Most items before the current one that fit in the window.
pub const BEFORE: usize = 200;
/// Longest text field (title, names, ids of albums and artists) in characters.
pub const MAX_TEXT: usize = 1000;
/// A quiet link is pinged after this long without a frame from the other side.
pub const PING_EVERY: Duration = Duration::from_secs(30);
/// A link with no frame for this long is dead.
pub const DEAD_AFTER: Duration = Duration::from_secs(75);
/// A transfer unanswered for this long failed.
pub const TRANSFER_TIMEOUT: Duration = Duration::from_secs(10);
/// How recent the other device's last activity must be for the hint.
pub const HINT_WINDOW: Duration = Duration::from_secs(12 * 60 * 60);
/// Outgoing states go at most this often; the newest of a burst wins.
pub const STATE_GAP: Duration = Duration::from_secs(1);
/// What a state says about "played ago" when the sender never played: older than any hint window.
pub const NEVER_PLAYED_MS: u64 = 7 * 24 * 60 * 60 * 1000;
/// The volume of a state restored with [`to_snapshot`]; the host puts its own volume back.
pub const DEFAULT_VOLUME: f32 = 0.8;
/// Longest wait for the writer to flush when a link ends cleanly.
const FLUSH: Duration = Duration::from_secs(2);

/// Payload version of [`PlayState`].
pub const STATE_VERSION: u32 = 1;

/// Whether the sender plays.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Status {
    Playing,
    Paused,
    /// No current item, or an error: nothing to resume at once.
    #[default]
    Stopped,
}

/// One queue entry on the wire: the track's names (so the other side can show it without
/// having it) and how it got into the queue.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CarryItem {
    pub track: PeerTrack,
    pub origin: Origin,
}

/// What a device plays: its queue (windowed to `MAX_ITEMS`), position and modes. Unknown
/// fields are ignored and missing ones take their defaults, so a later build can add to it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlayState {
    /// Payload version ([`STATE_VERSION`]).
    #[serde(default = "state_version")]
    pub v: u32,
    /// Changes with every new state: a random start per app run, then +1.
    #[serde(default)]
    pub stamp: u64,
    #[serde(default)]
    pub status: Status,
    /// Milliseconds since it last played (0 while playing); a duration, never a time.
    #[serde(default)]
    pub played_ago_ms: u64,
    #[serde(default)]
    pub items: Vec<CarryItem>,
    /// Index into `items`.
    #[serde(default)]
    pub current: Option<usize>,
    #[serde(default)]
    pub position_ms: u64,
    #[serde(default)]
    pub repeat: Repeat,
    #[serde(default)]
    pub shuffle: bool,
    /// Indices into `items` in the pre-shuffle order, a permutation, or `None`.
    #[serde(default)]
    pub original_order: Option<Vec<usize>>,
    #[serde(default)]
    pub context: QueueContext,
    #[serde(default)]
    pub mix: Option<MixSession>,
}

fn state_version() -> u32 {
    STATE_VERSION
}

impl Default for PlayState {
    /// Nothing playing: stopped, no items.
    fn default() -> Self {
        Self {
            v: STATE_VERSION,
            stamp: 0,
            status: Status::Stopped,
            played_ago_ms: 0,
            items: Vec::new(),
            current: None,
            position_ms: 0,
            repeat: Repeat::Off,
            shuffle: false,
            original_order: None,
            context: QueueContext::None,
            mix: None,
        }
    }
}

/// Why a receiver won't take a transfer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Refuse {
    /// Nothing in the queue it can play.
    Nothing,
    /// A transfer of its own is in flight, or one is being restored.
    Busy,
    /// The state failed validation.
    Invalid,
    /// Any other error, already in the receiver's language.
    Failed(String),
}

/// The answer to a transfer: `{ "ok": true }` or `{ "ok": false, "reason": Refuse }`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "TransferWire", into = "TransferWire")]
pub enum TransferResult {
    Ok,
    Refused(Refuse),
}

#[derive(Serialize, Deserialize)]
struct TransferWire {
    ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    reason: Option<Refuse>,
}

impl From<TransferWire> for TransferResult {
    fn from(w: TransferWire) -> Self {
        match (w.ok, w.reason) {
            (true, _) => Self::Ok,
            (false, Some(reason)) => Self::Refused(reason),
            // A refusal that says nothing about why is still a refusal.
            (false, None) => Self::Refused(Refuse::Failed(String::new())),
        }
    }
}

impl From<TransferResult> for TransferWire {
    fn from(r: TransferResult) -> Self {
        match r {
            TransferResult::Ok => Self {
                ok: true,
                reason: None,
            },
            TransferResult::Refused(reason) => Self {
                ok: false,
                reason: Some(reason),
            },
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Snapshot <-> PlayState
// ---------------------------------------------------------------------------------------------

/// The status a state carries for a player: the `playing` flag from `Player::carry_status`, and
/// whether the queue has a current item.
pub fn status_of(playing: bool, snapshot: &Snapshot) -> Status {
    match (snapshot.queue.current().is_some(), playing) {
        (false, _) => Status::Stopped,
        (true, true) => Status::Playing,
        (true, false) => Status::Paused,
    }
}

/// A state from the player's snapshot. The queue is windowed to [`MAX_ITEMS`] items, at most
/// [`BEFORE`] of them before the current one, and the pre-shuffle order is rebuilt for the
/// window. `tracks` gives the names of a track (an id it doesn't know becomes a bare
/// [`PeerTrack`] with just the id). Over-long texts are cut so the receiver's [`validate`]
/// accepts what a healthy sender made. Without a current item the status is `Stopped`.
pub fn from_snapshot(
    snapshot: &Snapshot,
    status: Status,
    played_ago: Option<Duration>,
    tracks: &dyn Fn(&TrackId) -> Option<PeerTrack>,
    stamp: u64,
) -> PlayState {
    let parts = snapshot.queue.to_parts();
    let n = parts.items.len();
    let start = parts.current.map_or(0, |c| c.saturating_sub(BEFORE));
    let end = n.min(start + MAX_ITEMS);
    let items = parts.items[start..end]
        .iter()
        .map(|(id, origin)| {
            let mut track = tracks(id).unwrap_or_else(|| bare(id));
            track.id = id.clone();
            CarryItem { track: clip(track), origin: *origin }
        })
        .collect();
    let status = if parts.current.is_none() { Status::Stopped } else { status };
    let played_ago_ms = match (status, played_ago) {
        (Status::Playing, _) => 0,
        (_, Some(d)) => u64::try_from(d.as_millis()).unwrap_or(u64::MAX),
        (_, None) => NEVER_PLAYED_MS,
    };
    PlayState {
        v: STATE_VERSION,
        stamp,
        status,
        played_ago_ms,
        items,
        current: parts.current.map(|c| c - start),
        position_ms: snapshot.position_ms,
        repeat: parts.repeat,
        shuffle: parts.shuffle,
        original_order: parts
            .original_order
            .map(|o| o.into_iter().filter(|i| (start..end).contains(i)).map(|i| i - start).collect()),
        context: parts.context,
        mix: snapshot.mix.clone(),
    }
}

fn bare(id: &TrackId) -> PeerTrack {
    PeerTrack { id: id.clone(), title: String::new(), artists: Vec::new(), album: None, duration_ms: 0 }
}

fn cut(s: &mut String) {
    if let Some((i, _)) = s.char_indices().nth(MAX_TEXT) {
        s.truncate(i);
    }
}

fn clip(mut t: PeerTrack) -> PeerTrack {
    cut(&mut t.title);
    for a in &mut t.artists {
        cut(&mut a.name);
        if let Some(id) = &mut a.id {
            cut(&mut id.0);
        }
    }
    if let Some(al) = &mut t.album {
        cut(&mut al.title);
        cut(&mut al.id.0);
    }
    t
}

fn text_ok(s: &str) -> bool {
    s.chars().nth(MAX_TEXT).is_none()
}

fn track_ok(t: &PeerTrack) -> bool {
    t.id.is_safe()
        && text_ok(&t.title)
        && t.artists.iter().all(|a| text_ok(&a.name) && a.id.as_ref().is_none_or(|id| text_ok(&id.0)))
        && t.album.as_ref().is_none_or(|al| text_ok(&al.title) && text_ok(&al.id.0))
}

fn context_ok(c: &QueueContext) -> bool {
    match c {
        QueueContext::None | QueueContext::Library | QueueContext::Liked | QueueContext::Search => true,
        QueueContext::Album(id) => text_ok(&id.0),
        QueueContext::Artist(id) => text_ok(&id.0),
        QueueContext::Playlist(id) => text_ok(&id.0),
        QueueContext::Mix(id) => id.is_safe(),
    }
}

/// Checks a state that came from outside: at most [`MAX_ITEMS`] items, `current` and the
/// original order in range (the order a permutation), safe track ids (1 to 64 characters of
/// `[A-Za-z0-9_-]`) and texts of at most [`MAX_TEXT`] characters. Anything else is `Invalid`.
pub fn validate(s: &PlayState) -> Result<(), Refuse> {
    let n = s.items.len();
    if n > MAX_ITEMS || s.current.is_some_and(|c| c >= n) {
        return Err(Refuse::Invalid);
    }
    if let Some(order) = &s.original_order {
        let mut seen = vec![false; n];
        if order.len() != n || order.iter().any(|&i| i >= n || std::mem::replace(&mut seen[i], true)) {
            return Err(Refuse::Invalid);
        }
    }
    // A blend's other feeds are as much input as its first: every seed must be a safe id and
    // there are at most `MAX_SEEDS` of them, or a peer could queue unbounded work for the fetcher.
    let mix_ok = s.mix.as_ref().is_none_or(|m| {
        let seeds = m.seeds();
        seeds.len() <= MAX_SEEDS && seeds.iter().all(TrackId::is_safe)
    });
    if !(mix_ok && context_ok(&s.context) && s.items.iter().all(|i| track_ok(&i.track))) {
        return Err(Refuse::Invalid);
    }
    Ok(())
}

/// A `Snapshot` this device can play from a received state. `keep` says whether the device can
/// play an id (see [`is_ytm_id`]). Items it can't are dropped; a current item that is dropped
/// moves to the next kept one at 0 ms, and with none left the answer is `Nothing` (so it is
/// when the state has no current item). The original order is filtered to the kept items, the
/// mix loses the feeds whose seed isn't kept (and is dropped when none is left), the position is clamped to the track's duration
/// minus a second. Repeat, shuffle and context carry over; the queue gets new uids. The volume
/// is [`DEFAULT_VOLUME`]: the host puts its own back. The state is [`validate`]d first.
pub fn to_snapshot(state: PlayState, keep: &dyn Fn(&TrackId) -> bool) -> Result<Snapshot, Refuse> {
    validate(&state)?;
    let PlayState { items, current, position_ms, repeat, shuffle, original_order, context, mix, .. } = state;
    let current = current.ok_or(Refuse::Nothing)?;
    let kept: Vec<bool> = items.iter().map(|i| keep(&i.track.id)).collect();
    let first = (current..items.len()).find(|&i| kept[i]).ok_or(Refuse::Nothing)?;
    // Old index -> index among the kept items.
    let mut at = vec![None; items.len()];
    let mut next = 0;
    for (i, k) in kept.iter().enumerate() {
        if *k {
            at[i] = Some(next);
            next += 1;
        }
    }
    let position_ms = if first == current { clamp_position(position_ms, items[first].track.duration_ms) } else { 0 };
    let queue = Queue::from_parts(QueueParts {
        items: items.iter().zip(&kept).filter(|(_, k)| **k).map(|(i, _)| (i.track.id.clone(), i.origin)).collect(),
        current: at[first],
        repeat,
        shuffle,
        original_order: original_order.map(|o| o.into_iter().filter_map(|i| at[i]).collect()),
        context,
    })
    .ok_or(Refuse::Invalid)?;
    // Feeds this device can't play drop out one by one: the first kept feed becomes feed 0 with
    // its own cursor, and no kept feed means no mix, as before blends.
    let mix = mix.and_then(|m| m.retain_feeds(keep));
    Ok(Snapshot { queue, position_ms, volume: DEFAULT_VOLUME, mix })
}

/// A position kept a second short of the end, so a restored track doesn't end on arrival. A
/// duration of 0 (unknown) leaves it alone.
pub fn clamp_position(position_ms: u64, duration_ms: u64) -> u64 {
    if duration_ms == 0 { position_ms } else { position_ms.min(duration_ms.saturating_sub(1000)) }
}

/// Whether `id` is a YouTube Music video id (11 characters), which a device can always stream.
/// Hosts' `keep` is this or "has a local file".
pub fn is_ytm_id(id: &TrackId) -> bool {
    id.as_str().len() == 11 && id.is_safe()
}

// ---------------------------------------------------------------------------------------------
// The other device's remembered state and the hint
// ---------------------------------------------------------------------------------------------

/// What this device knows of the other one's playback, kept in the settings so the hint can
/// show without a connection. Times are this device's clock (Unix ms).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Remembered {
    pub state: PlayState,
    /// When `state` (or the last heartbeat of a playing one) was heard.
    pub heard_at: i64,
    /// When the live connection closed, if it has since.
    #[serde(default)]
    pub lost_at: Option<i64>,
    /// The newest heartbeat position (`ping.at`) of the playing state.
    #[serde(default)]
    pub last_at: Option<u64>,
}

impl Remembered {
    pub fn new(state: PlayState, now: i64) -> Self {
        Self { state, heard_at: now, lost_at: None, last_at: None }
    }

    /// A new state arrived on a live link.
    pub fn with_state(&mut self, state: PlayState, now: i64) {
        *self = Self::new(state, now);
    }

    /// A heartbeat arrived. Only a playing state moves with it; a paused one stays dated by
    /// its own frame, or the pings would keep "last played" fresh forever.
    pub fn pinged(&mut self, at: Option<u64>, now: i64) {
        if let (Status::Playing, Some(at)) = (self.state.status, at) {
            self.heard_at = now;
            self.last_at = Some(at);
        }
    }

    /// The live connection closed.
    pub fn lost(&mut self, now: i64) {
        self.lost_at = Some(now);
    }
}

/// Saves the remembered state (settings key `peer_play_state`).
pub fn remember(db: &Db, r: &Remembered) -> mixtape_library::Result<()> {
    settings::set(db, peer_store::PLAY_STATE_KEY, r)
}

/// The remembered state of the other device, if any.
pub fn remembered(db: &Db) -> mixtape_library::Result<Option<Remembered>> {
    settings::get(db, peer_store::PLAY_STATE_KEY)
}

/// Forgets it (unpairing does this too).
pub fn forget(db: &Db) -> mixtape_library::Result<()> {
    db.write(|t| peer_store::clear_play_state(t))
}

/// What the hint shows: the other device's current track and where it stopped.
#[derive(Debug, Clone, PartialEq)]
pub struct Hint {
    /// The state's stamp: what "dismissed" is remembered by.
    pub stamp: u64,
    pub track: PeerTrack,
    pub position_ms: u64,
}

/// The "played on the other device, continue?" hint. All of these must hold:
/// 1. the state has a current item;
/// 2. it isn't playing with the link up;
/// 3. its last activity is within [`HINT_WINDOW`] of `now` and later than `local_last_played`
///    (this device's own last playback, Unix ms; `None` = never). The activity of a paused
///    state is `heard_at` minus its "played ago"; of a playing one, when the link was lost
///    (or last heard);
/// 4. this device isn't playing;
/// 5. the stamp isn't `dismissed`.
///
/// The position is `positionMs` of a paused state; of a playing one the newest heartbeat plus
/// the time from it to the loss. Always a second short of the end at most.
pub fn hint(
    r: &Remembered,
    link_up: bool,
    local_playing: bool,
    local_last_played: Option<i64>,
    dismissed: Option<u64>,
    now: i64,
) -> Option<Hint> {
    let s = &r.state;
    let item = s.items.get(s.current?)?;
    let playing = s.status == Status::Playing;
    if (playing && link_up) || local_playing || dismissed == Some(s.stamp) {
        return None;
    }
    let activity = if playing {
        r.lost_at.unwrap_or(r.heard_at)
    } else {
        r.heard_at.saturating_sub(i64::try_from(s.played_ago_ms).unwrap_or(i64::MAX))
    };
    let window = i64::try_from(HINT_WINDOW.as_millis()).unwrap_or(i64::MAX);
    if now.saturating_sub(activity) > window || local_last_played.is_some_and(|l| activity <= l) {
        return None;
    }
    let position = if playing {
        let gone = r.lost_at.unwrap_or(r.heard_at).saturating_sub(r.heard_at).max(0);
        r.last_at.unwrap_or(s.position_ms).saturating_add(gone as u64)
    } else {
        s.position_ms
    };
    Some(Hint { stamp: s.stamp, track: item.track.clone(), position_ms: clamp_position(position, item.track.duration_ms) })
}

// ---------------------------------------------------------------------------------------------
// The slot of a host's live link
// ---------------------------------------------------------------------------------------------

/// The slot where a host keeps its live link to the paired device (there is one pairing per
/// device, so one slot): a new link replaces the old one, whose owner then closes it.
#[derive(Debug)]
pub struct Newest<T> {
    last: u64,
    current: Option<(u64, T)>,
}

impl<T> Default for Newest<T> {
    fn default() -> Self {
        Self { last: 0, current: None }
    }
}

impl<T> Newest<T> {
    /// Puts `link` in the slot. Returns its ticket and the link it replaced; drop that one
    /// (for a link's outbox sender, that ends its [`drive`]).
    pub fn keep_newest(&mut self, link: T) -> (u64, Option<T>) {
        self.last += 1;
        let old = self.current.replace((self.last, link));
        (self.last, old.map(|(_, l)| l))
    }

    /// Empties the slot if `ticket` is still the newest. A link that ended on its own calls
    /// this and doesn't touch the one that replaced it (`false`).
    pub fn release(&mut self, ticket: u64) -> bool {
        if self.current.as_ref().is_some_and(|(t, _)| *t == ticket) {
            self.current = None;
            true
        } else {
            false
        }
    }

    pub fn get(&self) -> Option<&T> {
        self.current.as_ref().map(|(_, l)| l)
    }

    /// Empties the slot whatever is in it (unpairing).
    pub fn clear(&mut self) -> Option<T> {
        self.current.take().map(|(_, l)| l)
    }
}

// ---------------------------------------------------------------------------------------------
// The live connection
// ---------------------------------------------------------------------------------------------

/// What an app gives [`drive`]. The methods are quick and don't wait for the network; they run
/// on the link's task.
pub trait Host: Send + Sync + 'static {
    /// The current play state (from `Player::carry_status()` and [`from_snapshot`]), `None`
    /// when the player can't say.
    fn state(&self) -> Option<PlayState>;
    /// Takes over `state` (already validated) and plays it; returns once the player accepted it.
    fn take_over(&self, state: PlayState) -> Result<(), Refuse>;
    /// The other side's state changed or was heard: on connect, on `state`, on `ping`, on a
    /// transfer, and with `link_up = false` when the connection ends. Store it with [`remember`].
    fn heard(&self, remembered: &Remembered, link_up: bool);
}

/// What a host sends into a link's outbox.
#[derive(Debug)]
pub enum Out {
    /// The play state changed. At most one a second goes out and the newest wins.
    State(PlayState),
    /// Ask the other side to take over `state` and play; `reply` gets the outcome.
    Transfer { state: PlayState, reply: oneshot::Sender<Result<(), TransferFailure>> },
}

/// Why a transfer didn't happen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TransferFailure {
    /// The other side said no (`busy` included, also when this side already had one waiting).
    Refused(Refuse),
    /// No answer within [`TRANSFER_TIMEOUT`].
    Timeout,
    /// The link ended before an answer.
    Closed,
}

/// How [`drive`] ended.
#[derive(Debug)]
pub enum End {
    /// The outbox was dropped: this side closed the link.
    Local,
    /// No frame for [`DEAD_AFTER`].
    Silent,
    /// The other side closed it, or a frame couldn't be read or written.
    Failed(PeerError),
}

struct Own {
    id: u64,
    reply: oneshot::Sender<Result<(), TransferFailure>>,
    deadline: Instant,
}

struct Link<H: ?Sized> {
    host: Arc<H>,
    wtx: mpsc::UnboundedSender<Msg>,
    rem: Remembered,
    last_heard: Instant,
    last_ping: Option<Instant>,
    last_state: Option<Instant>,
    pending: Option<PlayState>,
    own: Option<Own>,
    next_id: u64,
}

fn wall() -> i64 {
    mixtape_library::repo::now_ms()
}

impl<H: Host + ?Sized> Link<H> {
    fn send(&self, msg: Msg) -> Result<(), End> {
        self.wtx.send(msg).map_err(|_| End::Failed(PeerError::Closed))
    }

    fn heard(&self) {
        self.host.heard(&self.rem, true);
    }

    fn on_frame(&mut self, msg: Msg, now: Instant) -> Result<(), End> {
        self.last_heard = now;
        match msg {
            Msg::State { state } => {
                if validate(&state).is_ok() {
                    self.rem.with_state(state, wall());
                    self.heard();
                } else {
                    tracing::warn!("ignored an invalid play state from the other device");
                }
            }
            Msg::Ping { at } => {
                self.rem.pinged(at, wall());
                self.send(Msg::Pong)?;
                self.heard();
            }
            Msg::Transfer { id, state } => {
                let result = if self.own.is_some() {
                    TransferResult::Refused(Refuse::Busy)
                } else if let Err(r) = validate(&state) {
                    TransferResult::Refused(r)
                } else {
                    self.rem.with_state(state.clone(), wall());
                    self.heard();
                    match self.host.take_over(state) {
                        Ok(()) => TransferResult::Ok,
                        Err(r) => TransferResult::Refused(r),
                    }
                };
                self.send(Msg::TransferDone { id, result })?;
            }
            Msg::TransferDone { id, result } => {
                if self.own.as_ref().is_some_and(|o| o.id == id)
                    && let Some(own) = self.own.take()
                {
                    let _ = own.reply.send(match result {
                        TransferResult::Ok => Ok(()),
                        TransferResult::Refused(r) => Err(TransferFailure::Refused(r)),
                    });
                }
            }
            // `Pong` only keeps the link alive; `Unknown` is a later revision's message, and a
            // frame that belongs to no live connection is not worth closing it for.
            _ => {}
        }
        Ok(())
    }

    fn on_out(&mut self, out: Out, now: Instant) -> Result<(), End> {
        match out {
            Out::State(state) => {
                self.pending = Some(state);
                self.flush_state(now)
            }
            Out::Transfer { state, reply } => {
                if self.own.is_some() {
                    let _ = reply.send(Err(TransferFailure::Refused(Refuse::Busy)));
                    return Ok(());
                }
                let id = self.next_id;
                self.next_id += 1;
                // The transfer carries the newest state; an older one waiting would only overtake it.
                self.pending = None;
                self.last_state = Some(now);
                self.send(Msg::Transfer { id, state })?;
                self.own = Some(Own { id, reply, deadline: now + TRANSFER_TIMEOUT });
                Ok(())
            }
        }
    }

    fn flush_state(&mut self, now: Instant) -> Result<(), End> {
        if self.pending.is_some()
            && self.last_state.is_none_or(|t| now >= t + STATE_GAP)
            && let Some(state) = self.pending.take()
        {
            self.last_state = Some(now);
            self.send(Msg::State { state })?;
        }
        Ok(())
    }

    fn ping_at(&self) -> Instant {
        self.last_ping.map_or(self.last_heard, |p| p.max(self.last_heard)) + PING_EVERY
    }

    fn tick(&mut self, now: Instant) -> Result<(), End> {
        if now >= self.last_heard + DEAD_AFTER {
            return Err(End::Silent);
        }
        if self.own.as_ref().is_some_and(|o| now >= o.deadline)
            && let Some(own) = self.own.take()
        {
            let _ = own.reply.send(Err(TransferFailure::Timeout));
        }
        self.flush_state(now)?;
        if now >= self.ping_at() {
            self.last_ping = Some(now);
            let at = self.host.state().filter(|s| s.status == Status::Playing).map(|s| s.position_ms);
            self.send(Msg::Ping { at })?;
        }
        Ok(())
    }

    fn next_wake(&self) -> Instant {
        let mut wake = (self.last_heard + DEAD_AFTER).min(self.ping_at());
        if let Some(o) = &self.own {
            wake = wake.min(o.deadline);
        }
        if let (Some(_), Some(t)) = (&self.pending, self.last_state) {
            wake = wake.min(t + STATE_GAP);
        }
        wake
    }

    /// Tells the host the link is gone and fails a transfer still waiting.
    fn close(mut self) {
        self.rem.lost(wall());
        self.host.heard(&self.rem, false);
        if let Some(own) = self.own.take() {
            let _ = own.reply.send(Err(TransferFailure::Closed));
        }
    }
}

/// Runs a live connection until it ends: pings after [`PING_EVERY`] of silence and answers the
/// other side's pings, gives up after [`DEAD_AFTER`], sends the host's states (at most one per
/// [`STATE_GAP`], the newest wins), answers `transfer` through [`Host::take_over`] (`busy`
/// while a transfer of this side waits), sends the host's transfers and hands each answer to
/// its `reply` (or [`TransferFailure::Timeout`] after [`TRANSFER_TIMEOUT`]), and ignores
/// frames it doesn't know. The host hears the other side's states (the one that came with
/// the handshake first, an empty one when it had none) and, last, that the link is down.
///
/// Dropping every sender of `outbox` ends it with [`End::Local`], after the frames already
/// queued were written. Writing goes through a task of its own, so two sides sending large
/// states at once can't block each other.
pub async fn drive<S, H>(live: Live<S>, host: Arc<H>, mut outbox: mpsc::Receiver<Out>) -> End
where
    S: Stream + 'static,
    H: Host + ?Sized,
{
    let Live { session, peer_state } = live;
    let (mut tx, mut rx) = session.split();
    let (wtx, mut wrx) = mpsc::unbounded_channel::<Msg>();
    let mut writer = tokio::spawn(async move {
        while let Some(msg) = wrx.recv().await {
            if tx.send(&msg).await.is_err() {
                break;
            }
        }
    });
    let now = Instant::now();
    let mut link = Link {
        host,
        wtx,
        rem: Remembered::new(peer_state.unwrap_or_default(), wall()),
        last_heard: now,
        last_ping: None,
        last_state: None,
        pending: None,
        own: None,
        next_id: 1,
    };
    link.heard();
    let end = loop {
        let step = tokio::select! {
            biased;
            msg = rx.recv() => match msg {
                Ok(m) => link.on_frame(m, Instant::now()),
                Err(e) => Err(End::Failed(e)),
            },
            out = outbox.recv() => match out {
                Some(o) => link.on_out(o, Instant::now()),
                None => Err(End::Local),
            },
            () = tokio::time::sleep_until(link.next_wake()) => Ok(()),
        };
        if let Err(end) = step.and_then(|()| link.tick(Instant::now())) {
            break end;
        }
    };
    link.close();
    // The sender is gone with the link, so the writer ends once it has written what was queued.
    if tokio::time::timeout(FLUSH, &mut writer).await.is_err() {
        writer.abort();
    }
    end
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transfer_results_use_the_contract_shapes() {
        assert_eq!(
            serde_json::to_string(&TransferResult::Ok).unwrap(),
            r#"{"ok":true}"#
        );
        for (r, json) in [
            (Refuse::Nothing, r#"{"ok":false,"reason":"nothing"}"#),
            (Refuse::Busy, r#"{"ok":false,"reason":"busy"}"#),
            (Refuse::Invalid, r#"{"ok":false,"reason":"invalid"}"#),
            (
                Refuse::Failed("нет".into()),
                r#"{"ok":false,"reason":{"failed":"нет"}}"#,
            ),
        ] {
            let result = TransferResult::Refused(r);
            assert_eq!(serde_json::to_string(&result).unwrap(), json);
            assert_eq!(
                serde_json::from_str::<TransferResult>(json).unwrap(),
                result
            );
        }
        // A refusal without a reason still parses as a refusal.
        assert_eq!(
            serde_json::from_str::<TransferResult>(r#"{"ok":false}"#).unwrap(),
            TransferResult::Refused(Refuse::Failed(String::new()))
        );
    }

    #[test]
    fn a_state_with_missing_and_extra_fields_parses() {
        let s: PlayState = serde_json::from_str(r#"{"stamp":5,"future":{"x":1}}"#).unwrap();
        assert_eq!(
            (s.v, s.stamp, s.status),
            (STATE_VERSION, 5, Status::Stopped)
        );
        assert!(s.items.is_empty() && s.current.is_none() && s.mix.is_none());
        assert_eq!(s.repeat, Repeat::Off);
    }

    // -----------------------------------------------------------------------------------------
    // Helpers
    // -----------------------------------------------------------------------------------------

    use crate::peer::wire::read_hello;
    use crate::peer::{PairCode, Served, now_s, pair, serve_with, watch};
    use mixtape_core::{AlbumId, AlbumRef, ArtistId, ArtistRef};
    use mixtape_player::MixPage;
    use std::sync::Mutex;
    use tokio::io::DuplexStream;

    fn tid(s: &str) -> TrackId {
        TrackId::from(s)
    }

    fn pt(id: &str) -> PeerTrack {
        PeerTrack {
            id: tid(id),
            title: format!("title {id}"),
            artists: vec![ArtistRef { id: None, name: "Artist".into() }],
            album: None,
            duration_ms: 200_000,
        }
    }

    fn lookup(id: &TrackId) -> Option<PeerTrack> {
        Some(pt(id.as_str()))
    }

    fn names(n: usize) -> Vec<TrackId> {
        (0..n).map(|i| tid(&format!("t{i}"))).collect()
    }

    fn queue(ids: Vec<TrackId>, current: usize, shuffle: bool) -> Queue {
        let mut q = Queue::new();
        q.set(ids, current, QueueContext::Album(AlbumId::from("MPRE1")));
        if shuffle {
            q.set_shuffle(true);
        }
        q
    }

    fn snap(queue: Queue, position_ms: u64) -> Snapshot {
        Snapshot { queue, position_ms, volume: 0.3, mix: None }
    }

    fn state_of(q: Queue) -> PlayState {
        from_snapshot(&snap(q, 90_500), Status::Paused, Some(Duration::from_secs(5)), &lookup, 7)
    }

    fn track_ids(q: &Queue) -> Vec<String> {
        q.items().iter().map(|i| i.track_id.as_str().to_owned()).collect()
    }

    fn all(_: &TrackId) -> bool {
        true
    }

    fn not_local(id: &TrackId) -> bool {
        !id.as_str().starts_with("loc")
    }

    fn seeded_mix(seed: &str) -> MixSession {
        MixSession::start(tid(seed), MixPage::default()).0
    }

    // -----------------------------------------------------------------------------------------
    // T013: from_snapshot / validate / to_snapshot
    // -----------------------------------------------------------------------------------------

    #[test]
    fn the_window_keeps_the_current_item_and_at_most_200_before_and_1000_in_all() {
        for n in [1usize, 50, 3000] {
            for current in [0, n / 2, n - 1] {
                let state = state_of(queue(names(n), current, false));
                let start = current.saturating_sub(BEFORE);
                let end = n.min(start + MAX_ITEMS);
                let got: Vec<&str> = state.items.iter().map(|i| i.track.id.as_str()).collect();
                let want: Vec<String> = (start..end).map(|i| format!("t{i}")).collect();
                assert_eq!(got, want, "n={n} current={current}");
                assert!(state.items.len() <= MAX_ITEMS, "n={n} current={current}");
                let at = state.current.unwrap();
                assert!(at <= BEFORE, "n={n} current={current}");
                assert_eq!(state.items[at].track.id.as_str(), format!("t{current}"), "n={n} current={current}");
                assert_eq!(validate(&state), Ok(()), "n={n} current={current}");
                // The round trip keeps the tracks, their order and the current one.
                let back = to_snapshot(state, &all).unwrap();
                assert_eq!(track_ids(&back.queue), want, "n={n} current={current}");
                assert_eq!(back.queue.current().unwrap().track_id.as_str(), format!("t{current}"));
            }
        }
    }

    #[test]
    fn a_window_of_a_long_queue_reaches_a_thousand_items_after_the_current_one() {
        let state = state_of(queue(names(3000), 100, false));
        assert_eq!((state.items.len(), state.current), (MAX_ITEMS, Some(100)));
        let state = state_of(queue(names(3000), 1500, false));
        assert_eq!((state.items.len(), state.current), (MAX_ITEMS, Some(BEFORE)));
        assert_eq!(state.items[0].track.id.as_str(), "t1300");
        assert_eq!(state.items[MAX_ITEMS - 1].track.id.as_str(), "t2299");
    }

    #[test]
    fn the_original_order_is_rebuilt_for_the_window_and_turns_shuffle_off_again() {
        for (n, current) in [(50usize, 0usize), (50, 49), (1500, 700), (3000, 2999)] {
            let q = queue(names(n), current, true);
            let parts = q.to_parts();
            let start = parts.current.unwrap().saturating_sub(BEFORE);
            let end = n.min(start + MAX_ITEMS);
            let state = state_of(q);
            assert_eq!(validate(&state), Ok(()), "n={n}");
            assert!(state.shuffle);
            // What the receiver gets back when it turns shuffle off: the window's items in
            // the order they had before shuffling.
            let want: Vec<String> = parts
                .original_order
                .unwrap()
                .into_iter()
                .filter(|i| (start..end).contains(i))
                .map(|i| parts.items[i].0.as_str().to_owned())
                .collect();
            let mut back = to_snapshot(state, &all).unwrap().queue;
            assert!(back.shuffle());
            back.set_shuffle(false);
            assert_eq!(track_ids(&back), want, "n={n} current={current}");
        }
    }

    #[test]
    fn a_state_survives_from_snapshot_and_to_snapshot_unchanged() {
        let mut q = queue(names(50), 20, true);
        q.set_repeat(Repeat::One);
        let mut s = snap(q.clone(), 42_000);
        s.mix = Some(seeded_mix("seed"));
        let state = from_snapshot(&s, Status::Playing, None, &lookup, 1);
        let back = to_snapshot(state, &all).unwrap();
        assert_eq!(back.queue.to_parts(), q.to_parts());
        assert_eq!(back.position_ms, 42_000);
        assert_eq!(back.mix, s.mix);
        assert_eq!(back.volume, DEFAULT_VOLUME);
    }

    #[test]
    fn items_without_names_become_bare_tracks_and_long_texts_are_cut() {
        let q = queue(names(3), 1, false);
        let none = |_: &TrackId| None;
        let state = from_snapshot(&snap(q.clone(), 0), Status::Paused, None, &none, 1);
        assert_eq!(state.items[1].track, PeerTrack { id: tid("t1"), title: String::new(), artists: vec![], album: None, duration_ms: 0 });
        assert_eq!(validate(&state), Ok(()));

        let long = |id: &TrackId| {
            let mut t = pt(id.as_str());
            t.title = "я".repeat(5000);
            t.artists = vec![ArtistRef { id: Some(ArtistId::from("a".repeat(2000).as_str())), name: "b".repeat(1500) }];
            t.album = Some(AlbumRef { id: AlbumId::from("c".repeat(1200).as_str()), title: "d".repeat(1001) });
            Some(t)
        };
        let state = from_snapshot(&snap(q, 0), Status::Paused, None, &long, 1);
        let t = &state.items[0].track;
        assert_eq!(t.title.chars().count(), MAX_TEXT);
        assert_eq!(t.artists[0].name.chars().count(), MAX_TEXT);
        assert_eq!(t.album.as_ref().unwrap().title.chars().count(), MAX_TEXT);
        assert_eq!(validate(&state), Ok(()), "what a healthy sender makes is accepted");
        // The lookup can't change which track an item is.
        let wrong = |_: &TrackId| Some(pt("other"));
        let state = from_snapshot(&snap(queue(names(2), 0, false), 0), Status::Paused, None, &wrong, 1);
        assert_eq!(state.items[1].track.id.as_str(), "t1");
    }

    #[test]
    fn status_and_played_ago_follow_the_player() {
        let q = queue(names(3), 1, false);
        let s = snap(q, 5);
        assert_eq!(status_of(true, &s), Status::Playing);
        assert_eq!(status_of(false, &s), Status::Paused);
        assert_eq!(status_of(true, &snap(Queue::new(), 0)), Status::Stopped);
        let ago = Some(Duration::from_millis(1234));
        let mk = |status, ago| from_snapshot(&s, status, ago, &lookup, 1);
        assert_eq!(mk(Status::Playing, ago).played_ago_ms, 0, "a duration, 0 while playing");
        assert_eq!(mk(Status::Paused, ago).played_ago_ms, 1234);
        assert_eq!(mk(Status::Paused, None).played_ago_ms, NEVER_PLAYED_MS);
        assert!(Duration::from_millis(NEVER_PLAYED_MS) > HINT_WINDOW, "a player that never played offers no hint");
        // Without a current item nothing is playing, whatever the caller says.
        let empty = from_snapshot(&snap(Queue::new(), 0), Status::Playing, None, &lookup, 1);
        assert_eq!((empty.status, empty.current, empty.items.len()), (Status::Stopped, None, 0));
        assert_eq!(empty.played_ago_ms, NEVER_PLAYED_MS);
    }

    fn base_state(n: usize) -> PlayState {
        state_of(queue(names(n), n / 2, false))
    }

    #[test]
    fn validate_refuses_each_kind_of_broken_state() {
        assert_eq!(validate(&base_state(5)), Ok(()));
        assert_eq!(validate(&PlayState::default()), Ok(()));

        // Too many items: 1000 are fine, 1001 are not.
        let mut s = base_state(5);
        s.items = vec![s.items[0].clone(); MAX_ITEMS];
        s.current = Some(0);
        assert_eq!(validate(&s), Ok(()));
        s.items.push(s.items[0].clone());
        assert_eq!(validate(&s), Err(Refuse::Invalid));

        // Current out of range.
        let mut s = base_state(5);
        s.current = Some(4);
        assert_eq!(validate(&s), Ok(()));
        s.current = Some(5);
        assert_eq!(validate(&s), Err(Refuse::Invalid));
        let s = PlayState { current: Some(0), ..PlayState::default() };
        assert_eq!(validate(&s), Err(Refuse::Invalid), "no items, so no current");

        // Original order: a permutation, or nothing.
        let mut s = base_state(5);
        for (order, ok) in [
            (vec![4, 3, 2, 1, 0], true),
            (vec![0, 0, 1, 2, 3], false),
            (vec![0, 1, 2, 3, 9], false),
            (vec![0, 1, 2], false),
            (vec![0, 1, 2, 3, 4, 5], false),
            (vec![], false),
        ] {
            s.original_order = Some(order.clone());
            assert_eq!(validate(&s).is_ok(), ok, "{order:?}");
        }

        // Ids: empty, too long, not safe for a file name.
        for (id, ok) in [("", false), (&"a".repeat(64), true), (&"a".repeat(65), false), ("a/b", false), ("a b", false), ("..", false)] {
            let mut s = base_state(5);
            s.items[0].track.id = tid(id);
            assert_eq!(validate(&s).is_ok(), ok, "{id:?}");
        }

        // Texts: 1000 characters are fine, 1001 are not (characters, not bytes).
        for (len, ok) in [(MAX_TEXT, true), (MAX_TEXT + 1, false)] {
            let text = "я".repeat(len);
            let edits: [&dyn Fn(&mut PlayState); 5] = [
                &|s| s.items[0].track.title = text.clone(),
                &|s| s.items[0].track.artists[0].name = text.clone(),
                &|s| s.items[0].track.artists[0].id = Some(ArtistId::from(text.as_str())),
                &|s| s.items[0].track.album = Some(AlbumRef { id: AlbumId::from("x"), title: text.clone() }),
                &|s| s.context = QueueContext::Playlist(text.as_str().into()),
            ];
            for (i, edit) in edits.iter().enumerate() {
                let mut s = base_state(5);
                edit(&mut s);
                assert_eq!(validate(&s).is_ok(), ok, "field {i}, {len} characters");
            }
        }
    }

    #[test]
    fn a_current_item_the_device_cant_play_moves_to_the_next_one_at_zero() {
        let q = queue(["a1", "loc1", "b2", "loc2", "c3", "d4"].iter().map(|s| tid(s)).collect(), 1, false);
        let s = state_of(q);
        let back = to_snapshot(s, &not_local).unwrap();
        assert_eq!(track_ids(&back.queue), ["a1", "b2", "c3", "d4"]);
        assert_eq!(back.queue.current().unwrap().track_id.as_str(), "b2");
        assert_eq!(back.queue.current_index(), Some(1));
        assert_eq!(back.position_ms, 0, "a new track starts at the top");
    }

    #[test]
    fn a_kept_current_item_keeps_its_position_up_to_a_second_before_the_end() {
        let q = queue(["a1", "loc1", "b2"].iter().map(|s| tid(s)).collect(), 2, false);
        let state = from_snapshot(&snap(q, 150_000), Status::Paused, None, &lookup, 1);
        let back = to_snapshot(state.clone(), &not_local).unwrap();
        assert_eq!((back.position_ms, back.queue.current_index()), (150_000, Some(1)));
        let mut late = state.clone();
        late.position_ms = 500_000;
        assert_eq!(to_snapshot(late.clone(), &not_local).unwrap().position_ms, 199_000);
        late.position_ms = 199_000;
        assert_eq!(to_snapshot(late.clone(), &not_local).unwrap().position_ms, 199_000);
        late.position_ms = 199_001;
        assert_eq!(to_snapshot(late, &not_local).unwrap().position_ms, 199_000);
        // An unknown duration leaves the position alone; a very short one clamps to 0.
        let mut unknown = state.clone();
        unknown.items[2].track.duration_ms = 0;
        assert_eq!(to_snapshot(unknown, &not_local).unwrap().position_ms, 150_000);
        let mut short = state;
        short.items[2].track.duration_ms = 500;
        assert_eq!(to_snapshot(short, &not_local).unwrap().position_ms, 0);
        assert_eq!(clamp_position(10, 0), 10);
    }

    #[test]
    fn with_nothing_it_can_play_after_the_current_item_the_state_is_refused() {
        let ids = |v: &[&str]| v.iter().map(|s| tid(s)).collect::<Vec<_>>();
        // Everything is local.
        let s = state_of(queue(ids(&["loc1", "loc2"]), 0, false));
        assert_eq!(to_snapshot(s, &not_local).unwrap_err(), Refuse::Nothing);
        // The current item and everything after it is local; only older ones could be played.
        let s = state_of(queue(ids(&["a1", "loc1", "loc2"]), 1, false));
        assert_eq!(to_snapshot(s, &not_local).unwrap_err(), Refuse::Nothing);
        // No current item.
        let s = state_of(Queue::new());
        assert_eq!(to_snapshot(s, &all).unwrap_err(), Refuse::Nothing);
        // Broken states are `invalid`, not `nothing`.
        let mut s = base_state(3);
        s.current = Some(3);
        assert_eq!(to_snapshot(s, &all).unwrap_err(), Refuse::Invalid);
    }

    #[test]
    fn the_mix_is_kept_unless_its_seed_cant_be_played() {
        let q = queue(["a1", "loc1", "b2"].iter().map(|s| tid(s)).collect(), 0, false);
        let mut s = snap(q, 0);
        s.mix = Some(seeded_mix("loc1"));
        let state = from_snapshot(&s, Status::Paused, None, &lookup, 1);
        assert_eq!(to_snapshot(state.clone(), &not_local).unwrap().mix, None, "the seed was dropped");
        assert_eq!(to_snapshot(state, &all).unwrap().mix, s.mix);
        // A seed outside the window (or the queue) still continues the mix when it can be played.
        s.mix = Some(seeded_mix("faraway"));
        let state = from_snapshot(&s, Status::Paused, None, &lookup, 1);
        assert_eq!(to_snapshot(state, &not_local).unwrap().mix, s.mix);
        // No mix stays none.
        s.mix = None;
        let state = from_snapshot(&s, Status::Paused, None, &lookup, 1);
        assert_eq!(to_snapshot(state, &all).unwrap().mix, None);
    }

    // -----------------------------------------------------------------------------------------
    // Blends (spec 011): a mix with several feeds crosses the wire and is filtered per feed
    // -----------------------------------------------------------------------------------------

    /// A blend of `seeds`, feed `i` continuing as `c<i>`.
    fn blended(seeds: &[&str]) -> MixSession {
        let feeds = seeds
            .iter()
            .enumerate()
            .skip(1)
            .map(|(i, s)| mixtape_player::Feed {
                seed: tid(s),
                playlist_id: Some(format!("p{i}")),
                continuation: Some(format!("c{i}")),
            })
            .collect();
        let page = MixPage {
            continuation: Some("c0".into()),
            playlist_id: Some("p0".into()),
            more_feeds: feeds,
            ..MixPage::default()
        };
        MixSession::start_seeds(seeds.iter().map(|s| tid(s)).collect(), page, None).unwrap().0
    }

    fn blend_state(seeds: &[&str]) -> PlayState {
        let mut s = base_state(5);
        s.mix = Some(blended(seeds));
        s
    }

    fn seeds_of(m: &MixSession) -> Vec<String> {
        m.seeds().iter().map(|s| s.as_str().to_owned()).collect()
    }

    /// The continuation of the first cursor a session would fetch: which feed is feed 0 now.
    fn first_cursor(mut m: MixSession) -> String {
        m.begin_more(0).unwrap().cursors[0].continuation.clone()
    }

    #[test]
    fn validate_checks_the_seed_of_every_feed() {
        assert_eq!(validate(&blend_state(&["a1", "b2", "c3"])), Ok(()));
        // Only the second feed's seed is bad: it is not an id a peer may have us fetch.
        let mut s = blend_state(&["a1", "b2", "c3"]);
        let bad = MixSession::start_seeds(
            vec![tid("a1")],
            MixPage {
                more_feeds: vec![
                    mixtape_player::Feed { seed: tid("b2"), playlist_id: None, continuation: None },
                    mixtape_player::Feed { seed: TrackId("../etc/passwd".into()), playlist_id: None, continuation: None },
                ],
                ..MixPage::default()
            },
            None,
        )
        .unwrap()
        .0;
        s.mix = Some(bad);
        assert_eq!(validate(&s), Err(Refuse::Invalid));
        assert_eq!(to_snapshot(s, &all).unwrap_err(), Refuse::Invalid);
    }

    #[test]
    fn a_blend_of_five_seeds_is_valid_and_six_is_not() {
        assert_eq!(validate(&blend_state(&["a1", "b2", "c3", "d4", "e5"])), Ok(()));
        let s = blend_state(&["a1", "b2", "c3", "d4", "e5", "f6"]);
        assert_eq!(s.mix.as_ref().unwrap().seeds().len(), crate::radio_mix::MAX_SEEDS + 1);
        assert_eq!(validate(&s), Err(Refuse::Invalid));
        assert_eq!(to_snapshot(s, &all).unwrap_err(), Refuse::Invalid);
    }

    #[test]
    fn a_device_that_cant_play_the_second_feed_loses_just_that_feed() {
        let state = blend_state(&["a1", "loc2", "c3"]);
        let mix = to_snapshot(state, &not_local).unwrap().mix.unwrap();
        assert_eq!(seeds_of(&mix), ["a1", "c3"]);
        assert!(mix.is_blend());
        assert_eq!(first_cursor(mix), "c0", "feed 0 keeps its cursor");
    }

    #[test]
    fn a_device_that_cant_play_the_first_feed_promotes_the_next_with_its_own_cursor() {
        let state = blend_state(&["loc1", "b2", "c3"]);
        let mix = to_snapshot(state, &not_local).unwrap().mix.unwrap();
        assert_eq!(seeds_of(&mix), ["b2", "c3"]);
        assert_eq!(mix.seed, tid("b2"));
        assert_eq!(first_cursor(mix), "c1", "b2's own continuation, not the dropped feed's");
    }

    #[test]
    fn a_device_that_can_play_no_feed_gets_no_mix() {
        let state = blend_state(&["loc1", "loc2"]);
        let snapshot = to_snapshot(state, &not_local).unwrap();
        assert_eq!(snapshot.mix, None);
        // The queue itself is untouched by what happens to the mix.
        assert_eq!(snapshot.queue.items().len(), 5);
    }

    #[test]
    fn a_device_that_can_play_every_feed_keeps_the_blend_whole() {
        let state = blend_state(&["a1", "b2", "c3"]);
        let before = state.mix.clone();
        assert_eq!(to_snapshot(state, &all).unwrap().mix, before);
    }

    #[test]
    fn a_state_from_before_blends_is_still_accepted_with_its_one_feed() {
        // What a build without `more_feeds` wrote: the old fields only.
        let mut value = serde_json::to_value(base_state(5)).unwrap();
        value["mix"] = serde_json::json!({
            "seed": "a1", "playlist_id": "RDAMVMa1", "chips": [], "continuation": "c0",
            "seen": ["a1"], "generation": 3
        });
        let state: PlayState = serde_json::from_value(value).unwrap();
        assert_eq!(validate(&state), Ok(()));
        let mix = to_snapshot(state, &all).unwrap().mix.unwrap();
        assert_eq!(seeds_of(&mix), ["a1"]);
        assert!(!mix.is_blend());
        assert_eq!(first_cursor(mix), "c0");
    }

    #[test]
    fn a_blended_state_survives_the_wire_and_an_old_reader_sees_feed_zero() {
        let state = blend_state(&["a1", "b2", "c3"]);
        let msg = Msg::State { state: state.clone() };
        let wire = serde_json::to_string(&msg).unwrap();
        assert_eq!(serde_json::from_str::<Msg>(&wire).unwrap(), msg);
        // A reader that does not know `more_feeds` ignores it and reads a one-radio mix.
        let mut value: serde_json::Value = serde_json::from_str(&wire).unwrap();
        value["state"]["mix"]["more_feeds"].take();
        value["state"]["mix"].as_object_mut().unwrap().remove("more_feeds");
        let old: Msg = serde_json::from_value(value).unwrap();
        let Msg::State { state: old } = old else { panic!("a state frame") };
        let mix = old.mix.unwrap();
        assert_eq!(seeds_of(&mix), ["a1"]);
        assert_eq!(first_cursor(mix), "c0");
        // And a one-feed state does not even write the field.
        let one = serde_json::to_string(&Msg::State { state: blend_state(&["a1"]) }).unwrap();
        assert!(!one.contains("more_feeds"));
    }

    #[test]
    fn repeat_shuffle_context_and_the_filtered_original_order_carry_over() {
        let ids: Vec<TrackId> = ["a1", "loc1", "b2", "loc2", "c3", "d4", "loc3", "e5"].iter().map(|s| tid(s)).collect();
        let mut q = queue(ids, 0, true);
        q.set_repeat(Repeat::All);
        let parts = q.to_parts();
        let want: Vec<String> = parts
            .original_order
            .clone()
            .unwrap()
            .into_iter()
            .map(|i| parts.items[i].0.as_str().to_owned())
            .filter(|id| !id.starts_with("loc"))
            .collect();
        // Start on a kept item so the position and window aren't what is under test.
        let mut state = state_of(q);
        let first_kept = state.items.iter().position(|i| not_local(&i.track.id)).unwrap();
        state.current = Some(first_kept);
        let mut back = to_snapshot(state, &not_local).unwrap().queue;
        assert_eq!((back.repeat(), back.shuffle()), (Repeat::All, true));
        assert_eq!(back.context(), &QueueContext::Album(AlbumId::from("MPRE1")));
        assert_eq!(back.items().len(), 5);
        back.set_shuffle(false);
        assert_eq!(track_ids(&back), want);
    }

    #[test]
    fn only_eleven_character_ids_are_youtube_ids() {
        assert!(is_ytm_id(&tid("dQw4w9WgXcQ")));
        assert!(is_ytm_id(&tid("-_aZ09-_aZ0")));
        for bad in ["", "short", "dQw4w9WgXc", "dQw4w9WgXcQQ", "dQw4w9WgX.Q", "dQw4w9WgX/Q", "локальный11"] {
            assert!(!is_ytm_id(&tid(bad)), "{bad:?}");
        }
    }

    // -----------------------------------------------------------------------------------------
    // T015: the remembered state and the hint
    // -----------------------------------------------------------------------------------------

    const T0: i64 = 1_800_000_000_000;
    const HOUR: i64 = 3_600_000;

    /// A paused state heard at `T0`, played an hour before.
    fn remembered_paused() -> Remembered {
        let mut state = PlayState { stamp: 7, status: Status::Paused, played_ago_ms: HOUR as u64, position_ms: 90_500, ..PlayState::default() };
        state.items = vec![CarryItem { track: pt("t0"), origin: Origin::Context }];
        state.current = Some(0);
        Remembered::new(state, T0)
    }

    /// When the other device last played in `remembered_paused()`.
    const ACTIVITY: i64 = T0 - HOUR;

    fn offered(r: &Remembered, link_up: bool, local_playing: bool, local_last: Option<i64>, dismissed: Option<u64>, now: i64) -> Option<Hint> {
        hint(r, link_up, local_playing, local_last, dismissed, now)
    }

    #[test]
    fn a_paused_state_is_offered_at_its_own_position() {
        let r = remembered_paused();
        let want = Hint { stamp: 7, track: pt("t0"), position_ms: 90_500 };
        for link_up in [false, true] {
            assert_eq!(offered(&r, link_up, false, None, None, T0 + 60_000), Some(want.clone()), "link_up={link_up}");
        }
        // Never longer than a second before the end.
        let mut r = r;
        r.state.position_ms = 999_999;
        assert_eq!(offered(&r, false, false, None, None, T0).unwrap().position_ms, 199_000);
    }

    #[test]
    fn each_of_the_five_conditions_alone_turns_the_hint_off() {
        let base = remembered_paused();
        let now = T0 + 60_000;
        assert!(offered(&base, true, false, Some(ACTIVITY - 1), None, now).is_some(), "the base case offers");

        // 1. no current item (or one that isn't there)
        let mut r = base.clone();
        r.state.current = None;
        assert_eq!(offered(&r, false, false, None, None, now), None);
        r.state.current = Some(1);
        assert_eq!(offered(&r, false, false, None, None, now), None);

        // 2. playing with the link up (lost, or only remembered, it is offered again)
        let mut r = base.clone();
        r.state.status = Status::Playing;
        r.state.played_ago_ms = 0;
        assert_eq!(offered(&r, true, false, None, None, now), None);
        assert!(offered(&r, false, false, None, None, now).is_some());

        // 3. too old
        let window = HINT_WINDOW.as_millis() as i64;
        assert!(offered(&base, false, false, None, None, ACTIVITY + window).is_some(), "exactly 12 h");
        assert_eq!(offered(&base, false, false, None, None, ACTIVITY + window + 1), None, "12 h and a millisecond");
        //    ... or not later than this device's own last playback
        assert!(offered(&base, false, false, Some(ACTIVITY - 1), None, now).is_some());
        assert_eq!(offered(&base, false, false, Some(ACTIVITY), None, now), None, "the same moment is not later");
        assert_eq!(offered(&base, false, false, Some(ACTIVITY + 1), None, now), None);
        assert_eq!(offered(&base, false, false, Some(T0), None, now), None, "this device played after");

        // 4. this device is playing
        assert_eq!(offered(&base, false, true, None, None, now), None);

        // 5. the stamp was dismissed; a new stamp is offered again
        assert_eq!(offered(&base, false, false, None, Some(7), now), None);
        assert!(offered(&base, false, false, None, Some(8), now).is_some());
        let mut newer = base;
        newer.state.stamp = 8;
        assert_eq!(offered(&newer, false, false, None, Some(7), now).unwrap().stamp, 8);
    }

    #[test]
    fn a_state_that_never_played_offers_nothing() {
        let state = base_state(3);
        let s = from_snapshot(&snap(queue(names(3), 1, false), 1000), Status::Paused, None, &lookup, 1);
        assert_eq!(s.played_ago_ms, NEVER_PLAYED_MS);
        assert_eq!(offered(&Remembered::new(s, T0), false, false, None, None, T0), None);
        assert_eq!(state.items.len(), 3);
    }

    #[test]
    fn a_state_that_was_playing_when_the_link_was_lost_is_offered_where_it_must_have_got_to() {
        let mut r = remembered_paused();
        r.state.status = Status::Playing;
        r.state.played_ago_ms = 0;
        r.state.position_ms = 10_000;
        // Still up: nothing to offer. The playing track is not "left".
        assert_eq!(offered(&r, true, false, None, None, T0 + 5_000), None);
        // Lost with no heartbeat since the state: its position plus the time it was heard.
        r.lost_at = Some(T0 + 25_000);
        assert_eq!(offered(&r, false, false, None, None, T0 + 60_000).unwrap().position_ms, 35_000);
        // A heartbeat said where it was: that, plus what passed from it to the loss.
        r.heard_at = T0 + 20_000;
        r.last_at = Some(100_000);
        assert_eq!(offered(&r, false, false, None, None, T0 + 60_000).unwrap().position_ms, 105_000);
        // Never past the end.
        r.last_at = Some(199_500);
        assert_eq!(offered(&r, false, false, None, None, T0 + 60_000).unwrap().position_ms, 199_000);
        // The loss, not the state, dates the activity: lost 13 h ago is too old even if heard 1 h ago.
        let now = T0 + 25_000 + 12 * HOUR;
        assert!(offered(&r, false, false, None, None, now).is_some());
        assert_eq!(offered(&r, false, false, None, None, now + 1), None);
        // And it must be later than the local playback.
        assert_eq!(offered(&r, false, false, Some(T0 + 25_000), None, T0 + 60_000), None);
        assert!(offered(&r, false, false, Some(T0 + 24_999), None, T0 + 60_000).is_some());
        // A restart that never saw the loss counts the last time it was heard.
        r.lost_at = None;
        r.last_at = Some(100_000);
        assert_eq!(offered(&r, false, false, None, None, T0 + 60_000).unwrap().position_ms, 100_000);
    }

    #[test]
    fn a_heartbeat_moves_a_playing_state_and_leaves_a_paused_one_dated() {
        let mut r = remembered_paused();
        r.pinged(Some(5), T0 + 30_000);
        assert_eq!((r.heard_at, r.last_at), (T0, None), "a paused state doesn't move with pings");
        let mut r = remembered_paused();
        r.state.status = Status::Playing;
        r.pinged(Some(5), T0 + 30_000);
        assert_eq!((r.heard_at, r.last_at), (T0 + 30_000, Some(5)));
        r.pinged(None, T0 + 60_000);
        assert_eq!((r.heard_at, r.last_at), (T0 + 30_000, Some(5)), "a ping without a position says nothing");
        r.lost(T0 + 70_000);
        assert_eq!(r.lost_at, Some(T0 + 70_000));
        let mut fresh = remembered_paused().state;
        fresh.stamp = 9;
        r.with_state(fresh, T0 + 80_000);
        assert_eq!((r.state.stamp, r.heard_at, r.lost_at, r.last_at), (9, T0 + 80_000, None, None), "a new state starts over");
    }

    fn open_db() -> (tempfile::TempDir, Db) {
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open(&dir.path().join("t.db")).unwrap();
        (dir, db)
    }

    #[test]
    fn the_remembered_state_is_stored_loaded_and_forgotten() {
        let (_dir, db) = open_db();
        assert_eq!(remembered(&db).unwrap(), None);
        let mut r = remembered_paused();
        r.lost_at = Some(T0 + 5);
        r.last_at = Some(77);
        remember(&db, &r).unwrap();
        assert_eq!(remembered(&db).unwrap(), Some(r.clone()));
        // The key and the camelCase names are the contract's.
        let raw: String = db
            .read(|c| Ok(c.query_row("SELECT value FROM settings WHERE key = 'peer_play_state'", [], |row| row.get(0))?))
            .unwrap();
        assert!(raw.contains("\"heardAt\"") && raw.contains("\"lostAt\"") && raw.contains("\"lastAt\""), "{raw}");
        // A newer one replaces it.
        r.state.stamp = 8;
        remember(&db, &r).unwrap();
        assert_eq!(remembered(&db).unwrap().unwrap().state.stamp, 8);
        forget(&db).unwrap();
        assert_eq!(remembered(&db).unwrap(), None);
        forget(&db).unwrap();
        // The library's own clearing (unpairing) empties the same slot.
        remember(&db, &r).unwrap();
        db.write(|t| peer_store::clear_play_state(t)).unwrap();
        assert_eq!(remembered(&db).unwrap(), None);
    }

    #[test]
    fn a_stored_state_without_the_optional_fields_still_loads() {
        let (_dir, db) = open_db();
        settings::set(&db, peer_store::PLAY_STATE_KEY, &serde_json::json!({"state": {"stamp": 3}, "heardAt": 5})).unwrap();
        let r = remembered(&db).unwrap().unwrap();
        assert_eq!((r.state.stamp, r.heard_at, r.lost_at, r.last_at), (3, 5, None, None));
    }

    // -----------------------------------------------------------------------------------------
    // The link slot
    // -----------------------------------------------------------------------------------------

    #[test]
    fn the_newest_link_replaces_the_older_and_an_old_one_cant_clear_the_slot() {
        let mut slot = Newest::default();
        assert!(slot.get().is_none());
        let (first, replaced) = slot.keep_newest("one");
        assert_eq!((replaced, slot.get()), (None, Some(&"one")));
        let (second, replaced) = slot.keep_newest("two");
        assert_eq!((replaced, slot.get()), (Some("one"), Some(&"two")));
        assert_ne!(first, second);
        assert!(!slot.release(first), "the replaced link ending must not empty the slot");
        assert_eq!(slot.get(), Some(&"two"));
        assert!(slot.release(second));
        assert!(slot.get().is_none());
        assert!(!slot.release(second));
        slot.keep_newest("three");
        assert_eq!(slot.clear(), Some("three"));
        assert_eq!(slot.clear(), None);
    }

    // -----------------------------------------------------------------------------------------
    // T017: drive
    // -----------------------------------------------------------------------------------------

    use crate::peer::wire::{Session, SessionRx, SessionTx};
    use tokio::io::{ReadHalf, WriteHalf};
    use tokio::task::JoinHandle;

    const PSK: [u8; 32] = [9; 32];

    async fn sessions(buffer: usize) -> (Session<DuplexStream>, Session<DuplexStream>) {
        let (a, mut b) = tokio::io::duplex(buffer);
        let client = Session::client(a, "client", &PSK, false);
        let server = async move {
            let hello = read_hello(&mut b).await?;
            Session::server(b, &hello, "server", &PSK).await
        };
        let (c, s) = tokio::join!(client, server);
        (c.unwrap(), s.unwrap())
    }

    fn item_state(stamp: u64, status: Status) -> PlayState {
        PlayState {
            stamp,
            status,
            items: vec![CarryItem { track: pt("t0"), origin: Origin::User }],
            current: Some(0),
            position_ms: 1000,
            ..PlayState::default()
        }
    }

    fn state(stamp: u64) -> PlayState {
        item_state(stamp, Status::Paused)
    }

    #[derive(Default)]
    struct FakeHost {
        own: Mutex<Option<PlayState>>,
        answer: Mutex<Option<Refuse>>,
        taken: Mutex<Vec<PlayState>>,
        heard: Mutex<Vec<(Remembered, bool)>>,
    }

    impl Host for FakeHost {
        fn state(&self) -> Option<PlayState> {
            self.own.lock().unwrap().clone()
        }
        fn take_over(&self, state: PlayState) -> Result<(), Refuse> {
            self.taken.lock().unwrap().push(state);
            self.answer.lock().unwrap().clone().map_or(Ok(()), Err)
        }
        fn heard(&self, remembered: &Remembered, link_up: bool) {
            self.heard.lock().unwrap().push((remembered.clone(), link_up));
        }
    }

    impl FakeHost {
        /// The stamps of the states heard while the link was up, in order.
        fn stamps(&self) -> Vec<u64> {
            self.heard.lock().unwrap().iter().filter(|(_, up)| *up).map(|(r, _)| r.state.stamp).collect()
        }
        fn last(&self) -> (Remembered, bool) {
            self.heard.lock().unwrap().last().cloned().unwrap()
        }
        fn taken(&self) -> usize {
            self.taken.lock().unwrap().len()
        }
    }

    struct Side {
        out: mpsc::Sender<Out>,
        host: Arc<FakeHost>,
        end: JoinHandle<End>,
    }

    fn run(live: Live<DuplexStream>) -> Side {
        let (out, outbox) = mpsc::channel(64);
        let host = Arc::new(FakeHost::default());
        let end = tokio::spawn(drive(live, host.clone(), outbox));
        Side { out, host, end }
    }

    /// Two ends of one live connection; each has been told the other's state (stamps 2000 and 1000).
    async fn pair_of_sides() -> (Side, Side) {
        let (c, s) = sessions(1 << 16).await;
        (
            run(Live { session: c, peer_state: Some(state(2000)) }),
            run(Live { session: s, peer_state: Some(state(1000)) }),
        )
    }

    /// One end running [`drive`] and the other held by the test, which speaks raw frames.
    async fn side_and_raw() -> (Side, SessionTx<WriteHalf<DuplexStream>>, SessionRx<ReadHalf<DuplexStream>>) {
        let (c, s) = sessions(1 << 16).await;
        let (tx, rx) = s.split();
        (run(Live { session: c, peer_state: None }), tx, rx)
    }

    /// Lets everything that can run, run (time is paused, so it also lets nothing else pass).
    async fn settle() {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }

    async fn transfer(side: &Side, stamp: u64) -> oneshot::Receiver<Result<(), TransferFailure>> {
        let (reply, answer) = oneshot::channel();
        side.out.send(Out::Transfer { state: state(stamp), reply }).await.unwrap();
        answer
    }

    #[tokio::test(start_paused = true)]
    async fn states_go_both_ways_and_the_handshake_state_is_heard_first() {
        let (a, b) = pair_of_sides().await;
        settle().await;
        assert_eq!(a.host.stamps(), [2000]);
        assert_eq!(b.host.stamps(), [1000]);
        a.out.send(Out::State(state(5))).await.unwrap();
        b.out.send(Out::State(state(6))).await.unwrap();
        settle().await;
        assert_eq!(b.host.stamps(), [1000, 5]);
        assert_eq!(a.host.stamps(), [2000, 6]);
        let (r, up) = b.host.last();
        assert!(up && r.lost_at.is_none() && r.heard_at > 0);
        assert_eq!(r.state, state(5));
    }

    #[tokio::test(start_paused = true)]
    async fn a_peer_with_no_state_is_heard_as_an_empty_one() {
        let (side, _tx, _rx) = side_and_raw().await;
        settle().await;
        let (r, up) = side.host.last();
        assert!(up);
        assert_eq!(r.state, PlayState::default());
    }

    #[tokio::test(start_paused = true)]
    async fn ten_states_in_a_hundred_milliseconds_make_two_frames_and_the_last_wins() {
        let (a, b) = pair_of_sides().await;
        for stamp in 1..=10 {
            a.out.send(Out::State(state(stamp))).await.unwrap();
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(b.host.stamps(), [1000, 1], "the first goes out at once");
        tokio::time::sleep(Duration::from_secs(2)).await;
        assert_eq!(b.host.stamps(), [1000, 1, 10], "the burst's newest follows after a second, nothing between");
    }

    #[tokio::test(start_paused = true)]
    async fn states_never_go_out_faster_than_one_a_second() {
        let (a, b) = pair_of_sides().await;
        for stamp in 1..=30 {
            a.out.send(Out::State(state(stamp))).await.unwrap();
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        tokio::time::sleep(Duration::from_secs(2)).await;
        let got = b.host.stamps();
        assert!(got.len() <= 1 + 4, "30 states in 3 s: {got:?}");
        assert_eq!(*got.last().unwrap(), 30, "the newest always arrives");
        assert!(got[1..].windows(2).all(|w| w[0] < w[1]), "in order: {got:?}");
    }

    #[tokio::test(start_paused = true)]
    async fn a_transfer_is_taken_over_and_answered_ok() {
        let (a, b) = pair_of_sides().await;
        let answer = transfer(&a, 42).await;
        assert_eq!(answer.await.unwrap(), Ok(()));
        let taken = b.host.taken.lock().unwrap().clone();
        assert_eq!(taken, [state(42)]);
        assert_eq!(b.host.stamps(), [1000, 42], "the other side's state is remembered from it");
        assert_eq!(a.host.taken(), 0);
        // Another one goes through the same way, with its own id.
        assert_eq!(transfer(&a, 43).await.await.unwrap(), Ok(()));
        assert_eq!(b.host.taken(), 2);
    }

    #[tokio::test(start_paused = true)]
    async fn a_refused_transfer_reaches_the_senders_reply() {
        let (a, b) = pair_of_sides().await;
        for refuse in [Refuse::Nothing, Refuse::Busy, Refuse::Failed("нет звука".into())] {
            *b.host.answer.lock().unwrap() = Some(refuse.clone());
            assert_eq!(transfer(&a, 1).await.await.unwrap(), Err(TransferFailure::Refused(refuse)));
        }
        // A state that fails validation never reaches the host.
        *b.host.answer.lock().unwrap() = None;
        let taken = b.host.taken();
        let mut bad = state(1);
        bad.current = Some(9);
        let (reply, answer) = oneshot::channel();
        a.out.send(Out::Transfer { state: bad, reply }).await.unwrap();
        assert_eq!(answer.await.unwrap(), Err(TransferFailure::Refused(Refuse::Invalid)));
        assert_eq!(b.host.taken(), taken);
    }

    #[tokio::test(start_paused = true)]
    async fn an_unanswered_transfer_times_out_after_ten_seconds_and_a_late_answer_is_ignored() {
        let (a, mut tx, mut rx) = side_and_raw().await;
        let t0 = Instant::now();
        let answer = transfer(&a, 1).await;
        let Msg::Transfer { id, state: sent } = rx.recv().await.unwrap() else { panic!("not a transfer") };
        assert_eq!(sent, state(1));
        assert_eq!(answer.await.unwrap(), Err(TransferFailure::Timeout));
        let waited = t0.elapsed();
        assert!(waited >= TRANSFER_TIMEOUT && waited < TRANSFER_TIMEOUT + Duration::from_millis(100), "{waited:?}");
        // The answer comes too late: nothing happens, the link lives, the next transfer has a new id.
        tx.send(&Msg::TransferDone { id, result: TransferResult::Ok }).await.unwrap();
        let answer = transfer(&a, 2).await;
        let Msg::Transfer { id: second, .. } = rx.recv().await.unwrap() else { panic!("not a transfer") };
        assert_ne!(id, second);
        tx.send(&Msg::TransferDone { id: second + 100, result: TransferResult::Refused(Refuse::Nothing) }).await.unwrap();
        tx.send(&Msg::TransferDone { id: second, result: TransferResult::Ok }).await.unwrap();
        assert_eq!(answer.await.unwrap(), Ok(()));
        assert!(!a.end.is_finished());
    }

    #[tokio::test(start_paused = true)]
    async fn a_second_transfer_while_one_waits_is_busy_at_once() {
        let (a, _tx, mut rx) = side_and_raw().await;
        let first = transfer(&a, 1).await;
        let second = transfer(&a, 2).await;
        assert_eq!(second.await.unwrap(), Err(TransferFailure::Refused(Refuse::Busy)));
        assert!(matches!(rx.recv().await.unwrap(), Msg::Transfer { .. }));
        drop(first);
    }

    #[tokio::test(start_paused = true)]
    async fn transfers_sent_at_once_from_both_sides_are_both_busy() {
        let (a, b) = pair_of_sides().await;
        // Both queue a transfer before either link has run: each sends its own before it
        // can hear the other's.
        let from_a = transfer(&a, 1).await;
        let from_b = transfer(&b, 2).await;
        assert_eq!(from_a.await.unwrap(), Err(TransferFailure::Refused(Refuse::Busy)));
        assert_eq!(from_b.await.unwrap(), Err(TransferFailure::Refused(Refuse::Busy)));
        assert_eq!((a.host.taken(), b.host.taken()), (0, 0), "nobody started playing");
        // Afterwards both can send again.
        assert_eq!(transfer(&a, 3).await.await.unwrap(), Ok(()));
    }

    #[tokio::test(start_paused = true)]
    async fn a_quiet_link_stays_up_past_seventy_five_seconds_on_pings_and_pongs() {
        let (a, b) = pair_of_sides().await;
        tokio::time::sleep(Duration::from_secs(200)).await;
        assert!(!a.end.is_finished() && !b.end.is_finished());
        assert!(a.host.heard.lock().unwrap().len() >= 6, "pings were heard");
        assert!(b.host.heard.lock().unwrap().len() >= 6);
        assert!(a.host.heard.lock().unwrap().iter().all(|(_, up)| *up));
        // Dropping one outbox closes the link cleanly; the other side sees it close.
        drop(a.out);
        assert!(matches!(a.end.await.unwrap(), End::Local));
        assert!(matches!(b.end.await.unwrap(), End::Failed(PeerError::Closed)));
        let (r, up) = b.host.last();
        assert!(!up && r.lost_at.is_some());
    }

    #[tokio::test(start_paused = true)]
    async fn a_silent_peer_is_pinged_then_given_up_on_at_seventy_five_seconds() {
        let (a, _tx, mut rx) = side_and_raw().await;
        let t0 = Instant::now();
        let end = a.end.await.unwrap();
        assert!(matches!(end, End::Silent), "{end:?}");
        let waited = t0.elapsed();
        assert!(waited >= DEAD_AFTER && waited < DEAD_AFTER + Duration::from_millis(100), "{waited:?}");
        let (r, up) = a.host.last();
        assert!(!up && r.lost_at.is_some(), "the host is told the link is down");
        // The silent side was pinged after 30 s and again after 60 s, nothing else.
        let mut pings = 0;
        while let Ok(msg) = rx.recv().await {
            assert!(matches!(msg, Msg::Ping { at: None }), "{msg:?}");
            pings += 1;
        }
        assert_eq!(pings, 2);
    }

    #[tokio::test(start_paused = true)]
    async fn a_ping_carries_the_live_position_while_playing() {
        let (a, _tx, mut rx) = side_and_raw().await;
        let mut playing = item_state(1, Status::Playing);
        playing.position_ms = 4242;
        *a.host.own.lock().unwrap() = Some(playing);
        assert!(matches!(rx.recv().await.unwrap(), Msg::Ping { at: Some(4242) }));
        *a.host.own.lock().unwrap() = Some(state(2));
        assert!(matches!(rx.recv().await.unwrap(), Msg::Ping { at: None }));
    }

    #[tokio::test(start_paused = true)]
    async fn a_heartbeat_updates_what_the_host_remembers_of_a_playing_state() {
        let (a, mut tx, mut rx) = side_and_raw().await;
        tx.send(&Msg::State { state: item_state(3, Status::Playing) }).await.unwrap();
        tx.send(&Msg::Ping { at: Some(5000) }).await.unwrap();
        assert_eq!(rx.recv().await.unwrap(), Msg::Pong);
        let (r, up) = a.host.last();
        assert!(up);
        assert_eq!((r.state.stamp, r.last_at), (3, Some(5000)));
    }

    #[tokio::test(start_paused = true)]
    async fn frames_a_build_doesnt_know_are_ignored_and_the_link_stays_up() {
        let (a, mut tx, mut rx) = side_and_raw().await;
        tx.send(&Msg::Unknown).await.unwrap();
        tx.send(&Msg::Unknown).await.unwrap();
        tx.send(&Msg::Watch { state: None }).await.unwrap();
        tx.send(&Msg::Ack).await.unwrap();
        settle().await;
        assert!(!a.end.is_finished());
        tx.send(&Msg::State { state: state(5) }).await.unwrap();
        settle().await;
        assert_eq!(a.host.stamps(), [0, 5]);
        // Unknown frames count as life: a peer that only sends them is not dead.
        for _ in 0..10 {
            tokio::time::sleep(Duration::from_secs(30)).await;
            tx.send(&Msg::Unknown).await.unwrap();
        }
        assert!(!a.end.is_finished());
        drop(rx.recv().await);
    }

    #[tokio::test(start_paused = true)]
    async fn an_invalid_state_from_the_other_side_is_ignored() {
        let (a, mut tx, _rx) = side_and_raw().await;
        let mut bad = state(9);
        bad.items = vec![bad.items[0].clone(); MAX_ITEMS + 1];
        tx.send(&Msg::State { state: bad }).await.unwrap();
        tx.send(&Msg::State { state: state(10) }).await.unwrap();
        settle().await;
        assert_eq!(a.host.stamps(), [0, 10]);
        assert!(!a.end.is_finished());
    }

    #[tokio::test(start_paused = true)]
    async fn dropping_the_outbox_writes_what_was_queued_then_closes_cleanly() {
        let (a, _tx, mut rx) = side_and_raw().await;
        a.out.send(Out::State(state(1))).await.unwrap();
        a.out.send(Out::State(state(2))).await.unwrap();
        drop(a.out);
        assert!(matches!(a.end.await.unwrap(), End::Local));
        assert_eq!(rx.recv().await.unwrap(), Msg::State { state: state(1) });
        assert!(matches!(rx.recv().await, Err(PeerError::Closed)), "then the connection is closed");
        let (_, up) = a.host.last();
        assert!(!up);
    }

    #[tokio::test(start_paused = true)]
    async fn a_transfer_waiting_when_the_link_closes_fails_as_closed() {
        let (a, tx, rx) = side_and_raw().await;
        let answer = transfer(&a, 1).await;
        settle().await;
        drop((tx, rx));
        assert_eq!(answer.await.unwrap(), Err(TransferFailure::Closed));
        assert!(matches!(a.end.await.unwrap(), End::Failed(PeerError::Closed)));
    }

    #[tokio::test(start_paused = true)]
    async fn large_states_sent_at_once_from_both_sides_dont_block_each_other() {
        // Each state is far larger than the pipe between them: with sending inside the read
        // loop both sides would wait for the other to read.
        let (c, s) = sessions(1 << 12).await;
        let (a, b) = (run(Live { session: c, peer_state: None }), run(Live { session: s, peer_state: None }));
        let big = |stamp| {
            let ids = names(MAX_ITEMS);
            state_of_with(stamp, ids)
        };
        a.out.send(Out::State(big(1))).await.unwrap();
        b.out.send(Out::State(big(2))).await.unwrap();
        settle().await;
        assert_eq!(a.host.stamps(), [0, 2]);
        assert_eq!(b.host.stamps(), [0, 1]);
    }

    fn state_of_with(stamp: u64, ids: Vec<TrackId>) -> PlayState {
        let mut s = state_of(queue(ids, 5, false));
        s.stamp = stamp;
        s
    }

    // -----------------------------------------------------------------------------------------
    // T018: a second watch from the same device replaces the first link
    // -----------------------------------------------------------------------------------------

    async fn paired_dbs() -> (tempfile::TempDir, Db, tempfile::TempDir, Db) {
        let (d1, pc) = open_db();
        let (d2, phone) = open_db();
        let code = PairCode::new("PC", crate::peer::PORT, vec!["127.0.0.1".into()], now_s()).unwrap();
        let (a, b) = tokio::io::duplex(1 << 16);
        let (served, paired) = tokio::join!(crate::peer::serve(b, &pc, Some(&code)), pair(a, &phone, &code));
        assert!(matches!(served.unwrap(), Served::Paired(_)));
        paired.unwrap();
        (d1, pc, d2, phone)
    }

    /// Waits (in real time) until `cond` holds.
    async fn until(cond: impl Fn() -> bool) {
        for _ in 0..500 {
            if cond() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("timed out");
    }

    #[tokio::test]
    async fn a_second_watch_from_the_same_device_replaces_the_first_link() {
        let (_d1, pc, _d2, phone) = paired_dbs().await;
        let pc_host = Arc::new(FakeHost::default());
        let phone_hosts = [Arc::new(FakeHost::default()), Arc::new(FakeHost::default())];
        let mut slot: Newest<mpsc::Sender<Out>> = Newest::default();
        let mut ends = Vec::new();
        let mut phone_outs = Vec::new();
        let mut tickets = Vec::new();

        for (i, phone_host) in phone_hosts.iter().enumerate() {
            let (a, b) = tokio::io::duplex(1 << 16);
            let (served, live) = tokio::join!(
                serve_with(b, &pc, None, || None),
                watch(a, &phone, Some("127.0.0.1:47821"), Some(state(100 + i as u64)))
            );
            let Served::Live(on_pc) = served.unwrap() else { panic!("not live") };
            // The server's link slot: the new outbox goes in, the old one comes out and is dropped.
            let (out, outbox) = mpsc::channel(8);
            let (ticket, old) = slot.keep_newest(out);
            assert_eq!(old.is_some(), i == 1, "the second watch replaces the first");
            drop(old);
            tickets.push(ticket);
            let host = pc_host.clone();
            ends.push(tokio::spawn(drive(*on_pc, host, outbox)));
            let (phone_out, phone_outbox) = mpsc::channel(8);
            phone_outs.push(phone_out);
            tokio::spawn(drive(live.unwrap(), phone_host.clone(), phone_outbox));
        }

        // The first link on the PC ended on its own; the phone's end of it saw it close.
        let first = tokio::time::timeout(Duration::from_secs(5), ends.remove(0)).await.unwrap().unwrap();
        assert!(matches!(first, End::Local), "{first:?}");
        until(|| phone_hosts[0].heard.lock().unwrap().last().is_some_and(|(_, up)| !*up)).await;
        // Its cleanup finds the slot taken by the newer link and leaves it.
        assert!(!slot.release(tickets[0]));
        assert!(slot.get().is_some());

        // The second link works both ways.
        phone_outs[1].send(Out::State(state(7))).await.unwrap();
        until(|| pc_host.stamps().contains(&7)).await;
        slot.get().unwrap().send(Out::State(state(8))).await.unwrap();
        until(|| phone_hosts[1].stamps().contains(&8)).await;
        assert!(!ends[0].is_finished());
        // The old phone-side link saw nothing of it.
        assert!(!phone_hosts[0].stamps().contains(&8));
        assert!(slot.release(tickets[1]));
    }
}
