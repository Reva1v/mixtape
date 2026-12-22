//! «Включить микс» (US3): starting a mix, switching its chips, keeping it fed as the queue
//! runs low, the offline fallback, likes sent to YouTube Music and «Скачать».

use super::{CmdResult, blocking};
use crate::commands::library::emit_changed;
use crate::commands::player::{PLAY_REQUESTS, PlayRequests};
use crate::state::Session;
use mixtape_core::{AppError, ErrorKind, TrackId, TrackState, tr};
use mixtape_library::views::ViewKind;
use mixtape_library::cache_lru::Promote;
use mixtape_library::{Db, cache_lru, jobs, likes, live, repo};
use mixtape_player::{AUTOPLAY_TIMEOUT, AutoplayRequest, MixPage, MorePage, MoreRequest, Player};
use mixtape_sync::radio_mix::{self, Attempt, BlendError, BlendErrorKind, MixStartReport, RadioSource, SeedsOnlyReason, SourceOf};
use mixtape_yt::YtError;
use mixtape_yt::radio::RadioChip;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use tauri::State;

type St<'a> = State<'a, Arc<Session>>;

/// Tracks a mix may still pick from the library when it runs dry offline.
const OFFLINE_BATCH: usize = 30;

fn need_account(st: &Session) -> CmdResult<()> {
    if st.yt.is_authenticated() {
        Ok(())
    } else {
        Err(AppError::new(
            ErrorKind::Auth,
            tr(
                "Mixes are made by YouTube Music, connect the account first",
                "Мікси збирає YouTube Music — спершу підключіть акаунт",
                "Миксы собирает YouTube Music — сначала подключите аккаунт",
            ),
        ))
    }
}

pub(super) fn yt_error(st: &Session, e: YtError) -> AppError {
    if matches!(e, YtError::Auth) {
        crate::account::auth_failed(&st.app, false);
    }
    e.into()
}

// ---------- the flows, behind a seam ----------
//
// The commands only gather the shell's parts (`Env`); the logic below takes them as arguments so
// a test can fake the radios and the player: no network, no audio device (spec 011 T022).
// `PlayRequests` is passed in for the same reason: the global one is shared by every test.

/// What the flows need from the player. The real one is [`Live`].
///
/// The writing calls return a `Send` future because the real ones run on the blocking pool
/// (they save the queue); the rest only take a lock.
pub(crate) trait MixPlayer: Sync {
    /// Queues `seeds` and starts the first at once.
    // 013 (autoplay): `Player::play_seeds` and `start_blend` reset autoplay themselves, so a
    // new selection never inherits a half-run autoplay; nothing here has to know about it.
    fn play_seeds(&self, seeds: Vec<TrackId>) -> impl Future<Output = CmdResult<()>> + Send;
    fn start_blend(&self, seeds: Vec<TrackId>, page: MixPage) -> impl Future<Output = CmdResult<()>> + Send;
    fn accept_more(&self, generation: u64, page: MorePage) -> impl Future<Output = CmdResult<()>> + Send;
    fn more_failed(&self, generation: u64);
    fn queued_ids(&self) -> Vec<TrackId>;
    /// Hands autoplay's page back (spec 013). A page for an older queue is dropped by the player.
    fn autoplay_accept(&self, generation: u64, page: MixPage) -> impl Future<Output = CmdResult<()>> + Send;
    fn autoplay_failed(&self, generation: u64, network: bool);
}

/// The engine's player.
pub(crate) struct Live(pub Arc<Player>);

impl MixPlayer for Live {
    fn play_seeds(&self, seeds: Vec<TrackId>) -> impl Future<Output = CmdResult<()>> + Send {
        let p = self.0.clone();
        blocking(move || {
            p.play_seeds(seeds);
            Ok(())
        })
    }

    fn start_blend(&self, seeds: Vec<TrackId>, page: MixPage) -> impl Future<Output = CmdResult<()>> + Send {
        let p = self.0.clone();
        blocking(move || {
            p.start_blend(seeds, page);
            Ok(())
        })
    }

    fn accept_more(&self, generation: u64, page: MorePage) -> impl Future<Output = CmdResult<()>> + Send {
        let p = self.0.clone();
        blocking(move || {
            p.mix_accept_more(generation, page);
            Ok(())
        })
    }

    fn more_failed(&self, generation: u64) {
        self.0.mix_more_failed(generation);
    }

    fn queued_ids(&self) -> Vec<TrackId> {
        self.0.queued_ids()
    }

    fn autoplay_accept(&self, generation: u64, page: MixPage) -> impl Future<Output = CmdResult<()>> + Send {
        let p = self.0.clone();
        blocking(move || {
            p.autoplay_accept(generation, page);
            Ok(())
        })
    }

    fn autoplay_failed(&self, generation: u64, network: bool) {
        self.0.autoplay_failed(generation, network);
    }
}

/// Everything a flow touches outside itself.
pub(crate) struct Env<'a, S, P> {
    pub src: &'a S,
    pub player: &'a P,
    pub http: &'a reqwest::Client,
    pub db: &'a mixtape_library::Db,
    pub covers: &'a mixtape_artwork::CoverStore,
    pub requests: &'a PlayRequests,
    pub source_of: SourceOf<'a>,
    /// An expired sign-in was seen: tell the account module (the PC's `yt_error` path).
    pub on_auth: &'a (dyn Fn() + Sync),
}

/// What the shell knows about the connection before any request.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Ready {
    pub online: bool,
    pub account: bool,
}

fn blend_error(on_auth: &(dyn Fn() + Sync), e: BlendError) -> AppError {
    if e.kind == BlendErrorKind::Auth {
        on_auth();
    }
    if let Some(cause) = e.cause {
        return cause;
    }
    let kind = match e.kind {
        BlendErrorKind::Auth => ErrorKind::Auth,
        BlendErrorKind::Offline => ErrorKind::Network,
        BlendErrorKind::NoRadio | BlendErrorKind::Library => ErrorKind::NotFound,
    };
    AppError::new(kind, e.to_string())
}

/// A one-track mix, as before spec 011: waits for the radio, and an error leaves the queue alone.
pub(crate) async fn start_one<S: RadioSource + Sync, P: MixPlayer>(
    env: &Env<'_, S, P>,
    track_id: TrackId,
) -> CmdResult<()> {
    let req = env.requests.begin();
    let blend = radio_mix::start(
        env.src,
        env.http,
        env.db,
        env.covers,
        std::slice::from_ref(&track_id),
        env.source_of,
    )
    .await
    .map_err(|e| blend_error(env.on_auth, e))?;
    // `start` drops the seed's own clip/audio twin and anything else the queue should not repeat;
    // a radio that is nothing but those leaves nothing to play.
    if blend.page.tracks.is_empty() {
        return Err(AppError::new(
            ErrorKind::NotFound,
            tr(
                "YouTube Music didn't make a mix for this track",
                "YouTube Music не зібрав мікс для цього треку",
                "YouTube Music не собрал микс для этого трека",
            ),
        ));
    }
    if !env.requests.is_latest(req) {
        return Ok(());
    }
    env.player.start_blend(vec![track_id], blend.page).await
}

/// The selection flow (see [`mix_start_seeds`]).
pub(crate) async fn start_seeds<S: RadioSource + Sync, P: MixPlayer>(
    env: &Env<'_, S, P>,
    ready: Ready,
    track_ids: Vec<TrackId>,
) -> CmdResult<MixStartReport> {
    let seeds = radio_mix::prepare_seeds(env.db, &track_ids, env.source_of)?;
    if seeds.queue_seeds.is_empty() {
        return Err(AppError::new(
            ErrorKind::NotFound,
            tr(
                "Nothing to play in the selection",
                "У виділеному нічого грати",
                "В выбранном нечего играть",
            ),
        ));
    }
    // Begun before the seeds start so that anything the user plays meanwhile (or a second mix)
    // supersedes this blend instead of being overwritten by it.
    let req = env.requests.begin();
    env.player.play_seeds(seeds.queue_seeds.clone()).await?;

    // No YouTube seed, no connection or no account: the seeds are all there will be, and no
    // request is sent.
    let skip = if seeds.picked.is_empty() {
        Some(SeedsOnlyReason::LocalOnly)
    } else if !ready.online {
        Some(SeedsOnlyReason::Offline)
    } else if !ready.account {
        Some(SeedsOnlyReason::NoAccount)
    } else {
        None
    };
    if let Some(why) = skip {
        return Ok(radio_mix::report(&seeds, Attempt::Skipped(why)));
    }

    match radio_mix::start(env.src, env.http, env.db, env.covers, &seeds.picked, env.source_of).await {
        Ok(blend) => {
            // A newer play request owns the queue now; this blend must not replace it.
            if env.requests.is_latest(req) {
                env.player
                    .start_blend(blend.queue_order(&seeds.queue_seeds), blend.page.clone())
                    .await?;
            }
            Ok(radio_mix::report(&seeds, Attempt::Blend(&blend)))
        }
        Err(e) => {
            if e.kind == BlendErrorKind::Auth {
                (env.on_auth)();
            }
            tracing::warn!(kind = ?e.kind, failed = e.failed.len(), "mix from a selection did not start");
            Ok(radio_mix::report(&seeds, Attempt::Failed(&e)))
        }
    }
}

/// The next page of every feed of the running mix. Returns the error when the fetch failed (the
/// player has been told), for the shell's offline hint.
pub(crate) async fn top_up_run<S: RadioSource + Sync, P: MixPlayer>(
    env: &Env<'_, S, P>,
    req: MoreRequest,
) -> Option<AppError> {
    let generation = req.generation;
    let queued = env.player.queued_ids();
    let page = radio_mix::more(env.src, env.http, env.db, env.covers, &req, &queued, env.source_of).await;
    let failure = match page {
        Ok(page) => match env.player.accept_more(generation, page).await {
            Ok(()) => return None,
            Err(e) => e,
        },
        Err(e) => {
            if e.kind == ErrorKind::Auth {
                (env.on_auth)();
            }
            e
        }
    };
    tracing::warn!(error = %failure.message, "mix continuation failed");
    env.player.more_failed(generation);
    Some(failure)
}

/// The radio that follows a finished queue (spec 013). Never an error and never a toast: when
/// nothing comes of it the player is told, and the queue ends as it would have without autoplay.
///
/// - no account: the player is told at once, no request goes out (on the PC radio is an account
///   feature, like «Включить микс»);
/// - no connection, or `limit` ran out: a failure that may be retried once when the network is
///   back (`Player::autoplay_retry`, see `net.rs`);
/// - a refused sign-in: the account module hears of it, no retry;
/// - nothing new in the radio, or any other error: no retry.
pub(crate) async fn autoplay_run<S: RadioSource + Sync, P: MixPlayer>(
    env: &Env<'_, S, P>,
    account: bool,
    limit: Duration,
    req: AutoplayRequest,
) {
    let generation = req.generation;
    if !account {
        env.player.autoplay_failed(generation, false);
        return;
    }
    let queued = env.player.queued_ids();
    let fetch = radio_mix::after_queue(env.src, env.http, env.db, env.covers, &req.seed, &queued, env.source_of);
    match tokio::time::timeout(limit, fetch).await {
        Ok(Ok(page)) => {
            // The page is judged against the queue as it is now (the player skips what the owner
            // added meanwhile) and against the generation (a replaced queue drops it).
            if let Err(e) = env.player.autoplay_accept(generation, page).await {
                tracing::warn!(error = %e.message, "autoplay page could not be applied");
                env.player.autoplay_failed(generation, false);
            }
        }
        Ok(Err(e)) => {
            let network = e.kind == BlendErrorKind::Offline;
            tracing::info!(kind = ?e.kind, "autoplay found no mix");
            if e.kind == BlendErrorKind::Auth {
                (env.on_auth)();
            }
            env.player.autoplay_failed(generation, network);
        }
        Err(_) => {
            tracing::info!("autoplay radio timed out");
            env.player.autoplay_failed(generation, true);
        }
    }
}

/// `PlayerEvent::AutoplayDue`: fetches the mix after the queue's last track. Runs on the player's
/// event thread, so the work (and every call back into the player) is moved to a task.
pub fn autoplay(st: &Arc<Session>, req: AutoplayRequest) {
    let Some(player) = st.running_player() else {
        return;
    };
    let st = st.clone();
    tauri::async_runtime::spawn(async move {
        let source_of = |id: &TrackId| st.audio.source(id);
        let env = Env {
            src: &*st.yt,
            player: &Live(player),
            http: st.yt.http(),
            db: &st.db,
            covers: &st.covers,
            // Autoplay is not a play request: nothing the owner plays is superseded by it.
            requests: &PLAY_REQUESTS,
            source_of: &source_of,
            on_auth: &|| crate::account::auth_failed(&st.app, false),
        };
        autoplay_run(&env, st.yt.is_authenticated(), AUTOPLAY_TIMEOUT, req).await;
    });
}

/// The network is back: lets a failed autoplay try once more (the player decides if it may).
pub fn autoplay_retry(st: &Arc<Session>) {
    let Some(player) = st.running_player() else {
        return;
    };
    // `set_online` runs on the probe task; the player emits its event after its lock is dropped,
    // but the call itself is kept off this path anyway.
    tauri::async_runtime::spawn_blocking(move || player.autoplay_retry());
}

#[tauri::command]
pub async fn mix_start(state: St<'_>, track_id: TrackId) -> CmdResult<()> {
    let st = state.inner().clone();
    need_account(&st)?;
    let player = st.player()?;
    let source_of = |id: &TrackId| st.audio.source(id);
    let env = Env {
        src: &*st.yt,
        player: &Live(player),
        http: st.yt.http(),
        db: &st.db,
        covers: &st.covers,
        requests: &PLAY_REQUESTS,
        source_of: &source_of,
        on_auth: &|| crate::account::auth_failed(&st.app, false),
    };
    start_one(&env, track_id).await
}

/// «Включить микс» on a selection: the selected tracks play at once, the blend of their radios
/// replaces the queue when it arrives (spec 011). Every outcome is an `Ok` report; only "nothing
/// to play" and engine failures are errors. The seeds are queued before any network question, so
/// offline, no account, or a failed radio all still play the selection.
#[tauri::command]
pub async fn mix_start_seeds(state: St<'_>, track_ids: Vec<TrackId>) -> CmdResult<MixStartReport> {
    let st = state.inner().clone();
    let player = st.player()?;
    let source_of = |id: &TrackId| st.audio.source(id);
    let env = Env {
        src: &*st.yt,
        player: &Live(player),
        http: st.yt.http(),
        db: &st.db,
        covers: &st.covers,
        requests: &PLAY_REQUESTS,
        source_of: &source_of,
        on_auth: &|| crate::account::auth_failed(&st.app, false),
    };
    let ready = Ready {
        online: st.online.load(Ordering::SeqCst),
        account: st.yt.is_authenticated(),
    };
    start_seeds(&env, ready, track_ids).await
}

#[tauri::command]
pub async fn mix_select_chip(state: St<'_>, chip_id: String) -> CmdResult<()> {
    let st = state.inner().clone();
    need_account(&st)?;
    let (seed, chip, generation) = st.player()?.mix_select_chip(&chip_id).ok_or_else(|| {
        AppError::new(
            ErrorKind::NotFound,
            tr(
                "The mix is already over",
                "Мікс уже закінчився",
                "Микс уже закончился",
            ),
        )
    })?;
    let chip = RadioChip {
        id: chip.id,
        title: chip.title,
        playlist_id: chip.playlist_id,
        params: chip.params,
        selected: true,
    };
    let radio = st
        .yt
        .radio_by_chip(&seed, &chip)
        .await
        .map_err(|e| yt_error(&st, e))?;
    let page = radio_mix::page_of(st.yt.http(), &st.db, &st.covers, radio).await?;
    blocking(move || {
        st.player()?.mix_accept_chip(generation, page);
        Ok(())
    })
    .await
}

/// Appends library tracks when the mix cannot continue online.
#[tauri::command]
pub async fn mix_continue_local(state: St<'_>) -> CmdResult<()> {
    let st = state.inner().clone();
    blocking(move || {
        let player = st.player()?;
        let queued = player.queued_ids();
        let ids = st
            .db
            .read(|c| repo::offline_mix_ids(c, &queued, OFFLINE_BATCH))?;
        if ids.is_empty() {
            return Err(AppError::new(
                ErrorKind::NotFound,
                tr(
                    "No downloaded tracks in the library",
                    "У бібліотеці немає завантажених треків",
                    "В библиотеке нет скачанных треков",
                ),
            ));
        }
        player.edit_queue(|q| q.append_mix(ids));
        Ok(())
    })
    .await
}

/// Called on every queue change: fetches the next page of every feed when the running mix is low.
pub fn top_up(st: &Arc<Session>) {
    let Some(player) = st.running_player() else {
        return;
    };
    let Some(req) = player.mix_begin_more() else {
        return;
    };
    let st = st.clone();
    tauri::async_runtime::spawn(async move {
        let source_of = |id: &TrackId| st.audio.source(id);
        let env = Env {
            src: &*st.yt,
            player: &Live(player.clone()),
            http: st.yt.http(),
            db: &st.db,
            covers: &st.covers,
            requests: &PLAY_REQUESTS,
            source_of: &source_of,
            on_auth: &|| crate::account::auth_failed(&st.app, false),
        };
        if let Some(e) = top_up_run(&env, req).await
            && e.kind == ErrorKind::Network
            && player.remaining() <= 1
        {
            crate::host::emit(&st.app, "mix:offline", ());
        }
    });
}

#[tauri::command]
pub async fn track_set_liked(state: St<'_>, id: TrackId, liked: bool) -> CmdResult<()> {
    let st = state.inner().clone();
    let st2 = st.clone();
    let root = st.paths.root.clone();
    // A liked track that is only cached moves into the library (T076).
    let moved_id = id.clone();
    let moved = blocking(move || {
        Ok(st2.db.write(move |t| {
            // Liking a track that was not liked is the user asking for it: it also clears a
            // removal tombstone. A like that is already there leaves one alone.
            let was_liked = repo::track(t, &id)?.is_some_and(|x| x.liked);
            likes::set_like(t, &id, liked)?;
            let why = if was_liked { Promote::Autosave } else { Promote::Like };
            Ok(liked && cache_lru::promote_for(t, &root, &id, why)?)
        })?)
    })
    .await?;
    if moved && let Some(p) = st.running_player() {
        p.media_moved(&moved_id);
    }
    emit_changed(
        &st.app,
        &[ViewKind::Liked, ViewKind::Tracks, ViewKind::Albums],
    );
    flush_likes(&st);
    Ok(())
}

static FLUSHING: AtomicBool = AtomicBool::new(false);
/// A retry timer is armed (at most one).
static RETRY_ARMED: AtomicBool = AtomicBool::new(false);

/// Sends pending likes to YouTube Music in the background; one flush at a time. Runs on
/// a like, at start and when the network returns; while rows are left after a failure, a
/// single retry timer backs off by their attempts (1 min doubling to 6 h). Nothing runs
/// while the outbox is empty.
pub fn flush_likes(st: &Arc<Session>) {
    if !crate::account::usable(st) || FLUSHING.swap(true, Ordering::SeqCst) {
        return;
    }
    let st = st.clone();
    tauri::async_runtime::spawn(async move {
        let mut report = mixtape_sync::likes::flush(&*st.yt, &st.db).await;
        // Likes queued while that flush ran have not been tried yet.
        for _ in 0..3 {
            if report.auth_expired
                || report.interrupted
                || st.db.read(likes::oldest_attempts).ok().flatten() != Some(0)
            {
                break;
            }
            report = mixtape_sync::likes::flush(&*st.yt, &st.db).await;
        }
        FLUSHING.store(false, Ordering::SeqCst);
        if report.auth_expired {
            crate::account::auth_failed(&st.app, false);
        } else {
            arm_like_retry(&st);
        }
        if report.sent + report.failed + report.dropped > 0 {
            tracing::info!(?report, "likes flushed");
        }
    });
}

/// Schedules the next flush while the outbox still has rows.
fn arm_like_retry(st: &Arc<Session>) {
    let Ok(Some(attempts)) = st.db.read(likes::oldest_attempts) else {
        return;
    };
    if RETRY_ARMED.swap(true, Ordering::SeqCst) {
        return;
    }
    let delay = likes::retry_delay(attempts);
    let st = st.clone();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(delay).await;
        RETRY_ARMED.store(false, Ordering::SeqCst);
        // Offline: `net.rs` flushes when the network is back.
        if st.online.load(Ordering::SeqCst) {
            flush_likes(&st);
        }
    });
}

/// «Скачать»: a cached track moves into the library at once, anything else is queued.
#[tauri::command]
pub async fn track_download(state: St<'_>, id: TrackId) -> CmdResult<()> {
    let st = state.inner().clone();
    let st2 = st.clone();
    let moved_id = id.clone();
    let promoted = blocking(move || queue_download(&st2.db, &st2.paths.root, id)).await?;
    if promoted {
        if let Some(p) = st.running_player() {
            p.media_moved(&moved_id);
        }
        emit_changed(
            &st.app,
            &[ViewKind::Tracks, ViewKind::Albums, ViewKind::Artists],
        );
    } else {
        st.downloads.wake();
    }
    Ok(())
}

/// What «Скачать» does in the library: `true` when a cached copy moved in, `false` when a job
/// was queued (or there is nothing to do). A broadcast has no end, so it is refused.
fn queue_download(db: &Db, root: &Path, id: TrackId) -> CmdResult<bool> {
    if db.read(|c| live::is_live(c, &id))? {
        return Err(AppError::new(ErrorKind::Invalid, mixtape_sync::downloader::live_refusal()));
    }
    let root = root.to_path_buf();
    Ok(db.write(move |t| {
        if cache_lru::promote_for(t, &root, &id, Promote::Manual)? {
            return Ok(true);
        }
        let state = repo::track(t, &id)?.map(|t| t.state);
        if !matches!(state, Some(TrackState::Downloaded)) {
            jobs::enqueue(t, &id, "manual")?;
        }
        Ok(false)
    })?)
}

/// Autosave (T076): a cached track played in full often enough moves into the library.
pub fn autosave(st: &Arc<Session>, id: &TrackId, full_plays: u32) {
    let threshold =
        cache_lru::autosave_threshold(&st.db).unwrap_or(Some(cache_lru::DEFAULT_AUTOSAVE_PLAYS));
    if !cache_lru::should_autosave(full_plays, threshold) {
        return;
    }
    let root = st.paths.root.clone();
    let (id, id_moved) = (id.clone(), id.clone());
    match st.db.write(move |t| cache_lru::promote_for(t, &root, &id, Promote::Autosave)) {
        Ok(true) => {
            emit_changed(
                &st.app,
                &[ViewKind::Tracks, ViewKind::Albums, ViewKind::Artists],
            );
            // This runs in a player event handler: reach the player from another thread.
            let (st, id) = (st.clone(), id_moved);
            tauri::async_runtime::spawn_blocking(move || {
                if let Some(p) = st.running_player() {
                    p.media_moved(&id);
                }
            });
        }
        Ok(false) => {}
        Err(e) => tracing::warn!(error = %e, "autosave failed"),
    }
}

#[cfg(test)]
#[path = "mix_tests.rs"]
mod tests;
