// Live broadcasts (spec 014): the player's side. Included at the end of the `tests` module of
// `player.rs`, so it shares its fixtures (`scripted_player`, `Scripted`, `started`, ...).
// Broadcasts are `LiveBuffer`s handed out by the test's provider and the engine runs without a
// device: nothing sounds and nothing goes to a network.
//
// Two kinds of buffer: a `quiet` one the engine can never open (it waits and reports
// `Buffering`, then nothing more), so engine events fed by hand have no others to race with;
// and a `buffered` one the engine opens at once, whose reader count shows whether the engine
// still holds the broadcast.

use mixtape_audio::LiveBuffer;

fn quiet() -> Arc<LiveBuffer> {
    LiveBuffer::new()
}

fn buffered() -> Arc<LiveBuffer> {
    let path =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../audio/tests/fixtures/live_sine.aac");
    let adts = std::fs::read(path).unwrap();
    let buffer = LiveBuffer::new();
    for _ in 0..5 {
        buffer.push_segment(&adts);
    }
    buffer
}

fn wait_until(what: &str, ready: impl Fn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !ready() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// Time for the engine and the player's event thread to do whatever they were going to do,
/// before checking that they did not.
fn settle() {
    std::thread::sleep(Duration::from_millis(200));
}

/// Answers the newest open of `id`.
fn answer(streams: &Scripted, id: &str, src: Source) {
    let done = {
        let mut p = streams.pending.lock().unwrap();
        let i = p
            .iter()
            .rposition(|(t, _)| t == id)
            .unwrap_or_else(|| panic!("no open of {id}"));
        p.remove(i).1
    };
    done(Ok(src));
}

fn answer_live(streams: &Scripted, id: &str, buffer: &Arc<LiveBuffer>) {
    answer(streams, id, Source::live(id, buffer.clone(), 0.0));
}

fn fixture_file(id: &str) -> Source {
    Source::file(
        id,
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../audio/tests/fixtures/sine_opus.webm"),
        0.0,
    )
}

/// Answers the current open of `id` with a broadcast that is still joining, and waits for the
/// engine's reports about it.
fn go_live(player: &Player, streams: &Scripted, id: &str) {
    answer_live(streams, id, &quiet());
    wait_until("the engine to report the join", || {
        player.state().status == Status::Buffering
    });
}

/// The engine started the broadcast `id`: it has no duration.
fn live_started(player: &Player, id: &str) {
    player.on_engine(EngineEvent::Started {
        id: id.into(),
        duration_ms: 0,
    });
}

/// `seconds` of positions, one a second.
fn hear(player: &Player, id: &str, seconds: u64) {
    for s in 0..=seconds {
        at(player, id, s * 1000);
    }
}

fn mark_live(player: &Player, id: &str) {
    let id = tid(id);
    player
        .db
        .write(move |t| live::set_live(t, &id, true, repo::now_ms()))
        .unwrap();
}

/// Gives `id` audio on disk, so it plays from the file.
fn add_file(dir: &tempfile::TempDir, player: &Player, id: &str) {
    std::fs::create_dir_all(dir.path().join("music")).unwrap();
    let fixture =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../audio/tests/fixtures/sine_opus.webm");
    std::fs::copy(fixture, dir.path().join("music/a.webm")).unwrap();
    let id = id.to_owned();
    player
        .db
        .write(move |t| {
            t.execute(
                "INSERT INTO media_files(track_id, path, container, size_bytes, last_access, location)
                 VALUES (?1, 'music/a.webm', 'webm', 1, 0, 'library')",
                [&id],
            )?;
            Ok(())
        })
        .unwrap();
}

fn opens_of(streams: &Scripted, id: &str) -> usize {
    streams
        .opened_ids()
        .iter()
        .filter(|x| x.as_str() == id)
        .count()
}

fn played(events: &Events) -> Vec<String> {
    events
        .lock()
        .unwrap()
        .iter()
        .filter_map(|e| match e {
            PlayerEvent::Played { track_id, .. } => Some(track_id.as_str().to_owned()),
            _ => None,
        })
        .collect()
}

fn live_ended(player: &Player, id: &str, played_ms: u64, completed: bool) {
    player.on_engine(EngineEvent::Ended {
        id: id.into(),
        played_ms,
        completed,
    });
}

fn uid_of(player: &Player, id: &str) -> u64 {
    player
        .lock()
        .queue
        .items()
        .iter()
        .find(|i| i.track_id.as_str() == id)
        .unwrap()
        .uid
}

fn saved_position(player: &Player) -> u64 {
    let pos: PlaybackPos = settings::get(&player.db, POSITION_KEY).unwrap().unwrap();
    pos.position_ms
}

// ----- what a source turns out to be -----

#[test]
fn an_unmarked_track_that_opens_live_is_live_with_no_duration() {
    let (_dir, player, events, streams) = scripted_player(1);
    player.play_tracks(ids(1), 0, QueueContext::None);
    assert!(!player.state().live, "nothing says so yet");
    assert_eq!(player.state().duration_ms, 200_000);
    events.lock().unwrap().clear();
    go_live(&player, &streams, "t0");
    let st = player.state();
    assert!(st.live);
    assert_eq!(st.duration_ms, 0);
    assert!(
        states(&events).iter().any(|s| s.live && s.duration_ms == 0),
        "the interface is told"
    );
}

#[test]
fn a_marked_track_is_live_before_its_source_opens() {
    let (_dir, player, events, _streams) = scripted_player(2);
    mark_live(&player, "t0");
    player.play_tracks(ids(2), 0, QueueContext::None);
    let st = player.state();
    assert!(st.live);
    assert_eq!(
        (st.duration_ms, st.position_ms, st.status),
        (0, 0, Status::Loading)
    );
    assert!(states(&events).last().unwrap().live);
    // The next track is not marked: the badge goes with the broadcast.
    player.next();
    assert!(!player.state().live);
    assert_eq!(player.state().duration_ms, 200_000);
}

#[test]
fn a_marked_track_that_opens_as_a_file_is_finite_again() {
    let (_dir, player, events, streams) = scripted_player(1);
    mark_live(&player, "t0");
    player.play_tracks(ids(1), 0, QueueContext::None);
    events.lock().unwrap().clear();
    answer(&streams, "t0", fixture_file("t0"));
    let st = player.state();
    assert!(!st.live);
    assert_eq!(
        st.duration_ms, 200_000,
        "the library's length until the engine says"
    );
    assert!(
        states(&events)
            .iter()
            .any(|s| !s.live && s.duration_ms == 200_000)
    );
    player.on_engine(EngineEvent::Started {
        id: "t0".into(),
        duration_ms: 180_000,
    });
    assert_eq!(player.state().duration_ms, 180_000);
}

#[test]
fn a_marked_track_with_audio_on_disk_is_never_live() {
    let (dir, player, _events, streams) = scripted_player(1);
    add_file(&dir, &player, "t0");
    mark_live(&player, "t0");
    player.play_tracks(ids(1), 0, QueueContext::None);
    assert!(!player.state().live);
    assert_eq!(player.state().duration_ms, 200_000);
    assert!(streams.opened_ids().is_empty());
}

#[test]
fn a_late_answer_for_a_track_already_left_does_not_make_the_new_one_live() {
    let (_dir, player, _events, streams) = scripted_player(2);
    player.play_tracks(ids(2), 0, QueueContext::None);
    player.next();
    let buffer = buffered();
    answer_live(&streams, "t0", &buffer);
    settle();
    assert!(!player.state().live);
    assert_eq!(buffer.readers(), 0, "not handed to the engine");
}

// ----- seek, pause, rejoin -----

#[test]
fn seek_does_nothing_while_live() {
    let (_dir, player, events, streams) = scripted_player(1);
    player.play_tracks(ids(1), 0, QueueContext::None);
    go_live(&player, &streams, "t0");
    at(&player, "t0", 10_000);
    events.lock().unwrap().clear();
    player.seek(90_000);
    assert_eq!(player.state().position_ms, 10_000);
    assert!(states(&events).is_empty());
    assert!(!player.lock().seeked_forward);
}

#[test]
fn pause_stops_the_engine_and_play_opens_the_broadcast_again() {
    let (_dir, player, _events, streams) = scripted_player(1);
    player.play_tracks(ids(1), 0, QueueContext::None);
    let first = buffered();
    answer_live(&streams, "t0", &first);
    wait_until("the engine to open the broadcast", || {
        first.readers() == 1 && player.state().status == Status::Playing
    });
    at(&player, "t0", 40_000);
    player.pause();
    wait_until("the engine to let go of the broadcast", || {
        first.readers() == 0
    });
    settle();
    let st = player.state();
    assert_eq!(
        (st.status, st.position_ms, st.live),
        (Status::Paused, 0, true)
    );
    assert_eq!(player.lock().deferred, Some((tid("t0"), 0)));
    assert_eq!(saved_position(&player), 0);
    assert_eq!(
        opens_of(&streams, "t0"),
        1,
        "nothing is opened while paused"
    );

    player.play();
    assert_eq!(
        opens_of(&streams, "t0"),
        2,
        "a new join through the provider"
    );
    assert_eq!(player.state().status, Status::Loading);
    let second = buffered();
    answer_live(&streams, "t0", &second);
    wait_until("the second join", || {
        second.readers() == 1 && player.state().status == Status::Playing
    });
}

#[test]
fn pause_while_joining_stays_paused() {
    let (_dir, player, _events, streams) = scripted_player(1);
    player.play_tracks(ids(1), 0, QueueContext::None);
    go_live(&player, &streams, "t0");
    player.pause();
    // The engine reports the end of its wait after the stop.
    settle();
    assert_eq!(player.state().status, Status::Paused);
}

#[test]
fn a_stream_that_answers_after_a_pause_does_not_start_the_broadcast() {
    let (_dir, player, _events, streams) = scripted_player(1);
    mark_live(&player, "t0");
    player.play_tracks(ids(1), 0, QueueContext::None);
    player.pause();
    let buffer = buffered();
    answer_live(&streams, "t0", &buffer);
    settle();
    assert_eq!(player.state().status, Status::Paused);
    assert_eq!(buffer.readers(), 0);
    assert_eq!(player.lock().deferred, Some((tid("t0"), 0)));
    player.play();
    assert_eq!(opens_of(&streams, "t0"), 2);
}

#[test]
fn play_after_the_broadcast_ended_joins_it_again() {
    let (_dir, player, _events, streams) = scripted_player(1);
    player.play_tracks(ids(1), 0, QueueContext::None);
    go_live(&player, &streams, "t0");
    live_started(&player, "t0");
    live_ended(&player, "t0", 40_000, true);
    assert_eq!(player.state().status, Status::Idle);
    assert_eq!(opens_of(&streams, "t0"), 1);
    player.play();
    assert_eq!(opens_of(&streams, "t0"), 2);
}

#[test]
fn play_after_a_broadcast_failed_joins_it_again() {
    let (_dir, player, _events, streams) = scripted_player(1);
    mark_live(&player, "t0");
    player.play_tracks(ids(1), 0, QueueContext::None);
    streams.fail("t0", OpenError::from("unreachable"));
    assert_eq!(player.state().status, Status::Idle);
    player.play();
    assert_eq!(opens_of(&streams, "t0"), 2);
}

#[test]
fn a_live_error_is_an_error_toast_and_marks_nothing_unplayable() {
    let (_dir, player, events, streams) = scripted_player(2);
    player.play_tracks(ids(2), 0, QueueContext::None);
    go_live(&player, &streams, "t0");
    player.on_engine(EngineEvent::Error {
        id: "t0".into(),
        message: "The broadcast is unreachable".into(),
    });
    assert_eq!(errors(&events), 1);
    assert!(!is_marked(&player, "t0"));
    assert_eq!(current_id(&player), "t1");
    assert!(!player.state().live);
}

// ----- plays, listening log, saved position -----

#[test]
fn a_broadcast_is_logged_as_listening_and_never_counted_as_a_play() {
    let (_dir, player, events, streams) = scripted_player(1);
    player.play_tracks(ids(1), 0, QueueContext::None);
    go_live(&player, &streams, "t0");
    live_started(&player, "t0");
    hear(&player, "t0", 40);
    // Its duration is 0, so by the numbers this was a «full» play.
    live_ended(&player, "t0", 40_000, true);
    assert!(played(&events).is_empty(), "{:?}", played(&events));
    assert_eq!(listened(&events), ["t0"]);
    assert_eq!(play_event_rows(&player), 1);
}

#[test]
fn leaving_a_broadcast_counts_no_play_not_even_when_its_end_arrives_late() {
    let (_dir, player, events, streams) = scripted_player(2);
    player.play_tracks(ids(2), 0, QueueContext::None);
    go_live(&player, &streams, "t0");
    live_started(&player, "t0");
    hear(&player, "t0", 40);
    player.next();
    // The engine reports the old play after the new track was taken up.
    live_ended(&player, "t0", 40_000, false);
    assert!(played(&events).is_empty(), "{:?}", played(&events));
    assert_eq!(listened(&events), ["t0"]);
}

#[test]
fn a_former_broadcast_that_plays_from_a_stream_file_counts_again() {
    let (_dir, player, events, streams) = scripted_player(1);
    player.play_tracks(ids(1), 0, QueueContext::None);
    go_live(&player, &streams, "t0");
    player.play_tracks(ids(1), 0, QueueContext::None);
    answer(&streams, "t0", fixture_file("t0"));
    live_ended(&player, "t0", 200_000, true);
    assert_eq!(played(&events), ["t0"]);
}

#[test]
fn a_former_broadcast_that_was_downloaded_counts_again() {
    let (dir, player, events, streams) = scripted_player(1);
    player.play_tracks(ids(1), 0, QueueContext::None);
    go_live(&player, &streams, "t0");
    add_file(&dir, &player, "t0");
    player.play_tracks(ids(1), 0, QueueContext::None);
    assert!(!player.state().live);
    live_ended(&player, "t0", 200_000, true);
    assert_eq!(played(&events), ["t0"]);
}

#[test]
fn a_broadcast_saves_and_hands_over_position_zero() {
    let (_dir, player, _events, streams) = scripted_player(1);
    player.play_tracks(ids(1), 0, QueueContext::None);
    go_live(&player, &streams, "t0");
    at(&player, "t0", 40_000);
    assert_eq!(player.state().position_ms, 40_000, "the time listened");
    player.lock().queue_dirty = true;
    player.save_snapshot(true);
    assert_eq!(saved_position(&player), 0);
    let snap: Snapshot = settings::get(&player.db, SNAPSHOT_KEY).unwrap().unwrap();
    assert_eq!(snap.position_ms, 0);
    assert_eq!(player.snapshot().0.position_ms, 0);
    assert_eq!(player.carry_status().0.position_ms, 0);
}

#[test]
fn a_restored_broadcast_waits_paused_at_zero_and_play_joins_it() {
    let (_dir, player, _events, streams) = scripted_player(2);
    mark_live(&player, "t0");
    player.play_tracks(ids(2), 0, QueueContext::None);
    let (mut snap, _) = player.snapshot();
    snap.position_ms = 90_000;
    player.restore_snapshot(snap, false);
    let st = player.state();
    assert_eq!(
        (st.live, st.position_ms, st.status),
        (true, 0, Status::Paused)
    );
    assert_eq!(opens_of(&streams, "t0"), 1);
    player.play();
    assert_eq!(opens_of(&streams, "t0"), 2);
}

#[test]
fn a_saved_position_is_dropped_when_the_track_turns_out_to_be_live() {
    let (_dir, player, _events, streams) = scripted_player(1);
    player.play_tracks(ids(1), 0, QueueContext::None);
    let (mut snap, _) = player.snapshot();
    snap.position_ms = 90_000;
    player.restore_snapshot(snap, true);
    assert_eq!(
        player.state().position_ms,
        90_000,
        "not known to be a broadcast yet"
    );
    go_live(&player, &streams, "t0");
    assert_eq!(player.state().position_ms, 0, "joined at the live edge");
}

#[test]
fn restoring_an_empty_queue_drops_the_live_state() {
    let (_dir, player, _events, _streams) = scripted_player(1);
    mark_live(&player, "t0");
    player.play_tracks(ids(1), 0, QueueContext::None);
    player.restore_snapshot(
        Snapshot {
            queue: Queue::new(),
            position_ms: 0,
            volume: 0.5,
            mix: None,
        },
        false,
    );
    assert!(!player.state().live);
}

// ----- the sleep timer -----

#[test]
fn end_of_track_is_refused_while_a_broadcast_plays() {
    let (_dir, player, _events, _streams) = scripted_player(1);
    mark_live(&player, "t0");
    player.play_tracks(ids(1), 0, QueueContext::None);
    let e = player.set_sleep(SleepRequest::EndOfTrack).unwrap_err();
    assert_eq!(e.kind, ErrorKind::Invalid);
    assert_eq!(player.sleep(), None);
    assert!(
        player
            .set_sleep(SleepRequest::After { minutes: 30 })
            .is_ok(),
        "minutes are fine"
    );
}

#[test]
fn an_armed_end_of_track_is_cancelled_when_a_broadcast_opens() {
    let (_dir, player, events, streams) = scripted_player(2);
    player.play_tracks(ids(2), 0, QueueContext::None);
    player.set_sleep(SleepRequest::EndOfTrack).unwrap();
    assert_eq!(opens_of(&streams, "t1"), 0);
    events.lock().unwrap().clear();
    go_live(&player, &streams, "t0");
    assert_eq!(player.sleep(), None);
    assert_eq!(player.state().sleep, None);
    assert_eq!(errors(&events), 1, "the owner is told");
    assert!(states(&events).iter().any(|s| s.live && s.sleep.is_none()));
    assert_eq!(
        opens_of(&streams, "t1"),
        1,
        "the successor the timer held back is lined up again"
    );
}

#[test]
fn a_time_timer_survives_a_broadcast_and_a_file_cancels_nothing() {
    let (_dir, player, events, streams) = scripted_player(1);
    player.play_tracks(ids(1), 0, QueueContext::None);
    let view = player
        .set_sleep(SleepRequest::After { minutes: 30 })
        .unwrap();
    go_live(&player, &streams, "t0");
    assert_eq!(player.sleep(), Some(view));
    assert_eq!(errors(&events), 0);

    let (_dir, player, events, streams) = scripted_player(1);
    player.play_tracks(ids(1), 0, QueueContext::None);
    player.set_sleep(SleepRequest::EndOfTrack).unwrap();
    answer(&streams, "t0", fixture_file("t0"));
    assert!(player.sleep().is_some());
    assert_eq!(errors(&events), 0);
}

// ----- successors -----

// In the successor tests the current track is a stream that never answers: nothing is in the
// engine, so no report of its own races with the ones fed by hand.

#[test]
fn a_live_successor_never_reaches_the_engine_and_is_opened_again_when_due() {
    let (_dir, player, events, streams) = scripted_player(2);
    player.play_tracks(ids(2), 0, QueueContext::None);
    started(&player, "t0");
    answer_live(&streams, "t1", &quiet());
    assert_eq!(player.lock().pending_next, None);
    assert_eq!(player.lock().next_request, None);
    assert!(
        !player.state().live,
        "the current track is not the broadcast"
    );

    live_ended(&player, "t0", 200_000, true);
    assert_eq!(current_id(&player), "t1");
    assert_eq!(opens_of(&streams, "t1"), 2);
    go_live(&player, &streams, "t1");
    assert!(player.state().live);
    assert_eq!(errors(&events), 0);
}

#[test]
fn a_provider_that_refuses_a_live_successor_is_asked_again_when_it_is_due() {
    let (_dir, player, events, streams) = scripted_player(2);
    player.play_tracks(ids(2), 0, QueueContext::None);
    started(&player, "t0");
    streams.fail("t1", OpenError::from("a broadcast is not opened ahead"));
    assert_eq!(errors(&events), 0);
    assert!(!is_marked(&player, "t1"));
    live_ended(&player, "t0", 200_000, true);
    assert_eq!(current_id(&player), "t1");
    assert_eq!(opens_of(&streams, "t1"), 2);
}

#[test]
fn a_successor_lined_up_before_does_not_play_in_place_of_a_broadcast() {
    let (dir, player, _events, streams) = scripted_player(3);
    add_file(&dir, &player, "t1");
    player.play_tracks(ids(3), 0, QueueContext::None);
    started(&player, "t0");
    assert_eq!(player.lock().pending_next, Some(tid("t1")));
    // The owner takes the file out: the broadcast t2 is what follows now.
    let t1 = uid_of(&player, "t1");
    player.edit_queue(|q| q.remove(t1));
    assert_eq!(player.lock().pending_next, None);
    answer_live(&streams, "t2", &quiet());
    live_ended(&player, "t0", 200_000, true);
    assert_eq!(current_id(&player), "t2");
    assert_eq!(opens_of(&streams, "t2"), 2);
}

#[test]
fn a_track_after_a_broadcast_starts_as_a_finite_one() {
    let (dir, player, events, streams) = scripted_player(2);
    add_file(&dir, &player, "t1");
    player.play_tracks(ids(2), 0, QueueContext::None);
    go_live(&player, &streams, "t0");
    live_started(&player, "t0");
    assert_eq!(
        player.lock().pending_next,
        Some(tid("t1")),
        "what follows a broadcast is lined up"
    );
    live_ended(&player, "t0", 40_000, true);
    // The gapless successor becomes audible.
    started(&player, "t1");
    let st = player.state();
    assert_eq!(
        (st.track_id, st.live, st.duration_ms),
        (Some(tid("t1")), false, 200_000)
    );
    live_ended(&player, "t1", 200_000, true);
    assert_eq!(played(&events), ["t1"]);
}

#[test]
fn repeat_one_on_a_broadcast_that_ends_opens_it_again() {
    let (_dir, player, _events, streams) = scripted_player(1);
    player.set_repeat(Repeat::One);
    player.play_tracks(ids(1), 0, QueueContext::None);
    go_live(&player, &streams, "t0");
    live_started(&player, "t0");
    // Lining up the «next» play asks for the same broadcast; its live answer is dropped.
    answer_live(&streams, "t0", &quiet());
    assert_eq!(player.lock().pending_next, None);
    let before = opens_of(&streams, "t0");
    let seq = player.lock().load_seq;
    live_ended(&player, "t0", 40_000, true);
    assert!(
        player.lock().load_seq > seq,
        "loaded again, not replayed by the engine"
    );
    assert!(opens_of(&streams, "t0") > before);
}

#[test]
fn next_from_a_broadcast_still_blends_briefly_when_crossfade_is_on() {
    for (crossfade, held) in [(5_000, 1), (0, 0)] {
        let (dir, player, _events, streams) = scripted_player(2);
        add_file(&dir, &player, "t1");
        player.set_crossfade(crossfade);
        player.play_tracks(ids(2), 0, QueueContext::None);
        let buffer = buffered();
        answer_live(&streams, "t0", &buffer);
        wait_until("the engine to open the broadcast", || {
            buffer.readers() == 1 && player.state().status == Status::Playing
        });
        player.next();
        settle();
        assert_eq!(current_id(&player), "t1");
        assert_eq!(buffer.readers(), held, "crossfade {crossfade} ms");
    }
}

// ----- autoplay -----

#[test]
fn autoplay_is_not_due_when_the_last_item_is_marked_live() {
    for (marked, asked) in [(true, 0), (false, 1)] {
        let (_dir, player, events, _streams) = scripted_player(2);
        if marked {
            mark_live(&player, "t1");
        }
        player.set_autoplay(true);
        player.play_tracks(ids(2), 0, QueueContext::None);
        started(&player, "t0");
        assert_eq!(
            count(&events, |e| matches!(e, PlayerEvent::AutoplayDue(_))),
            asked,
            "marked: {marked}"
        );
    }
}

#[test]
fn autoplay_is_not_due_when_the_last_item_opened_live_before_it_was_marked() {
    let (_dir, player, events, streams) = scripted_player(1);
    player.set_autoplay(true);
    player.play_tracks(ids(1), 0, QueueContext::None);
    go_live(&player, &streams, "t0");
    live_started(&player, "t0");
    assert_eq!(
        count(&events, |e| matches!(e, PlayerEvent::AutoplayDue(_))),
        0
    );
}

// ----- the queue panel -----

#[test]
fn queue_entries_carry_the_live_mark() {
    let (_dir, player, _events, _streams) = scripted_player(3);
    mark_live(&player, "t1");
    player.play_tracks(ids(3), 0, QueueContext::None);
    let marks: Vec<bool> = player.queue_view().items.iter().map(|e| e.live).collect();
    assert_eq!(marks, [false, true, false]);
}
