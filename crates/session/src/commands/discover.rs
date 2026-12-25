//! «Поиск новых интересов» (specs/012-discovery-game), the PC side: a round of swipe cards, each
//! a 30 s fragment of a song the owner has not heard, played through the player's preview mode.
//!
//! The interface asks for every fragment itself (`discover_play`: the first card, the one after
//! a verdict, after an undo, a replacement, a retry); the core never starts a fragment on its own
//! except to prefetch the *next* card's stream. A verdict only counts for the round's current
//! card, so a double swipe or one for an old card is ignored.
//!
//! Everything works through [`Env`] (the library, the player, the pool builder, the stream
//! resolver and the events to the interface) so the tests run it with fakes: no sound device, no
//! network, no window. [`Session`] is the real [`Env`].
//!
//! Player events are filtered by [`on_player_event`]: while the game holds the player, Last.fm,
//! Discord, SMTC and the carry pushes hear nothing about the cards (they must not scrobble or
//! announce a 30 s fragment). The player calls its sink with its own lock held, so nothing here
//! may call into the player from that path: the filter keys on the ids of the round's cards,
//! never on `Player::is_previewing`.
//!
//! Events: `discover:preview` ([`PreviewEvent`]), `discover:replace` ([`ReplaceEvent`]),
//! `discover:ended` ([`EndedEvent`]).

use super::{CmdResult, blocking};
use crate::state::Session;
use mixtape_core::{AppError, ArtistRef, ErrorKind, PlaylistId, Track, TrackId, tr};
use mixtape_library::discover::{
    self as lib, MIN_ROUND, PREVIEW_MS, RESERVE, Ranked, ROUND_SIZES, preview_window,
};
use mixtape_library::discover_store::{self as store, Verdict};
use mixtape_library::{Db, live, repo, settings};
use mixtape_player::{EndPreview, PlaybackState, Player, PlayerEvent, QueueContext, Status};
use mixtape_sync::discover::{Pool, finds_title};
use mixtape_yt::api::{VideoKind, YtTrack};
use mixtape_yt::resolver::ResolvedStream;
use serde::Serialize;
use std::collections::{HashMap, HashSet, VecDeque};
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard};
use tauri::State;
use ts_rs::TS;

/// A pool is reused for this long (plan «Rules»).
const POOL_TTL_MS: i64 = 30 * 60 * 1000;
/// Setting: the last round size the owner chose (a JSON number).
const SIZE_KEY: &str = "discover_round_size";
/// The round size when none was chosen yet (owner, 2026-12-10).
const DEFAULT_SIZE: usize = 15;

// ---- What the interface sees ----

/// What the start card needs.
#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct DiscoverStatus {
    pub online: bool,
    /// A YouTube Music guest: cards work, the heart does not.
    pub guest: bool,
    pub round_size: u32,
    /// How many tracks «Находки» holds.
    pub finds: u32,
}

/// Why a card was picked; the chip on it.
#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase", tag = "kind")]
#[ts(export)]
pub enum Reason {
    LikeArtist { artist: String },
    NewRelease,
    Chart { rank: u16 },
    ForYou,
    Popular,
}

impl From<&lib::Reason> for Reason {
    fn from(r: &lib::Reason) -> Self {
        match r {
            lib::Reason::LikeArtist(a) => Self::LikeArtist { artist: a.clone() },
            lib::Reason::NewRelease => Self::NewRelease,
            lib::Reason::Chart(n) => Self::Chart { rank: *n },
            lib::Reason::ForYou => Self::ForYou,
            lib::Reason::Popular => Self::Popular,
        }
    }
}

/// One swipe card. `start_ms`/`len_ms` are the fragment as far as the length is known up front;
/// a card from the home feed or a chart has none (0, 0) until the stream is resolved, and the
/// `discover:preview` `playing` event then carries the real window.
#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct Card {
    pub track: Track,
    pub reason: Reason,
    #[ts(type = "number")]
    pub start_ms: u64,
    #[ts(type = "number")]
    pub len_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct Round {
    pub id: String,
    /// The round's own cards; the reserve stays in the core and replaces failed ones.
    pub cards: Vec<Card>,
    /// Fewer cards than asked for: not enough new songs.
    pub short: bool,
    /// Nothing played and nothing liked yet: the cards are what is popular.
    pub empty_history: bool,
}

/// Where the round stands after a verdict.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct Progress {
    /// Cards judged so far (undone ones do not count).
    pub judged: u32,
    pub finds: u32,
    /// Cards in the round now (replacements keep it, a drained reserve lowers it).
    pub total: u32,
    /// Every card is judged: ask for the summary.
    pub done: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct Summary {
    /// The round's finds in swipe order.
    pub finds: Vec<Track>,
    pub judged: u32,
    pub total: u32,
    /// The reserve ran out after replacements, or the round started short.
    pub short: bool,
    /// «Находки», to open it; `None` while it holds nothing.
    pub playlist_id: Option<PlaylistId>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum PreviewState {
    Loading,
    Playing,
    Ended,
    Failed,
}

/// `discover:preview`: how the current card's fragment is doing.
#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct PreviewEvent {
    pub track_id: TrackId,
    pub state: PreviewState,
    /// The fragment's window, on `playing` (the length was unknown for some cards before).
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub start_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub len_ms: Option<u64>,
}

/// `discover:replace`: a card could not play and was swapped for the next one in the reserve (or
/// dropped, `card: null`, when the reserve is empty). No verdict was made for it.
#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ReplaceEvent {
    pub round_id: String,
    pub failed: TrackId,
    pub card: Option<Card>,
}

/// `discover:ended`: something else started playing, so the round is over and the old queue is
/// not coming back.
#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct EndedEvent {
    pub round_id: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum DiscoverErrorKind {
    /// No network: nothing was asked.
    Offline,
    /// Too few new songs for a round; `report` says why candidates were left out.
    Empty,
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum DropReason {
    Played,
    Liked,
    Judged,
    HeardArtist,
    Duplicate,
    NotYouTube,
}

#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct DropCount {
    pub reason: DropReason,
    pub count: u32,
}

/// Why `discover_start` gave no round. Shaped like `AppError` (`kind` and `message`) so a generic
/// handler still works; `report` is filled for `empty`.
#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct DiscoverError {
    pub kind: DiscoverErrorKind,
    pub message: String,
    pub report: Vec<DropCount>,
    pub empty_history: bool,
}

impl DiscoverError {
    fn offline() -> Self {
        Self {
            kind: DiscoverErrorKind::Offline,
            message: tr(
                "Needs the internet",
                "Потрібен інтернет",
                "Нужен интернет",
            )
            .to_owned(),
            report: Vec::new(),
            empty_history: false,
        }
    }
}

impl From<AppError> for DiscoverError {
    fn from(e: AppError) -> Self {
        // A pool whose every call failed on the network is the same as being offline.
        let kind = if e.kind == ErrorKind::Network {
            DiscoverErrorKind::Offline
        } else {
            DiscoverErrorKind::Failed
        };
        Self { kind, message: e.message, report: Vec::new(), empty_history: false }
    }
}

fn report_of(r: &std::collections::BTreeMap<lib::Drop, u32>) -> Vec<DropCount> {
    r.iter()
        .map(|(d, n)| DropCount {
            reason: match d {
                lib::Drop::Played => DropReason::Played,
                lib::Drop::Liked => DropReason::Liked,
                lib::Drop::Judged => DropReason::Judged,
                lib::Drop::HeardArtist => DropReason::HeardArtist,
                lib::Drop::Duplicate => DropReason::Duplicate,
                lib::Drop::NotYouTube => DropReason::NotYouTube,
            },
            count: *n,
        })
        .collect()
}

// ---- The state in the session ----

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    /// No fragment is asked for: before the first `discover_play`, after a verdict, over.
    Idle,
    Loading,
    Playing,
    Ended,
    Failed,
}

/// A verdict made in the round, with what it needs to be taken back.
#[derive(Debug, Clone)]
struct Judged {
    /// The card's place in the deck.
    index: usize,
    id: TrackId,
    verdict: Verdict,
    /// The verdict (and when) that was there before this one, restored on undo.
    prev: Option<(Verdict, i64)>,
    /// This verdict put the track into «Находки».
    added: bool,
}

struct Live {
    id: String,
    deck: Vec<Card>,
    reserve: VecDeque<Card>,
    /// The current card; `deck.len()` once every card is judged.
    index: usize,
    judged: Vec<Judged>,
    short: bool,
    phase: Phase,
    /// Numbers the fragments asked for; work started for an older one stops.
    ticket: u64,
    /// The player's generation of the current fragment (0 until `preview` returned).
    player_gen: u64,
    window: Option<(u64, u64)>,
    /// Lengths found when the streams were resolved (cards from feeds have none).
    resolved: HashMap<TrackId, u64>,
    /// Every card of the round, reserve included: the player events that belong to the game.
    all_ids: HashSet<TrackId>,
    /// The player confirmed it plays a card of this round.
    entered: bool,
    /// The summary was asked for.
    ended: bool,
    /// A `discover_play` for the next card that arrived before the verdict for this one.
    queued_play: Option<TrackId>,
}

impl Live {
    fn current(&self) -> Option<&Card> {
        self.deck.get(self.index)
    }

    fn current_id(&self) -> Option<&TrackId> {
        self.current().map(|c| &c.track.id)
    }

    fn done(&self) -> bool {
        self.index >= self.deck.len()
    }

    fn finds(&self) -> u32 {
        self.judged.iter().filter(|j| j.verdict == Verdict::Find).count() as u32
    }

    fn progress(&self) -> Progress {
        Progress {
            judged: self.judged.len() as u32,
            finds: self.finds(),
            total: self.deck.len() as u32,
            done: self.done(),
        }
    }
}

struct Cached {
    pool: Pool,
    /// Cards already shown from this pool, so the next round takes new ones.
    taken: HashSet<TrackId>,
}

impl Cached {
    fn available(&self) -> Vec<Ranked> {
        self.pool
            .ranked
            .iter()
            .filter(|r| !self.taken.contains(&r.candidate.id))
            .cloned()
            .collect()
    }
}

#[derive(Default)]
struct Inner {
    next_round: u64,
    /// The game holds the player: from the first round started until `discover_close`, or until
    /// something else starts playing.
    active: bool,
    round: Option<Live>,
    pool: Option<Cached>,
    /// The last state seen outside the game, to tell the outside world it paused when a first
    /// fragment takes over.
    held: Option<PlaybackState>,
}

#[derive(Default)]
pub struct DiscoverState {
    inner: Mutex<Inner>,
    /// Serialises starting a fragment (check, then the player call), so two asks cannot cross.
    /// Never taken by the event filter: the player calls it with its own lock held.
    serial: Mutex<()>,
}

impl DiscoverState {
    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Whether the game holds the player now.
    pub fn is_active(&self) -> bool {
        self.lock().active
    }
}

// ---- The seams ----

pub type Task = Pin<Box<dyn Future<Output = ()> + Send>>;

/// The player, as the game needs it.
pub trait Stage: Send + Sync {
    fn preview(&self, id: TrackId, from_ms: u64, until_ms: u64) -> u64;
    fn replay(&self) -> Option<u64>;
    fn full(&self) -> Option<u64>;
    fn pause(&self);
    fn end_preview(&self, how: EndPreview);
    fn play_tracks(&self, ids: Vec<TrackId>, context: QueueContext);
}

impl Stage for Player {
    fn preview(&self, id: TrackId, from_ms: u64, until_ms: u64) -> u64 {
        Player::preview(self, id, from_ms, until_ms)
    }
    fn replay(&self) -> Option<u64> {
        self.preview_replay()
    }
    fn full(&self) -> Option<u64> {
        self.preview_full()
    }
    fn pause(&self) {
        Player::pause(self);
    }
    fn end_preview(&self, how: EndPreview) {
        Player::end_preview(self, how);
    }
    fn play_tracks(&self, ids: Vec<TrackId>, context: QueueContext) {
        Player::play_tracks(self, ids, 0, context);
    }
}

/// What the game needs of the app.
pub trait Env: Send + Sync + 'static {
    fn discover(&self) -> &DiscoverState;
    fn db(&self) -> &Db;
    fn online(&self) -> bool;
    fn guest(&self) -> bool;
    /// The player; with `start` it is started when it isn't running, without it `None` means it
    /// isn't.
    fn stage(&self, start: bool) -> CmdResult<Option<Arc<dyn Stage>>>;
    /// A pool for a round of `n` (taste, sources, ranking).
    fn pool(&self, n: usize, seed: u64, now: i64) -> impl Future<Output = CmdResult<Pool>> + Send;
    /// Writes the cards as `remote` rows (with their covers).
    fn store(&self, tracks: Vec<YtTrack>) -> impl Future<Output = CmdResult<()>> + Send;
    /// Resolves the stream of a track (warming the resolver's cache) and gives its length in ms.
    fn resolve(&self, id: &TrackId) -> impl Future<Output = Result<u64, String>> + Send;
    /// Starts a mix from the tracks (the multi-seed start of «Включить микс»; it picks the radio
    /// seeds itself, at most five spread over the list).
    fn mix(&self, seeds: Vec<TrackId>) -> impl Future<Output = CmdResult<()>> + Send;
    fn spawn(&self, task: Task);
    fn emit_preview(&self, e: &PreviewEvent);
    fn emit_replace(&self, e: &ReplaceEvent);
    fn emit_ended(&self, e: &EndedEvent);
}

impl Env for Session {
    fn discover(&self) -> &DiscoverState {
        &self.discover
    }
    fn db(&self) -> &Db {
        &self.db
    }
    fn online(&self) -> bool {
        self.online.load(std::sync::atomic::Ordering::SeqCst)
    }
    fn guest(&self) -> bool {
        !self.yt.is_authenticated()
    }
    fn stage(&self, start: bool) -> CmdResult<Option<Arc<dyn Stage>>> {
        let player = if start { Some(self.player()?) } else { self.running_player() };
        Ok(player.map(|p| p as Arc<dyn Stage>))
    }
    async fn pool(&self, n: usize, seed: u64, now: i64) -> CmdResult<Pool> {
        mixtape_sync::discover::build_pool(&*self.yt, &self.db, now, seed, n).await
    }
    async fn store(&self, tracks: Vec<YtTrack>) -> CmdResult<()> {
        mixtape_sync::sources::store_tracks(self.yt.http(), &self.db, &self.covers, tracks).await?;
        Ok(())
    }
    async fn resolve(&self, id: &TrackId) -> Result<u64, String> {
        let stream = self.mapped.resolve_one(id).await.map_err(|e| AppError::from(e).message)?;
        card_length(&self.db, id, &stream)
    }
    async fn mix(&self, seeds: Vec<TrackId>) -> CmdResult<()> {
        use tauri::Manager;
        // The report says which radios worked; the game only needs the seeds to play, which
        // `mix_start_seeds` does before any network question.
        super::mix::mix_start_seeds(self.app.state::<Arc<Session>>(), seeds).await.map(|_| ())
    }
    fn spawn(&self, task: Task) {
        tauri::async_runtime::spawn(task);
    }
    fn emit_preview(&self, e: &PreviewEvent) {
        crate::host::emit(&self.app, "discover:preview", e.clone());
    }
    fn emit_replace(&self, e: &ReplaceEvent) {
        crate::host::emit(&self.app, "discover:replace", e.clone());
    }
    fn emit_ended(&self, e: &EndedEvent) {
        crate::host::emit(&self.app, "discover:ended", e.clone());
    }
}

// ---- Cards ----

/// The length of a card's stream. A broadcast has no fragment to cut and no place in the game:
/// it is marked live and refused, so the card is replaced like one that cannot play.
fn card_length(db: &Db, id: &TrackId, stream: &ResolvedStream) -> Result<u64, String> {
    let (on, id2) = (stream.is_live(), id.clone());
    if let Err(e) = db.write(move |t| live::set_live(t, &id2, on, repo::now_ms())) {
        tracing::warn!(%id, error = %e, "the live mark was not stored");
    }
    if on {
        return Err(tr(
            "A live broadcast can't be in the game",
            "Прямий ефір не бере участі у грі",
            "Прямой эфир не участвует в игре",
        )
        .to_owned());
    }
    Ok(stream.duration_ms)
}

fn now_ms() -> i64 {
    repo::now_ms()
}

/// The row a card is stored as. The cover is the candidate's own thumbnail; one that came with
/// none gets the video's own still (`hqdefault`), which the cover fetcher knows how to cut.
fn yt_track(r: &Ranked) -> YtTrack {
    let c = &r.candidate;
    YtTrack {
        id: c.id.clone(),
        title: c.title.clone(),
        artists: c.artists.iter().map(|n| ArtistRef { id: None, name: n.clone() }).collect(),
        album: None,
        duration_ms: c.duration_ms,
        thumbnail: Some(
            c.thumbnail.clone().unwrap_or_else(|| format!("https://i.ytimg.com/vi/{}/hqdefault.jpg", c.id)),
        ),
        kind: if c.is_video { VideoKind::Video } else { VideoKind::Audio },
        track_no: None,
        plays: None,
    }
}

fn card_of(r: &Ranked, track: Track) -> Card {
    let (start_ms, len_ms) = if r.candidate.duration_ms > 0 {
        preview_window(r.candidate.duration_ms)
    } else {
        (0, 0)
    };
    Card { track, reason: Reason::from(&r.reason), start_ms, len_ms }
}

fn clamp_size(size: u32) -> usize {
    let max = ROUND_SIZES.iter().copied().max().unwrap_or(DEFAULT_SIZE);
    (size as usize).clamp(MIN_ROUND, max)
}

fn stored_size(db: &Db) -> usize {
    settings::get_or(db, SIZE_KEY, DEFAULT_SIZE as u32).map_or(DEFAULT_SIZE, clamp_size)
}

// ---- Status ----

pub fn status_now<E: Env + ?Sized>(env: &E) -> CmdResult<DiscoverStatus> {
    Ok(DiscoverStatus {
        online: env.online(),
        guest: env.guest(),
        round_size: stored_size(env.db()) as u32,
        finds: env.db().read(store::finds_count)?,
    })
}

// ---- Starting a round ----

/// Starts a round of about `size` cards (10, 15 or 20; anything else is moved into 5..=20).
/// Offline asks nothing. The pool of the last 30 minutes is reused while it has enough cards left.
/// Nothing plays yet: the interface asks for the first fragment with `discover_play`.
pub async fn start<E: Env>(env: &Arc<E>, size: u32) -> Result<Round, DiscoverError> {
    if !env.online() {
        return Err(DiscoverError::offline());
    }
    let size = clamp_size(size);
    // The player must be there for the whole game (the island starts it lazily).
    env.stage(true)?;
    let now = now_ms();
    let cached = {
        let i = env.discover().lock();
        i.pool
            .as_ref()
            .filter(|c| now - c.pool.built_at < POOL_TTL_MS && c.available().len() >= size)
            .is_some()
    };
    if !cached {
        let seed = now as u64;
        let pool = env.pool(size, seed, now).await?;
        env.discover().lock().pool = Some(Cached { pool, taken: HashSet::new() });
    }
    let (picked, spare, report, empty_history) = {
        let i = env.discover().lock();
        let c = i.pool.as_ref().expect("the pool was just stored");
        let avail = c.available();
        let (picked, spare) = lib::round(&avail, size, RESERVE, c.pool.rules.per_artist);
        (picked, spare, c.pool.report.clone(), c.pool.empty_history)
    };
    let empty = |report: &std::collections::BTreeMap<lib::Drop, u32>| DiscoverError {
        kind: DiscoverErrorKind::Empty,
        message: tr(
            "No new songs found for a round",
            "Не знайшлося нових пісень для раунду",
            "Не нашлось новых песен для раунда",
        )
        .to_owned(),
        report: report_of(report),
        empty_history,
    };
    if picked.len() < MIN_ROUND {
        return Err(empty(&report));
    }
    // The cards (and the reserve behind them) need rows for covers, the player and the playlist.
    let all: Vec<&Ranked> = picked.iter().chain(&spare).collect();
    env.store(all.iter().map(|r| yt_track(r)).collect()).await?;
    let ids: Vec<TrackId> = all.iter().map(|r| r.candidate.id.clone()).collect();
    let e = env.clone();
    let rows: HashMap<TrackId, Track> = blocking(move || Ok(e.db().read(|c| repo::tracks_by_ids(c, &ids))?))
        .await?
        .into_iter()
        .map(|t| (t.id.clone(), t))
        .collect();
    // A card whose row did not land cannot be played or put in a playlist: it is left out.
    let make = |r: &Ranked| rows.get(&r.candidate.id).map(|t| card_of(r, t.clone()));
    let deck: Vec<Card> = picked.iter().filter_map(make).collect();
    let reserve: VecDeque<Card> = spare.iter().filter_map(make).collect();
    if deck.len() < MIN_ROUND {
        return Err(empty(&report));
    }
    let e = env.clone();
    let _ = blocking(move || Ok(settings::set(e.db(), SIZE_KEY, &(size as u32))?)).await;
    let short = deck.len() < size;
    let mut i = env.discover().lock();
    if let Some(c) = i.pool.as_mut() {
        c.taken.extend(deck.iter().map(|c| c.track.id.clone()));
    }
    i.next_round += 1;
    let id = i.next_round.to_string();
    let all_ids = deck.iter().chain(&reserve).map(|c| c.track.id.clone()).collect();
    let round = Round { id: id.clone(), cards: deck.clone(), short, empty_history };
    i.round = Some(Live {
        id,
        deck,
        reserve,
        index: 0,
        judged: Vec::new(),
        short,
        phase: Phase::Idle,
        ticket: 0,
        player_gen: 0,
        window: None,
        resolved: HashMap::new(),
        all_ids,
        entered: false,
        ended: false,
        queued_play: None,
    });
    // A new round while the game already holds the player keeps the old queue's stash: the
    // player's preview mode is still on.
    i.active = true;
    Ok(round)
}

// ---- Playing a fragment ----

/// `discover_play`: starts the fragment of the round's current card. A card that is not the
/// current one is ignored; the next card's ask that came before the verdict for this one waits
/// for it.
pub async fn play<E: Env>(env: &Arc<E>, round_id: &str, track_id: &TrackId) -> CmdResult<()> {
    let index = {
        let mut i = env.discover().lock();
        let Some(r) = i.round.as_mut().filter(|r| r.id == round_id && !r.ended) else {
            return Ok(());
        };
        if r.current_id() == Some(track_id) {
            r.index
        } else if r.deck.get(r.index + 1).is_some_and(|c| &c.track.id == track_id) {
            r.queued_play = Some(track_id.clone());
            return Ok(());
        } else {
            return Ok(());
        }
    };
    begin_card(env.clone(), round_id.to_owned(), index).await;
    Ok(())
}

/// Asks for the fragment of card `index` of the round: resolves its stream (for the real length),
/// starts the preview in the player and lets the next card's stream warm up. Stale when the round
/// moved on meanwhile. A card that cannot be resolved is replaced like one that cannot play.
fn begin_card<E: Env>(env: Arc<E>, round_id: String, index: usize) -> Task {
    Box::pin(async move {
        let (id, known, listed_ms, ticket) = {
            let mut i = env.discover().lock();
            let Some(r) = i.round.as_mut().filter(|r| r.id == round_id && r.index == index && !r.ended) else {
                return;
            };
            let Some(card) = r.deck.get(index) else { return };
            let (id, listed) = (card.track.id.clone(), card.track.duration_ms);
            r.ticket += 1;
            r.phase = Phase::Loading;
            r.player_gen = 0;
            r.window = None;
            r.queued_play = None;
            (id.clone(), r.resolved.get(&id).copied(), listed, r.ticket)
        };
        env.emit_preview(&PreviewEvent { track_id: id.clone(), state: PreviewState::Loading, start_ms: None, len_ms: None });
        let duration = match known {
            Some(d) => d,
            None => match env.resolve(&id).await {
                Ok(d) => {
                    if let Some(r) = env.discover().lock().round.as_mut().filter(|r| r.id == round_id) {
                        r.resolved.insert(id.clone(), d);
                    }
                    d
                }
                Err(message) => {
                    tracing::info!(%id, %message, "discovery card could not be resolved");
                    if still(&*env, &round_id, index, ticket) {
                        env.emit_preview(&PreviewEvent { track_id: id.clone(), state: PreviewState::Failed, start_ms: None, len_ms: None });
                        fail_card(&*env, &round_id, &id);
                    }
                    return;
                }
            },
        };
        // The stream's own length wins; the library's is the fallback; unknown plays from 0.
        let length = if duration > 0 { duration } else { listed_ms };
        let (start, len) = if length > 0 { preview_window(length) } else { (0, PREVIEW_MS) };
        let stage = match env.stage(true) {
            Ok(Some(s)) => s,
            _ => return,
        };
        {
            let _turn = env.discover().serial.lock().unwrap_or_else(|e| e.into_inner());
            {
                let mut i = env.discover().lock();
                let Some(r) = i.round.as_mut().filter(|r| r.id == round_id && r.index == index && r.ticket == ticket) else {
                    return;
                };
                r.window = Some((start, len));
            }
            // No lock of ours is held while the player runs: it calls the event filter inside.
            let generation = stage.preview(id.clone(), start, start + len);
            if let Some(r) = env.discover().lock().round.as_mut().filter(|r| r.id == round_id && r.ticket == ticket) {
                r.player_gen = generation;
            }
        }
        env.spawn(prefetch_next(env.clone(), round_id, index + 1));
    })
}

/// Whether the round is still waiting for the fragment `ticket` of card `index`.
fn still<E: Env + ?Sized>(env: &E, round_id: &str, index: usize, ticket: u64) -> bool {
    env.discover()
        .lock()
        .round
        .as_ref()
        .is_some_and(|r| r.id == round_id && r.index == index && r.ticket == ticket && !r.ended)
}

/// Resolves the stream of card `index` ahead of time, so its fragment starts at once; a card that
/// cannot be resolved is replaced quietly before anyone gets to it.
fn prefetch_next<E: Env>(env: Arc<E>, round_id: String, index: usize) -> Task {
    Box::pin(async move {
        let id = {
            let i = env.discover().lock();
            let Some(r) = i.round.as_ref().filter(|r| r.id == round_id && !r.ended) else { return };
            let Some(card) = r.deck.get(index) else { return };
            if r.resolved.contains_key(&card.track.id) {
                return;
            }
            card.track.id.clone()
        };
        match env.resolve(&id).await {
            Ok(d) => {
                if let Some(r) = env.discover().lock().round.as_mut().filter(|r| r.id == round_id) {
                    r.resolved.insert(id, d);
                }
            }
            Err(message) => {
                tracing::info!(%id, %message, "discovery card failed to resolve ahead of time");
                fail_card(&*env, &round_id, &id);
            }
        }
    })
}

/// A card could not play: no verdict. The next card of the reserve takes its place; with the
/// reserve empty the card is dropped and the round is short. The interface hears it as
/// `discover:replace` and asks for the fragment again when it was the current card.
fn fail_card<E: Env + ?Sized>(env: &E, round_id: &str, failed: &TrackId) {
    let event = {
        let mut i = env.discover().lock();
        let Some(r) = i.round.as_mut().filter(|r| r.id == round_id && !r.ended) else { return };
        let Some(pos) = r.deck.iter().position(|c| &c.track.id == failed) else { return };
        if pos < r.index {
            return;
        }
        let card = match r.reserve.pop_front() {
            Some(c) => {
                r.deck[pos] = c.clone();
                Some(c)
            }
            None => {
                r.deck.remove(pos);
                r.short = true;
                None
            }
        };
        if pos == r.index {
            r.phase = Phase::Idle;
            r.ticket += 1;
        }
        if let (Some(c), Some(cached)) = (&card, i.pool.as_mut()) {
            cached.taken.insert(c.track.id.clone());
        }
        ReplaceEvent { round_id: round_id.to_owned(), failed: failed.clone(), card }
    };
    env.emit_replace(&event);
}

/// `discover_replay`: the current fragment again from its start.
pub fn replay<E: Env>(env: &Arc<E>) -> CmdResult<()> {
    let Some(stage) = env.stage(false)? else { return Ok(()) };
    let Some(generation) = stage.replay() else { return Ok(()) };
    let id = {
        let mut i = env.discover().lock();
        let Some(r) = i.round.as_mut().filter(|r| !r.ended) else { return Ok(()) };
        r.ticket += 1;
        r.phase = Phase::Loading;
        r.player_gen = generation;
        r.current_id().cloned()
    };
    if let Some(track_id) = id {
        env.emit_preview(&PreviewEvent { track_id, state: PreviewState::Loading, start_ms: None, len_ms: None });
    }
    Ok(())
}

/// `discover_full`: the whole track from its start, still inside the game.
pub fn full<E: Env>(env: &Arc<E>) -> CmdResult<()> {
    let Some(stage) = env.stage(false)? else { return Ok(()) };
    if stage.full().is_some()
        && let Some(r) = env.discover().lock().round.as_mut()
    {
        r.phase = Phase::Playing;
    }
    Ok(())
}

// ---- Verdicts ----

/// `discover_judge`: a verdict for the round's current card; anything else is ignored and the
/// current progress comes back. The core moves on to the next card but does not start it.
pub fn judge<E: Env>(env: &Arc<E>, round_id: &str, track_id: &TrackId, verdict: Verdict) -> CmdResult<Progress> {
    let (progress, queued, finished) = {
        let mut i = env.discover().lock();
        let Some(r) = i.round.as_mut().filter(|r| r.id == round_id && !r.ended) else {
            return Ok(Progress { judged: 0, finds: 0, total: 0, done: false });
        };
        if r.current_id() != Some(track_id) {
            return Ok(r.progress());
        }
        let id = track_id.clone();
        let at = now_ms();
        let (prev, added) = env.db().write({
            let id = id.clone();
            move |t| {
                let prev = store::verdict(t, &id)?;
                let device = settings::device_id(t)?;
                store::judge(t, &id, verdict, at, &device)?;
                let added = verdict == Verdict::Find && store::add_find(t, &id, finds_title())?;
                Ok((prev, added))
            }
        })?;
        r.judged.push(Judged { index: r.index, id, verdict, prev, added });
        r.index += 1;
        r.phase = Phase::Idle;
        r.ticket += 1;
        let queued = r.queued_play.take().filter(|q| r.current_id() == Some(q));
        (r.progress(), queued.map(|_| (r.id.clone(), r.index)), r.done())
    };
    if finished {
        // Nothing more to hear: do not let the last fragment run on into the summary.
        if let Ok(Some(stage)) = env.stage(false) {
            stage.pause();
        }
    }
    if let Some((round, index)) = queued {
        env.spawn(begin_card(env.clone(), round, index));
    }
    Ok(progress)
}

/// `discover_undo`: takes back the last verdict of the round and gives that card back (the
/// interface asks for its fragment). `None` when nothing was judged or the summary was asked for.
pub fn undo<E: Env>(env: &Arc<E>, round_id: &str) -> CmdResult<Option<Card>> {
    let mut i = env.discover().lock();
    let Some(r) = i.round.as_mut().filter(|r| r.id == round_id && !r.ended) else { return Ok(None) };
    let Some(last) = r.judged.last().cloned() else { return Ok(None) };
    env.db().write(move |t| {
        match last.prev {
            Some((v, at)) => store::judge(t, &last.id, v, at, &settings::device_id(t)?)?,
            None => store::unjudge(t, &last.id)?,
        }
        if last.added {
            store::remove_find(t, &last.id)?;
        }
        Ok(())
    })?;
    r.judged.pop();
    r.index = last.index;
    r.phase = Phase::Idle;
    r.ticket += 1;
    r.queued_play = None;
    Ok(r.deck.get(r.index).cloned())
}

// ---- Ending ----

fn finds_of(r: &Live) -> Vec<TrackId> {
    r.judged.iter().filter(|j| j.verdict == Verdict::Find).map(|j| j.id.clone()).collect()
}

/// `discover_end`: the round's summary. The fragment stops; the game still holds the player (for
/// «ещё раунд» or playing the finds) until `discover_close`.
pub fn end<E: Env>(env: &Arc<E>, round_id: &str) -> CmdResult<Summary> {
    let (ids, judged, total, short) = {
        let mut i = env.discover().lock();
        let Some(r) = i.round.as_mut().filter(|r| r.id == round_id) else {
            return Err(AppError::new(
                ErrorKind::NotFound,
                tr("The round is over", "Раунд завершено", "Раунд завершён"),
            ));
        };
        r.ended = true;
        r.phase = Phase::Idle;
        r.ticket += 1;
        (finds_of(r), r.judged.len() as u32, r.deck.len() as u32, r.short)
    };
    if let Ok(Some(stage)) = env.stage(false) {
        stage.pause();
    }
    let mut finds = env.db().read(|c| repo::tracks_by_ids(c, &ids))?;
    finds.sort_by_key(|t| ids.iter().position(|i| *i == t.id));
    let playlist_id = if env.db().read(store::finds_count)? > 0 {
        Some(env.db().write(|t| store::finds_playlist(t, finds_title()))?)
    } else {
        None
    };
    Ok(Summary { finds, judged, total, short, playlist_id })
}

/// Lets the game go without touching the player: the round is forgotten, the game no longer holds
/// the player.
fn release<E: Env + ?Sized>(env: &E) -> Option<Live> {
    let mut i = env.discover().lock();
    i.active = false;
    i.round.take()
}

/// `discover_close`: leaves the game, putting the music from before back, paused. Idempotent: the
/// interface calls it on every leave, also after the finds started playing.
pub fn close<E: Env>(env: &Arc<E>) -> CmdResult<()> {
    let was_active = env.discover().lock().active;
    if !was_active {
        return Ok(());
    }
    // The game lets go first, so the restored track's events reach Last.fm and the rest.
    release(&**env);
    if let Some(stage) = env.stage(false)? {
        stage.end_preview(EndPreview::Restore);
    }
    Ok(())
}

/// `discover_play_finds`: the round's finds become the queue and play.
pub fn play_finds<E: Env>(env: &Arc<E>, round_id: &str) -> CmdResult<()> {
    let ids = {
        let i = env.discover().lock();
        finds_of(i.round.as_ref().filter(|r| r.id == round_id).ok_or_else(round_over)?)
    };
    if ids.is_empty() {
        return Err(no_finds());
    }
    let finds_playlist = env.db().write(|t| store::finds_playlist(t, finds_title()))?;
    release(&**env);
    if let Some(stage) = env.stage(true)? {
        // The preview track stays loaded paused; the queue start right after replaces it.
        stage.end_preview(EndPreview::Drop);
        stage.play_tracks(ids, QueueContext::Playlist(finds_playlist));
    }
    Ok(())
}

/// `discover_mix_finds`: a mix from the round's finds, the same flow as a selection («Включить
/// микс»): every find goes in and `radio_mix::prepare_seeds` spreads them down to the radio seeds.
pub async fn mix_finds<E: Env>(env: &Arc<E>, round_id: &str) -> CmdResult<()> {
    let seeds = {
        let i = env.discover().lock();
        let r = i.round.as_ref().filter(|r| r.id == round_id).ok_or_else(round_over)?;
        let finds = finds_of(r);
        if finds.is_empty() {
            return Err(no_finds());
        }
        finds
    };
    // The mix start replaces the player's queue itself and ends the preview; if it fails the
    // game is still there for the summary.
    env.mix(seeds).await?;
    release(&**env);
    Ok(())
}

fn round_over() -> AppError {
    AppError::new(ErrorKind::NotFound, tr("The round is over", "Раунд завершено", "Раунд завершён"))
}

fn no_finds() -> AppError {
    AppError::new(
        ErrorKind::Invalid,
        tr("Nothing was found in this round", "У цьому раунді нічого не знайдено", "В этом раунде ничего не найдено"),
    )
}

// ---- Player events ----

/// What the rest of the app does with a player event.
#[derive(Debug, Clone, PartialEq)]
pub enum Flow {
    /// Business as usual.
    Pass,
    /// The event belongs to a fragment: Last.fm, Discord, SMTC and the carry state do not hear it.
    Mute,
    /// The first event of a fragment while real music played: tell the outside world that music
    /// paused (this is the state to give it), then say nothing more.
    Pause(Box<PlaybackState>),
}

enum Note {
    Preview(PreviewEvent),
    Ended(EndedEvent),
    /// The current card failed to play.
    Failed { round_id: String, id: TrackId },
}

fn is_live(s: Status) -> bool {
    matches!(s, Status::Playing | Status::Loading | Status::Buffering)
}

impl DiscoverState {
    /// Sorts a player event. Called on the player's event thread, with the player's lock held:
    /// only messages, never a call into the player.
    fn observe(&self, ev: &PlayerEvent, notes: &mut Vec<Note>) -> Flow {
        let mut i = self.lock();
        let i = &mut *i;
        match ev {
            PlayerEvent::State(s) => {
                let ours = i.active
                    && i.round
                        .as_ref()
                        .is_some_and(|r| s.track_id.as_ref().is_some_and(|t| r.all_ids.contains(t)));
                if ours {
                    let r = i.round.as_mut().expect("checked above");
                    let flow = enter(r, &mut i.held);
                    if s.status == Status::Playing
                        && r.phase == Phase::Loading
                        && s.track_id.as_ref() == r.current_id()
                    {
                        r.phase = Phase::Playing;
                        let (start_ms, len_ms) = r.window.map_or((None, None), |(a, b)| (Some(a), Some(b)));
                        notes.push(Note::Preview(PreviewEvent {
                            track_id: s.track_id.clone().expect("ours"),
                            state: PreviewState::Playing,
                            start_ms,
                            len_ms,
                        }));
                    }
                    return flow;
                }
                let foreign = i.active
                    && s.track_id.is_some()
                    && i.round.as_ref().is_some_and(|r| r.entered);
                if foreign {
                    stop(i, notes);
                }
                i.held = Some(s.clone());
                Flow::Pass
            }
            PlayerEvent::TrackChanged { track, .. } => {
                if !i.active {
                    return Flow::Pass;
                }
                let Some(r) = i.round.as_mut() else { return Flow::Pass };
                if r.all_ids.contains(&track.id) {
                    return enter(r, &mut i.held);
                }
                if r.entered {
                    stop(i, notes);
                }
                Flow::Pass
            }
            PlayerEvent::PreviewEnded { track_id, generation } => {
                if let Some(r) = i.round.as_mut().filter(|_| i.active) {
                    let current = r.current_id() == Some(track_id);
                    let fresh = r.player_gen == 0 || r.player_gen == *generation;
                    if current && fresh && matches!(r.phase, Phase::Loading | Phase::Playing) {
                        r.phase = Phase::Ended;
                        notes.push(Note::Preview(PreviewEvent {
                            track_id: track_id.clone(),
                            state: PreviewState::Ended,
                            start_ms: None,
                            len_ms: None,
                        }));
                    }
                }
                Flow::Mute
            }
            PlayerEvent::Error(_) => {
                let Some(r) = i.round.as_mut().filter(|_| i.active) else { return Flow::Pass };
                if !matches!(r.phase, Phase::Loading | Phase::Playing) {
                    return Flow::Pass;
                }
                let Some(id) = r.current_id().cloned() else { return Flow::Pass };
                r.phase = Phase::Failed;
                notes.push(Note::Failed { round_id: r.id.clone(), id });
                // No toast: the card is replaced and the owner never hears of it.
                Flow::Mute
            }
            _ => Flow::Pass,
        }
    }
}

/// The player plays a card of the round. The first time, the real music that was playing is told
/// to have paused.
fn enter(r: &mut Live, held: &mut Option<PlaybackState>) -> Flow {
    if r.entered {
        return Flow::Mute;
    }
    r.entered = true;
    match held.take() {
        Some(mut s) if is_live(s.status) => {
            s.status = Status::Paused;
            Flow::Pause(Box::new(s))
        }
        _ => Flow::Mute,
    }
}

/// Something else started playing: the round is over and the player's own preview with it.
fn stop(i: &mut Inner, notes: &mut Vec<Note>) {
    i.active = false;
    if let Some(r) = i.round.take() {
        notes.push(Note::Ended(EndedEvent { round_id: r.id }));
    }
}

/// Filters a player event for the game and acts on it (events to the interface, a failed card's
/// replacement). The caller passes the event on to Last.fm, Discord, SMTC and carry only for
/// [`Flow::Pass`] (and the given state for [`Flow::Pause`]).
pub fn on_player_event<E: Env>(env: &Arc<E>, ev: &PlayerEvent) -> Flow {
    let mut notes = Vec::new();
    let flow = env.discover().observe(ev, &mut notes);
    for n in notes {
        match n {
            Note::Preview(e) => env.emit_preview(&e),
            Note::Ended(e) => env.emit_ended(&e),
            Note::Failed { round_id, id } => {
                env.emit_preview(&PreviewEvent { track_id: id.clone(), state: PreviewState::Failed, start_ms: None, len_ms: None });
                fail_card(&**env, &round_id, &id);
            }
        }
    }
    flow
}

// ---- Commands ----

type St<'a> = State<'a, Arc<Session>>;

#[tauri::command]
pub async fn discover_status(state: St<'_>) -> CmdResult<DiscoverStatus> {
    let st = state.inner().clone();
    blocking(move || status_now(&*st)).await
}

#[tauri::command]
pub async fn discover_start(state: St<'_>, size: u32) -> Result<Round, DiscoverError> {
    // The game plays its own fragments; a room needs the player.
    #[cfg(feature = "rooms")]
    if state.room.is_open() {
        return Err(crate::room::in_a_room().into());
    }
    start(state.inner(), size).await
}

#[tauri::command]
pub async fn discover_play(state: St<'_>, round_id: String, track_id: TrackId) -> CmdResult<()> {
    play(state.inner(), &round_id, &track_id).await
}

#[tauri::command]
pub async fn discover_replay(state: St<'_>) -> CmdResult<()> {
    let st = state.inner().clone();
    blocking(move || replay(&st)).await
}

#[tauri::command]
pub async fn discover_full(state: St<'_>) -> CmdResult<()> {
    let st = state.inner().clone();
    blocking(move || full(&st)).await
}

#[tauri::command]
pub async fn discover_judge(state: St<'_>, round_id: String, track_id: TrackId, verdict: Verdict) -> CmdResult<Progress> {
    let st = state.inner().clone();
    blocking(move || judge(&st, &round_id, &track_id, verdict)).await
}

#[tauri::command]
pub async fn discover_undo(state: St<'_>, round_id: String) -> CmdResult<Option<Card>> {
    let st = state.inner().clone();
    blocking(move || undo(&st, &round_id)).await
}

#[tauri::command]
pub async fn discover_end(state: St<'_>, round_id: String) -> CmdResult<Summary> {
    let st = state.inner().clone();
    blocking(move || end(&st, &round_id)).await
}

#[tauri::command]
pub async fn discover_close(state: St<'_>) -> CmdResult<()> {
    let st = state.inner().clone();
    blocking(move || close(&st)).await
}

#[tauri::command]
pub async fn discover_play_finds(state: St<'_>, round_id: String) -> CmdResult<()> {
    let st = state.inner().clone();
    blocking(move || play_finds(&st, &round_id)).await
}

#[tauri::command]
pub async fn discover_mix_finds(state: St<'_>, round_id: String) -> CmdResult<()> {
    mix_finds(state.inner(), &round_id).await
}

#[cfg(test)]
mod tests;
