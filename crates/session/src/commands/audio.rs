//! Audio instead of clips and «Remove from library» (spec 008): the user's choice between a
//! clip and its audio version, and removing a downloaded track with a short undo.
//!
//! The decisions live in plain functions over the database ([`set_version`], [`remove_track`],
//! [`restore_track`], [`purge_old_trash`]) so they run in tests without a window; the commands
//! add what needs the app: the player, the downloader and the events.

use super::{CmdResult, blocking};
use crate::commands::library::emit_changed;
use crate::state::Session;
use mixtape_core::TrackId;
use mixtape_library::audio_source::{self, AudioPref, AudioVersion, Followup, SourceChange};
use mixtape_library::views::ViewKind;
use mixtape_library::{Db, jobs, removal, repo};
use mixtape_sync::audio_source::AudioMap;
use std::path::Path;
use std::sync::Arc;
use tauri::State;

type St<'a> = State<'a, Arc<Session>>;

// ---------- the audio version ----------

/// Records the user's choice for `id` and applies what follows from it: the resolver's map, the
/// forgotten cache record of the wrong version (its path comes back to delete) and a replacement
/// download of a library file of the wrong version.
pub fn set_version(
    db: &Db,
    map: &AudioMap,
    id: &TrackId,
    version: AudioVersion,
) -> mixtape_library::Result<(SourceChange, Followup)> {
    let key = id.clone();
    let (change, followup) = db.write(move |t| {
        let change = audio_source::set_pref(t, &key, AudioPref::from(version))?;
        let followup = if change.moved() {
            audio_source::apply_source_change(t, &key)?
        } else {
            Followup::default()
        };
        Ok((change, followup))
    })?;
    map.set(id, &change.to);
    Ok((change, followup))
}

/// What the app does after a track's source changed, however it came about (the user, or the
/// background check): forgets stale links of both videos, deletes a dropped cache file, wakes the
/// downloader for a queued replacement, lines up the player's next track again and tells the UI.
pub fn source_changed(st: &Arc<Session>, id: &TrackId, change: &SourceChange, followup: &Followup) {
    for video in [&change.from, &change.to] {
        st.streams.invalidate(video);
    }
    if let Some(path) = &followup.delete
        && is_cache_path(path)
        && let Err(e) = std::fs::remove_file(st.paths.root.join(path))
        && e.kind() != std::io::ErrorKind::NotFound
    {
        tracing::debug!(%id, error = %e, "cache file of the old version left behind");
    }
    if followup.queued {
        st.downloads.wake();
    }
    if let Some(p) = st.running_player() {
        p.media_moved(id);
    }
    crate::host::emit(&st.app, "audio:versions", ());
    emit_changed(
        &st.app,
        &[
            ViewKind::Tracks,
            ViewKind::Liked,
            ViewKind::Albums,
            ViewKind::Playlists,
        ],
    );
}

/// A relative path that stays inside `cache/`.
fn is_cache_path(path: &str) -> bool {
    path.starts_with("cache/") && !path.split(['/', '\\']).any(|part| part == "..")
}

/// «Use the music video» / «Use the audio version».
#[tauri::command]
pub async fn track_set_audio_version(
    state: St<'_>,
    id: TrackId,
    version: AudioVersion,
) -> CmdResult<()> {
    let st = state.inner().clone();
    let st2 = st.clone();
    let id2 = id.clone();
    let (change, followup) =
        blocking(move || Ok(set_version(&st2.db, &st2.audio, &id2, version)?)).await?;
    source_changed(&st, &id, &change, &followup);
    Ok(())
}

/// The tracks that have an audio version and which one they use now.
#[tauri::command]
pub async fn audio_versions(state: St<'_>) -> CmdResult<Vec<(TrackId, AudioVersion)>> {
    let st = state.inner().clone();
    blocking(move || Ok(st.db.read(audio_source::versions)?)).await
}

// ---------- removing a track ----------

/// Queues the tracks among `ids` that were removed from the library: a collection download is the
/// user asking for them, so the tombstone goes (`manual` clears it). Others are left to the sync
/// that queued them. Returns how many were queued.
pub fn download_removed(db: &Db, ids: &[TrackId]) -> mixtape_library::Result<usize> {
    let ids = ids.to_vec();
    db.write(move |t| {
        let mut queued = 0;
        for id in &ids {
            if removal::is_removed(t, id)? && jobs::enqueue(t, id, jobs::MANUAL_SOURCE)?.is_some() {
                queued += 1;
            }
        }
        Ok(queued)
    })
}

/// What a removal left to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoveOutcome {
    /// A download job of the track was running: the caller stops it.
    pub running_job: Option<i64>,
    /// The audio file went to the trash, so «Undo» can bring it back. A broken track had none.
    pub undoable: bool,
}

/// Removes `id` from the library (see `library::removal::remove`). Call it last: it moves the file
/// before it commits.
pub fn remove_track(
    db: &Db,
    root: &Path,
    id: &TrackId,
    now: i64,
) -> mixtape_library::Result<RemoveOutcome> {
    let root2 = root.to_path_buf();
    let key = id.clone();
    let has_file = db.read(move |c| {
        Ok(repo::media_file(c, &key)?.is_some_and(|m| {
            (m.path.starts_with("library/") || m.path.starts_with("cache/"))
                && !m.path.split(['/', '\\']).any(|part| part == "..")
                && root2.join(&m.path).is_file()
        }))
    })?;
    let (root, key) = (root.to_path_buf(), id.clone());
    let removed = db.write(move |t| removal::remove(t, &root, &key, now))?;
    Ok(RemoveOutcome {
        running_job: removed.running_job,
        undoable: has_file,
    })
}

/// Undo of [`remove_track`]: `false` when it is too late (the trash is purged, the track was
/// downloaded again).
pub fn restore_track(db: &Db, root: &Path, id: &TrackId) -> mixtape_library::Result<bool> {
    let (root, key) = (root.to_path_buf(), id.clone());
    db.write(move |t| removal::restore(t, &root, &key))
}

/// Deletes the trash files older than `older_than_ms` (0: all of them); the tombstones stay.
pub fn purge_old_trash(db: &Db, root: &Path, older_than_ms: i64) -> mixtape_library::Result<usize> {
    let (root, now) = (root.to_path_buf(), repo::now_ms());
    db.write(move |t| removal::purge_trash(t, &root, older_than_ms, now))
}

/// Deletes the trash of the removals that are past the undo window, now and once more when the
/// last removal's window ends (so a file does not wait for the next start).
fn schedule_purge(st: &Arc<Session>) {
    let _ = purge_old_trash(&st.db, &st.paths.root, removal::UNDO_WINDOW_MS);
    let st = st.clone();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_millis(
            removal::UNDO_WINDOW_MS as u64 + 1_000,
        ))
        .await;
        let st2 = st.clone();
        let _ = blocking(move || {
            Ok(purge_old_trash(
                &st2.db,
                &st2.paths.root,
                removal::UNDO_WINDOW_MS,
            )?)
        })
        .await;
    });
}

/// «Remove from library». Returns whether «Undo» is possible (an audio file was moved to the trash).
#[tauri::command]
pub async fn library_remove(state: St<'_>, id: TrackId) -> CmdResult<bool> {
    let st = state.inner().clone();
    let st2 = st.clone();
    let id2 = id.clone();
    let outcome = blocking(move || {
        Ok(remove_track(
            &st2.db,
            &st2.paths.root,
            &id2,
            repo::now_ms(),
        )?)
    })
    .await?;
    if outcome.running_job.is_some() {
        st.downloads.cancel_track(&id);
    }
    if let Some(p) = st.running_player() {
        p.media_moved(&id);
    }
    st.downloads.wake();
    emit_changed(
        &st.app,
        &[
            ViewKind::Tracks,
            ViewKind::Liked,
            ViewKind::Albums,
            ViewKind::Artists,
            ViewKind::Playlists,
        ],
    );
    schedule_purge(&st);
    Ok(outcome.undoable)
}

/// «Undo» of a removal. `false`: too late, nothing changed.
#[tauri::command]
pub async fn library_restore(state: St<'_>, id: TrackId) -> CmdResult<bool> {
    let st = state.inner().clone();
    let st2 = st.clone();
    let id2 = id.clone();
    let restored = blocking(move || Ok(restore_track(&st2.db, &st2.paths.root, &id2)?)).await?;
    if restored {
        if let Some(p) = st.running_player() {
            p.media_moved(&id);
        }
        emit_changed(
            &st.app,
            &[
                ViewKind::Tracks,
                ViewKind::Liked,
                ViewKind::Albums,
                ViewKind::Artists,
                ViewKind::Playlists,
            ],
        );
    }
    Ok(restored)
}

#[cfg(test)]
mod tests {
    use super::*;
    use mixtape_core::{ArtistRef, TrackState};
    use mixtape_library::cache_lru::{self, Promote};
    use mixtape_library::repo::{FileLocation, MediaFile, TrackMeta};
    use mixtape_library::likes;

    const CLIP: &str = "clipAAAAAAA";
    const AUDIO: &str = "audioBBBBBB";

    fn id(s: &str) -> TrackId {
        TrackId::new(s)
    }

    struct Env {
        dir: tempfile::TempDir,
        db: Db,
        map: AudioMap,
    }

    impl Env {
        fn root(&self) -> &Path {
            self.dir.path()
        }

        fn track(&self, tid: &str, liked: bool) {
            let meta = TrackMeta {
                id: id(tid),
                title: format!("Song {tid}"),
                artists: vec![ArtistRef {
                    id: None,
                    name: "Artist".into(),
                }],
                album: None,
                track_no: None,
                duration_ms: 200_000,
                cover_key: None,
            };
            let key = tid.to_owned();
            self.db
                .write(move |t| {
                    repo::upsert_track(t, &meta)?;
                    if liked {
                        t.execute("UPDATE tracks SET liked = 1 WHERE id = ?1", [&key])?;
                    }
                    Ok(())
                })
                .unwrap();
        }

        /// A file of `tid` at `rel` in the given place.
        fn file(&self, tid: &str, rel: &str, location: FileLocation) {
            let full = self.root().join(rel);
            std::fs::create_dir_all(full.parent().unwrap()).unwrap();
            std::fs::write(&full, b"audio bytes").unwrap();
            let media = MediaFile {
                track_id: id(tid),
                path: rel.into(),
                container: "webm".into(),
                itag: Some(251),
                size_bytes: 11,
                sample_rate: None,
                location,
            };
            self.db
                .write(move |t| repo::put_media_file(t, &media))
                .unwrap();
        }

        fn state(&self, tid: &str) -> TrackState {
            let key = id(tid);
            self.db
                .read(move |c| Ok(repo::track(c, &key)?.unwrap().state))
                .unwrap()
        }

        fn enqueue(&self, tid: &str, source: &'static str) -> Option<i64> {
            let key = id(tid);
            self.db.write(move |t| jobs::enqueue(t, &key, source)).unwrap()
        }

        fn promote(&self, tid: &str, why: Promote) -> bool {
            let (key, root) = (id(tid), self.root().to_path_buf());
            self.db.write(move |t| cache_lru::promote_for(t, &root, &key, why)).unwrap()
        }

        fn removed(&self, tid: &str) -> bool {
            let key = id(tid);
            self.db.read(move |c| removal::is_removed(c, &key)).unwrap()
        }
    }

    fn env() -> Env {
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open(&dir.path().join("t.db")).unwrap();
        Env {
            dir,
            db,
            map: AudioMap::default(),
        }
    }

    fn with_audio_version(e: &Env) {
        e.track(CLIP, true);
        e.track(AUDIO, false);
        e.db.write(|t| audio_source::set_found(t, &id(CLIP), &id(AUDIO)).map(|_| ()))
            .unwrap();
        e.map.reload(&e.db).unwrap();
    }

    // ---------- the choice of version ----------

    #[test]
    fn choosing_the_clip_empties_the_map_and_choosing_audio_fills_it() {
        let e = env();
        with_audio_version(&e);
        assert_eq!(e.map.get(&id(CLIP)), Some(id(AUDIO)));

        let (change, _) = set_version(&e.db, &e.map, &id(CLIP), AudioVersion::Clip).unwrap();
        assert_eq!((change.from, change.to), (id(AUDIO), id(CLIP)));
        assert_eq!(
            e.map.get(&id(CLIP)),
            None,
            "the resolver plays the clip now"
        );

        let (change, _) = set_version(&e.db, &e.map, &id(CLIP), AudioVersion::Audio).unwrap();
        assert_eq!((change.from, change.to), (id(CLIP), id(AUDIO)));
        assert_eq!(e.map.get(&id(CLIP)), Some(id(AUDIO)));
    }

    #[test]
    fn choosing_the_same_version_again_changes_nothing() {
        let e = env();
        with_audio_version(&e);
        let (change, followup) =
            set_version(&e.db, &e.map, &id(CLIP), AudioVersion::Audio).unwrap();
        assert!(!change.moved());
        assert_eq!(followup, Followup::default());
    }

    #[test]
    fn switching_drops_a_cache_file_of_the_other_version_and_queues_a_library_file_replacement() {
        let e = env();
        with_audio_version(&e);
        // The user streamed the audio version into the cache.
        e.file(
            CLIP,
            "cache/clipAAAAAAA~audioBBBBBB.webm",
            FileLocation::Cache,
        );
        e.db.write(|t| audio_source::set_file_source(t, &id(CLIP), &id(AUDIO)))
            .unwrap();

        let (_, followup) = set_version(&e.db, &e.map, &id(CLIP), AudioVersion::Clip).unwrap();
        assert_eq!(
            followup.delete.as_deref(),
            Some("cache/clipAAAAAAA~audioBBBBBB.webm")
        );
        assert!(!followup.queued);
        assert!(is_cache_path(followup.delete.as_deref().unwrap()));

        // A library file of the clip, then back to the audio version: replaced in the background.
        e.file(CLIP, "library/clipAAAAAAA.webm", FileLocation::Library);
        let (_, followup) = set_version(&e.db, &e.map, &id(CLIP), AudioVersion::Audio).unwrap();
        assert!(followup.queued, "a replacement download is queued");
        assert_eq!(
            followup.delete, None,
            "the old file keeps playing until then"
        );
        assert!(e.root().join("library/clipAAAAAAA.webm").is_file());
    }

    #[test]
    fn only_paths_inside_cache_are_deleted() {
        assert!(is_cache_path("cache/a.webm"));
        assert!(!is_cache_path("library/a.webm"));
        assert!(!is_cache_path("cache/../library/a.webm"));
        assert!(!is_cache_path("cache\\..\\a.webm"));
    }

    // ---------- removing ----------

    #[test]
    fn removing_a_downloaded_track_moves_the_file_to_the_trash_and_undo_brings_it_back() {
        let e = env();
        e.track(CLIP, true);
        e.file(CLIP, "library/clipAAAAAAA.webm", FileLocation::Library);

        let out = remove_track(&e.db, e.root(), &id(CLIP), repo::now_ms()).unwrap();

        assert_eq!(
            out,
            RemoveOutcome {
                running_job: None,
                undoable: true
            }
        );
        assert!(!e.root().join("library/clipAAAAAAA.webm").exists());
        assert!(
            e.root().join("trash/clipAAAAAAA.webm").is_file(),
            "in the trash, not deleted"
        );
        assert_eq!(e.state(CLIP), TrackState::Remote);
        assert!(e.removed(CLIP));

        assert!(restore_track(&e.db, e.root(), &id(CLIP)).unwrap());
        assert!(e.root().join("library/clipAAAAAAA.webm").is_file());
        assert!(!e.root().join("trash/clipAAAAAAA.webm").exists());
        assert_eq!(e.state(CLIP), TrackState::Downloaded);
        assert!(!e.removed(CLIP));
    }

    #[test]
    fn undo_after_the_trash_is_purged_is_too_late_and_the_tombstone_stays() {
        let e = env();
        e.track(CLIP, true);
        e.file(CLIP, "library/clipAAAAAAA.webm", FileLocation::Library);
        remove_track(&e.db, e.root(), &id(CLIP), repo::now_ms()).unwrap();

        // A restart ends the undo window.
        assert_eq!(purge_old_trash(&e.db, e.root(), 0).unwrap(), 1);

        assert!(!restore_track(&e.db, e.root(), &id(CLIP)).unwrap());
        assert!(e.removed(CLIP), "the tombstone outlives the file");
        assert_eq!(e.state(CLIP), TrackState::Remote);
    }

    #[test]
    fn a_purge_inside_the_window_keeps_the_trash() {
        let e = env();
        e.track(CLIP, true);
        e.file(CLIP, "library/clipAAAAAAA.webm", FileLocation::Library);
        remove_track(&e.db, e.root(), &id(CLIP), repo::now_ms()).unwrap();

        assert_eq!(
            purge_old_trash(&e.db, e.root(), removal::UNDO_WINDOW_MS).unwrap(),
            0
        );

        assert!(restore_track(&e.db, e.root(), &id(CLIP)).unwrap());
    }

    #[test]
    fn a_broken_track_is_removed_without_an_undo() {
        let e = env();
        e.track(CLIP, true);
        e.file(CLIP, "library/clipAAAAAAA.webm", FileLocation::Library);
        std::fs::remove_file(e.root().join("library/clipAAAAAAA.webm")).unwrap();
        e.db.write(|t| {
            t.execute("UPDATE tracks SET state = 'broken' WHERE id = ?1", [CLIP])?;
            Ok(())
        })
        .unwrap();

        let out = remove_track(&e.db, e.root(), &id(CLIP), repo::now_ms()).unwrap();

        assert!(
            !out.undoable,
            "nothing was moved, so there is nothing to bring back"
        );
        assert!(e.removed(CLIP));
        assert!(!restore_track(&e.db, e.root(), &id(CLIP)).unwrap());
    }

    #[test]
    fn a_local_import_and_a_remote_track_cannot_be_removed() {
        let e = env();
        e.track("local1234567", false);
        e.track(CLIP, true);
        assert!(remove_track(&e.db, e.root(), &id("local1234567"), 1).is_err());
        assert!(
            remove_track(&e.db, e.root(), &id(CLIP), 1).is_err(),
            "never downloaded"
        );
        assert!(!e.removed(CLIP));
    }

    #[test]
    fn the_running_download_of_the_removed_track_is_reported_and_queued_ones_are_dropped() {
        let e = env();
        e.track(CLIP, true);
        e.track(AUDIO, true);
        e.file(CLIP, "library/clipAAAAAAA.webm", FileLocation::Library);
        e.file(AUDIO, "library/audioBBBBBB.webm", FileLocation::Library);
        let job =
            e.db.write(|t| {
                let job = jobs::enqueue_replace(t, &id(CLIP), "audio")?.unwrap();
                jobs::mark_running(t, job)?;
                jobs::enqueue_replace(t, &id(AUDIO), "audio")?;
                Ok(job)
            })
            .unwrap();

        let out = remove_track(&e.db, e.root(), &id(CLIP), 1).unwrap();
        assert_eq!(out.running_job, Some(job), "the caller cancels it");
        let out = remove_track(&e.db, e.root(), &id(AUDIO), 1).unwrap();
        assert_eq!(out.running_job, None);
        let summary = e.db.read(jobs::summary).unwrap();
        assert_eq!(summary.queued, 0, "queued jobs of removed tracks are gone");
    }

    // ---------- tombstones on the other paths ----------

    #[test]
    fn a_removed_track_is_not_queued_by_sync_likes_or_autosave_and_manual_clears_it() {
        let e = env();
        e.track(CLIP, true);
        e.file(CLIP, "library/clipAAAAAAA.webm", FileLocation::Library);
        remove_track(&e.db, e.root(), &id(CLIP), 1).unwrap();

        // Sync, playlist, album, artist, url and Spotify sources respect the tombstone.
        for source in ["liked", "playlist", "album", "artist", "url", "sync"] {
            assert_eq!(e.enqueue(CLIP, source), None, "{source}");
        }
        assert!(e.removed(CLIP));

        // Autosave never promotes a removed track, even with a cached copy.
        e.file(CLIP, "cache/clipAAAAAAA.webm", FileLocation::Cache);
        assert!(!e.promote(CLIP, Promote::Autosave));
        assert!(e.removed(CLIP));

        // The user's own «Download» clears it.
        assert!(e.enqueue(CLIP, jobs::MANUAL_SOURCE).is_some());
        assert!(!e.removed(CLIP));
    }

    #[test]
    fn liking_again_clears_the_tombstone_through_a_promote_of_the_cached_copy() {
        let e = env();
        e.track(CLIP, true);
        e.file(CLIP, "library/clipAAAAAAA.webm", FileLocation::Library);
        remove_track(&e.db, e.root(), &id(CLIP), 1).unwrap();
        let key = id(CLIP);
        e.db.write(move |t| likes::set_like(t, &key, false)).unwrap();
        e.file(CLIP, "cache/clipAAAAAAA.webm", FileLocation::Cache);

        assert!(e.promote(CLIP, Promote::Like));

        assert!(!e.removed(CLIP));
        assert_eq!(e.state(CLIP), TrackState::Downloaded);
    }

    #[test]
    fn a_collection_download_queues_the_removed_tracks_and_leaves_the_others_alone() {
        let e = env();
        e.track(CLIP, true);
        e.track(AUDIO, true);
        e.file(CLIP, "library/clipAAAAAAA.webm", FileLocation::Library);
        remove_track(&e.db, e.root(), &id(CLIP), 1).unwrap();

        let queued = download_removed(&e.db, &[id(CLIP), id(AUDIO)]).unwrap();

        assert_eq!(queued, 1, "only the removed one: the sync queues the rest");
        assert!(!e.removed(CLIP));
        assert_eq!(e.db.read(jobs::summary).unwrap().queued, 1);
        // The tombstone of a track the collection does not hold stays.
        e.file(AUDIO, "library/audioBBBBBB.webm", FileLocation::Library);
        remove_track(&e.db, e.root(), &id(AUDIO), 1).unwrap();
        assert_eq!(download_removed(&e.db, &[id(CLIP)]).unwrap(), 0);
        assert!(e.removed(AUDIO));
    }
}
