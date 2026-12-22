//! Glue between the download worker and the app: audio analysis with our decoder,
//! progress to the UI channel, and batched `library:changed` events as tracks land.

use crate::commands::library::emit_changed;
use crate::state::Session;
use mixtape_core::TrackId;
use mixtape_library::views::ViewKind;
use mixtape_sync::downloader::{Analysis, DownloadsProgress, Hooks};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use tauri::{AppHandle, Manager};

/// Finished downloads are announced at most this often, so a running sync does not
/// make every open list reload per track.
const LIBRARY_EVENT_EVERY: Duration = Duration::from_millis(1500);

pub struct AppHooks {
    app: AppHandle,
    dirty: Arc<AtomicBool>,
}

impl AppHooks {
    pub fn new(app: &AppHandle) -> Arc<Self> {
        Arc::new(Self {
            app: app.clone(),
            dirty: Arc::new(AtomicBool::new(false)),
        })
    }
}

impl Hooks for AppHooks {
    fn analyze(&self, path: &Path) -> Analysis {
        let sample_rate = mixtape_audio::probe(path).ok().map(|p| p.sample_rate);
        let loudness = mixtape_audio::measure_loudness(path).ok();
        Analysis {
            sample_rate,
            lufs: loudness.as_ref().map(|l| l.lufs),
            true_peak: loudness.map(|l| l.true_peak),
        }
    }

    fn progress(&self, p: &DownloadsProgress) {
        if let Some(st) = self.app.try_state::<Arc<Session>>()
            && let Some(ch) = st
                .downloads_channel
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .as_ref()
        {
            let _ = ch.send(p.clone());
        }
    }

    /// A download YouTube refused for good marked the track: lists grey it at once.
    fn unplayable(&self, track: &TrackId, why: &mixtape_core::Unplayable) {
        crate::events::emit_unplayable_changed(&self.app, track.clone(), Some(why.clone()));
    }

    /// The first track of a burst schedules one event; the rest join it. No timer runs idle.
    fn finished(&self, _track: &TrackId) {
        if let Some(st) = self.app.try_state::<Arc<Session>>()
            && let Some(e) = st.running()
        {
            e.analyzer.kick();
        }
        if self.dirty.swap(true, Ordering::SeqCst) {
            return;
        }
        let (flag, handle) = (self.dirty.clone(), self.app.clone());
        tauri::async_runtime::spawn(async move {
            tokio::time::sleep(LIBRARY_EVENT_EVERY).await;
            flag.store(false, Ordering::SeqCst);
            emit_changed(
                &handle,
                &[
                    ViewKind::Tracks,
                    ViewKind::Liked,
                    ViewKind::Albums,
                    ViewKind::Artists,
                ],
            );
        });
    }

    fn auth_expired(&self) {
        crate::account::auth_failed(&self.app, true);
    }

    fn low_space(&self) {
        crate::events::toast_error(
            &self.app,
            mixtape_core::tr(
                "Less than 2 GB left on the disk, downloads are paused",
                "На диску менше 2 ГБ — завантаження на паузі",
                "На диске меньше 2 ГБ — загрузки на паузе",
            ),
        );
    }
}
