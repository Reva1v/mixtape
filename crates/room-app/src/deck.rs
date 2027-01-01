//! The room's view of the real player.

use crate::{refuse, text};
use mixtape_core::{AppError, ArtistRef, Track, TrackId};
use mixtape_library::Db;
use mixtape_library::repo::{self, TrackMeta};
use mixtape_player::{Player, QueueItem, Status};
use mixtape_room::deck::{GuestDeck, HostDeck, Playing, Spot};
use mixtape_room::wire::{MAX_ITEMS_PER_MESSAGE, TrackInfo};
use mixtape_sync::audio_source::AudioMap;
use std::collections::HashSet;
use std::sync::{Arc, Mutex};

/// The player as a room sees it, with what it needs of the library.
pub struct Deck {
    pub(crate) player: Arc<Player>,
    db: Db,
    audio: AudioMap,
    /// Rows made from what a member wrote, to be completed from YouTube.
    fresh: Mutex<Vec<TrackId>>,
}

fn state(s: Status, failed: bool) -> Playing {
    match s {
        _ if failed => Playing::Failed,
        Status::Idle | Status::Error => Playing::Idle,
        Status::Loading => Playing::Loading,
        Status::Buffering => Playing::Stalled,
        Status::Playing => Playing::Playing,
        Status::Paused => Playing::Paused,
    }
}

impl Deck {
    /// The player, unless a fragment of the discovery game holds it.
    pub fn for_room(player: Arc<Player>, db: Db, audio: AudioMap) -> Result<Self, AppError> {
        if player.is_previewing() {
            return Err(refuse(&text::busy()));
        }
        Ok(Self::new(player, db, audio))
    }

    pub(crate) fn new(player: Arc<Player>, db: Db, audio: AudioMap) -> Self {
        Self { player, db, audio, fresh: Mutex::default() }
    }

    pub(crate) fn db(&self) -> &Db {
        &self.db
    }

    pub fn take_fresh(&self) -> Vec<TrackId> {
        std::mem::take(&mut *self.fresh.lock().unwrap_or_else(|e| e.into_inner()))
    }

    fn look(&self) -> Spot {
        let s = self.player.spot();
        Spot {
            item: s.current,
            state: state(s.status, s.failed),
            pos_ms: s.position_ms,
            duration_ms: s.duration_ms,
            heard: s.heard,
            live: s.live,
        }
    }

    /// The id that sounds: a clip plays as its audio version, and a friend's app may not know of
    /// it (or know another one), so the version itself is named.
    fn info(&self, t: Track) -> TrackInfo {
        TrackInfo {
            id: self.audio.source(&t.id),
            title: t.title,
            artists: t.artists.into_iter().map(|a| a.name).collect(),
            album: t.album.map(|a| a.title),
            duration_ms: (t.duration_ms > 0).then_some(t.duration_ms),
            host_only: false,
        }
    }

    fn tracks(&self, ids: &[TrackId]) -> std::collections::HashMap<TrackId, Track> {
        let found = self.db.read(|c| repo::tracks_by_ids(c, ids)).unwrap_or_default();
        found.into_iter().map(|t| (t.id.clone(), t)).collect()
    }

    /// The tracks this library does not know yet get a row with what the message says.
    fn learn<'a>(&self, tracks: impl Iterator<Item = &'a TrackInfo>) {
        let tracks: Vec<&TrackInfo> = tracks.collect();
        let ids: Vec<TrackId> = tracks.iter().map(|t| t.id.clone()).collect();
        let known = self.tracks(&ids);
        let fresh: Vec<TrackMeta> = tracks
            .into_iter()
            .filter(|t| !known.contains_key(&t.id))
            .map(|t| TrackMeta {
                id: t.id.clone(),
                title: t.title.clone(),
                artists: t.artists.iter().map(|name| ArtistRef { id: None, name: name.clone() }).collect(),
                album: None,
                track_no: None,
                duration_ms: t.duration_ms.unwrap_or(0),
                cover_key: None,
            })
            .collect();
        if fresh.is_empty() {
            return;
        }
        self.fresh.lock().unwrap_or_else(|e| e.into_inner()).extend(fresh.iter().map(|t| t.id.clone()));
        if let Err(e) = self.db.write(move |c| fresh.iter().try_for_each(|t| repo::upsert_track(c, t)))
        {
            tracing::warn!(error = %e, "a room's tracks were not stored");
        }
    }
}

impl HostDeck for Deck {
    fn spot(&self) -> Spot {
        self.look()
    }

    fn queue(&self) -> Vec<(u64, TrackInfo)> {
        let items = self.player.queue_window(MAX_ITEMS_PER_MESSAGE);
        let ids: Vec<TrackId> = items.iter().map(|i| i.track_id.clone()).collect();
        let tracks = self.tracks(&ids);
        items
            .into_iter()
            .filter_map(|i| Some((i.uid, self.info(tracks.get(&i.track_id)?.clone()))))
            .collect()
    }

    fn all_items(&self) -> HashSet<u64> {
        self.player.queue_uids()
    }

    fn play(&self) {
        self.player.play();
    }

    fn pause(&self) {
        self.player.pause();
    }

    fn seek(&self, ms: u64) {
        self.player.seek(ms);
    }

    fn next(&self) {
        self.player.next();
    }

    fn jump(&self, item: u64) {
        self.player.jump(item);
    }

    fn remove(&self, item: u64) {
        self.player.edit_queue(|q| q.remove(item));
    }

    fn place(&self, item: u64, after: Option<u64>) {
        self.player.edit_queue(|q| {
            let uids: Vec<u64> = q.items().iter().map(|i| i.uid).filter(|u| *u != item).collect();
            let after = after.or(q.current().map(|i| i.uid));
            let to = after.and_then(|a| uids.iter().position(|u| *u == a)).map_or(0, |at| at + 1);
            q.move_item(item, to)
        });
    }

    fn add(&self, tracks: Vec<TrackInfo>, next: bool) -> Vec<u64> {
        self.learn(tracks.iter());
        let ids: Vec<TrackId> = tracks.into_iter().map(|t| t.id).collect();
        self.player.edit_queue(|q| {
            let before: HashSet<u64> = q.items().iter().map(|i| i.uid).collect();
            if next {
                q.play_next(ids);
            } else {
                q.add_to_queue(ids);
            }
            q.items().iter().map(|i| i.uid).filter(|u| !before.contains(u)).collect()
        })
    }
}

impl GuestDeck for Deck {
    fn spot(&self) -> Spot {
        self.look()
    }

    fn set_queue(&self, items: Vec<(u64, TrackInfo)>) {
        self.learn(items.iter().map(|(_, t)| t));
        let items = items
            .into_iter()
            .map(|(uid, t)| QueueItem { uid, track_id: t.id, origin: mixtape_player::Origin::Context })
            .collect();
        self.player.guided_queue(items);
    }

    fn load(&self, item: u64, ms: u64, play: bool) -> bool {
        self.player.guided_load(item, ms, play)
    }

    fn play(&self) {
        self.player.guided_play();
    }

    fn pause(&self) {
        self.player.guided_pause();
    }

    fn seek(&self, ms: u64) {
        self.player.guided_seek(ms);
    }

    fn set_speed(&self, speed: f32) {
        self.player.guided_speed(speed);
    }

    fn describe(&self, tracks: &[TrackId]) -> Vec<TrackInfo> {
        let mut known = self.tracks(tracks);
        tracks.iter().filter_map(|t| Some(self.info(known.remove(t)?))).collect()
    }
}
