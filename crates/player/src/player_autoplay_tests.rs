// Autoplay after the queue ends (spec 013): the player's side. Included at the end of the
// `tests` module of `player.rs`, so it shares its fixtures (`stream_player`, `started`, ...).
// Remote tracks and a stream provider that never answers: nothing reaches the engine or a
// device, engine events are fed by hand.

fn ap_ctx() -> QueueContext {
    QueueContext::Album(mixtape_core::AlbumId::from("MPREx"))
}

/// Tracks `t0..t11` in the library, autoplay on, nothing queued.
fn ap_player() -> (tempfile::TempDir, Arc<Player>, Events, Arc<Silent>) {
    let (dir, player, events, streams) = stream_player(12);
    player.set_autoplay(true);
    (dir, player, events, streams)
}

/// Starts the album `t0..t{n-1}` and the engine reports its first track playing.
fn ap_album(player: &Player, n: usize) {
    let ids: Vec<TrackId> = (0..n).map(|i| tid(&format!("t{i}"))).collect();
    player.play_tracks(ids, 0, ap_ctx());
    started(player, "t0");
}

/// The owner skips to the next track and it starts.
fn ap_go(player: &Player) {
    player.next();
    let id = player.lock().queue.current().unwrap().track_id.clone();
    started(player, id.as_str());
}

/// A radio page of `tracks`, continuing.
fn ap_page(tracks: &[&str]) -> MixPage {
    MixPage {
        tracks: tids(tracks),
        chips: vec![
            crate::mix::MixChip { id: "all".into(), title: "all".into(), playlist_id: Some("RDall".into()), params: None, selected: true },
            crate::mix::MixChip { id: "familiar".into(), title: "familiar".into(), playlist_id: Some("RDfam".into()), params: None, selected: false },
        ],
        continuation: Some("c1".into()),
        playlist_id: Some("RDx".into()),
        more_feeds: Vec::new(),
    }
}

fn ap_due(events: &Events) -> Vec<AutoplayRequest> {
    events
        .lock()
        .unwrap()
        .iter()
        .filter_map(|e| match e {
            PlayerEvent::AutoplayDue(r) => Some(r.clone()),
            _ => None,
        })
        .collect()
}

fn ap_errors(events: &Events) -> usize {
    count(events, |e| matches!(e, PlayerEvent::Error(_)))
}

fn ap_ids(player: &Player) -> Vec<String> {
    player.queued_ids().iter().map(|t| t.as_str().to_owned()).collect()
}

fn ap_names(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| (*s).to_owned()).collect()
}

fn ap_current(player: &Player) -> String {
    player.lock().queue.current().unwrap().track_id.as_str().to_owned()
}

fn ap_phase(player: &Player) -> Phase {
    player.lock().autoplay.phase().clone()
}

fn ap_generation(player: &Player) -> u64 {
    player.lock().autoplay.generation()
}

fn ap_ended(player: &Player, id: &str) {
    player.on_engine(EngineEvent::Ended { id: id.into(), played_ms: 200_000, completed: true });
}

/// The album `t0..t4` playing on its last track, the request out; returns its generation.
fn ap_at_the_end() -> (tempfile::TempDir, Arc<Player>, Events, Arc<Silent>, u64) {
    let (dir, player, events, streams) = ap_player();
    ap_album(&player, 5);
    for _ in 0..4 {
        ap_go(&player);
    }
    let token = ap_due(&events)[0].generation;
    (dir, player, events, streams, token)
}

// ----- when it is asked -----

#[test]
fn a_five_track_album_asks_once_at_the_second_to_last_track() {
    let (_dir, player, events, _streams) = ap_player();
    ap_album(&player, 5);
    for _ in 0..2 {
        ap_go(&player);
    }
    assert!(ap_due(&events).is_empty(), "three tracks to go: not yet");
    ap_go(&player); // t3 starts: one track left
    let due = ap_due(&events);
    assert_eq!(due, vec![AutoplayRequest { seed: tid("t4"), generation: ap_generation(&player) }]);
    ap_go(&player); // t4 starts
    assert_eq!(ap_due(&events).len(), 1, "not again on the last track");
}

#[test]
fn repeat_all_and_repeat_one_ask_for_nothing() {
    for repeat in [Repeat::All, Repeat::One] {
        let (_dir, player, events, _streams) = ap_player();
        player.set_repeat(repeat);
        ap_album(&player, 5);
        for _ in 0..4 {
            ap_go(&player);
        }
        assert_eq!(ap_current(&player), "t4");
        assert!(ap_due(&events).is_empty(), "{repeat:?}");
        // Back to off while the last track plays: due at once.
        player.set_repeat(Repeat::Off);
        let due = ap_due(&events);
        assert_eq!(due.len(), 1, "{repeat:?}");
        assert_eq!(due[0].seed, tid("t4"));
    }
}

#[test]
fn repeat_one_ending_replays_the_track_and_asks_for_nothing() {
    let (_dir, player, events, _streams) = ap_player();
    player.set_repeat(Repeat::One);
    ap_album(&player, 2);
    ap_go(&player);
    ap_ended(&player, "t1");
    assert!(ap_due(&events).is_empty());
    assert_eq!(ap_current(&player), "t1", "the same track again");
}

#[test]
fn an_album_of_one_track_asks_when_it_starts() {
    let (_dir, player, events, _streams) = ap_player();
    player.play_tracks(tids(&["t0"]), 0, ap_ctx());
    assert!(ap_due(&events).is_empty(), "nothing plays yet");
    started(&player, "t0");
    let due = ap_due(&events);
    assert_eq!(due.len(), 1);
    assert_eq!(due[0].seed, tid("t0"));
}

#[test]
fn a_single_unplayable_track_asks_nothing_and_stops() {
    // No stream provider and no audio on disk: the track cannot be loaded at all.
    let (_dir, player, events) = library_player(0);
    player.set_autoplay(true);
    player.play_tracks(tids(&["ghost"]), 0, ap_ctx());
    assert!(ap_due(&events).is_empty());
    assert_eq!(player.state().status, Status::Idle);
    assert_eq!(ap_phase(&player), Phase::Idle);
}

#[test]
fn it_is_off_until_the_host_turns_it_on() {
    let (_dir, player, events, _streams) = stream_player(12);
    ap_album(&player, 5);
    for _ in 0..4 {
        ap_go(&player);
    }
    assert!(ap_due(&events).is_empty());
    // Turned on near the end: asked at once.
    player.set_autoplay(true);
    assert_eq!(ap_due(&events).len(), 1);
}

#[test]
fn turned_off_in_the_settings_nothing_is_asked() {
    let (_dir, player, events, _streams) = ap_player();
    player.set_autoplay(false);
    ap_album(&player, 3);
    ap_go(&player);
    ap_go(&player);
    assert!(ap_due(&events).is_empty());
    ap_ended(&player, "t2");
    assert_eq!(player.state().status, Status::Idle, "ends as today");
}

#[test]
fn a_double_trigger_is_one_request() {
    let (_dir, player, events, _streams) = ap_player();
    ap_album(&player, 5);
    for _ in 0..3 {
        ap_go(&player);
    }
    // The same track starts again, the queue is edited, repeat is toggled while loading.
    started(&player, "t3");
    player.edit_queue(|_| {});
    player.set_repeat(Repeat::All);
    player.set_repeat(Repeat::Off);
    player.set_autoplay(true);
    player.play();
    assert_eq!(ap_due(&events).len(), 1);
}

#[test]
fn editing_the_queue_near_the_end_recomputes_when_it_is_due() {
    let (_dir, player, events, _streams) = ap_player();
    ap_album(&player, 5);
    ap_go(&player);
    ap_go(&player); // t2: two to go
    assert!(ap_due(&events).is_empty());
    let last = player.lock().queue.items().last().unwrap().uid;
    player.edit_queue(|q| {
        q.remove(last);
    });
    let due = ap_due(&events);
    assert_eq!(due.len(), 1, "t3 is the last now");
    assert_eq!(due[0].seed, tid("t3"));
}

#[test]
fn queued_tracks_added_before_the_end_move_the_request_later() {
    let (_dir, player, events, _streams) = ap_player();
    ap_album(&player, 5);
    ap_go(&player);
    ap_go(&player); // t2
    // «Add to queue» goes before the rest of the album: t8, t9, then t3, t4.
    player.edit_queue(|q| q.add_to_queue(tids(&["t8", "t9"])));
    ap_go(&player); // t8: three to go
    ap_go(&player); // t9: two to go
    assert!(ap_due(&events).is_empty());
    ap_go(&player); // t3: one to go
    let due = ap_due(&events);
    assert_eq!(due.len(), 1);
    assert_eq!(due[0].seed, tid("t4"));
}

#[test]
fn a_restored_paused_queue_on_its_last_track_asks_only_after_play() {
    let (_dir, player, events, _streams) = ap_player();
    let mut queue = Queue::new();
    queue.set(tids(&["t0", "t1", "t2"]), 2, ap_ctx());
    player.restore_snapshot(Snapshot { queue, position_ms: 0, volume: 0.5, mix: None }, false);
    assert!(ap_due(&events).is_empty());
    assert_eq!(player.state().status, Status::Paused);
    player.play();
    let due = ap_due(&events);
    assert_eq!(due.len(), 1);
    assert_eq!(due[0].seed, tid("t2"));
}

#[test]
fn shuffle_asks_with_the_track_that_plays_last() {
    let (_dir, player, events, _streams) = ap_player();
    ap_album(&player, 5);
    player.set_shuffle(true);
    for _ in 0..3 {
        ap_go(&player);
    }
    let due = ap_due(&events);
    assert_eq!(due.len(), 1);
    let last = player.queued_ids().last().cloned().unwrap();
    assert_eq!(due[0].seed, last, "the last in play order");
    assert_eq!(player.remaining(), 1);
}

#[test]
fn turning_shuffle_on_near_the_end_moves_the_seed_with_the_last_track() {
    let (_dir, player, events, _streams) = ap_player();
    ap_album(&player, 5);
    for _ in 0..3 {
        ap_go(&player);
    }
    assert_eq!(ap_due(&events).len(), 1, "t4 is the seed so far");
    // Nothing to shuffle when one item is left: the request stands.
    player.set_shuffle(true);
    assert_eq!(ap_due(&events).len(), 1);
}

// ----- queues that never end are left alone -----

#[test]
fn mix_queues_never_ask() {
    let (_dir, player, events, _streams) = ap_player();
    player.start_mix(tid("t0"), ap_page(&["t1", "t2"]));
    started(&player, "t0");
    ap_go(&player);
    ap_go(&player); // the last track of the first page
    assert!(ap_due(&events).is_empty());
    // A blend's seeds queue (a Mix context without a session yet) is no album either.
    player.play_seeds(tids(&["t5", "t6"]));
    started(&player, "t5");
    ap_go(&player);
    assert!(ap_due(&events).is_empty());
}

#[test]
fn a_running_mix_session_in_an_album_context_never_asks() {
    let (_dir, player, events, _streams) = ap_player();
    let (session, _) = MixSession::start(tid("t0"), ap_page(&["t1"]));
    let mut queue = Queue::new();
    queue.set(tids(&["t0", "t1", "t2"]), 0, ap_ctx());
    player.restore_snapshot(Snapshot { queue, position_ms: 0, volume: 0.5, mix: Some(session) }, true);
    started(&player, "t0");
    ap_go(&player);
    assert_eq!(player.remaining(), 1);
    assert!(ap_due(&events).is_empty());
}

#[test]
fn preview_mode_never_asks() {
    let (_dir, player, events, _streams) = ap_player();
    ap_album(&player, 5);
    player.preview(tid("t9"), 0, 30_000);
    started(&player, "t9");
    // Everything that would make it due, while the fragment plays.
    let tail: Vec<u64> = player.lock().queue.items()[2..].iter().map(|i| i.uid).collect();
    player.edit_queue(|q| {
        for uid in &tail {
            q.remove(*uid);
        }
    });
    player.set_repeat(Repeat::All);
    player.set_repeat(Repeat::Off);
    player.set_autoplay(true);
    player.play();
    assert!(player.is_previewing());
    assert!(ap_due(&events).is_empty(), "{:?}", ap_due(&events));
    // The fragment ended: the queue comes back paused, and nobody listens to it yet.
    player.end_preview(EndPreview::Restore);
    assert!(ap_due(&events).is_empty());
}

// ----- the answer -----

#[test]
fn the_page_is_appended_as_mix_items_after_the_album_and_the_first_is_lined_up() {
    let (_dir, player, events, _streams, token) = ap_at_the_end_early();
    // Accepted while t3 plays; the page repeats a queued track and the seed.
    player.autoplay_accept(token, ap_page(&["t4", "t0", "t5", "t6", "t7"]));
    assert_eq!(ap_ids(&player), ap_names(&["t0", "t1", "t2", "t3", "t4", "t5", "t6", "t7"]));
    let o = origins(&player);
    assert_eq!(o[..5], [Origin::Context; 5]);
    assert_eq!(o[5..], [Origin::Mix; 3]);
    let view = player.queue_view();
    assert_eq!(view.context, ap_ctx(), "still the album");
    assert_eq!(view.autoplay_seed, Some(tid("t4")));
    assert!(view.chips.is_some(), "the mix part has chips");
    assert_eq!(player.remaining(), 4);
    assert_eq!(ap_phase(&player), Phase::Active);
    assert_eq!(player.mix().unwrap().seed, tid("t4"));
    // t4 starts: the first mix track is lined up behind it.
    ap_go(&player);
    assert_eq!(player.lock().next_request, Some(tid("t5")));
    assert_eq!(ap_due(&events).len(), 1);
}

/// The album `t0..t4` with t3 playing: the request is out, the last track not started.
fn ap_at_the_end_early() -> (tempfile::TempDir, Arc<Player>, Events, Arc<Silent>, u64) {
    let (dir, player, events, streams) = ap_player();
    ap_album(&player, 5);
    for _ in 0..3 {
        ap_go(&player);
    }
    let token = ap_due(&events)[0].generation;
    (dir, player, events, streams, token)
}

#[test]
fn queue_view_has_no_autoplay_seed_key_unless_autoplay_runs() {
    let (_dir, player, _events, _streams, token) = ap_at_the_end_early();
    let json = serde_json::to_value(player.queue_view()).unwrap();
    assert!(json.get("autoplaySeed").is_none(), "{json}");
    player.autoplay_accept(token, ap_page(&["t5"]));
    let json = serde_json::to_value(player.queue_view()).unwrap();
    assert_eq!(json["autoplaySeed"], "t4");
    // A mix of its own has no autoplay seed: the header logic of a mix applies.
    player.start_mix(tid("t0"), ap_page(&["t1"]));
    let json = serde_json::to_value(player.queue_view()).unwrap();
    assert!(json.get("autoplaySeed").is_none(), "{json}");
}

#[test]
fn a_page_after_the_last_track_ended_starts_the_mix_from_loading_never_idle() {
    let (_dir, player, events, streams, token) = ap_at_the_end();
    events.lock().unwrap().clear();
    ap_ended(&player, "t4");
    assert_eq!(player.state().status, Status::Loading, "waits for the radio");
    assert_eq!(ap_current(&player), "t4");
    player.autoplay_accept(token, ap_page(&["t5", "t6"]));
    assert_eq!(ap_current(&player), "t5", "the first new track is current");
    assert_eq!(streams.opened.lock().unwrap().last().map(String::as_str), Some("t5"));
    assert_eq!(player.state().status, Status::Loading);
    started(&player, "t5");
    assert_eq!(player.state().status, Status::Playing);
    let seen: Vec<Status> = states(&events).iter().map(|s| s.status).collect();
    assert!(!seen.contains(&Status::Idle), "{seen:?}");
    assert_eq!(ap_errors(&events), 0);
    // The mix goes on like any mix.
    assert_eq!(ap_phase(&player), Phase::Active);
    assert_eq!(ap_due(&events).len(), 0, "one request in all");
}

#[test]
fn paused_while_waiting_the_first_mix_track_is_current_and_loaded_paused() {
    let (_dir, player, _events, streams, token) = ap_at_the_end();
    ap_ended(&player, "t4");
    player.pause();
    assert_eq!(player.state().status, Status::Paused);
    player.autoplay_accept(token, ap_page(&["t5", "t6"]));
    assert_eq!(ap_current(&player), "t5");
    assert_eq!(player.state().status, Status::Paused, "nothing plays until Play");
    assert_eq!(player.state().track_id, Some(tid("t5")));
    assert!(!streams.opened.lock().unwrap().contains(&"t5".to_owned()), "no stream opened for a paused load");
    assert!(player.lock().deferred.is_some(), "loaded on the first Play");
}

#[test]
fn a_failure_while_waiting_ends_idle_with_the_queue_unchanged_and_no_error() {
    let (_dir, player, events, _streams, token) = ap_at_the_end();
    let before = ap_ids(&player);
    ap_ended(&player, "t4");
    assert_eq!(player.state().status, Status::Loading);
    player.autoplay_failed(token, false);
    assert_eq!(player.state().status, Status::Idle);
    assert_eq!(ap_ids(&player), before);
    assert_eq!(ap_errors(&events), 0, "not a playback error");
    assert_eq!(ap_phase(&player), Phase::Failed { retry: false });
}

#[test]
fn a_failure_before_the_end_leaves_playback_alone_and_the_album_ends_as_today() {
    let (_dir, player, events, _streams, token) = ap_at_the_end();
    player.autoplay_failed(token, false);
    assert_eq!(player.state().status, Status::Playing);
    assert_eq!(ap_errors(&events), 0);
    ap_ended(&player, "t4");
    assert_eq!(player.state().status, Status::Idle);
    assert_eq!(player.state().position_ms, 0);
}

#[test]
fn a_network_failure_is_retried_once_when_the_network_returns() {
    let (_dir, player, events, _streams, token) = ap_at_the_end();
    player.autoplay_failed(token, true);
    assert_eq!(ap_due(&events).len(), 1, "nothing yet");
    player.autoplay_retry();
    let due = ap_due(&events);
    assert_eq!(due.len(), 2);
    assert_eq!(due[1], due[0], "the same request again");
    player.autoplay_failed(token, true);
    player.autoplay_retry();
    assert_eq!(ap_due(&events).len(), 2, "only one retry per queue");
}

#[test]
fn a_retry_with_the_album_over_does_nothing() {
    let (_dir, player, events, _streams, token) = ap_at_the_end();
    ap_ended(&player, "t4");
    player.autoplay_failed(token, true); // Idle now
    player.autoplay_retry();
    assert_eq!(ap_due(&events).len(), 1);
}

#[test]
fn a_stale_failure_is_ignored() {
    let (_dir, player, _events, _streams, token) = ap_at_the_end();
    player.autoplay_failed(token + 1, true);
    assert_eq!(ap_phase(&player), Phase::Loading { seed: tid("t4") });
}

#[test]
fn a_page_of_only_queued_tracks_appends_nothing_and_fails_quietly() {
    let (_dir, player, events, _streams, token) = ap_at_the_end();
    let before = ap_ids(&player);
    player.autoplay_accept(token, ap_page(&["t0", "t4", "t2"]));
    assert_eq!(ap_ids(&player), before);
    assert_eq!(ap_phase(&player), Phase::Failed { retry: false });
    assert!(player.mix().is_none());
    assert_eq!(ap_errors(&events), 0);
    ap_ended(&player, "t4");
    assert_eq!(player.state().status, Status::Idle);
}

#[test]
fn an_empty_page_while_waiting_goes_idle() {
    let (_dir, player, _events, _streams, token) = ap_at_the_end();
    ap_ended(&player, "t4");
    player.autoplay_accept(token, ap_page(&["t1"]));
    assert_eq!(player.state().status, Status::Idle);
    assert_eq!(ap_current(&player), "t4");
}

#[test]
fn a_late_page_for_an_older_queue_is_dropped() {
    let (_dir, player, _events, _streams, token) = ap_at_the_end_early();
    player.play_tracks(tids(&["t8", "t9"]), 0, ap_ctx());
    player.autoplay_accept(token, ap_page(&["t5", "t6"]));
    assert_eq!(ap_ids(&player), ap_names(&["t8", "t9"]));
    assert!(player.mix().is_none());
    // The new queue asks for itself.
    assert_eq!(ap_phase(&player), Phase::Idle);
}

#[test]
fn a_new_mix_or_restore_also_drops_the_late_page() {
    let (_dir, player, _events, _streams, token) = ap_at_the_end_early();
    player.start_mix(tid("t1"), ap_page(&["t2"]));
    player.autoplay_accept(token, ap_page(&["t5", "t6"]));
    assert_eq!(ap_ids(&player), ap_names(&["t1", "t2"]));

    let (_dir, player, _events, _streams, token) = ap_at_the_end_early();
    let mut queue = Queue::new();
    queue.set(tids(&["t8", "t9"]), 0, ap_ctx());
    player.restore_snapshot(Snapshot { queue, position_ms: 0, volume: 0.5, mix: None }, false);
    player.autoplay_accept(token, ap_page(&["t5"]));
    assert_eq!(ap_ids(&player), ap_names(&["t8", "t9"]));
}

#[test]
fn a_blend_start_drops_the_late_page() {
    let (_dir, player, _events, _streams, token) = ap_at_the_end_early();
    player.start_blend(tids(&["t1", "t2"]), blend_page(&["t6"], &["t2"]));
    let before = ap_ids(&player);
    player.autoplay_accept(token, ap_page(&["t7"]));
    assert_eq!(ap_ids(&player), before);
}

#[test]
fn next_on_the_last_track_while_loading_does_nothing() {
    let (_dir, player, events, _streams, _gen) = ap_at_the_end();
    events.lock().unwrap().clear();
    player.next();
    assert_eq!(ap_current(&player), "t4");
    assert_eq!(player.state().status, Status::Playing);
    assert_eq!(count(&events, |e| matches!(e, PlayerEvent::QueueChanged)), 0);
    // While it waits at the end, too.
    ap_ended(&player, "t4");
    player.next();
    assert_eq!(ap_current(&player), "t4");
    assert_eq!(player.state().status, Status::Loading);
}

#[test]
fn next_moves_into_the_mix_once_it_is_appended() {
    let (_dir, player, _events, _streams, token) = ap_at_the_end();
    player.autoplay_accept(token, ap_page(&["t5", "t6"]));
    player.next();
    assert_eq!(ap_current(&player), "t5");
}

#[test]
fn the_owner_jumping_away_while_waiting_cancels_the_wait() {
    let (_dir, player, _events, _streams, token) = ap_at_the_end();
    ap_ended(&player, "t4");
    let uid = player.lock().queue.items()[2].uid;
    player.jump(uid);
    started(&player, "t2");
    player.autoplay_accept(token, ap_page(&["t5", "t6"]));
    assert_eq!(ap_current(&player), "t2", "the page only appends");
    assert_eq!(ap_ids(&player), ap_names(&["t0", "t1", "t2", "t3", "t4", "t5", "t6"]));
}

#[test]
fn play_next_near_the_end_goes_before_the_mix() {
    let (_dir, player, _events, _streams, token) = ap_at_the_end_early();
    player.autoplay_accept(token, ap_page(&["t5", "t6"]));
    player.edit_queue(|q| q.play_next(tids(&["t9"])));
    assert_eq!(ap_ids(&player), ap_names(&["t0", "t1", "t2", "t3", "t9", "t4", "t5", "t6"]));
    assert_eq!(player.lock().queue.items()[4].origin, Origin::User);
}

// ----- the last track cannot play -----

#[test]
fn a_last_track_that_fails_in_the_engine_moves_into_the_appended_mix() {
    let (_dir, player, _events, _streams, token) = ap_at_the_end();
    player.autoplay_accept(token, ap_page(&["t5", "t6"]));
    player.on_engine(EngineEvent::Error { id: "t4".into(), message: "gone".into() });
    assert_eq!(ap_current(&player), "t5");
}

#[test]
fn a_last_track_that_fails_in_the_engine_waits_while_the_radio_loads() {
    let (_dir, player, events, _streams, token) = ap_at_the_end();
    player.on_engine(EngineEvent::Error { id: "t4".into(), message: "gone".into() });
    assert_eq!(player.state().status, Status::Loading, "waits");
    assert_eq!(ap_current(&player), "t4");
    // Its own failure is told once; the waiting adds nothing.
    assert_eq!(ap_errors(&events), 1);
    player.autoplay_accept(token, ap_page(&["t5"]));
    assert_eq!(ap_current(&player), "t5");
}

#[test]
fn a_last_track_that_fails_in_the_engine_ends_idle_when_autoplay_failed() {
    let (_dir, player, _events, _streams, token) = ap_at_the_end();
    player.autoplay_failed(token, false);
    player.on_engine(EngineEvent::Error { id: "t4".into(), message: "gone".into() });
    assert_eq!(player.state().status, Status::Idle);
}

#[test]
fn too_many_failures_in_a_row_stop_without_waiting() {
    let (_dir, player, _events, _streams, _gen) = ap_at_the_end();
    player.lock().skips = MAX_SKIPS;
    player.on_engine(EngineEvent::Error { id: "t4".into(), message: "gone".into() });
    assert_eq!(player.state().status, Status::Idle, "the skip limit wins over the wait");
}

#[test]
fn an_unplayable_last_track_waits_for_the_radio_then_plays_the_mix() {
    // `ghost` has no audio and there is no stream provider: it cannot be loaded.
    let (_dir, player, events) = library_player(2);
    player.set_autoplay(true);
    player.lock().queue.set(tids(&["t0", "ghost"]), 0, ap_ctx());
    set_status(&player, Status::Playing);
    started(&player, "t0");
    let due = ap_due(&events);
    assert_eq!(due.len(), 1);
    assert_eq!(due[0].seed, tid("ghost"));
    // t0 ends; the unplayable last track is tried and the player waits for the page.
    ap_ended(&player, "t0");
    assert_eq!(player.state().status, Status::Loading);
    assert_eq!(ap_current(&player), "ghost");
    player.autoplay_accept(due[0].generation, ap_page(&["t1"]));
    assert_eq!(ap_current(&player), "t1");
}

#[test]
fn an_unplayable_last_track_with_a_failed_autoplay_ends_idle() {
    let (_dir, player, events) = library_player(2);
    player.set_autoplay(true);
    player.lock().queue.set(tids(&["t0", "ghost"]), 0, ap_ctx());
    set_status(&player, Status::Playing);
    started(&player, "t0");
    let due = ap_due(&events);
    player.autoplay_failed(due[0].generation, false);
    ap_ended(&player, "t0");
    assert_eq!(player.state().status, Status::Idle);
}

#[test]
fn an_unplayable_last_track_after_the_page_moves_into_the_mix() {
    let (_dir, player, events) = library_player(2);
    player.set_autoplay(true);
    player.lock().queue.set(tids(&["t0", "ghost"]), 0, ap_ctx());
    set_status(&player, Status::Playing);
    started(&player, "t0");
    let due = ap_due(&events);
    player.autoplay_accept(due[0].generation, ap_page(&["t1"]));
    ap_ended(&player, "t0");
    assert_eq!(ap_current(&player), "t1", "the usual error skip leads into the mix");
}

#[test]
fn a_waiting_player_whose_autoplay_fails_ends_idle() {
    let (_dir, player, events) = library_player(1);
    player.set_autoplay(true);
    player.lock().queue.set(tids(&["t0", "ghost"]), 0, ap_ctx());
    set_status(&player, Status::Playing);
    started(&player, "t0");
    let due = ap_due(&events);
    ap_ended(&player, "t0");
    assert_eq!(player.state().status, Status::Loading);
    player.autoplay_failed(due[0].generation, true);
    assert_eq!(player.state().status, Status::Idle);
}

// ----- the owner's rules -----

#[test]
fn removing_every_upcoming_mix_item_while_an_album_track_plays_dismisses_autoplay() {
    let (_dir, player, events, _streams, token) = ap_at_the_end_early();
    player.autoplay_accept(token, ap_page(&["t5", "t6"]));
    let mix_uids: Vec<u64> = player.lock().queue.items().iter().filter(|i| i.origin == Origin::Mix).map(|i| i.uid).collect();
    player.edit_queue(|q| {
        for uid in &mix_uids {
            q.remove(*uid);
        }
    });
    assert!(player.mix().is_none(), "the session stops feeding");
    assert_eq!(ap_phase(&player), Phase::Dismissed);
    ap_go(&player); // t4
    ap_ended(&player, "t4");
    assert_eq!(player.state().status, Status::Idle);
    assert_eq!(ap_due(&events).len(), 1, "no new request");
}

#[test]
fn removing_the_upcoming_mix_items_while_a_mix_item_plays_keeps_the_session() {
    let (_dir, player, _events, _streams, token) = ap_at_the_end();
    player.autoplay_accept(token, ap_page(&["t5", "t6"]));
    ap_go(&player); // t5, a mix item
    let uid = player.lock().queue.items()[6].uid;
    player.edit_queue(|q| {
        q.remove(uid);
    });
    assert!(player.mix().is_some());
    assert_eq!(ap_phase(&player), Phase::Active);
}

#[test]
fn clear_dismisses_autoplay_while_an_album_track_plays_and_drops_the_page() {
    let (_dir, player, events, _streams, token) = ap_at_the_end_early();
    player.autoplay_dismiss();
    assert_eq!(ap_phase(&player), Phase::Dismissed);
    player.autoplay_accept(token, ap_page(&["t5", "t6"]));
    assert_eq!(ap_ids(&player), ap_names(&["t0", "t1", "t2", "t3", "t4"]), "the late page is dropped");
    assert!(player.mix().is_none());
    ap_go(&player);
    assert_eq!(ap_due(&events).len(), 1);
}

#[test]
fn clear_after_the_page_arrived_drops_the_session() {
    let (_dir, player, _events, _streams, token) = ap_at_the_end_early();
    player.autoplay_accept(token, ap_page(&["t5", "t6"]));
    player.autoplay_dismiss();
    assert!(player.mix().is_none());
    assert_eq!(ap_phase(&player), Phase::Dismissed);
}

#[test]
fn clear_while_a_mix_item_plays_keeps_the_mix_feeding() {
    let (_dir, player, _events, _streams, token) = ap_at_the_end();
    player.autoplay_accept(token, ap_page(&["t5", "t6"]));
    ap_go(&player);
    player.autoplay_dismiss();
    assert!(player.mix().is_some());
    assert_eq!(ap_phase(&player), Phase::Active);
}

#[test]
fn clear_while_waiting_at_the_end_goes_idle_and_drops_the_page() {
    let (_dir, player, _events, _streams, token) = ap_at_the_end();
    ap_ended(&player, "t4");
    assert_eq!(player.state().status, Status::Loading);
    player.autoplay_dismiss();
    assert_eq!(player.state().status, Status::Idle);
    player.autoplay_accept(token, ap_page(&["t5"]));
    assert_eq!(ap_ids(&player), ap_names(&["t0", "t1", "t2", "t3", "t4"]));
}

#[test]
fn sleep_until_end_of_track_on_the_last_track_does_not_start_the_mix() {
    let (_dir, player, _events, _streams, token) = ap_at_the_end();
    player.set_sleep(SleepRequest::EndOfTrack).unwrap();
    ap_ended(&player, "t4");
    assert_eq!(player.state().status, Status::Idle, "stopped, not waiting");
    player.autoplay_accept(token, ap_page(&["t5", "t6"]));
    assert_eq!(player.state().status, Status::Idle);
    assert_eq!(ap_current(&player), "t4", "the page only appends");
    assert_eq!(ap_ids(&player).len(), 7);
}

#[test]
fn a_chip_switch_after_autoplay_replaces_only_the_mix_part_and_brings_no_album_track() {
    let (_dir, player, _events, _streams, token) = ap_at_the_end_early();
    player.autoplay_accept(token, ap_page(&["t5", "t6"]));
    let (seed, chip, chip_gen) = player.mix_select_chip("familiar").unwrap();
    assert_eq!(seed, tid("t4"));
    assert_eq!(chip.id, "familiar");
    // The chip's page offers album tracks ahead (t4) and behind (t0) next to new ones.
    player.mix_accept_chip(chip_gen, ap_page(&["t4", "t0", "t7", "t8"]));
    assert_eq!(ap_ids(&player), ap_names(&["t0", "t1", "t2", "t3", "t4", "t7", "t8"]));
    assert_eq!(player.queue_view().autoplay_seed, Some(tid("t4")));
}

#[test]
fn the_mix_part_keeps_feeding_like_a_mix() {
    let (_dir, player, _events, _streams, token) = ap_at_the_end();
    player.autoplay_accept(token, ap_page(&["t5", "t6"]));
    ap_go(&player);
    let more = player.mix_begin_more().expect("low on tracks: the mix asks for its next page");
    player.mix_accept_more(
        more.generation,
        MorePage { tracks: tids(&["t1", "t7", "t8"]), updates: Vec::new() },
    );
    assert_eq!(ap_ids(&player), ap_names(&["t0", "t1", "t2", "t3", "t4", "t5", "t6", "t7", "t8"]), "the queued t1 is skipped");
    assert_eq!(ap_phase(&player), Phase::Active);
}

#[test]
fn an_empty_chip_page_does_not_dismiss_autoplay() {
    let (_dir, player, _events, _streams, token) = ap_at_the_end_early();
    player.autoplay_accept(token, ap_page(&["t5"]));
    let (_, _, chip_gen) = player.mix_select_chip("familiar").unwrap();
    player.mix_accept_chip(chip_gen, ap_page(&["t0", "t1"]));
    assert_eq!(ap_ids(&player), ap_names(&["t0", "t1", "t2", "t3", "t4"]));
    assert_eq!(ap_phase(&player), Phase::Active, "the mix itself ran dry, the owner did not remove it");
    assert!(player.mix().is_some());
}

// ----- the last track is still loading, not waiting at the end (gaps found by mutation checks) -----

/// The request is out and the last track was started by hand: its stream has not opened yet.
fn ap_last_track_loading() -> (tempfile::TempDir, Arc<Player>, Events, u64) {
    let (dir, player, events, _streams, token) = ap_at_the_end_early();
    player.next();
    assert_eq!(ap_current(&player), "t4");
    assert_eq!(player.state().status, Status::Loading);
    (dir, player, events, token)
}

#[test]
fn a_failed_fetch_never_stops_a_track_that_is_still_loading() {
    let (_dir, player, _events, token) = ap_last_track_loading();
    player.autoplay_failed(token, false);
    assert_eq!(player.state().status, Status::Loading);
    started(&player, "t4");
    assert_eq!(player.state().status, Status::Playing);
}

#[test]
fn a_page_with_nothing_new_never_stops_a_track_that_is_still_loading() {
    let (_dir, player, _events, token) = ap_last_track_loading();
    player.autoplay_accept(token, ap_page(&["t0", "t4"]));
    assert_eq!(player.state().status, Status::Loading);
    assert_eq!(ap_current(&player), "t4");
}

#[test]
fn a_page_never_skips_a_track_that_is_still_loading() {
    let (_dir, player, _events, token) = ap_last_track_loading();
    player.autoplay_accept(token, ap_page(&["t5", "t6"]));
    assert_eq!(ap_current(&player), "t4", "the last album track is played first");
    assert_eq!(player.state().status, Status::Loading);
    assert_eq!(ap_ids(&player).last(), Some(&"t6".to_owned()));
}

#[test]
fn clear_never_stops_a_track_that_is_still_loading() {
    let (_dir, player, _events, _token) = ap_last_track_loading();
    player.autoplay_dismiss();
    assert_eq!(player.state().status, Status::Loading);
}

#[test]
fn the_network_coming_back_asks_nothing_during_a_fragment_of_the_game() {
    let (_dir, player, events, _streams, token) = ap_at_the_end_early();
    player.autoplay_failed(token, true);
    player.preview(tid("t9"), 0, 30_000);
    player.autoplay_retry();
    assert_eq!(ap_due(&events).len(), 1, "only the first request");
}
