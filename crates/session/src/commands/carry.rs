//! Continue playback on the other device (specs 010), the PC side.
//!
//! The phone dials a live link (`mixtape_sync::peer::carry::drive`) that the PC keeps in
//! [`CarryState`]. Over it the PC sends its play state, takes over the phone's queue when the
//! phone sends a transfer ([`PcHost::take_over`]) and sends its own on «Continue on the phone»
//! ([`send`]). A hint «played on the phone, continue?» is computed from the state the phone
//! last sent ([`hint_now`]).
//!
//! Everything works through [`Env`] (the settings, the player, the events to the UI) so the
//! tests run it with a fake player and no window, sound or network. [`Session`] is the real
//! [`Env`]. Receiving never shows the window: it only restores the player.
//!
//! Events: `carry:status` ([`CarryStatus`]), `carry:hint` (`CarryHint | null`),
//! `carry:result` ([`CarryResult`]).

use super::{CmdResult, blocking};
use crate::state::Session;
use mixtape_core::{AppError, ErrorKind, TrackId, TrackState, tr, trf};
use mixtape_library::peer_store::{self, PeerTrack};
use mixtape_library::{Db, repo, settings};
use mixtape_player::{PlaybackState, Player, PlayerEvent, Repeat, Snapshot, Status as PlayStatus};
use mixtape_sync::peer::carry::{self, BEFORE, MAX_ITEMS, TRANSFER_TIMEOUT};
use mixtape_sync::peer::wire::Stream;
use mixtape_sync::peer::{
    Host, Live, Newest, Out, PlayState, Refuse, Remembered, TransferFailure, drive,
};
use serde::Serialize;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};
use tauri::State;
use tokio::sync::{mpsc, oneshot};
use ts_rs::TS;

/// The other device's protocol revision that has live links and transfers.
const MIN_REV: u32 = 2;
/// Room for states and transfers waiting for the link.
const OUTBOX: usize = 64;
/// A burst of player events becomes one state push after this long.
const PUSH_DELAY: Duration = Duration::from_millis(250);
/// A hint is re-evaluated when the other device is heard within this long of the interface
/// asking for it.
const HINT_FOLLOW: Duration = Duration::from_secs(15);
/// A position that moved this much more than the clock explains was a seek.
const SEEK_JUMP_MS: u64 = 3_000;
/// The settings key of the dismissed hint's stamp (`Option<u64>`).
const DISMISSED_KEY: &str = "carry_dismissed";
/// Stamps stay below 2^52 so the interface's numbers hold them exactly.
const STAMP_MASK: u64 = (1 << 52) - 1;

// ---- What the interface sees ----

/// The button's and the tray item's state; also the `carry:status` event.
#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct CarryStatus {
    pub paired: bool,
    pub peer_name: Option<String>,
    /// The phone holds a live link now.
    pub reachable: bool,
    /// The phone's Mixtape is too old for live links (`peer_rev` < 2).
    pub peer_outdated: bool,
    /// A transfer to the phone is in flight.
    pub sending: bool,
}

/// «Played on the phone — continue?»: the other device's track and where it stopped.
#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct CarryHint {
    /// What «dismissed» is remembered by.
    #[ts(type = "number")]
    pub stamp: u64,
    pub peer_name: String,
    pub title: String,
    /// The cover, when this PC knows the track.
    pub cover_key: Option<String>,
    #[ts(type = "number")]
    pub position_ms: u64,
}

/// Why a transfer didn't happen; the interface words it (`failed` carries the phone's own text).
#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum CarryReason {
    /// The phone has nothing it can play from this queue.
    Nothing,
    Busy,
    Invalid,
    /// No answer in time.
    Timeout,
    /// No link to the phone (or it broke).
    Unreachable,
    Failed(String),
}

/// The outcome of a transfer; also the `carry:result` event.
#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct CarryResult {
    pub ok: bool,
    #[ts(optional = nullable)]
    pub reason: Option<CarryReason>,
}

impl CarryResult {
    fn ok() -> Self {
        Self {
            ok: true,
            reason: None,
        }
    }
    fn err(reason: CarryReason) -> Self {
        Self {
            ok: false,
            reason: Some(reason),
        }
    }
}

fn reason_of(f: TransferFailure) -> CarryReason {
    match f {
        TransferFailure::Refused(Refuse::Nothing) => CarryReason::Nothing,
        TransferFailure::Refused(Refuse::Busy) => CarryReason::Busy,
        TransferFailure::Refused(Refuse::Invalid) => CarryReason::Invalid,
        TransferFailure::Refused(Refuse::Failed(t)) => CarryReason::Failed(t),
        TransferFailure::Timeout => CarryReason::Timeout,
        TransferFailure::Closed => CarryReason::Unreachable,
    }
}

// ---- The state in the session ----

/// What decides whether a player state event is worth sending to the phone: the status, the
/// track, the modes, or a jump of the position (a seek). The 5 s drift corrections are not.
#[derive(Debug, Clone, PartialEq)]
struct Gate {
    active: bool,
    track: Option<TrackId>,
    repeat: Repeat,
    shuffle: bool,
    position_ms: u64,
    at_ms: u64,
}

impl Gate {
    fn of(s: &PlaybackState) -> Self {
        Self {
            active: matches!(
                s.status,
                PlayStatus::Playing | PlayStatus::Buffering | PlayStatus::Loading
            ),
            track: s.track_id.clone(),
            repeat: s.repeat,
            shuffle: s.shuffle,
            position_ms: s.position_ms,
            at_ms: s.timestamp_ms,
        }
    }

    /// Whether `s` differs from the previous state in a way the phone should hear about.
    fn changed(prev: &Option<Gate>, s: &PlaybackState) -> bool {
        let now = Self::of(s);
        let Some(p) = prev else { return true };
        if (p.active, &p.track, p.repeat, p.shuffle)
            != (now.active, &now.track, now.repeat, now.shuffle)
        {
            return true;
        }
        let expected = p.position_ms
            + if p.active {
                now.at_ms.saturating_sub(p.at_ms)
            } else {
                0
            };
        now.position_ms.abs_diff(expected) > SEEK_JUMP_MS
    }
}

#[derive(Default)]
struct Inner {
    /// The phone's live link: the outbox of the running [`drive`].
    link: Newest<mpsc::Sender<Out>>,
    /// The ticket of the link in the slot (0: none).
    ticket: u64,
    /// A transfer to the phone is in flight (from the pause to the answer).
    sending: bool,
    /// The newest play state stamp; 0 until first used.
    stamp: u64,
    push_scheduled: bool,
    gate: Option<Gate>,
    hint_asked: Option<Instant>,
    /// The stamp of the hint the interface shows.
    hint_shown: Option<u64>,
    last_status: Option<CarryStatus>,
}

impl Inner {
    fn current_stamp(&mut self) -> u64 {
        if self.stamp == 0 {
            use std::hash::BuildHasher;
            self.stamp = (std::hash::RandomState::new().hash_one(0u8) & STAMP_MASK).max(1);
        }
        self.stamp
    }

    fn next_stamp(&mut self) -> u64 {
        let s = self.current_stamp();
        self.stamp = (s + 1) & STAMP_MASK;
        self.stamp.max(1)
    }
}

/// The carry state of the PC, in [`Session`], next to `peer`.
#[derive(Default)]
pub struct CarryState {
    inner: Mutex<Inner>,
}

impl CarryState {
    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn is_current(&self, ticket: u64) -> bool {
        let i = self.lock();
        i.ticket == ticket && i.link.get().is_some()
    }
}

// ---- The seams ----

/// The player, as carry needs it.
pub trait Deck: Send + Sync {
    /// Snapshot, whether it plays, how long ago it stopped ([`Player::carry_status`]).
    fn carry_status(&self) -> (Snapshot, bool, Option<Duration>);
    fn volume(&self) -> f32;
    fn pause(&self);
    fn play(&self);
    fn restore(&self, snapshot: Snapshot, play: bool);
    fn cancel_sleep(&self);
    /// A fragment of the discovery game plays: the queue is set aside and is not the owner's now.
    fn previewing(&self) -> bool;
}

impl Deck for Player {
    fn carry_status(&self) -> (Snapshot, bool, Option<Duration>) {
        Player::carry_status(self)
    }
    fn volume(&self) -> f32 {
        self.state().volume
    }
    fn pause(&self) {
        Player::pause(self);
    }
    fn play(&self) {
        Player::play(self);
    }
    fn restore(&self, snapshot: Snapshot, play: bool) {
        self.restore_snapshot(snapshot, play);
    }
    fn cancel_sleep(&self) {
        Player::cancel_sleep(self);
    }
    fn previewing(&self) -> bool {
        // In a room the queue set aside is not what plays either.
        self.is_previewing() || self.is_guided()
    }
}

/// What carry needs of the app: the state, the library, the player and the interface.
pub trait Env: Send + Sync + 'static {
    fn carry(&self) -> &CarryState;
    fn db(&self) -> &Db;
    /// The player; with `start` it is started when it isn't running (a user's action), without
    /// it `None` means it isn't.
    fn deck(&self, start: bool) -> CmdResult<Option<Arc<dyn Deck>>>;
    fn emit_status(&self, status: &CarryStatus);
    fn emit_hint(&self, hint: Option<&CarryHint>);
    fn emit_result(&self, result: &CarryResult);
}

impl Env for Session {
    fn carry(&self) -> &CarryState {
        &self.carry
    }
    fn db(&self) -> &Db {
        &self.db
    }
    fn deck(&self, start: bool) -> CmdResult<Option<Arc<dyn Deck>>> {
        let player = if start {
            Some(self.player()?)
        } else {
            self.running_player()
        };
        Ok(player.map(|p| p as Arc<dyn Deck>))
    }
    fn emit_status(&self, status: &CarryStatus) {
        crate::host::emit(&self.app, "carry:status", status.clone());
    }
    fn emit_hint(&self, hint: Option<&CarryHint>) {
        crate::host::emit(&self.app, "carry:hint", hint.cloned());
    }
    fn emit_result(&self, result: &CarryResult) {
        crate::host::emit(&self.app, "carry:result", result.clone());
    }
}

// ---- Status ----

fn pairing<E: Env + ?Sized>(env: &E) -> Option<peer_store::Pairing> {
    env.db()
        .read(peer_store::pairing)
        .inspect_err(|e| tracing::warn!(error = %e, "pairing unreadable"))
        .ok()
        .flatten()
}

/// What the button shows now.
pub fn status_now<E: Env + ?Sized>(env: &E) -> CarryStatus {
    let p = pairing(env);
    let rev = env.db().read(peer_store::peer_rev).ok().flatten();
    let i = env.carry().lock();
    CarryStatus {
        paired: p.is_some(),
        peer_name: p.map(|p| p.peer_name),
        reachable: i.link.get().is_some(),
        peer_outdated: rev.is_some_and(|r| r < MIN_REV),
        sending: i.sending,
    }
}

/// Emits `carry:status` when it differs from the last one emitted.
fn emit_status<E: Env + ?Sized>(env: &E) {
    let s = status_now(env);
    {
        let mut i = env.carry().lock();
        if i.last_status.as_ref() == Some(&s) {
            return;
        }
        i.last_status = Some(s.clone());
    }
    env.emit_status(&s);
}

// ---- This PC's play state ----

/// The ids of the queue's window: what [`carry::from_snapshot`] will carry.
fn window_ids(s: &Snapshot) -> Vec<TrackId> {
    let parts = s.queue.to_parts();
    let start = parts.current.map_or(0, |c| c.saturating_sub(BEFORE));
    let end = parts.items.len().min(start + MAX_ITEMS);
    let mut seen = HashSet::new();
    parts.items[start..end]
        .iter()
        .filter(|(id, _)| seen.insert(id.clone()))
        .map(|(id, _)| id.clone())
        .collect()
}

/// The play state of the player. `start` starts the engine when it isn't running; `bump`
/// gives it a new stamp (a change), otherwise it carries the current one.
fn build_state<E: Env + ?Sized>(env: &E, start: bool, bump: bool) -> Option<PlayState> {
    let deck = env.deck(start).ok().flatten()?;
    let (snapshot, playing, ago) = deck.carry_status();
    let ids = window_ids(&snapshot);
    let tracks: HashMap<TrackId, PeerTrack> = env
        .db()
        .read(|c| repo::tracks_by_ids(c, &ids))
        .inspect_err(|e| tracing::warn!(error = %e, "tracks for the play state unreadable"))
        .unwrap_or_default()
        .into_iter()
        .map(|t| {
            (
                t.id.clone(),
                PeerTrack {
                    id: t.id,
                    title: t.title,
                    artists: t.artists,
                    album: t.album,
                    duration_ms: t.duration_ms,
                },
            )
        })
        .collect();
    let stamp = {
        let mut i = env.carry().lock();
        if bump {
            i.next_stamp()
        } else {
            i.current_stamp()
        }
    };
    Some(carry::from_snapshot(
        &snapshot,
        carry::status_of(playing, &snapshot),
        ago,
        &|id| tracks.get(id).cloned(),
        stamp,
    ))
}

// ---- The host: what the link calls ----

/// [`Host`] for one live link. A link that was replaced by a newer one (`ticket` no longer
/// the newest) stays silent, so its closing doesn't overwrite what the new one remembered.
pub struct PcHost<E: Env> {
    env: Arc<E>,
    ticket: u64,
}

impl<E: Env> Host for PcHost<E> {
    fn state(&self) -> Option<PlayState> {
        build_state(&*self.env, false, false)
    }

    fn take_over(&self, state: PlayState) -> Result<(), Refuse> {
        take_over(&*self.env, state)
    }

    fn heard(&self, remembered: &Remembered, link_up: bool) {
        if !self.env.carry().is_current(self.ticket) {
            return;
        }
        if let Err(e) = carry::remember(self.env.db(), remembered) {
            tracing::warn!(error = %e, "the phone's play state not saved");
        }
        if link_up {
            follow_hint(&*self.env);
        }
    }
}

/// Ids of the state's items that aren't YouTube ids but have a file here.
fn local_ids(db: &Db, state: &PlayState) -> HashSet<TrackId> {
    let ids: Vec<TrackId> = state
        .items
        .iter()
        .map(|i| i.track.id.clone())
        .filter(|id| !carry::is_ytm_id(id))
        .collect::<HashSet<_>>()
        .into_iter()
        .collect();
    if ids.is_empty() {
        return HashSet::new();
    }
    db.read(|c| repo::tracks_by_ids(c, &ids))
        .unwrap_or_default()
        .into_iter()
        .filter(|t| matches!(t.state, TrackState::Cached | TrackState::Downloaded))
        .map(|t| t.id)
        .collect()
}

fn failed(e: impl std::fmt::Display) -> Refuse {
    Refuse::Failed(e.to_string())
}

/// Takes over a validated state: queue, position, modes and mix replace the player's, it plays
/// at the user's own volume. Tracks this PC lacks are stored as stubs first (they play through
/// the stream path). Nothing here shows the window.
fn take_over<E: Env + ?Sized>(env: &E, state: PlayState) -> Result<(), Refuse> {
    if env.carry().lock().sending {
        return Err(Refuse::Busy);
    }
    let tracks: Vec<PeerTrack> = state.items.iter().map(|i| i.track.clone()).collect();
    let local = local_ids(env.db(), &state);
    let keep = |id: &TrackId| carry::is_ytm_id(id) || local.contains(id);
    let mut snapshot = carry::to_snapshot(state, &keep)?;
    let stubs: Vec<PeerTrack> = tracks.into_iter().filter(|t| keep(&t.id)).collect();
    env.db()
        .write(move |t| peer_store::store_tracks(t, &stubs))
        .map_err(failed)?;
    let deck = env
        .deck(true)
        .map_err(failed)?
        .ok_or_else(|| failed("the player is not running"))?;
    snapshot.volume = deck.volume();
    deck.restore(snapshot, true);
    hide_hint(env);
    Ok(())
}

// ---- The live link ----

/// Runs the phone's live link until it ends: puts its outbox in the slot (a newer link from
/// the same phone replaces and closes the older), sends the first state and drives the link.
pub async fn run_link<E: Env, S: Stream + 'static>(env: Arc<E>, live: Live<S>) {
    let (tx, rx) = mpsc::channel(OUTBOX);
    let ticket = install(&*env, tx, build_state(&*env, false, false));
    emit_status(&*env);
    let host = Arc::new(PcHost {
        env: env.clone(),
        ticket,
    });
    let end = drive(live, host, rx).await;
    let released = {
        let mut i = env.carry().lock();
        let released = i.link.release(ticket);
        if released {
            i.ticket = 0;
        }
        released
    };
    tracing::info!(?end, replaced = !released, "phone live link ended");
    emit_status(&*env);
}

/// Puts `tx` in the slot after queueing `first` on it; the link it replaces is dropped, which
/// ends that link's [`drive`]. Returns the ticket of the new link.
fn install<E: Env + ?Sized>(env: &E, tx: mpsc::Sender<Out>, first: Option<PlayState>) -> u64 {
    if let Some(s) = first {
        let _ = tx.try_send(Out::State(s));
    }
    let (ticket, old) = {
        let mut i = env.carry().lock();
        let (ticket, old) = i.link.keep_newest(tx);
        i.ticket = ticket;
        (ticket, old)
    };
    drop(old);
    ticket
}

/// Player events, from the player's own thread: messages only, never a call into the player.
pub fn on_player_event<E: Env>(env: &Arc<E>, ev: &PlayerEvent) {
    let (push, recheck) = {
        let mut i = env.carry().lock();
        match ev {
            PlayerEvent::State(s) => {
                let changed = Gate::changed(&i.gate, s);
                i.gate = Some(Gate::of(s));
                let local_started =
                    changed && i.gate.as_ref().is_some_and(|g| g.active) && i.hint_shown.is_some();
                (changed, local_started)
            }
            PlayerEvent::TrackChanged { .. } | PlayerEvent::QueueChanged => (true, false),
            _ => (false, false),
        }
    };
    if recheck {
        let env = env.clone();
        tauri::async_runtime::spawn(async move { follow_hint(&*env) });
    }
    if push {
        poke(env);
    }
}

/// Schedules one push of the current state to the phone (a burst of events makes one).
fn poke<E: Env>(env: &Arc<E>) {
    {
        let mut i = env.carry().lock();
        if i.sending || i.push_scheduled || i.link.get().is_none() {
            return;
        }
        i.push_scheduled = true;
    }
    let env = env.clone();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(PUSH_DELAY).await;
        env.carry().lock().push_scheduled = false;
        push_now(&env).await;
    });
}

/// Sends the current state down the link, if there is one.
async fn push_now<E: Env>(env: &Arc<E>) {
    let tx = env.carry().lock().link.get().cloned();
    let Some(tx) = tx else { return };
    let e = env.clone();
    let state = blocking(move || Ok(build_state(&*e, false, true)))
        .await
        .ok()
        .flatten();
    if let Some(state) = state {
        let _ = tx.try_send(Out::State(state));
    }
}

/// The pairing changed or ended: the link closes and what was remembered of the phone goes.
pub fn on_unpaired<E: Env + ?Sized>(env: &E) {
    let old = {
        let mut i = env.carry().lock();
        i.hint_shown = None;
        i.hint_asked = None;
        i.ticket = 0;
        i.link.clear()
    };
    drop(old);
    if let Err(e) = carry::forget(env.db())
        .and_then(|()| settings::set(env.db(), DISMISSED_KEY, &Option::<u64>::None))
    {
        tracing::warn!(error = %e, "carry state not cleared");
    }
    env.emit_hint(None);
    emit_status(env);
}

// ---- Sending ----

fn reject(text: String) -> AppError {
    AppError::new(ErrorKind::Invalid, text)
}

/// The text of a rejection before anything was sent.
fn no_link_text() -> String {
    tr(
        "The phone isn't connected: open Mixtape on it",
        "Телефон не на зв'язку: відкрийте Mixtape на ньому",
        "Телефон не на связи: откройте Mixtape на нём",
    )
    .to_owned()
}

/// «Continue on the phone»: pauses, hands the queue and position to the phone and, when it
/// answers `ok`, stays paused. On a refusal or silence it resumes if it was playing. Rejects
/// before doing anything when there is no pairing, no link, the phone is outdated, the queue is
/// empty or a transfer is already in flight (`Invalid` with the reason in words). The outcome of
/// a sent transfer is also the `carry:result` event.
pub async fn send<E: Env>(env: &Arc<E>) -> CmdResult<CarryResult> {
    // The game's fragment is not what the owner listens to, and sending would hand over the
    // queue that was set aside for it. Not starting the engine just to look.
    if env.deck(false)?.is_some_and(|d| d.previewing()) {
        return Err(reject(
            tr(
                "Unavailable during the game",
                "Недоступно під час гри",
                "Недоступно во время игры",
            )
            .to_owned(),
        ));
    }
    let pair = pairing(&**env).ok_or_else(|| {
        reject(
            tr(
                "No phone is paired",
                "Телефон не підключено",
                "Телефон не подключён",
            )
            .to_owned(),
        )
    })?;
    if env
        .db()
        .read(peer_store::peer_rev)
        .ok()
        .flatten()
        .is_some_and(|r| r < MIN_REV)
    {
        return Err(reject(trf!(
            "Update Mixtape on {}",
            "Оновіть Mixtape на {}",
            "Обновите Mixtape на {}",
            pair.peer_name
        )));
    }
    let deck = env.deck(true)?.ok_or_else(|| {
        reject(
            tr(
                "Nothing to continue",
                "Немає що продовжувати",
                "Нечего продолжать",
            )
            .to_owned(),
        )
    })?;
    let (snapshot, was_playing, _) = deck.carry_status();
    if snapshot.queue.current().is_none() {
        return Err(reject(
            tr(
                "Nothing to continue: the queue is empty",
                "Немає що продовжувати: черга порожня",
                "Нечего продолжать: очередь пуста",
            )
            .to_owned(),
        ));
    }
    let tx = {
        let mut i = env.carry().lock();
        let Some(tx) = i.link.get().cloned() else {
            return Err(reject(no_link_text()));
        };
        if i.sending {
            return Err(reject(
                tr("Already sending", "Уже надсилається", "Уже отправляется").to_owned(),
            ));
        }
        i.sending = true;
        tx
    };
    emit_status(&**env);
    let outcome = transfer(env, &deck, &tx, was_playing).await;
    env.carry().lock().sending = false;
    let result = match outcome {
        Ok(()) => CarryResult::ok(),
        Err(reason) => CarryResult::err(reason),
    };
    env.emit_result(&result);
    emit_status(&**env);
    poke(env);
    Ok(result)
}

/// Pause, transfer, wait for the answer; resumes on failure when it was playing.
async fn transfer<E: Env>(
    env: &Arc<E>,
    deck: &Arc<dyn Deck>,
    tx: &mpsc::Sender<Out>,
    was_playing: bool,
) -> Result<(), CarryReason> {
    deck.pause();
    let e = env.clone();
    let state = blocking(move || Ok(build_state(&*e, true, true)))
        .await
        .ok()
        .flatten();
    let attempt = match state {
        None => Err(TransferFailure::Closed),
        Some(state) => {
            let (reply, answer) = oneshot::channel();
            match tx.send(Out::Transfer { state, reply }).await {
                Err(_) => Err(TransferFailure::Closed),
                // The link answers within TRANSFER_TIMEOUT itself; this is only a backstop.
                Ok(()) => {
                    match tokio::time::timeout(TRANSFER_TIMEOUT + Duration::from_secs(3), answer)
                        .await
                    {
                        Ok(Ok(r)) => r,
                        Ok(Err(_)) => Err(TransferFailure::Closed),
                        Err(_) => Err(TransferFailure::Timeout),
                    }
                }
            }
        }
    };
    match attempt {
        Ok(()) => {
            // The playback lives on the phone now; this PC's sleep timer is no longer about it.
            deck.cancel_sleep();
            Ok(())
        }
        Err(f) => {
            if was_playing {
                deck.play();
            }
            Err(reason_of(f))
        }
    }
}

/// The tray's «Continue on the phone»: [`send`], with a rejection told the same way as a
/// failed transfer (the tray has no command result to show it in).
pub async fn tray_continue<E: Env>(env: &Arc<E>) {
    if let Err(e) = send(env).await {
        let reason = if env.carry().lock().link.get().is_none() && pairing(&**env).is_some() {
            CarryReason::Unreachable
        } else {
            CarryReason::Failed(e.message)
        };
        env.emit_result(&CarryResult::err(reason));
    }
}

// ---- The hint ----

fn now_ms() -> i64 {
    repo::now_ms()
}

fn dismissed<E: Env + ?Sized>(env: &E) -> Option<u64> {
    settings::get::<Option<u64>>(env.db(), DISMISSED_KEY)
        .ok()
        .flatten()
        .flatten()
}

/// The hint for now, or `None` ([`carry::hint`] with this PC's own playback).
fn hint_now<E: Env + ?Sized>(env: &E) -> Option<CarryHint> {
    let r = carry::remembered(env.db()).ok().flatten()?;
    let peer = pairing(env)?;
    let link_up = env.carry().lock().link.get().is_some();
    let now = now_ms();
    let (playing, last) = match env.deck(false).ok().flatten() {
        Some(d) => {
            let (_, playing, ago) = d.carry_status();
            (
                playing,
                ago.map(|a| now - i64::try_from(a.as_millis()).unwrap_or(i64::MAX)),
            )
        }
        None => (false, None),
    };
    let h = carry::hint(&r, link_up, playing, last, dismissed(env), now)?;
    let cover_key = env
        .db()
        .read(|c| repo::track(c, &h.track.id))
        .ok()
        .flatten()
        .and_then(|t| t.cover_key);
    Some(CarryHint {
        stamp: h.stamp,
        peer_name: peer.peer_name,
        title: h.track.title,
        cover_key,
        position_ms: h.position_ms,
    })
}

/// The other device was heard: while a hint shows, or within [`HINT_FOLLOW`] of the interface
/// asking for one, tell it when the hint appears, changes or goes.
fn follow_hint<E: Env + ?Sized>(env: &E) {
    let h = hint_now(env);
    let new = h.as_ref().map(|h| h.stamp);
    let emit = {
        let mut i = env.carry().lock();
        let asked = i.hint_asked.is_some_and(|t| t.elapsed() < HINT_FOLLOW);
        if (asked || i.hint_shown.is_some()) && i.hint_shown != new {
            i.hint_shown = new;
            true
        } else {
            false
        }
    };
    if emit {
        env.emit_hint(h.as_ref());
    }
}

fn hide_hint<E: Env + ?Sized>(env: &E) {
    let was = env.carry().lock().hint_shown.take();
    if was.is_some() {
        env.emit_hint(None);
    }
}

/// The interface asks: the hint to show now. Remembers that it asked, so the hint follows the
/// phone for the next [`HINT_FOLLOW`].
pub fn hint_ask<E: Env + ?Sized>(env: &E) -> Option<CarryHint> {
    let h = hint_now(env);
    let mut i = env.carry().lock();
    i.hint_asked = Some(Instant::now());
    i.hint_shown = h.as_ref().map(|h| h.stamp);
    h
}

/// Continues from the hint: restores the remembered queue and position through the same
/// take-over as a transfer, without a message to the phone.
pub fn hint_accept<E: Env + ?Sized>(env: &E, stamp: u64) -> CmdResult<()> {
    let gone = || {
        reject(
            tr(
                "That is no longer playing on the other device",
                "Це вже не грає на іншому пристрої",
                "Это уже не играет на другом устройстве",
            )
            .to_owned(),
        )
    };
    let hint = hint_now(env)
        .filter(|h| h.stamp == stamp)
        .ok_or_else(gone)?;
    let r = carry::remembered(env.db())
        .ok()
        .flatten()
        .filter(|r| r.state.stamp == stamp)
        .ok_or_else(gone)?;
    let mut state = r.state;
    state.position_ms = hint.position_ms;
    carry::validate(&state).map_err(|_| gone())?;
    take_over(env, state).map_err(|r| match r {
        Refuse::Nothing => reject(
            tr(
                "Nothing from that queue can be played here: local files aren't transferred",
                "Нічого з тієї черги не можна відтворити тут: локальні файли не переносяться",
                "Ничего из той очереди нельзя воспроизвести здесь: локальные файлы не переносятся",
            )
            .to_owned(),
        ),
        Refuse::Busy => reject(
            tr(
                "Busy, try again",
                "Зайнято, спробуйте ще раз",
                "Занято, попробуйте ещё раз",
            )
            .to_owned(),
        ),
        Refuse::Invalid => gone(),
        Refuse::Failed(t) => AppError::new(ErrorKind::Internal, t),
    })?;
    // It plays here now: the stamp is spent.
    let _ = settings::set(env.db(), DISMISSED_KEY, &Some(stamp));
    Ok(())
}

/// ✕ on the hint: its stamp is stored, so it stays away across restarts.
pub fn hint_dismiss<E: Env + ?Sized>(env: &E, stamp: u64) -> CmdResult<()> {
    settings::set(env.db(), DISMISSED_KEY, &Some(stamp))?;
    hide_hint(env);
    Ok(())
}

// ---- Commands ----

#[tauri::command]
pub async fn carry_status(state: State<'_, Arc<Session>>) -> CmdResult<CarryStatus> {
    let st = state.inner().clone();
    blocking(move || Ok(status_now(&*st))).await
}

/// «Continue on the phone». Rejections come back as errors; the outcome of a sent transfer is
/// the result and also the `carry:result` event.
#[tauri::command]
pub async fn carry_send(state: State<'_, Arc<Session>>) -> CmdResult<CarryResult> {
    send(state.inner()).await
}

#[tauri::command]
pub async fn carry_hint(state: State<'_, Arc<Session>>) -> CmdResult<Option<CarryHint>> {
    let st = state.inner().clone();
    blocking(move || Ok(hint_ask(&*st))).await
}

#[tauri::command]
pub async fn carry_accept_hint(state: State<'_, Arc<Session>>, stamp: u64) -> CmdResult<()> {
    let st = state.inner().clone();
    blocking(move || hint_accept(&*st, stamp)).await
}

#[tauri::command]
pub async fn carry_dismiss_hint(state: State<'_, Arc<Session>>, stamp: u64) -> CmdResult<()> {
    let st = state.inner().clone();
    blocking(move || hint_dismiss(&*st, stamp)).await
}

/// The play state for a live link's `Watching` answer.
pub fn watching_state<E: Env + ?Sized>(env: &E) -> Option<PlayState> {
    build_state(env, false, false)
}

/// The status as the tray menu shows it (`None` is never returned, kept `Option` for the
/// interface's optional field).
pub fn tray_status<E: Env + ?Sized>(env: &E) -> Option<CarryStatus> {
    Some(status_now(env))
}

#[cfg(test)]
mod tests;
