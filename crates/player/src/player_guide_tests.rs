// Guided mode (spec 019). Included at the end of the `tests` module of `player.rs`.

type Actions = Arc<Mutex<Vec<UserAction>>>;

fn gate(log: &Actions) -> Gate {
    let log = log.clone();
    Arc::new(move |a| log.lock().unwrap().push(a))
}

fn room_items(ids: &[(u64, &str)]) -> Vec<crate::QueueItem> {
    ids.iter().map(|(uid, id)| crate::QueueItem { uid: *uid, track_id: tid(id), origin: Origin::Context }).collect()
}

/// A player with its own queue `t0..t3` at `t1`, then guided with items 70, 71, 72.
fn guided_player() -> (tempfile::TempDir, Arc<Player>, Events, Arc<Scripted>, Actions) {
    let (dir, player, events, streams) = scripted_player(8);
    player.play_tracks(ids(4), 1, QueueContext::Library);
    started(&player, "t1");
    at(&player, "t1", 42_000);
    let log = Actions::default();
    assert!(player.guided_start(gate(&log)));
    player.guided_queue(room_items(&[(70, "t5"), (71, "t6"), (72, "t7")]));
    (dir, player, events, streams, log)
}

#[test]
fn every_action_of_the_user_goes_to_the_gate_and_moves_nothing() {
    let (_dir, player, _events, _streams, log) = guided_player();
    assert!(player.guided_load(70, 5_000, true));
    started(&player, "t5");
    let before = player.spot();
    player.toggle();
    player.play();
    player.pause();
    player.next();
    player.prev();
    player.seek(9_000);
    player.jump(72);
    player.set_shuffle(true);
    player.set_repeat(Repeat::One);
    player.play_tracks(ids(3), 1, QueueContext::Library);
    player.preview(tid("t0"), 0, 1_000);
    use UserAction::*;
    assert_eq!(
        *log.lock().unwrap(),
        [
            Toggle, Play, Pause, Next, Prev, Seek(9_000), Jump(72), Other, Other,
            PlayTracks(vec![tid("t1"), tid("t2")]), Other
        ]
    );
    let after = player.spot();
    assert_eq!((after.current, after.status), (before.current, before.status));
    assert!(after.position_ms < 9_000);
    assert!(!player.state().shuffle && !player.is_previewing());
}

#[test]
fn the_own_queue_comes_back_paused_where_it_was() {
    let (_dir, player, _events, _streams, _log) = guided_player();
    player.guided_load(70, 0, true);
    started(&player, "t5");
    player.set_volume(0.3);
    player.guided_end();
    assert!(!player.is_guided() && !player.spot().failed);
    let s = player.state();
    assert_eq!((s.track_id.unwrap().0.as_str(), s.status), ("t1", Status::Paused));
    assert!((42_000..43_000).contains(&s.position_ms), "{}", s.position_ms);
    assert_eq!(s.volume, 0.3, "the volume is of this device");
    assert_eq!(player.queued_ids(), ids(4));
    player.next();
    assert_eq!(current_id(&player), "t2", "the player is the user's again");
}

#[test]
fn a_crash_in_a_room_brings_the_own_queue_back() {
    let (_dir, player, _events, _streams, _log) = guided_player();
    player.guided_load(71, 0, true);
    player.save_snapshot(true);
    let saved: Snapshot = settings::get(&player.db, SNAPSHOT_KEY).unwrap().unwrap();
    assert_eq!(saved.queue.current().unwrap().track_id, tid("t1"));
    // A hand-off gives the own queue too.
    assert_eq!(player.snapshot().0.queue.current().unwrap().track_id, tid("t1"));
    player.shutdown();
    let saved: Snapshot = settings::get(&player.db, SNAPSHOT_KEY).unwrap().unwrap();
    assert_eq!(saved.queue.current().unwrap().track_id, tid("t1"));
}

#[test]
fn a_new_queue_keeps_the_playing_item_and_its_uids() {
    let (_dir, player, _events, streams, _log) = guided_player();
    player.guided_load(70, 0, true);
    started(&player, "t5");
    let opened = streams.opened_ids().iter().filter(|t| *t == "t5").count();
    player.guided_queue(room_items(&[(70, "t5"), (90, "t2"), (71, "t6")]));
    let g = player.spot();
    assert_eq!((g.current, g.status), (Some(70), Status::Playing));
    assert_eq!(streams.opened_ids().iter().filter(|t| *t == "t5").count(), opened, "not loaded again");
    // Without the playing item: silence until the plan names another.
    player.guided_queue(room_items(&[(90, "t2")]));
    let g = player.spot();
    assert_eq!((g.current, g.status), (None, Status::Idle));
    assert!(!player.guided_load(70, 0, true), "an item that is gone");
    assert!(player.guided_load(90, 1_000, false));
    assert_eq!(player.spot().status, Status::Paused);
}

#[test]
fn a_track_that_cannot_play_here_is_waited_out_not_skipped() {
    let (_dir, player, events, streams, _log) = guided_player();
    player.guided_load(70, 0, true);
    streams.fail("t5", refused(UnplayableKind::Region));
    let g = player.spot();
    assert_eq!((g.current, g.status, g.failed), (Some(70), Status::Error, true));
    assert!(skipped(&events).is_empty());
    // An ordinary failure is the same, and the next item starts clean.
    player.guided_load(71, 0, true);
    assert!(!player.spot().failed);
    streams.fail("t6", OpenError::from("no network".to_owned()));
    assert!(player.spot().failed);
    assert_eq!(player.spot().current, Some(71));
    assert_eq!(errors(&events), 0);
}

#[test]
fn a_room_asks_for_no_autoplay_and_stops_at_the_end() {
    let (_dir, player, events, _streams, _log) = guided_player();
    player.set_autoplay(true);
    player.guided_load(72, 0, true);
    started(&player, "t7");
    player.on_engine(EngineEvent::Ended { id: "t7".into(), played_ms: 200_000, completed: true });
    assert_eq!(count(&events, |e| matches!(e, PlayerEvent::AutoplayDue(_))), 0);
    assert_eq!(player.spot().status, Status::Idle);
}

#[test]
fn falling_asleep_in_a_room_pauses_only_this_member() {
    let (_dir, player, _events, _streams, log) = guided_player();
    player.guided_load(70, 0, true);
    started(&player, "t5");
    player.apply_sleep(SleepAction::Pause);
    assert_eq!(player.spot().status, Status::Paused);
    assert!(log.lock().unwrap().is_empty());
}

#[test]
fn guided_mode_starts_once_and_not_in_a_preview() {
    let (_dir, player, _events, _streams, log) = guided_player();
    assert!(!player.guided_start(gate(&log)));
    player.guided_end();
    player.guided_end();
    player.preview(tid("t0"), 0, 1_000);
    assert!(!player.guided_start(gate(&log)));
    assert!(player.is_previewing());
}

#[test]
fn a_seek_before_the_stream_opens_is_where_it_starts() {
    let (_dir, player, _events, _streams, _log) = guided_player();
    player.guided_load(70, 1_000, false);
    player.guided_seek(30_000);
    player.guided_play();
    assert_eq!(player.spot().status, Status::Loading);
    assert!(player.spot().position_ms >= 30_000);
}

#[test]
fn a_track_the_room_waits_for_is_fetched_once_through_any_pauses() {
    let (_dir, player, _events, streams, _log) = guided_player();
    let asked = || streams.opened_ids().iter().filter(|t| *t == "t5").count();
    player.guided_load(70, 0, false);
    assert_eq!((asked(), player.spot().status), (1, Status::Paused), "fetched while waiting");
    for _ in 0..3 {
        player.guided_play();
        assert_eq!(player.spot().status, Status::Loading);
        assert!(player.lock().opening_plays);
        player.guided_pause();
        assert_eq!(player.spot().status, Status::Paused);
        assert!(player.is_opening() && !player.lock().opening_plays, "it will not start by itself");
    }
    assert_eq!(asked(), 1, "never thrown away");
}

#[test]
fn a_position_counts_as_heard_once_the_engine_played_from_it() {
    let (_dir, player, _events, _streams, _log) = guided_player();
    player.guided_load(70, 5_000, true);
    started(&player, "t5");
    at(&player, "t5", 5_000);
    assert!(!player.spot().heard, "the engine repeats what it was asked for");
    at(&player, "t5", 5_700);
    assert!(player.spot().heard);
    player.guided_seek(60_000);
    assert!(!player.spot().heard);
    at(&player, "t5", 60_000);
    at(&player, "t5", 60_900);
    let s = player.spot();
    assert!(s.heard && s.position_ms >= 60_900);
}

#[test]
fn the_window_starts_at_the_current_item() {
    let (_dir, player, _events, _streams) = scripted_player(8);
    assert!(player.queue_window(5).is_empty());
    player.play_tracks(ids(8), 5, QueueContext::Library);
    let w: Vec<String> = player.queue_window(2).into_iter().map(|i| i.track_id.0).collect();
    assert_eq!(w, ["t5", "t6"]);
    assert_eq!(player.queue_window(100).len(), 3);
}

#[test]
fn the_end_of_a_track_is_not_a_pause() {
    let (_dir, player, _events, _streams, _log) = guided_player();
    let end = |id: &str| {
        player.on_engine(EngineEvent::Ended { id: id.into(), played_ms: 200_000, completed: true });
        player.on_engine(EngineEvent::StateChanged { playing: false });
    };
    // The next one is still being opened.
    player.guided_load(71, 0, true);
    started(&player, "t6");
    end("t6");
    assert_eq!((player.spot().current, player.spot().status), (Some(72), Status::Loading));
    started(&player, "t7");
    end("t7");
    assert_eq!(player.spot().status, Status::Idle);
}

#[test]
fn a_refused_successor_is_asked_for_once() {
    let (_dir, player, _events, streams, _log) = guided_player();
    player.guided_load(70, 0, true);
    started(&player, "t5");
    streams.fail("t6", refused(UnplayableKind::Region));
    player.refresh_next();
    let asked = |id: &str| streams.opened_ids().iter().filter(|t| *t == id).count();
    assert_eq!(asked("t6"), 1);
    // Due, it is tried again and then waited out.
    player.on_engine(EngineEvent::Ended { id: "t5".into(), played_ms: 200_000, completed: true });
    assert_eq!(asked("t6"), 2);
    streams.fail("t6", refused(UnplayableKind::Region));
    assert!(player.spot().failed);
    assert_eq!(player.spot().current, Some(71));
}

#[test]
fn a_hand_off_into_a_room_brings_the_transitions_back() {
    let (_dir, player, _events, _streams, _log) = guided_player();
    assert!(player.lock().plain);
    let own = player.snapshot().0;
    player.restore_snapshot(own, false);
    assert!(!player.is_guided() && !player.lock().plain);
}
