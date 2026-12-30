//! User preferences (Settings screen).

use super::{CmdResult, blocking};
use crate::state::{Engine, Session};
use mixtape_core::Lang;
use mixtape_library::{Db, cache_lru, settings};
use mixtape_yt::chain::{ChainMode, Served, Way};
use mixtape_yt::resolver::YtdlpRun;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::sync::Arc;
use tauri::State;
use ts_rs::TS;

const KEY: &str = "prefs";

/// Look of the sidebar icons.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, TS)]
#[serde(rename_all = "lowercase")]
#[ts(export)]
pub enum IconStyle {
    /// Thin outlines (Lucide).
    #[default]
    Outline,
    /// Filled Solar icons, the original look.
    Solid,
    /// Two-tone Solar icons.
    Duotone,
    /// Filled rounded Phosphor icons.
    Rounded,
}

/// «Stream links» (Settings → Playback): where a track's audio link comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum StreamLinks {
    /// Direct clients first, yt-dlp for what they cannot serve.
    #[default]
    Auto,
    /// Only yt-dlp, as before direct links existed.
    YtdlpOnly,
}

impl From<StreamLinks> for ChainMode {
    fn from(l: StreamLinks) -> Self {
        match l {
            StreamLinks::Auto => Self::Auto,
            StreamLinks::YtdlpOnly => Self::YtdlpOnly,
        }
    }
}

impl From<ChainMode> for StreamLinks {
    fn from(m: ChainMode) -> Self {
        match m {
            ChainMode::Auto => Self::Auto,
            ChainMode::YtdlpOnly => Self::YtdlpOnly,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", default)]
#[ts(export)]
pub struct Prefs {
    /// Artwork glow and full-screen backdrop blend into the next track's colours.
    pub smooth_background: bool,
    /// Tracks blend into each other (crossfade).
    pub crossfade: bool,
    /// Crossfade length for automatic transitions, seconds.
    pub crossfade_sec: u32,
    /// «Включить микс» also opens the full-screen player.
    pub mix_fullscreen: bool,
    /// Tracks play at a similar loudness (loud ones turned down, like YouTube Music).
    pub normalize_volume: bool,
    /// «Умные переходы (бета)»: beat-matched DJ-style transitions between analysed tracks
    /// (like Apple Music's AutoMix); tracks are analysed in the background while it is on.
    pub smart_transitions: bool,
    /// Interface language; absent until chosen, then the Windows display language decides.
    #[ts(optional)]
    pub language: Option<Lang>,
    /// Look for a new version on start and once a day.
    pub auto_update: bool,
    /// Install a new yt-dlp by itself, 5 days after its release and only after the signature,
    /// hash and a smoke test check out; off: only tell that a new one exists.
    pub ytdlp_auto_update: bool,
    pub icon_style: IconStyle,
    /// The window's close button hides it to the tray; the music keeps playing.
    pub close_to_tray: bool,
    /// Discord shows what plays ("Listening to …"); only in builds with a Discord app id.
    pub discord_presence: bool,
    /// Where stream links come from (direct clients first, or yt-dlp only).
    pub stream_links: StreamLinks,
    /// When an album or playlist ends, a mix from its last track plays on (spec 013). Needs a
    /// YouTube Music account; without one the queue simply ends.
    pub autoplay: bool,
    /// Listening rooms are offered (specs/019); off, nothing of them is shown.
    pub rooms: bool,
    /// Members of a room connect directly and see each other's IP address (specs/020). Off:
    /// through the connection service only. For the next room, not the open one.
    pub rooms_direct: bool,
    /// The full-screen player has a button for the equalizer.
    pub fullscreen_eq: bool,
    /// The player bar's buttons the listener moved: action → in the bar (else behind «⋯»).
    /// Only the differences from the defaults, which the interface knows.
    pub bar: BTreeMap<String, bool>,
    /// The order of the bar's buttons, the volume among them, once the listener has moved one;
    /// empty: the interface's own. Names it does not know are left out by the interface.
    pub bar_order: Vec<String>,
}

impl Default for Prefs {
    fn default() -> Self {
        Self { smooth_background: true, crossfade: false, crossfade_sec: 6, mix_fullscreen: false, language: None, auto_update: true, ytdlp_auto_update: true, icon_style: IconStyle::Outline, close_to_tray: true, discord_presence: true, normalize_volume: true, smart_transitions: false, stream_links: StreamLinks::Auto, autoplay: true, rooms: true, rooms_direct: false, fullscreen_eq: false, bar: BTreeMap::new(), bar_order: Vec::new() }
    }
}

impl Prefs {
    /// Stored preferences with the language always filled in.
    pub fn load(st: &Session) -> Self {
        let mut p: Self = settings::get(&st.db, KEY).ok().flatten().unwrap_or_default();
        p.language = Some(p.language.unwrap_or_else(|| Lang::from_locale(mixtape_win::ui_language())));
        p
    }

    /// The saved «Stream links» choice, for before a [`Session`] exists.
    pub fn stored_stream_links(db: &Db) -> StreamLinks {
        settings::get::<Self>(db, KEY).ok().flatten().unwrap_or_default().stream_links
    }

    /// Makes the core's own messages and YouTube's answers follow the chosen language.
    pub fn apply_language(&self, st: &Session) {
        let lang = self.language.unwrap_or_default();
        mixtape_core::l10n::set_lang(lang);
        st.yt.set_language(lang.code());
    }

    /// Hands the playback preferences to the player (and the analyser behind smart
    /// transitions), if the engine runs; [`Session::engine`] applies them when it starts.
    pub fn apply_playback(&self, st: &Session) {
        // Not tied to the engine: downloads resolve links without it.
        st.streams.set_mode(self.stream_links.into());
        if let Some(engine) = st.running() {
            self.apply_engine(&engine);
        }
    }

    pub fn apply_engine(&self, engine: &Engine) {
        engine.player.set_crossfade(self.crossfade_ms());
        engine.player.set_normalization(self.normalize_volume);
        engine.player.set_smart_transitions(self.smart_transitions);
        engine.player.set_autoplay(self.autoplay);
        engine.analyzer.set_enabled(self.smart_transitions);
    }

    /// Crossfade in ms as the player wants it (0 = off, gapless).
    pub fn crossfade_ms(&self) -> u32 {
        if self.crossfade { self.crossfade_sec.clamp(1, 12) * 1000 } else { 0 }
    }
}

#[tauri::command]
pub async fn prefs_get(state: State<'_, Arc<Session>>) -> CmdResult<Prefs> {
    let st = state.inner().clone();
    blocking(move || Ok(Prefs::load(&st))).await
}

#[tauri::command]
pub async fn prefs_set(state: State<'_, Arc<Session>>, prefs: Prefs) -> CmdResult<()> {
    let st = state.inner().clone();
    blocking(move || {
        settings::set(&st.db, KEY, &prefs)?;
        prefs.apply_playback(&st);
        #[cfg(feature = "rooms")]
        if !prefs.rooms && st.room.is_open() {
            crate::room::leave(&st);
        }
        crate::discord::set_enabled(&st, prefs.discord_presence);
        Prefs::load(&st).apply_language(&st);
        Ok(())
    })
    .await
}

/// Where the last link came from, as the interface wants it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS)]
#[serde(tag = "kind", rename_all = "camelCase")]
#[ts(export)]
pub enum LinkWay {
    /// A direct client, named as in `clients.json` (`Android VR 1.61`).
    Direct { client: String },
    /// yt-dlp with the account's cookies.
    YtdlpSigned,
    /// yt-dlp without them.
    YtdlpAnonymous,
}

impl From<Way> for LinkWay {
    fn from(w: Way) -> Self {
        match w {
            Way::Direct { client } => Self::Direct { client },
            Way::Ytdlp(YtdlpRun::Signed) => Self::YtdlpSigned,
            Way::Ytdlp(YtdlpRun::Anonymous) => Self::YtdlpAnonymous,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct LastLink {
    pub track_id: String,
    pub way: LinkWay,
    /// Unix milliseconds.
    #[ts(type = "number")]
    pub at_ms: u64,
}

impl From<Served> for LastLink {
    fn from(s: Served) -> Self {
        Self { track_id: s.track_id.to_string(), way: s.way.into(), at_ms: s.at_ms }
    }
}

/// The «Stream links» line in Settings → Playback.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct StreamLinksStatus {
    pub mode: StreamLinks,
    /// The last link that was resolved this session; absent before the first one.
    #[ts(optional)]
    pub last: Option<LastLink>,
    /// Direct links are paused for a while after several failures in a row.
    pub direct_paused: bool,
}

impl StreamLinksStatus {
    pub fn of(chain: &mixtape_yt::chain::ChainResolver) -> Self {
        Self {
            mode: chain.mode().into(),
            last: chain.last_served().map(Into::into),
            direct_paused: chain.direct_paused(),
        }
    }
}

#[tauri::command]
pub fn stream_links_status(state: State<'_, Arc<Session>>) -> StreamLinksStatus {
    StreamLinksStatus::of(&state.streams)
}

/// The «Хранилище» section of settings.
#[derive(Debug, Clone, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct StorageInfo {
    #[ts(type = "number")]
    pub cache_bytes: u64,
    #[ts(type = "number")]
    pub cache_limit: u64,
    /// Full plays before a streamed track is saved; absent = autosave off.
    #[ts(optional)]
    pub autosave_plays: Option<u32>,
    pub data_dir: String,
}

fn storage_info(st: &Session) -> CmdResult<StorageInfo> {
    Ok(StorageInfo {
        cache_bytes: st.db.read(cache_lru::cache_size)?,
        cache_limit: cache_lru::cache_limit(&st.db)?,
        autosave_plays: cache_lru::autosave_threshold(&st.db)?,
        data_dir: st.paths.root.display().to_string(),
    })
}

#[tauri::command]
pub async fn storage_get(state: State<'_, Arc<Session>>) -> CmdResult<StorageInfo> {
    let st = state.inner().clone();
    blocking(move || storage_info(&st)).await
}

/// Sets the cache limit and trims the cache to it right away.
#[tauri::command]
pub async fn storage_set_cache_limit(state: State<'_, Arc<Session>>, bytes: u64) -> CmdResult<StorageInfo> {
    let st = state.inner().clone();
    blocking(move || {
        let bytes = bytes.max(512 * 1024 * 1024);
        settings::set(&st.db, cache_lru::CACHE_LIMIT_KEY, &bytes)?;
        trim(&st, bytes)?;
        storage_info(&st)
    })
    .await
}

#[tauri::command]
pub async fn storage_set_autosave(state: State<'_, Arc<Session>>, plays: Option<u32>) -> CmdResult<StorageInfo> {
    let st = state.inner().clone();
    blocking(move || {
        settings::set(&st.db, cache_lru::AUTOSAVE_KEY, &plays.filter(|&n| n > 0))?;
        storage_info(&st)
    })
    .await
}

/// Deletes every cached stream except the playing track's, then covers left without a row.
#[tauri::command]
pub async fn cache_clear(state: State<'_, Arc<Session>>) -> CmdResult<StorageInfo> {
    let st = state.inner().clone();
    blocking(move || {
        trim(&st, 0)?;
        crate::background::clean_covers_in_background(st.clone());
        storage_info(&st)
    })
    .await
}

fn trim(st: &Session, limit: u64) -> CmdResult<()> {
    // The playing track and the one lined up after it: evicting the successor's file would
    // make it fail just before it is due.
    let protect = st.running_player().map(|p| p.upcoming()).unwrap_or_default();
    let root = st.paths.root.clone();
    st.db.write(move |t| cache_lru::evict(t, &root, limit, &protect))?;
    Ok(())
}

#[tauri::command]
pub fn open_data_dir(state: State<'_, Arc<Session>>) -> CmdResult<()> {
    open_in_explorer(&state.paths.root)
}

/// Shows a folder in Explorer.
pub(crate) fn open_in_explorer(dir: &std::path::Path) -> CmdResult<()> {
    // By full path, so an explorer.exe in the working directory or on PATH never runs.
    let windows = std::env::var_os("SystemRoot")
        .map(std::path::PathBuf::from)
        .filter(|p| p.is_absolute())
        .unwrap_or_else(|| r"C:\Windows".into());
    std::process::Command::new(windows.join("explorer.exe"))
        .arg(dir)
        .spawn()
        .map(drop)
        .map_err(|e| mixtape_core::AppError::new(mixtape_core::ErrorKind::Internal, e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use mixtape_core::TrackId;
    use mixtape_yt::chain::{ChainResolver, DirectFuture, DirectTier, FallbackFuture, FallbackTier};
    use mixtape_yt::resolver::{Container, Resolve, ResolvedStream};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio::sync::Notify;

    fn stream() -> ResolvedStream {
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
        ResolvedStream {
            url: "https://example.invalid/a".into(),
            itag: 251,
            container: Container::Webm,
            size: None,
            duration_ms: 1000,
            expires_at: now + 6 * 3600,
        }
    }

    /// Answers every id; waits for `gate` first when there is one.
    struct Direct {
        calls: AtomicUsize,
        gate: Option<Arc<Notify>>,
    }

    impl DirectTier for Direct {
        fn resolve<'a>(&'a self, _id: &'a TrackId) -> DirectFuture<'a> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            Box::pin(async move {
                if let Some(g) = &self.gate {
                    g.notified().await;
                }
                Ok((stream(), "Android VR 1.61".to_owned()))
            })
        }

        fn cached(&self, _id: &TrackId) -> Option<ResolvedStream> {
            None
        }

        fn invalidate(&self, _id: &TrackId) {}
    }

    struct Ytdlp {
        calls: AtomicUsize,
        run: YtdlpRun,
    }

    impl FallbackTier for Ytdlp {
        fn resolve<'a>(&'a self, ids: &'a [TrackId]) -> FallbackFuture<'a> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            Box::pin(async move { ids.iter().map(|i| (i.clone(), Ok((stream(), self.run)))).collect() })
        }

        fn cached(&self, _id: &TrackId) -> Option<ResolvedStream> {
            None
        }

        fn invalidate(&self, _id: &TrackId) {}
    }

    fn chain(gate: Option<Arc<Notify>>, run: YtdlpRun) -> (Arc<ChainResolver>, Arc<Direct>, Arc<Ytdlp>) {
        let d = Arc::new(Direct { calls: AtomicUsize::new(0), gate });
        let y = Arc::new(Ytdlp { calls: AtomicUsize::new(0), run });
        (Arc::new(ChainResolver::new(d.clone(), y.clone())), d, y)
    }

    fn id(s: &str) -> TrackId {
        TrackId::new(s)
    }

    #[test]
    fn prefs_from_before_stream_links_read_as_auto() {
        let old = r#"{"crossfade":true,"crossfadeSec":8,"autoUpdate":false}"#;
        let p: Prefs = serde_json::from_str(old).unwrap();
        assert_eq!(p.stream_links, StreamLinks::Auto);
        assert!(p.crossfade);
        assert_eq!(Prefs::default().stream_links, StreamLinks::Auto);
    }

    #[test]
    fn autoplay_is_on_unless_the_owner_turned_it_off() {
        assert!(Prefs::default().autoplay);
        // Prefs saved before spec 013 have no `autoplay`: they must read as on, not as `false`.
        let old = r#"{"crossfade":true,"crossfadeSec":8,"autoUpdate":false}"#;
        assert!(serde_json::from_str::<Prefs>(old).unwrap().autoplay);
        assert!(serde_json::from_str::<Prefs>("{}").unwrap().autoplay);
        let off: Prefs = serde_json::from_str(r#"{"autoplay":false}"#).unwrap();
        assert!(!off.autoplay);
        let json = serde_json::to_value(Prefs::default()).unwrap();
        assert_eq!(json["autoplay"], true);
    }

    #[test]
    fn stream_links_round_trips_both_values() {
        for (v, text) in [(StreamLinks::Auto, "auto"), (StreamLinks::YtdlpOnly, "ytdlpOnly")] {
            let p = Prefs { stream_links: v, ..Prefs::default() };
            let json = serde_json::to_value(&p).unwrap();
            assert_eq!(json["streamLinks"], text);
            let back: Prefs = serde_json::from_value(json).unwrap();
            assert_eq!(back.stream_links, v);
            assert_eq!(StreamLinks::from(ChainMode::from(v)), v);
        }
        assert_eq!(ChainMode::from(StreamLinks::YtdlpOnly), ChainMode::YtdlpOnly);
        assert_eq!(ChainMode::from(StreamLinks::Auto), ChainMode::Auto);
    }

    #[test]
    fn the_saved_choice_is_read_without_a_session() {
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open(&dir.path().join("t.db")).unwrap();
        assert_eq!(Prefs::stored_stream_links(&db), StreamLinks::Auto, "nothing saved");
        let p = Prefs { stream_links: StreamLinks::YtdlpOnly, ..Prefs::default() };
        settings::set(&db, KEY, &p).unwrap();
        assert_eq!(Prefs::stored_stream_links(&db), StreamLinks::YtdlpOnly);
    }

    fn served(way: Way) -> Served {
        Served { track_id: id("aaaaaaaaaaa"), way, at_ms: 42 }
    }

    #[test]
    fn every_way_maps_to_its_dto_and_json() {
        let cases = [
            (Way::Direct { client: "Android VR 1.61".into() }, serde_json::json!({"kind": "direct", "client": "Android VR 1.61"})),
            (Way::Ytdlp(YtdlpRun::Signed), serde_json::json!({"kind": "ytdlpSigned"})),
            (Way::Ytdlp(YtdlpRun::Anonymous), serde_json::json!({"kind": "ytdlpAnonymous"})),
        ];
        for (way, json) in cases {
            let last = LastLink::from(served(way));
            assert_eq!(last.track_id, "aaaaaaaaaaa");
            assert_eq!(last.at_ms, 42);
            assert_eq!(serde_json::to_value(&last.way).unwrap(), json);
        }
        assert_eq!(
            LinkWay::from(Way::Direct { client: "x".into() }),
            LinkWay::Direct { client: "x".into() }
        );
        assert_eq!(LinkWay::from(Way::Ytdlp(YtdlpRun::Signed)), LinkWay::YtdlpSigned);
        assert_eq!(LinkWay::from(Way::Ytdlp(YtdlpRun::Anonymous)), LinkWay::YtdlpAnonymous);
    }

    #[test]
    fn status_without_a_link_has_no_last() {
        let (c, _, _) = chain(None, YtdlpRun::Signed);
        let status = StreamLinksStatus::of(&c);
        assert_eq!(status, StreamLinksStatus { mode: StreamLinks::Auto, last: None, direct_paused: false });
        let json = serde_json::to_value(&status).unwrap();
        assert_eq!(json["mode"], "auto");
        assert_eq!(json["directPaused"], false);
    }

    #[tokio::test]
    async fn status_follows_the_chain_and_each_way() {
        let (c, d, y) = chain(None, YtdlpRun::Signed);
        c.resolve_one(&id("aaaaaaaaaaa")).await.unwrap();
        let last = StreamLinksStatus::of(&c).last.unwrap();
        assert_eq!(last.way, LinkWay::Direct { client: "Android VR 1.61".into() });
        assert_eq!(last.track_id, "aaaaaaaaaaa");

        c.set_mode(StreamLinks::YtdlpOnly.into());
        c.resolve_one(&id("bbbbbbbbbbb")).await.unwrap();
        let status = StreamLinksStatus::of(&c);
        assert_eq!(status.mode, StreamLinks::YtdlpOnly);
        assert_eq!(status.last.unwrap().way, LinkWay::YtdlpSigned);
        assert_eq!((d.calls.load(Ordering::SeqCst), y.calls.load(Ordering::SeqCst)), (1, 1));

        let (c, _, _) = chain(None, YtdlpRun::Anonymous);
        c.set_mode(ChainMode::YtdlpOnly);
        c.resolve_one(&id("ccccccccccc")).await.unwrap();
        assert_eq!(StreamLinksStatus::of(&c).last.unwrap().way, LinkWay::YtdlpAnonymous);
    }

    #[tokio::test]
    async fn switching_the_pref_mid_resolve_leaves_that_resolve_alone() {
        let gate = Arc::new(Notify::new());
        let (c, d, y) = chain(Some(gate.clone()), YtdlpRun::Anonymous);
        let running = {
            let c = c.clone();
            tokio::spawn(async move { c.resolve_one(&id("aaaaaaaaaaa")).await })
        };
        while d.calls.load(Ordering::SeqCst) == 0 {
            tokio::task::yield_now().await;
        }
        // The user picks «yt-dlp only» while the direct client is still answering.
        c.set_mode(StreamLinks::YtdlpOnly.into());
        gate.notify_one();
        running.await.unwrap().unwrap();
        assert_eq!(c.way_of(&id("aaaaaaaaaaa")), Some(Way::Direct { client: "Android VR 1.61".into() }));
        assert_eq!(y.calls.load(Ordering::SeqCst), 0);

        // The next one follows the new choice.
        c.resolve_one(&id("bbbbbbbbbbb")).await.unwrap();
        assert_eq!(d.calls.load(Ordering::SeqCst), 1, "no more direct calls");
        assert_eq!(y.calls.load(Ordering::SeqCst), 1);
        assert_eq!(c.way_of(&id("bbbbbbbbbbb")), Some(Way::Ytdlp(YtdlpRun::Anonymous)));
    }
}
