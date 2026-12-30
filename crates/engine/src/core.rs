//! The engine's work behind the pipe: who plays ([`crate::owner`]), the session (opened only
//! when the owner machine asks for it), the hand-off with the standalone Mixtape
//! ([`crate::link`]), and the calls, events and covers of the pages.

use crate::calls::json;
use crate::host::Shared;
use crate::link::{self, Channel, Handler, Probe};
use crate::owner::{Action, Event, Owner};
use crate::proto::{After, BusyWhy, FromEngine, FromIsland, NoticeKind};
use crate::serve::{Backend, Hello, Outbox};
use crate::status::{self, Due, Gate, Key};
use crate::types::{MusicStatus, MusicTrack};
use base64::Engine as _;
use mixtape_core::{Track, TrackId};
use mixtape_library::views::ViewKind;
use mixtape_player::{PlaybackState, Player, Snapshot, Status};
use mixtape_session::Session;
use mixtape_session::handoff::{Handoff, Peer};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, Weak};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tauri::{AppHandle, EventId, Listener, Manager};
use tokio::sync::watch;

/// Pause this long and the engine goes.
pub const PARK_AFTER: Duration = Duration::from_secs(60);

/// How often a download's start and end are looked for.
const BUSY_EVERY: Duration = Duration::from_secs(1);

/// The standalone app's executables: `mixtape.exe` in dev, `mixtape-player.exe` as installed.
const MIXTAPE_EXES: [&str; 2] = ["mixtape.exe", "mixtape-player.exe"];

/// Error codes the island's pages know.
pub const ERR_OFF: &str = "music.error.off";
pub const ERR_STANDALONE: &str = "music.error.standalone";
pub const ERR_LEGACY: &str = "music.error.legacy";
pub const ERR_OFFLINE: &str = "music.error.offline";
pub const ERR_NOTHING: &str = "music.error.nothing";
pub const ERR_UPDATE: &str = "music.error.update";
pub const ERR_TITLE: &str = "music.error.title";

/// An error in the shape of the island's commands.
pub fn err(message: &str) -> Value {
    json!({ "kind": "module", "message": message })
}

/// The code of `failed` for a session that did not open. Only a library made by a newer Mixtape
/// gets the code the island knows: it asks for an update then and rolls nothing back, which is
/// wrong for a migration that failed in this very version.
pub fn failed_code(error: &(dyn std::error::Error + 'static)) -> String {
    match error.downcast_ref::<mixtape_library::Error>() {
        Some(mixtape_library::Error::TooNew { .. }) => ERR_UPDATE.to_owned(),
        _ => error.to_string(),
    }
}

/// What the engine may touch of the user's own Windows session.
#[derive(Debug, Clone, Default)]
pub struct Env {
    /// The island's and the standalone app's hand-off pipes; `None` = no channel.
    pub link: Option<(String, String)>,
    /// The standalone app's executables to look for.
    pub exes: Vec<String>,
    /// Discord, Last.fm, the network probe, the likes check and the phone server.
    pub services: bool,
    /// A trial on a copy of the owner's library (`MIXTAPE_TRIAL`, set by the island's
    /// `tools/mixtape-try`): nothing of it may reach their accounts, their phone or Discord.
    pub trial: bool,
    /// The system's media session.
    pub smtc: bool,
}

impl Env {
    /// A test build (`no-device`) never reaches the real pipes, processes, network or media
    /// keys: its pipes and processes are named by `MIXTAPE_ENGINE_LINK` (`island|app`) and
    /// `MIXTAPE_ENGINE_EXES` (comma separated), when at all.
    pub fn real() -> Self {
        if cfg!(feature = "no-device") {
            let var = |name: &str| std::env::var(name).unwrap_or_default();
            let link = var("MIXTAPE_ENGINE_LINK")
                .split_once('|')
                .map(|(a, b)| (a.to_owned(), b.to_owned()));
            let exes = var("MIXTAPE_ENGINE_EXES")
                .split(',')
                .filter(|e| !e.is_empty())
                .map(str::to_owned)
                .collect();
            return Self {
                link,
                exes,
                services: false,
                trial: false,
                smtc: false,
            };
        }
        Self {
            link: Channel::names()
                .inspect_err(|e| tracing::warn!(error = %e, "engine: no pipe name"))
                .ok(),
            exes: MIXTAPE_EXES.map(str::to_owned).to_vec(),
            services: true,
            trial: std::env::var_os("MIXTAPE_TRIAL").is_some(),
            smtc: true,
        }
    }
}

/// The minute of pause after which the engine is let go.
#[derive(Debug, Default)]
pub struct PauseClock {
    armed: bool,
    generation: u64,
}

impl PauseClock {
    /// A state of the player under `owner`; the answer is the minute to wait for, when one
    /// starts.
    pub fn state(&mut self, paused: bool, owner: Owner) -> Option<u64> {
        if !paused {
            self.reset();
        } else if !self.armed && owner == Owner::Playing {
            self.armed = true;
            self.generation += 1;
            return Some(self.generation);
        }
        None
    }

    pub fn reset(&mut self) {
        self.armed = false;
        self.generation += 1;
    }

    /// The minute `generation` is over: true when nothing played since it started. The next
    /// pause starts a new one.
    pub fn fire(&mut self, generation: u64) -> bool {
        let due = self.armed && self.generation == generation;
        if due {
            self.armed = false;
        }
        due
    }
}

/// Waits [`PARK_AFTER`]; true when the pause of `generation` still lasts then.
pub async fn after_pause(clock: &Mutex<PauseClock>, generation: u64) -> bool {
    tokio::time::sleep(PARK_AFTER).await;
    clock.lock().expect("pause clock poisoned").fire(generation)
}

/// Commands of the plugin that start the engine when it does not run: none of them may while
/// the playback is not the engine's.
pub fn engine_command(cmd: &str) -> bool {
    ["player_", "queue_", "mix_"]
        .iter()
        .any(|p| cmd.starts_with(p))
        || (cmd.starts_with("discover_") && cmd != "discover_status")
        || matches!(cmd, "play" | "carry_accept_hint")
}

/// Commands that start sound: the user's action, so the owner goes `Playing` first.
pub fn sounds(cmd: &str) -> bool {
    cmd.starts_with("mix_")
        || matches!(
            cmd,
            "play"
                | "player_toggle"
                | "player_next"
                | "player_prev"
                | "queue_jump"
                | "carry_accept_hint"
                | "discover_start"
                | "discover_play"
                | "discover_replay"
                | "discover_full"
                | "discover_judge"
                | "discover_undo"
                | "discover_play_finds"
                | "discover_mix_finds"
        )
}

pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

#[derive(Default)]
struct St {
    owner: Owner,
    channel: Option<Arc<Channel>>,
    /// Discord, Last.fm, the network probe and the account were set up (once per process).
    services_installed: bool,
    /// The island sees a media session of the standalone Mixtape.
    smtc: bool,
    after: After,
    /// The last current track, for the track notice.
    last_track: Option<String>,
    /// The session's inbox hands links straight on.
    inbox_open: bool,
    /// `ready` went out: the island gets statuses.
    ready: bool,
    /// The `busy` the island last heard.
    busy: Option<BusyWhy>,
}

pub struct Core {
    app: AppHandle,
    env: Env,
    shared: Arc<Shared>,
    st: Mutex<St>,
    pause: Mutex<PauseClock>,
    /// One opening of the session at a time: a second one would start a second downloader.
    opening: Mutex<()>,
    /// True once the owner is known: calls and operations wait for it.
    enabled: watch::Sender<bool>,
    /// The code of `failed`.
    failed: OnceLock<String>,
    listening: Mutex<HashMap<String, EventId>>,
    /// What was sent last; held while a status is made, so they go out in order.
    gate: Mutex<Gate>,
    /// Mixtape's page or window is on screen (`ui.seen`): the likes are checked more often.
    seen: AtomicBool,
    /// Sign-ins waiting for the user.
    signing_in: AtomicUsize,
}

/// The hand-off channel's callbacks.
struct LinkHandler(Weak<Core>);

impl Handler for LinkHandler {
    fn connected(&self, peer: &Peer) {
        tracing::info!(?peer, "engine: mixtape linked");
    }

    fn claimed(&self) -> Option<Handoff> {
        let core = self.0.upgrade()?;
        if !core.owner().is_island() {
            return None;
        }
        let _ = core.feed(Event::Claim, None);
        core.session().and_then(|s| s.handoff_out())
    }

    fn gave(&self, ok: bool) {
        if let Some(core) = self.0.upgrade()
            && let Some(session) = core.session()
        {
            tracing::info!(ok, "engine: handed over");
            session.park();
            session.media.clear();
            core.emit_status(true);
        }
    }

    fn bye(&self, state: Option<Handoff>) {
        let Some(core) = self.0.upgrade() else {
            return;
        };
        let after = core.lock().after;
        let event = Event::Bye {
            after,
            has_state: state.is_some(),
        };
        if let Err(e) = core.feed(event, state) {
            core.notice(NoticeKind::Error, None, Some(e), None);
        }
    }

    fn lost(&self) {
        if let Some(core) = self.0.upgrade() {
            let _ = core.feed(Event::LinkLost, None);
        }
    }

    fn changed(&self, kinds: Vec<ViewKind>) {
        if let Some(core) = self.0.upgrade() {
            // The pages' lists read again (with a session); the status follows either way:
            // the standalone app's like comes from the database too.
            if core.session().is_some() {
                mixtape_session::commands::library::emit_changed_local(&core.app, &kinds);
            }
            core.emit_status(true);
        }
    }
}

impl Core {
    pub fn new(app: AppHandle, env: Env, shared: Arc<Shared>) -> Arc<Self> {
        let core = Arc::new(Self {
            app,
            env,
            shared,
            st: Mutex::default(),
            pause: Mutex::default(),
            opening: Mutex::default(),
            enabled: watch::channel(false).0,
            failed: OnceLock::new(),
            listening: Mutex::default(),
            gate: Mutex::default(),
            seen: AtomicBool::new(false),
            signing_in: AtomicUsize::new(0),
        });
        let _ = core.shared.core.set(Arc::downgrade(&core));
        core.listen_session();
        core
    }

    fn listen_session(self: &Arc<Self>) {
        // A stream or network error of the session: the error notice.
        let weak = Arc::downgrade(self);
        self.app.listen_any("toast", move |ev| {
            let Some(core) = weak.upgrade() else { return };
            if core.owner().is_island()
                && let Some(text) = error_toast(ev.payload())
            {
                core.notice(NoticeKind::Error, None, Some(text), None);
            }
        });
        // The queue changed: the island's list follows while the engine owns it.
        let weak = Arc::downgrade(self);
        self.app.listen_any("queue:changed", move |_| {
            let Some(core) = weak.upgrade() else { return };
            // Not on the player's event thread.
            tauri::async_runtime::spawn_blocking(move || {
                if core.owner().is_island()
                    && let Some(player) = core.session().and_then(|s| s.running_player())
                {
                    core.send(FromEngine::Queue {
                        queue: json(&player.queue_view()),
                    });
                }
            });
        });
        // A sign-in, its end, the network: `signedIn` and `canStartMix` follow.
        for event in ["account:changed", "account:expired", "net:status"] {
            let weak = Arc::downgrade(self);
            self.app.listen_any(event, move |_| {
                let Some(core) = weak.upgrade() else { return };
                tauri::async_runtime::spawn_blocking(move || core.emit_status(false));
            });
        }
        // A like or any library change: the standalone app's views and the status.
        let weak = Arc::downgrade(self);
        self.app.listen_any("library:changed", move |ev| {
            let Some(core) = weak.upgrade() else { return };
            #[derive(serde::Deserialize)]
            struct Changed {
                kinds: Vec<ViewKind>,
            }
            if let Ok(changed) = serde_json::from_str::<Changed>(ev.payload())
                && let Some(link) = core.channel()
            {
                link.changed(&changed.kinds);
            }
            tauri::async_runtime::spawn_blocking(move || core.emit_status(true));
        });
    }

    fn lock(&self) -> MutexGuard<'_, St> {
        self.st.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn owner(&self) -> Owner {
        self.lock().owner
    }

    pub fn channel(&self) -> Option<Arc<Channel>> {
        self.lock().channel.clone()
    }

    pub fn app(&self) -> &AppHandle {
        &self.app
    }

    /// The session, when it is open.
    pub fn session(&self) -> Option<Arc<Session>> {
        self.app
            .try_state::<Arc<Session>>()
            .map(|s| s.inner().clone())
    }

    /// Why the playback is not the engine's.
    pub fn refusal(&self) -> Value {
        if let Some(code) = self.failed.get() {
            return err(code);
        }
        err(match self.owner() {
            Owner::Standalone => ERR_STANDALONE,
            Owner::Legacy => ERR_LEGACY,
            _ => ERR_OFF,
        })
    }

    /// Resolves once `hello` has been answered with `ready` or `failed`.
    pub async fn enabled(&self) {
        let _ = self.enabled.subscribe().wait_for(|on| *on).await;
    }

    fn mixtape_running(&self) -> bool {
        self.env
            .exes
            .iter()
            .any(|e| mixtape_win::process::find_in_session(e).is_some())
    }

    /// Serves the island's hand-off pipe, looks for the standalone app and decides who plays.
    fn enable(self: &Arc<Self>) -> Result<(), String> {
        let probe = self
            .env
            .link
            .as_ref()
            .map_or(Probe::NoPeer, |(island, app)| {
                let rt = tauri::async_runtime::handle().inner().clone();
                let handler = Arc::new(LinkHandler(Arc::downgrade(self)));
                match Channel::start(&rt, island, app, handler) {
                    Ok(channel) => {
                        let channel = Arc::new(channel);
                        self.lock().channel = Some(channel.clone());
                        let wait = link::ACK_WAIT.min(Duration::from_millis(800));
                        tauri::async_runtime::block_on(async move {
                            tokio::time::timeout(wait, channel.probe())
                                .await
                                .unwrap_or(Probe::Failed("timeout".into()))
                        })
                    }
                    Err(e) => {
                        // Another island serves the pipe: no channel.
                        tracing::warn!(error = %e, "engine: the island's pipe is not served");
                        Probe::NoPeer
                    }
                }
            });
        let app_link = probe == Probe::Linked;
        let smtc = self.lock().smtc;
        let mixtape_seen =
            !app_link && (matches!(probe, Probe::Failed(_)) || smtc || self.mixtape_running());
        if let Probe::Failed(why) = &probe {
            tracing::info!(%why, "engine: mixtape answered without the channel");
        }
        self.feed(
            Event::Enable {
                app_link,
                mixtape_seen,
            },
            None,
        )
    }

    /// `hello` was accepted: decides the owner and answers `ready` or `failed`.
    fn greet(self: Arc<Self>) {
        match self.enable() {
            Ok(()) => {
                self.shared.send(FromEngine::Ready);
                self.lock().ready = true;
                self.update_busy();
                self.emit_status(true);
            }
            Err(code) => {
                let _ = self.failed.set(code.clone());
                self.shared.send(FromEngine::Failed { code });
            }
        }
        self.enabled.send_replace(true);
    }

    /// Feeds the owner machine and carries out its actions in order; `handoff` is the state
    /// a `bye` brought. The first failed action is the answer (the rest still run).
    pub fn feed(self: &Arc<Self>, event: Event, handoff: Option<Handoff>) -> Result<(), String> {
        let (from, to, actions) = {
            let mut st = self.lock();
            let from = st.owner;
            let (to, actions) = from.on(event);
            st.owner = to;
            (from, to, actions)
        };
        if from != to {
            tracing::info!(?from, ?to, ?event, "engine: owner");
        }
        let mut handoff = handoff;
        let mut first = None;
        for action in actions {
            if let Err(e) = self.act(action, &mut handoff) {
                tracing::warn!(?action, error = %e, "engine: action failed");
                if action == Action::OpenSession {
                    // No session: nothing of the engine works.
                    self.lock().owner = Owner::Off;
                }
                first.get_or_insert(e);
            }
        }
        self.update_busy();
        self.emit_status(true);
        first.map_or(Ok(()), Err)
    }

    fn act(self: &Arc<Self>, action: Action, handoff: &mut Option<Handoff>) -> Result<(), String> {
        match action {
            Action::OpenSession => self.open_session().map(|_| ()),
            Action::Engine => {
                let session = self.open_session()?;
                session.engine().map_err(|e| e.message)?;
                self.install_media(&session);
                // A restored engine may say nothing: its minute of pause starts here.
                let paused = session
                    .running_player()
                    .is_none_or(|p| !is_playing(p.state().status));
                self.arm_pause(paused, Owner::Playing);
                Ok(())
            }
            Action::Park => {
                if let Some(session) = self.session() {
                    session.park();
                }
                Ok(())
            }
            Action::ServicesOn => {
                let session = self.open_session()?;
                self.services_on(&session);
                Ok(())
            }
            Action::ServicesOff => {
                if let Some(session) = self.session() {
                    services_off(&session);
                }
                Ok(())
            }
            // The channel answers the claim itself (`LinkHandler::claimed`).
            Action::HandOut => Ok(()),
            Action::HandIn { play } => {
                let Some(state) = handoff.take() else {
                    return Ok(());
                };
                let session = self.open_session()?;
                session.handoff_in(state, play).map_err(|e| e.message)?;
                self.install_media(&session);
                Ok(())
            }
            // The island shows it from the status (`owner: legacy`).
            Action::LegacyCard => Ok(()),
            Action::HandoffCard => {
                let to_mixtape = self.owner() == Owner::Standalone;
                let track = if to_mixtape {
                    None
                } else {
                    self.status().track
                };
                self.notice(NoticeKind::Handoff, track.as_ref(), None, Some(to_mixtape));
                Ok(())
            }
            Action::Teardown => {
                self.pause.lock().expect("pause clock poisoned").reset();
                if let Some(session) = self.session() {
                    if let Some(player) = session.running_player() {
                        player.save_snapshot(true);
                        player.finish_listens();
                    }
                    session.park();
                    services_off(&session);
                }
                Ok(())
            }
        }
    }

    /// Opens (once) and returns the session. A database newer than the engine is left
    /// alone (`music.error.update`).
    fn open_session(self: &Arc<Self>) -> Result<Arc<Session>, String> {
        let _opening = self.opening.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(session) = self.session() {
            return Ok(session);
        }
        let session = mixtape_session::open(&self.app).map_err(|e| {
            tracing::error!(error = %e, "engine: the session did not open");
            failed_code(e.as_ref())
        })?;
        tauri::async_runtime::spawn(crate::sidecar::prefer_newer_ytdlp(session.clone()));
        self.watch_busy();
        Ok(session)
    }

    /// The system's media session, once the engine first runs (the main thread does it).
    fn install_media(&self, session: &Arc<Session>) {
        if !self.env.smtc || session.media.installed() {
            return;
        }
        let (app, session) = (self.app.clone(), session.clone());
        let _ = self
            .app
            .run_on_main_thread(move || session.media.install(&app));
    }

    /// The services by Mixtape's own settings: installed once, then the phone server and
    /// Discord switched on again.
    fn services_on(self: &Arc<Self>, session: &Arc<Session>) {
        if !self.env.services {
            return;
        }
        let prefs = mixtape_session::commands::settings::Prefs::load(session);
        let first = !std::mem::replace(&mut self.lock().services_installed, true);
        if first {
            prefs.apply_language(session);
        }
        if self.env.trial {
            return;
        }
        if first {
            mixtape_session::account::restore(session);
            mixtape_session::discord::install(&self.app, prefs.discord_presence);
            mixtape_session::lastfm::install(session);
            mixtape_session::net::spawn(session.clone());
            crate::likes::spawn(Arc::downgrade(self), session.clone());
        } else {
            mixtape_session::discord::set_enabled(session, prefs.discord_presence);
        }
        mixtape_session::commands::peer::spawn(session.clone());
    }

    /// The status as the island shows it.
    pub fn status(&self) -> MusicStatus {
        let owner = self.owner();
        let mut out = MusicStatus {
            owner,
            at_ms: now_ms(),
            volume: 1.0,
            ..Default::default()
        };
        if !owner.is_island() {
            if owner == Owner::Standalone {
                out.app_track = app_track().map(|t| MusicTrack::from_track(&t));
            }
            return out;
        }
        let Some(session) = self.session() else {
            return out;
        };
        let account = mixtape_session::account::status(&session);
        out.signed_in = account.connected;
        out.can_start_mix = account.connected && session.online.load(Ordering::SeqCst);
        if let Some(player) = session.running_player() {
            let state = player.state();
            out.position_ms = state.position_ms;
            out.playing = is_playing(state.status);
            out.volume = state.volume;
            out.shuffle = state.shuffle;
            out.repeat = state.repeat.into();
            if state.timestamp_ms > 0 {
                out.at_ms = state.timestamp_ms;
            }
            out.track = state
                .track_id
                .as_ref()
                .and_then(|id| fresh(&session, id))
                .or_else(|| player.current_track())
                .map(|t| MusicTrack::from_track(&t));
        } else if let Some((track, position, volume)) = saved(&session) {
            let track = MusicTrack::from_track(&track);
            out.volume = volume;
            if owner == Owner::Parked {
                out.position_ms = position;
                out.track = Some(track.clone());
            }
            out.last_track = Some(track);
        }
        if out.last_track.is_none() {
            out.last_track = out.track.clone();
        }
        out
    }

    /// Sends the status, once the island has `ready`: at once when something but the
    /// position changed (or after an action, `force`), the position once a second, never
    /// faster than 10 a second.
    pub fn emit_status(self: &Arc<Self>, force: bool) {
        if !self.lock().ready {
            return;
        }
        let mut gate = self.gate.lock().unwrap_or_else(|e| e.into_inner());
        let status = self.status();
        match gate.offer(Key::of(&status), force, Instant::now()) {
            Due::Send => self.shared.send(FromEngine::Status {
                status: json(&status),
            }),
            Due::Later(wait) => {
                let core = self.clone();
                tauri::async_runtime::spawn(async move {
                    tokio::time::sleep(wait).await;
                    let _ = tauri::async_runtime::spawn_blocking(move || {
                        core.gate.lock().unwrap_or_else(|e| e.into_inner()).retry();
                        core.emit_status(force);
                    })
                    .await;
                });
            }
            Due::Skip => {}
        }
    }

    /// Mixtape's page or window is on screen.
    pub fn seen(&self) -> bool {
        self.seen.load(Ordering::SeqCst)
    }

    /// Tells the island when `busy` changes.
    pub fn update_busy(&self) {
        let downloading = self.session().is_some_and(|s| {
            let progress = s.downloads.snapshot();
            progress.running && !progress.paused
        });
        let signing_in = self.signing_in.load(Ordering::SeqCst) > 0;
        let why = status::busy(self.owner(), downloading, signing_in);
        // Sent under the lock, so two changes cannot overtake each other.
        let mut st = self.lock();
        if st.ready && st.busy != why {
            st.busy = why;
            self.shared.send(FromEngine::Busy {
                busy: why.is_some(),
                why,
            });
        }
    }

    /// Downloads say nothing when they start or end: they are looked at.
    fn watch_busy(self: &Arc<Self>) {
        let weak = Arc::downgrade(self);
        tauri::async_runtime::spawn(async move {
            loop {
                tokio::time::sleep(BUSY_EVERY).await;
                let Some(core) = weak.upgrade() else { return };
                core.update_busy();
            }
        });
    }

    pub fn send(&self, msg: FromEngine) {
        self.shared.send(msg);
    }

    pub fn notice(
        &self,
        kind: NoticeKind,
        track: Option<&MusicTrack>,
        text: Option<String>,
        to_mixtape: Option<bool>,
    ) {
        self.shared.send(FromEngine::Notice {
            kind,
            track: track.map(json),
            text,
            to_mixtape,
        });
    }

    /// The player for a user's action: the owner goes `Playing` (or `Legacy` when an old
    /// Mixtape runs), the engine starts. Never in `Standalone` / `Legacy`.
    pub fn engine_player(self: &Arc<Self>) -> Result<Arc<Player>, Value> {
        match self.owner() {
            Owner::Off | Owner::Standalone | Owner::Legacy => return Err(self.refusal()),
            Owner::Playing => {
                if let Some(player) = self.session().and_then(|s| s.running_player()) {
                    return Ok(player);
                }
            }
            Owner::Idle | Owner::Parked => {}
        }
        let mixtape_running = self.mixtape_running();
        self.feed(Event::Play { mixtape_running }, None)
            .map_err(|e| err(&e))?;
        match self.owner() {
            Owner::Playing => self
                .session()
                .and_then(|s| s.running_player())
                .ok_or_else(|| err("the engine did not start")),
            _ => Err(self.refusal()),
        }
    }

    /// The island sees the standalone Mixtape's media session (or it went).
    fn peers(self: &Arc<Self>, smtc: bool) {
        self.lock().smtc = smtc;
        if !smtc && self.owner() == Owner::Legacy {
            let core = self.clone();
            tauri::async_runtime::spawn_blocking(move || {
                if !core.mixtape_running() {
                    let _ = core.feed(Event::MixtapeGone, None);
                }
            });
        }
    }

    /// Starts the minute of pause when one begins, and lets the engine go after it.
    fn arm_pause(self: &Arc<Self>, paused: bool, owner: Owner) {
        let minute = self
            .pause
            .lock()
            .expect("pause clock poisoned")
            .state(paused, owner);
        let Some(generation) = minute else {
            return;
        };
        let core = self.clone();
        tauri::async_runtime::spawn(async move {
            if after_pause(&core.pause, generation).await {
                let _ = tauri::async_runtime::spawn_blocking(move || {
                    core.feed(Event::PausedLong, None)
                })
                .await;
            }
        });
    }

    /// The player's state (its event thread: no call into the player here).
    pub fn on_state(self: &Arc<Self>, state: &PlaybackState) {
        let paused = !is_playing(state.status);
        let owner = self.owner();
        self.arm_pause(paused, owner);
        // Sound started past the commands (a media key): the user's action too.
        let woke = !paused && matches!(owner, Owner::Idle | Owner::Parked);
        let core = self.clone();
        tauri::async_runtime::spawn_blocking(move || {
            if woke {
                let _ = core.feed(
                    Event::Play {
                        mixtape_running: false,
                    },
                    None,
                );
            } else {
                core.emit_status(false);
            }
        });
    }

    /// A new current track (its event thread).
    pub fn on_track(self: &Arc<Self>, track: &Track) {
        let track = MusicTrack::from_track(track);
        let new = {
            let mut st = self.lock();
            let new = st.last_track.as_deref() != Some(track.id.as_str());
            st.last_track = Some(track.id.clone());
            new && st.owner == Owner::Playing
        };
        if new {
            self.notice(NoticeKind::Track, Some(&track), None, None);
        }
        let core = self.clone();
        tauri::async_runtime::spawn_blocking(move || core.emit_status(true));
    }

    /// The session's inbox starts handing links straight on (the engine has no
    /// `app_ready`): once.
    pub fn open_inbox(&self, session: &Arc<Session>) {
        if !std::mem::replace(&mut self.lock().inbox_open, true) {
            mixtape_session::commands::link::set_ready(session);
        }
    }

    fn answer(&self, id: u64, out: Result<Value, Value>) {
        let (ok, value) = match out {
            Ok(v) => (true, v),
            Err(v) => (false, v),
        };
        self.shared.send(FromEngine::Result { id, ok, value });
    }

    /// A page's command: the plugin's, as its IPC would run it.
    async fn call(self: Arc<Self>, cmd: String, args: Value) -> Result<Value, Value> {
        self.enabled().await;
        // Without a session the commands would panic.
        let Some(session) = self.session().filter(|_| self.failed.get().is_none()) else {
            return Err(self.refusal());
        };
        let sink = self
            .shared
            .out
            .lock()
            .expect("outbox poisoned")
            .as_ref()
            .map(Outbox::sink);
        let Some(sink) = sink else {
            return Err(err(ERR_OFF));
        };
        if engine_command(&cmd) {
            if !self.owner().is_island() {
                // The page keeps its updates for when the playback comes back.
                if cmd == "player_subscribe" {
                    let channel = crate::calls::channel(&args, &cmd, "channel", &sink)?;
                    *session
                        .player_channel
                        .lock()
                        .expect("channel slot poisoned") = Some(channel);
                    return Ok(Value::Null);
                }
                return Err(self.refusal());
            }
            if sounds(&cmd) {
                let core = self.clone();
                tauri::async_runtime::spawn_blocking(move || core.engine_player().map(|_| ()))
                    .await
                    .map_err(|e| err(&e.to_string()))??;
            }
        }
        let sign_in = cmd == "account_connect_webview";
        if sign_in {
            self.signing_in.fetch_add(1, Ordering::SeqCst);
            self.update_busy();
        }
        let out = crate::table::call(&self.app, &cmd, args, &sink).await;
        if sign_in {
            self.signing_in.fetch_sub(1, Ordering::SeqCst);
            self.update_busy();
        }
        out
    }

    /// Repeats are harmless.
    fn listen(&self, event: String) {
        let mut listening = self.listening.lock().expect("listeners poisoned");
        if listening.contains_key(&event) {
            return;
        }
        let (shared, name) = (self.shared.clone(), event.clone());
        let handle = self.app.listen_any(event.clone(), move |e| {
            shared.send(FromEngine::Event {
                event: name.clone(),
                payload: serde_json::from_str(e.payload()).unwrap_or(Value::Null),
            });
        });
        listening.insert(event, handle);
    }

    fn unlisten(&self, event: &str) {
        let handle = self
            .listening
            .lock()
            .expect("listeners poisoned")
            .remove(event);
        if let Some(handle) = handle {
            self.app.unlisten(handle);
        }
    }

    fn cover(self: Arc<Self>, id: u64, path: String) {
        let Some(session) = self.session() else {
            return self.shared.send(FromEngine::Cover {
                id,
                status: 404,
                kind: None,
                body: String::new(),
            });
        };
        let covers = session.covers.clone();
        tauri::async_runtime::spawn_blocking(move || {
            let res = mixtape_session::cover_protocol::serve(&covers, &path);
            let kind = res
                .headers()
                .get("content-type")
                .and_then(|v| v.to_str().ok());
            self.shared.send(FromEngine::Cover {
                id,
                status: res.status().as_u16(),
                kind: kind.map(str::to_owned),
                body: base64::engine::general_purpose::STANDARD.encode(res.body()),
            });
        });
    }
}

impl Backend for Core {
    fn start(self: Arc<Self>, hello: Hello, out: Outbox) {
        *self.shared.out.lock().expect("outbox poisoned") = Some(out);
        {
            let mut st = self.lock();
            st.after = hello.after;
            st.smtc = hello.peers.smtc;
        }
        // Looking for the standalone app and opening the session take a while: `ping` is
        // answered meanwhile.
        tauri::async_runtime::spawn_blocking(move || self.greet());
    }

    fn handle(self: Arc<Self>, msg: FromIsland) {
        match msg {
            FromIsland::Call { id, cmd, args } => {
                // One task per call: a slow command holds no other, as with IPC.
                tauri::async_runtime::spawn(async move {
                    let out = self.clone().call(cmd, args).await;
                    self.answer(id, out);
                });
            }
            FromIsland::Api { id, op, args } => {
                tauri::async_runtime::spawn(async move {
                    let out = crate::api::run(&self, &op, args).await;
                    self.answer(id, out);
                });
            }
            FromIsland::Listen { event } => self.listen(event),
            FromIsland::Unlisten { event } => self.unlisten(&event),
            FromIsland::Cover { id, path } => self.cover(id, path),
            FromIsland::Settings { after } => self.lock().after = after,
            FromIsland::Peers { smtc } => self.peers(smtc),
            FromIsland::Ui { seen } => self.seen.store(seen, Ordering::SeqCst),
            // `hello`, `ping` and `quit` are the server's.
            FromIsland::Hello { .. } | FromIsland::Ping { .. } | FromIsland::Quit => {}
        }
    }

    fn stop(self: Arc<Self>) {
        if self.failed.get().is_none() {
            let _ = self.feed(Event::Disable, None);
        }
        self.lock().channel = None;
    }
}

fn is_playing(status: Status) -> bool {
    matches!(
        status,
        Status::Playing | Status::Buffering | Status::Loading
    )
}

/// The text of a `toast` that is an error.
fn error_toast(payload: &str) -> Option<String> {
    #[derive(serde::Deserialize)]
    struct Toast {
        level: String,
        text: String,
    }
    let toast: Toast = serde_json::from_str(payload).ok()?;
    (toast.level == "error").then_some(toast.text)
}

fn services_off(session: &Session) {
    mixtape_session::discord::set_enabled(session, false);
    mixtape_session::commands::peer::stop(session);
    session.media.clear();
}

/// A track as the database has it now (its like is fresh).
fn fresh(session: &Session, id: &TrackId) -> Option<Track> {
    // `tracks_by_ids`, not `track`: a twin of a liked track shows liked, as in Mixtape.
    session
        .db
        .read(|c| mixtape_library::repo::tracks_by_ids(c, std::slice::from_ref(id)))
        .ok()?
        .into_iter()
        .next()
}

/// The standalone app's current track as its last saved snapshot has it, read straight from
/// the shared database (read-only): no session opens while Mixtape runs on its own.
fn app_track() -> Option<Track> {
    let path = mixtape_library::paths::DataPaths::default_location()
        .ok()?
        .db;
    let conn = mixtape_library::db::open_reader(&path).ok()?;
    let raw: String = conn
        .query_row(
            "SELECT value FROM settings WHERE key = 'queue_snapshot'",
            [],
            |r| r.get(0),
        )
        .ok()?;
    let snapshot: Snapshot = serde_json::from_str(&raw).ok()?;
    let id = snapshot.queue.current()?.track_id.clone();
    mixtape_library::repo::tracks_by_ids(&conn, &[id])
        .ok()?
        .into_iter()
        .next()
}

/// The saved snapshot's current track, its position and the volume (no engine).
fn saved(session: &Session) -> Option<(Track, u64, f32)> {
    let snapshot: Snapshot = mixtape_library::settings::get(&session.db, "queue_snapshot")
        .ok()
        .flatten()?;
    let id = snapshot.queue.current()?.track_id.clone();
    Some((fresh(session, &id)?, snapshot.position_ms, snapshot.volume))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_newer_library_is_told_as_update() {
        use mixtape_library::Error;
        assert_eq!(
            failed_code(&Error::TooNew {
                found: 99,
                known: 12
            }),
            ERR_UPDATE
        );
        // Both speak of a version or a migration; the previous engine may still open the library.
        let failed = Error::Other("migration: a newer version of the table".into());
        assert_eq!(failed_code(&failed), failed.to_string());
        let io = std::io::Error::other("access is denied");
        assert_eq!(failed_code(&io), "access is denied");
    }

    #[test]
    fn a_test_build_reaches_nothing_of_the_user_s() {
        // Tests run a silent audio output.
        const { assert!(cfg!(feature = "no-device")) };
        let env = Env::real();
        assert!(!env.services && !env.smtc);
    }

    #[test]
    fn engine_and_sound_commands_are_commands_of_the_table() {
        let all = crate::table::COMMANDS;
        for cmd in [
            "play",
            "player_subscribe",
            "queue_get",
            "mix_start",
            "discover_start",
        ] {
            assert!(all.contains(&cmd) && engine_command(cmd), "{cmd}");
        }
        for cmd in [
            "library_view",
            "prefs_get",
            "discover_status",
            "eq_get",
            "host_caps",
        ] {
            assert!(all.contains(&cmd) && !engine_command(cmd), "{cmd}");
        }
        for cmd in all.iter().filter(|c| sounds(c)) {
            assert!(engine_command(cmd), "a sound needs the engine: {cmd}");
        }
    }

    #[test]
    fn a_pause_starts_one_minute_while_the_engine_plays() {
        let mut clock = PauseClock::default();
        assert_eq!(clock.state(true, Owner::Idle), None);
        let first = clock.state(true, Owner::Playing).unwrap();
        assert_eq!(
            clock.state(true, Owner::Playing),
            None,
            "one minute, not one a state"
        );
        assert!(clock.fire(first));
        assert!(!clock.fire(first), "it fires once");
        let second = clock.state(true, Owner::Playing).unwrap();
        clock.state(false, Owner::Playing);
        assert!(!clock.fire(second), "it played again");
    }

    #[tokio::test(start_paused = true)]
    async fn the_engine_goes_after_60_seconds_of_pause_not_59() {
        let clock = Arc::new(Mutex::new(PauseClock::default()));
        let generation = clock.lock().unwrap().state(true, Owner::Playing).unwrap();
        let waiting = clock.clone();
        let task = tokio::spawn(async move { after_pause(&waiting, generation).await });
        tokio::time::sleep(Duration::from_secs(59)).await;
        assert!(!task.is_finished());
        assert!(task.await.unwrap());
    }
}
