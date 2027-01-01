// Tracks YouTube refuses for good (spec 017): the player's side. Included at the end of the
// `tests` module of `player.rs`. Remote tracks and a provider whose answers the test gives
// by hand: nothing reaches the engine or a device.

use mixtape_core::UnplayableKind;

/// A provider that keeps every `done` so the test answers it (or never does).
#[derive(Default)]
struct Scripted {
    pending: Mutex<Vec<(String, Opened)>>,
    opened: Mutex<Vec<String>>,
    prefetched: Mutex<Vec<Vec<String>>>,
}

impl StreamProvider for Scripted {
    fn open(&self, id: &TrackId, done: Opened) {
        self.opened.lock().unwrap().push(id.as_str().to_owned());
        self.pending.lock().unwrap().push((id.as_str().to_owned(), done));
    }

    fn prefetch(&self, _current: Option<&TrackId>, upcoming: &[TrackId]) {
        self.prefetched.lock().unwrap().push(upcoming.iter().map(|t| t.as_str().to_owned()).collect());
    }
}

impl Scripted {
    /// Answers the newest open of `id` with an error.
    fn fail(&self, id: &str, err: OpenError) {
        let done = {
            let mut p = self.pending.lock().unwrap();
            let i = p.iter().rposition(|(t, _)| t == id).unwrap_or_else(|| panic!("no open of {id}"));
            p.remove(i).1
        };
        done(Err(err));
    }

    fn opened_ids(&self) -> Vec<String> {
        self.opened.lock().unwrap().clone()
    }
}

fn scripted_player(n: usize) -> (tempfile::TempDir, Arc<Player>, Events, Arc<Scripted>) {
    let dir = tempfile::tempdir().unwrap();
    let db = Db::open(&dir.path().join("t.db")).unwrap();
    db.write(move |t| {
        for i in 0..n {
            lib_repo::upsert_track(
                t,
                &TrackMeta {
                    id: tid(&format!("t{i}")),
                    title: format!("t{i}"),
                    artists: vec![],
                    album: None,
                    track_no: None,
                    duration_ms: 200_000,
                    cover_key: None,
                },
            )?;
        }
        Ok(())
    })
    .unwrap();
    let events: Events = Arc::default();
    let sink: EventSink = {
        let events = events.clone();
        Arc::new(move |e| events.lock().unwrap().push(e))
    };
    let streams = Arc::new(Scripted::default());
    let player =
        Player::start(db, dir.path().to_path_buf(), sink, Some(streams.clone() as Arc<dyn StreamProvider>)).unwrap();
    (dir, player, events, streams)
}

fn refusal(kind: UnplayableKind) -> Unplayable {
    Unplayable { kind, reason: "because".into() }
}

fn refused(kind: UnplayableKind) -> OpenError {
    OpenError::unplayable(refusal(kind))
}

/// A mark in the library, as an earlier session left it.
fn mark_in_db(player: &Player, id: &str, kind: UnplayableKind) {
    let (id, u) = (tid(id), refusal(kind));
    assert!(player.db.write(move |t| unplayable::mark(t, &id, &u, repo::now_ms())).unwrap());
}

fn is_marked(player: &Player, id: &str) -> bool {
    player.db.read(|c| unplayable::get(c, &tid(id), repo::now_ms())).unwrap().is_some()
}

fn skipped(events: &Events) -> Vec<(u32, String)> {
    events
        .lock()
        .unwrap()
        .iter()
        .filter_map(|e| match e {
            PlayerEvent::Skipped { count, message } => Some((*count, message.clone())),
            _ => None,
        })
        .collect()
}

fn mark_events(events: &Events) -> Vec<(String, bool)> {
    events
        .lock()
        .unwrap()
        .iter()
        .filter_map(|e| match e {
            PlayerEvent::Unplayable { track_id, unplayable } => Some((track_id.as_str().to_owned(), unplayable.is_some())),
            _ => None,
        })
        .collect()
}

fn errors(events: &Events) -> usize {
    count(events, |e| matches!(e, PlayerEvent::Error(_)))
}

fn current_id(player: &Player) -> String {
    player.lock().queue.current().unwrap().track_id.as_str().to_owned()
}

fn ids(n: usize) -> Vec<TrackId> {
    (0..n).map(|i| tid(&format!("t{i}"))).collect()
}

#[test]
fn a_refused_open_marks_the_track_skips_it_and_toasts_once() {
    let (_dir, player, events, streams) = scripted_player(4);
    player.play_tracks(ids(4), 0, QueueContext::None);
    streams.fail("t0", refused(UnplayableKind::Copyright));
    assert!(is_marked(&player, "t0"));
    assert_eq!(current_id(&player), "t1", "the queue moved on");
    assert_eq!(streams.opened_ids().last().unwrap(), "t1");
    assert_eq!(errors(&events), 0, "not an error");
    assert!(skipped(&events).is_empty(), "the toast waits for the next track to start");
    started(&player, "t1");
    let toasts = skipped(&events);
    assert_eq!(toasts.len(), 1);
    assert_eq!(toasts[0].0, 1);
    assert!(toasts[0].1.contains("t0") && toasts[0].1.contains(UnplayableKind::Copyright.label()), "{}", toasts[0].1);
    assert_eq!(mark_events(&events), vec![("t0".to_owned(), true)]);
    // It is not counted as one of the failures in a row that stop the player.
    assert_eq!(player.lock().skips, 0);
}

#[test]
fn a_refusal_does_not_count_toward_the_three_failures_in_a_row() {
    let (_dir, player, events, streams) = scripted_player(8);
    player.play_tracks(ids(8), 0, QueueContext::None);
    for i in 0..5 {
        streams.fail(&format!("t{i}"), refused(UnplayableKind::Removed));
    }
    assert_eq!(current_id(&player), "t5");
    assert_eq!(player.state().status, Status::Loading, "still going, not stopped");
    started(&player, "t5");
    assert_eq!(skipped(&events).len(), 1, "five refusals in a row, one toast");
    assert_eq!(skipped(&events)[0].0, 5);
    assert_eq!(errors(&events), 0);
}

#[test]
fn transient_failures_never_mark_and_still_stop_after_three() {
    let (_dir, player, events, streams) = scripted_player(8);
    player.play_tracks(ids(8), 0, QueueContext::None);
    for i in 0..3 {
        streams.fail(&format!("t{i}"), OpenError::from("network down"));
    }
    for i in 0..3 {
        assert!(!is_marked(&player, &format!("t{i}")));
    }
    assert!(mark_events(&events).is_empty());
    assert!(skipped(&events).is_empty());
    assert_eq!(errors(&events), 3);
    streams.fail("t3", OpenError::from("network down"));
    assert_eq!(player.state().status, Status::Idle, "the fourth failure in a row stops");
    assert!(skipped(&events).is_empty(), "no skip toast for ordinary failures");
}

#[test]
fn a_marked_track_is_passed_over_by_next_with_no_request() {
    let (_dir, player, events, streams) = scripted_player(4);
    player.play_tracks(ids(4), 0, QueueContext::None);
    started(&player, "t0");
    // The successor t1 was already asked for before it was marked (a mark can arrive late).
    mark_in_db(&player, "t1", UnplayableKind::Region);
    let before = streams.opened_ids().len();
    player.next();
    assert_eq!(current_id(&player), "t2");
    assert_eq!(streams.opened_ids()[before..], ["t2"], "no request for t1");
    started(&player, "t2");
    let toasts = skipped(&events);
    assert_eq!(toasts.len(), 1);
    assert!(toasts[0].1.contains("t1") && toasts[0].1.contains(UnplayableKind::Region.label()), "{}", toasts[0].1);
}

#[test]
fn a_run_of_marked_tracks_is_one_toast_with_the_count() {
    let (_dir, player, events, streams) = scripted_player(8);
    for i in 1..=5 {
        mark_in_db(&player, &format!("t{i}"), UnplayableKind::Private);
    }
    player.play_tracks(ids(8), 0, QueueContext::None);
    started(&player, "t0");
    player.next();
    started(&player, "t6");
    let toasts = skipped(&events);
    assert_eq!(toasts.len(), 1);
    assert_eq!(toasts[0].0, 5);
    assert!(toasts[0].1.contains('5'), "{}", toasts[0].1);
    assert!(!streams.opened_ids().iter().any(|t| ["t1", "t2", "t3", "t4", "t5"].contains(&t.as_str())));
}

#[test]
fn previous_passes_over_marked_tracks() {
    let (_dir, player, events, streams) = scripted_player(4);
    mark_in_db(&player, "t1", UnplayableKind::Age);
    player.play_tracks(ids(4), 2, QueueContext::None);
    started(&player, "t2");
    player.prev();
    assert_eq!(current_id(&player), "t0");
    assert!(!streams.opened_ids().contains(&"t1".to_owned()));
    started(&player, "t0");
    assert_eq!(skipped(&events).len(), 1);
}

#[test]
fn a_marked_successor_is_never_lined_up_the_next_playable_one_is() {
    let (_dir, player, _events, streams) = scripted_player(4);
    mark_in_db(&player, "t1", UnplayableKind::Premium);
    player.play_tracks(ids(4), 0, QueueContext::None);
    started(&player, "t0");
    let opened = streams.opened_ids();
    assert!(!opened.contains(&"t1".to_owned()), "{opened:?}");
    assert!(opened.contains(&"t2".to_owned()), "the successor is the one after the marked track: {opened:?}");
    assert!(
        streams.prefetched.lock().unwrap().iter().all(|w| !w.contains(&"t1".to_owned())),
        "prefetch leaves it out"
    );
}

#[test]
fn a_natural_end_goes_on_past_a_marked_track() {
    let (_dir, player, events, streams) = scripted_player(3);
    mark_in_db(&player, "t1", UnplayableKind::MembersOnly);
    player.play_tracks(ids(3), 0, QueueContext::None);
    started(&player, "t0");
    ended(&player, "t0");
    assert_eq!(current_id(&player), "t2");
    assert!(!streams.opened_ids().contains(&"t1".to_owned()));
    started(&player, "t2");
    assert_eq!(skipped(&events).len(), 1);
}

fn ended(player: &Player, id: &str) {
    player.on_engine(EngineEvent::Ended { id: id.into(), played_ms: 200_000, completed: true });
}

#[test]
fn repeat_all_with_everything_marked_stops_after_one_pass_with_one_toast() {
    let (_dir, player, events, _streams) = scripted_player(3);
    player.play_tracks(ids(3), 0, QueueContext::None);
    started(&player, "t0");
    player.set_repeat(Repeat::All);
    for i in 0..3 {
        mark_in_db(&player, &format!("t{i}"), UnplayableKind::Removed);
    }
    ended(&player, "t0");
    assert_eq!(player.state().status, Status::Idle);
    let toasts = skipped(&events);
    assert_eq!(toasts.len(), 1, "{toasts:?}");
    assert_eq!(toasts[0].1, tr("Nothing in the queue can be played", "У черзі немає доступних треків", "В очереди нет доступных треков"));
}

#[test]
fn repeat_one_on_a_marked_track_does_not_loop() {
    let (_dir, player, events, streams) = scripted_player(2);
    player.play_tracks(ids(2), 0, QueueContext::None);
    started(&player, "t0");
    player.set_repeat(Repeat::One);
    mark_in_db(&player, "t0", UnplayableKind::Removed);
    mark_in_db(&player, "t1", UnplayableKind::Removed);
    let before = streams.opened_ids().len();
    ended(&player, "t0");
    assert_eq!(player.state().status, Status::Idle);
    assert_eq!(streams.opened_ids().len(), before, "no request for marked tracks");
    assert_eq!(skipped(&events).len(), 1);
}

#[test]
fn everything_refused_ends_in_one_pass_with_one_toast() {
    let (_dir, player, events, streams) = scripted_player(3);
    player.play_tracks(ids(3), 0, QueueContext::None);
    player.set_repeat(Repeat::All);
    for i in 0..3 {
        streams.fail(&format!("t{i}"), refused(UnplayableKind::Region));
    }
    assert_eq!(player.state().status, Status::Idle);
    let toasts = skipped(&events);
    assert_eq!(toasts.len(), 1, "{toasts:?}");
    assert_eq!(streams.opened_ids().iter().filter(|t| *t == "t0").count(), 1, "t0 asked once, no second lap");
    assert_eq!(errors(&events), 0);
}

#[test]
fn a_marked_track_with_a_file_on_disk_plays_and_is_not_skipped() {
    let (dir, player, _events, _streams) = scripted_player(3);
    mark_in_db(&player, "t1", UnplayableKind::Removed);
    // Audio arrives (a download): the library clears the mark and the track counts as playable.
    std::fs::create_dir_all(dir.path().join("music")).unwrap();
    std::fs::write(dir.path().join("music/a.webm"), b"x").unwrap();
    player
        .db
        .write(|t| {
            lib_repo::put_media_file(
                t,
                &lib_repo::MediaFile {
                    track_id: tid("t1"),
                    path: "music/a.webm".into(),
                    container: "webm".into(),
                    itag: None,
                    size_bytes: 1,
                    sample_rate: None,
                    location: lib_repo::FileLocation::Library,
                },
            )
        })
        .unwrap();
    assert!(!is_marked(&player, "t1"));
    // Even a stale row for a track with a file does not make it blocked.
    player.db.write(|t| {
        t.execute("INSERT OR REPLACE INTO track_unplayable(track_id, kind, reason, checked_at) VALUES ('t1', 'removed', 'x', ?1)", [repo::now_ms()])?;
        Ok(())
    }).unwrap();
    player.play_tracks(ids(3), 0, QueueContext::None);
    started(&player, "t0");
    assert_eq!(player.pass_next(false).unwrap().track_id, tid("t1"));
    assert!(player.pass_next(false).unwrap().skipped.is_empty());
}

#[test]
fn a_manual_pick_retries_a_marked_track_and_started_clears_the_mark() {
    let (_dir, player, events, streams) = scripted_player(3);
    mark_in_db(&player, "t0", UnplayableKind::Region);
    player.play_tracks(ids(3), 0, QueueContext::None);
    assert_eq!(streams.opened_ids(), vec!["t0"], "tried despite the mark");
    started(&player, "t0");
    assert!(!is_marked(&player, "t0"));
    assert_eq!(mark_events(&events), vec![("t0".to_owned(), false)]);
    assert!(skipped(&events).is_empty());
}

#[test]
fn a_manual_pick_that_is_refused_again_renews_the_mark_and_plays_the_next() {
    let (_dir, player, events, streams) = scripted_player(3);
    mark_in_db(&player, "t0", UnplayableKind::Region);
    player.play_tracks(ids(3), 0, QueueContext::None);
    streams.fail("t0", refused(UnplayableKind::Removed));
    assert_eq!(current_id(&player), "t1");
    let got = player.db.read(|c| unplayable::get(c, &tid("t0"), repo::now_ms())).unwrap().unwrap();
    assert_eq!(got.kind, UnplayableKind::Removed, "the new answer replaced the old");
    started(&player, "t1");
    assert_eq!(skipped(&events).len(), 1);
}

#[test]
fn jump_mix_seed_and_restore_retry_a_marked_track() {
    let (_dir, player, _events, streams) = scripted_player(4);
    player.play_tracks(ids(4), 0, QueueContext::None);
    started(&player, "t0");
    mark_in_db(&player, "t2", UnplayableKind::Region);
    let uid = player.lock().queue.items()[2].uid;
    player.jump(uid);
    assert_eq!(streams.opened_ids().last().unwrap(), "t2", "jump asks for the marked track");
    // A mix seeded with a marked track.
    mark_in_db(&player, "t3", UnplayableKind::Region);
    player.start_mix(tid("t3"), MixPage { tracks: tids(&["t1"]), ..MixPage::default() });
    assert_eq!(streams.opened_ids().last().unwrap(), "t3");
    // Restored state, then Play.
    let mut q = Queue::new();
    q.set(ids(3), 2, QueueContext::None);
    player.restore_snapshot(Snapshot { queue: q, position_ms: 0, volume: 0.5, mix: None }, true);
    assert_eq!(streams.opened_ids().last().unwrap(), "t2");
}

#[test]
fn the_pending_run_is_reported_when_the_user_picks_something_new() {
    let (_dir, player, events, streams) = scripted_player(5);
    player.play_tracks(ids(5), 0, QueueContext::None);
    streams.fail("t0", refused(UnplayableKind::Removed));
    assert!(skipped(&events).is_empty());
    player.play_tracks(ids(5), 3, QueueContext::None);
    assert_eq!(skipped(&events).len(), 1, "the run ended with the new command");
}

#[test]
fn a_stop_after_a_skip_reports_that_nothing_can_play() {
    let (_dir, player, events, streams) = scripted_player(2);
    player.play_tracks(ids(2), 0, QueueContext::None);
    streams.fail("t0", refused(UnplayableKind::Removed));
    streams.fail("t1", refused(UnplayableKind::Removed));
    assert_eq!(player.state().status, Status::Idle);
    assert_eq!(skipped(&events).len(), 1);
}

#[test]
fn noting_a_refusal_ahead_marks_and_relines_the_successor() {
    let (_dir, player, events, streams) = scripted_player(4);
    player.play_tracks(ids(4), 0, QueueContext::None);
    started(&player, "t0");
    assert!(streams.opened_ids().contains(&"t1".to_owned()), "t1 is requested as the successor");
    player.note_unplayable(&tid("t1"), refusal(UnplayableKind::Premium));
    assert!(is_marked(&player, "t1"));
    assert_eq!(mark_events(&events), vec![("t1".to_owned(), true)]);
    assert_eq!(player.lock().pending_next, None);
    assert!(streams.opened_ids().contains(&"t2".to_owned()), "{:?}", streams.opened_ids());
}

#[test]
fn a_refused_successor_open_marks_it_and_lines_up_the_one_after() {
    let (_dir, player, events, streams) = scripted_player(4);
    player.play_tracks(ids(4), 0, QueueContext::None);
    started(&player, "t0");
    streams.fail("t1", refused(UnplayableKind::Copyright));
    assert!(is_marked(&player, "t1"));
    assert_eq!(errors(&events), 0);
    assert!(streams.opened_ids().contains(&"t2".to_owned()));
    assert_eq!(current_id(&player), "t0", "the current track plays on");
}

#[test]
fn noting_a_refusal_for_a_track_with_audio_or_unknown_does_nothing() {
    let (_dir, player, events, _streams) = scripted_player(2);
    player.note_unplayable(&tid("nope"), refusal(UnplayableKind::Removed));
    assert!(mark_events(&events).is_empty());
    player
        .db
        .write(|t| lib_repo::set_state(t, &tid("t1"), mixtape_core::TrackState::Downloaded))
        .unwrap();
    player.note_unplayable(&tid("t1"), refusal(UnplayableKind::Removed));
    assert!(mark_events(&events).is_empty());
    assert!(!is_marked(&player, "t1"));
}

#[test]
fn a_refused_preview_marks_the_track_and_still_reports_an_error() {
    let (_dir, player, events, streams) = scripted_player(3);
    player.play_tracks(ids(3), 0, QueueContext::None);
    started(&player, "t0");
    player.preview(tid("t2"), 0, 30_000);
    streams.fail("t2", refused(UnplayableKind::Region));
    assert!(is_marked(&player, "t2"));
    assert!(errors(&events) >= 1 || count(&events, |e| matches!(e, PlayerEvent::PreviewEnded { .. })) >= 1);
    assert!(skipped(&events).is_empty(), "a preview is never a skip");
}

// ---------- gaps found by mutation checks ----------

#[test]
fn refusals_leave_the_whole_budget_of_ordinary_failures_to_the_next_tracks() {
    let (_dir, player, events, streams) = scripted_player(10);
    player.play_tracks(ids(10), 0, QueueContext::None);
    for i in 0..4 {
        streams.fail(&format!("t{i}"), refused(UnplayableKind::Removed));
    }
    // Three ordinary failures after four refusals still move on; only the fourth stops.
    for i in 4..7 {
        streams.fail(&format!("t{i}"), OpenError::from("network down"));
        assert_ne!(player.state().status, Status::Idle, "failure {i}");
    }
    assert_eq!(current_id(&player), "t7");
    assert_eq!(errors(&events), 3);
    streams.fail("t7", OpenError::from("network down"));
    assert_eq!(player.state().status, Status::Idle);
}

#[test]
fn a_jump_by_the_user_reports_the_run_so_far() {
    let (_dir, player, events, streams) = scripted_player(5);
    player.play_tracks(ids(5), 0, QueueContext::None);
    streams.fail("t0", refused(UnplayableKind::Removed));
    assert!(skipped(&events).is_empty());
    let uid = player.lock().queue.items()[3].uid;
    player.jump(uid);
    assert_eq!(current_id(&player), "t3");
    assert_eq!(skipped(&events).len(), 1, "the run ended with the jump, before t3 started");
}

#[test]
fn a_run_round_a_whole_repeating_queue_of_tracks_that_cannot_be_marked_stops() {
    // The tracks are not in the library, so a refusal cannot be stored and nothing is ever
    // passed over by a mark: the count of the run is what ends the loop.
    let (_dir, player, _events, streams) = scripted_player(0);
    player.play_tracks(ids(3), 0, QueueContext::None);
    player.set_repeat(Repeat::All);
    for i in 0..3 {
        streams.fail(&format!("t{i}"), refused(UnplayableKind::Region));
    }
    assert_eq!(player.state().status, Status::Idle);
    let opened = streams.opened_ids();
    assert_eq!(opened.iter().filter(|t| *t == "t0").count(), 1, "no second lap: {opened:?}");
}

// ---------- a record whose file is gone (bug missing-file-not-streamed) ----------

/// A record of a file that is not on the disk.
fn lost_file(player: &Player, id: &str, location: lib_repo::FileLocation) {
    let file = lib_repo::MediaFile {
        track_id: tid(id),
        path: format!("cache/{id}.webm"),
        container: "webm".into(),
        itag: None,
        size_bytes: 1,
        sample_rate: None,
        location,
    };
    player.db.write(move |t| lib_repo::put_media_file(t, &file)).unwrap();
}

#[test]
fn a_track_whose_file_is_gone_is_streamed() {
    for location in [lib_repo::FileLocation::Cache, lib_repo::FileLocation::Library] {
        let (_dir, player, events, streams) = scripted_player(2);
        lost_file(&player, "t0", location);
        player.play_tracks(ids(2), 0, QueueContext::None);
        assert_eq!(streams.opened_ids(), vec!["t0"], "{location:?}");
        assert_eq!((player.state().status, errors(&events)), (Status::Loading, 0), "{location:?}");
    }
}

#[test]
fn a_successor_whose_file_is_gone_is_streamed_too() {
    let (_dir, player, events, streams) = scripted_player(3);
    lost_file(&player, "t1", lib_repo::FileLocation::Library);
    player.play_tracks(ids(3), 0, QueueContext::None);
    started(&player, "t0");
    player.refresh_next();
    assert!(streams.opened_ids().contains(&"t1".to_owned()), "{:?}", streams.opened_ids());
    // It is fetched ahead like any track without audio.
    assert!(streams.prefetched.lock().unwrap().iter().any(|w| w.contains(&"t1".to_owned())));
    assert_eq!(errors(&events), 0);
}
