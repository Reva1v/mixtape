//! Process-wide state handed to commands through `tauri::State<Arc<Session>>`.

use crate::handoff::Handoff;
use crate::host::Host;
use crate::media::Media;
use mixtape_artwork::CoverStore;
use mixtape_core::{AppError, ErrorKind};
use mixtape_library::views::ViewCache;
use mixtape_library::{DataPaths, Db};
use mixtape_player::analyzer::AnalyzerHooks;
use mixtape_player::{Analyzer, PlaybackState, Player};
use mixtape_sync::audio_source::{AudioMap, Checker, MappedResolver};
use mixtape_sync::downloader::{Downloader, DownloadsProgress};
use mixtape_sync::lyrics::Lrclib;
use mixtape_yt::chain::ChainResolver;
use mixtape_yt::direct::{DEFAULT_CLIENTS, DirectResolver, parse_clients};
use mixtape_yt::innertube::InnerTube;
use mixtape_yt::resolver::{Resolve, StreamResolver};
use mixtape_yt::visitor::{VisitedDirect, Visitor};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Instant;
use tauri::AppHandle;
use tauri::ipc::Channel;

/// What makes sound: the player (its audio thread and, while something plays, the output
/// device) and the background analyser behind smart transitions.
pub struct Engine {
    pub player: Arc<Player>,
    /// Background track analysis for smart transitions (on while they are).
    pub analyzer: Analyzer,
}

pub struct Session {
    pub app: AppHandle,
    /// The app running this session (window, tray, sidecars).
    pub host: Arc<dyn Host>,
    pub paths: DataPaths,
    pub db: Db,
    pub covers: CoverStore,
    pub views: ViewCache,
    /// The player and the analyser: started by [`Session::engine`], let go by
    /// [`Session::park`].
    engine: Mutex<Option<Arc<Engine>>>,
    starting: Mutex<()>,
    /// The output the engine opened last, for the equalizer (spec 018).
    pub eq_output: Mutex<Option<crate::commands::eq::EqOutput>>,
    /// Where `PlaybackState` updates go; set by `player_subscribe`.
    pub player_channel: Mutex<Option<Channel<PlaybackState>>>,
    pub media: Media,
    pub started: Instant,
    pub yt: Arc<InnerTube>,
    /// yt-dlp: updates, cookies, imports; playback and downloads go through [`Self::streams`].
    pub resolver: Arc<StreamResolver>,
    /// Stream links: direct clients first, yt-dlp (`resolver`) for the rest.
    pub streams: Arc<ChainResolver>,
    /// Clip → the audio version it plays as (spec 008); shared by the resolver below, the
    /// streaming and the checker.
    pub audio: AudioMap,
    /// `streams` behind the audio map: what playback and the downloader resolve through.
    pub mapped: Arc<dyn Resolve>,
    /// Looks for the audio versions of clips in the background.
    pub checker: Arc<Checker<InnerTube>>,
    pub account: crate::account::AccountHealth,
    pub browser_login: crate::browser_login::BrowserLogin,
    pub catalog_pages: crate::commands::catalog::CatalogPages,
    /// Catalog search: the result cache and the gate that cancels a superseded search.
    pub search: mixtape_sync::search::CatalogSearch,
    pub recognition: crate::commands::recognize::Recognition,
    pub downloads: Downloader,
    /// Where `DownloadsProgress` updates go; set by `downloads_subscribe`.
    pub downloads_channel: Mutex<Option<Channel<DownloadsProgress>>>,
    /// A source sync is running (only one at a time).
    pub syncing: AtomicBool,
    /// Last network probe succeeded (see `net.rs`).
    pub online: AtomicBool,
    /// Stats sync with the phone: the server and the pairing code on screen.
    pub peer: crate::commands::peer::PeerState,
    /// Continue on the phone (specs 010): the live link, the transfer in flight, the hint.
    pub carry: crate::commands::carry::CarryState,
    /// The discovery game (specs/012): the round, the pool cache, the filter of player events.
    pub discover: crate::commands::discover::DiscoverState,
    /// Albums whose YouTube play counts were already re-read this run (spec 015, decision D1):
    /// one background read per album per app start. In memory on purpose.
    pub plays_read: Mutex<std::collections::HashSet<mixtape_core::AlbumId>>,
    /// The listening room, while one is open (specs/019).
    #[cfg(feature = "rooms")]
    pub room: crate::room::RoomState,
    lrclib: OnceLock<Lrclib>,
}

/// The direct clients over a second `InnerTube` that never gets the account's cookies, with
/// yt-dlp behind them. The mode starts as `Auto`; [`Session::init`] sets the saved one and
/// every `prefs_set` applies a new one.
fn build_chain(
    resolver: &Arc<StreamResolver>,
) -> Result<Arc<ChainResolver>, Box<dyn std::error::Error>> {
    let anonymous = Arc::new(InnerTube::new("ru", "RU")?);
    let clients = parse_clients(DEFAULT_CLIENTS)?;
    let direct = DirectResolver::new(anonymous.http().clone(), clients, "ru", "RU");
    let visited = Arc::new(VisitedDirect::new(
        direct,
        Visitor::from_innertube(anonymous),
    ));
    Ok(Arc::new(ChainResolver::new(visited, resolver.clone())))
}

/// Settings flag: the one-time fold of local imports into their YouTube twins is done.
const LOCAL_TWINS_KEY: &str = "local_twins_merged";

impl Session {
    /// Opens the database, covers, the YouTube client and the downloader; the engine starts
    /// later, on [`Session::engine`] (the Mixtape app asks for it right away).
    pub fn init(app: &AppHandle, host: Arc<dyn Host>) -> Result<Self, Box<dyn std::error::Error>> {
        let started = Instant::now();
        let paths = DataPaths::default_location()?;
        let db = Db::open(&paths.db)?;
        tracing::debug!(ms = started.elapsed().as_millis() as u64, "db open");
        let covers = CoverStore::new(&paths.covers);
        let report = mixtape_library::integrity::check(&db, &paths.root)?;
        tracing::debug!(
            ms = started.elapsed().as_millis() as u64,
            "integrity checked"
        );
        // Once per database: later imports and syncs link their own credits.
        if !mixtape_library::settings::get_or(&db, LOCAL_TWINS_KEY, false)? {
            let merged = db.write(|t| {
                let merged = mixtape_library::ytm::merge_local_twins(t)?;
                mixtape_library::ytm::link_artists_by_name(t)?;
                Ok(merged)
            })?;
            mixtape_library::settings::set(&db, LOCAL_TWINS_KEY, &true)?;
            if merged > 0 {
                tracing::info!(
                    merged,
                    "local imports folded into their YouTube Music twins"
                );
            }
        }
        tracing::info!(root = %paths.root.display(), ?report, "data directory ready");
        let yt = Arc::new(InnerTube::new("ru", "RU")?);
        if let Some(app) = crate::browser_login::google_app() {
            yt.set_google_app(app);
        }
        let tmp = paths.root.join("tmp");
        std::fs::create_dir_all(&tmp)?;
        let resolver = Arc::new(StreamResolver::new(
            host.sidecar("yt-dlp"),
            host.sidecar("deno"),
            tmp,
        ));
        let client = yt.clone();
        resolver.set_cookie_return(move |text| {
            if let Ok(saved) = mixtape_yt::auth::Cookies::parse(text) {
                client.merge_rotating(&saved);
            }
        });
        let streams = build_chain(&resolver)?;
        streams.set_mode(crate::commands::settings::Prefs::stored_stream_links(&db).into());
        let audio = AudioMap::load(&db)?;
        let mapped: Arc<dyn Resolve> = Arc::new(MappedResolver::new(streams.clone(), audio.clone()));
        let checker = Arc::new(Checker::new(
            yt.clone(),
            db.clone(),
            covers.clone(),
            audio.clone(),
        ));
        let downloads = Downloader::start(
            tauri::async_runtime::handle().inner(),
            db.clone(),
            mapped.clone(),
            yt.http().clone(),
            paths.root.clone(),
            crate::downloads::AppHooks::new(app),
        );
        downloads.set_checker(checker.clone());
        Ok(Self {
            app: app.clone(),
            host,
            paths,
            db,
            covers,
            views: ViewCache::default(),
            engine: Mutex::new(None),
            starting: Mutex::new(()),
            eq_output: Mutex::new(None),
            player_channel: Mutex::new(None),
            media: Media::default(),
            started,
            yt,
            resolver,
            streams,
            audio,
            mapped,
            checker,
            account: Default::default(),
            browser_login: Default::default(),
            catalog_pages: Default::default(),
            search: Default::default(),
            recognition: Default::default(),
            downloads,
            downloads_channel: Mutex::new(None),
            syncing: AtomicBool::new(false),
            online: AtomicBool::new(true),
            peer: Default::default(),
            carry: Default::default(),
            discover: Default::default(),
            plays_read: Default::default(),
            #[cfg(feature = "rooms")]
            room: Default::default(),
            lrclib: OnceLock::new(),
        })
    }

    /// The engine, started on first use: the player restores the saved queue paused at its
    /// position, and the playback preferences are applied.
    pub fn engine(&self) -> Result<Arc<Engine>, AppError> {
        // One start at a time. The slot itself is not held meanwhile: the player sends its
        // first events while it starts, and their handlers look at the slot.
        let _starting = self.starting.lock().expect("engine start poisoned");
        if let Some(e) = self.running() {
            return Ok(e);
        }
        let engine = Arc::new(self.start_engine()?);
        *self.engine.lock().expect("engine slot poisoned") = Some(engine.clone());
        crate::commands::settings::Prefs::load(self).apply_engine(&engine);
        crate::commands::eq::apply_stored(&self.db, &*engine.player);
        Ok(engine)
    }

    /// The player, starting the engine if it is not running (a user's action).
    pub fn player(&self) -> Result<Arc<Player>, AppError> {
        Ok(self.engine()?.player.clone())
    }

    /// The engine if it runs; for what only follows playback (events, status, cleanup).
    pub fn running(&self) -> Option<Arc<Engine>> {
        self.engine.lock().expect("engine slot poisoned").clone()
    }

    pub fn running_player(&self) -> Option<Arc<Player>> {
        self.running().map(|e| e.player.clone())
    }

    /// Lets the engine go: the player saves its snapshot and closes the audio
    /// ([`Player::shutdown`]); the next [`Session::engine`] starts it again from there.
    pub fn park(&self) {
        let _starting = self.starting.lock().expect("engine start poisoned");
        let engine = self.engine.lock().expect("engine slot poisoned").take();
        if let Some(e) = engine {
            e.player.shutdown();
            tracing::info!("engine parked");
        }
    }

    /// What to hand over: pauses the player and saves its snapshot; `playing` tells
    /// whether it was playing. `None` when the engine does not run (nothing to give).
    pub fn handoff_out(&self) -> Option<Handoff> {
        let player = self.running_player()?;
        Some(hand_out(&player))
    }

    /// Takes a hand-off: the queue, position, volume and mix replace the player's, playing
    /// when `play`.
    pub fn handoff_in(&self, handoff: Handoff, play: bool) -> Result<(), AppError> {
        let (snapshot, _) = handoff.into_snapshot();
        let player = self.player()?;
        // The other app may have saved the equalizer since this engine started.
        crate::commands::eq::apply_stored(&self.db, &*player);
        player.restore_snapshot(snapshot, play);
        Ok(())
    }

    fn start_engine(&self) -> Result<Engine, AppError> {
        let internal = |e: String| AppError::new(ErrorKind::Internal, e);
        let streams = crate::streaming::AppStreams::new(
            self.app.clone(),
            tauri::async_runtime::handle().inner().clone(),
            self.db.clone(),
            self.paths.root.clone(),
            self.mapped.clone(),
            self.audio.clone(),
            self.yt.clone(),
        );
        let handle = self.app.clone();
        tracing::debug!("starting player");
        let player = Player::start(
            self.db.clone(),
            self.paths.root.clone(),
            Arc::new(move |ev| crate::events::on_player_event(&handle, ev)),
            Some(streams.clone()),
        )?;
        streams.set_player(&player);
        tracing::debug!("player started");
        let analyzer = Analyzer::start(
            self.db.clone(),
            self.paths.root.clone(),
            AnalyzerHooks::for_player(&player, mixtape_win::enter_background_mode),
        )
        .map_err(|e| internal(e.to_string()))?;
        Ok(Engine { player, analyzer })
    }

    /// The lrclib client, built on first use (most sessions never open lyrics).
    pub fn lrclib(&self) -> Result<&Lrclib, mixtape_core::AppError> {
        if let Some(l) = self.lrclib.get() {
            return Ok(l);
        }
        let l = Lrclib::new().map_err(|e| {
            mixtape_core::AppError::new(mixtape_core::ErrorKind::Internal, e.to_string())
        })?;
        Ok(self.lrclib.get_or_init(|| l))
    }
}

/// Pauses `player`, saves its snapshot and packs it for the other device. A sleep timer is
/// this PC's own and does not travel: it is cancelled first, so a fade in progress comes
/// back to full volume instead of freezing the PC at silence.
pub(crate) fn hand_out(player: &Player) -> Handoff {
    // In a room the other app gets the user's own queue; the room notices and ends for him.
    player.guided_end();
    player.cancel_sleep();
    let (snapshot, playing) = player.snapshot();
    player.pause();
    player.save_snapshot(true);
    Handoff::from_snapshot(snapshot, playing)
}

#[cfg(test)]
mod tests {
    use super::*;
    use mixtape_player::SleepRequest;

    /// A `Session` cannot be built in a test, so the two places are checked in the source.
    #[test]
    fn the_stored_equalizer_is_applied_on_start_and_before_a_hand_off_plays() {
        let src = include_str!("state.rs").replace('\r', "");
        let body = |head: &str| {
            let from = &src[src.find(head).expect(head)..];
            from[..from.find("\n    }\n").expect("closing brace")].to_owned()
        };
        let apply = "eq::apply_stored(&self.db";
        assert!(body("pub fn engine(&self)").contains(apply));
        let hand_in = body("pub fn handoff_in(");
        assert!(hand_in.find(apply).expect("applied") < hand_in.find("restore_snapshot").unwrap());
    }

    #[test]
    fn handing_out_cancels_the_sleep_timer() {
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open(&dir.path().join("t.db")).unwrap();
        let player = Player::start(db, dir.path().to_path_buf(), Arc::new(|_| {}), None).unwrap();
        player
            .set_sleep(SleepRequest::After { minutes: 30 })
            .unwrap();
        assert!(player.sleep().is_some());

        let handoff = hand_out(&player);

        assert!(player.sleep().is_none(), "the timer stays on this PC no more");
        assert!(player.state().sleep.is_none());
        drop(handoff);
        // Nothing armed: handing out again is just a pause.
        hand_out(&player);
        assert!(player.sleep().is_none());
    }
}
