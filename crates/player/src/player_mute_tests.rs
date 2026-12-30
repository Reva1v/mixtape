// A muted player (plan-phone D2). Included at the end of the `tests` module of `player.rs`.

/// Positions of `id` every 5 seconds, `from` and `to` in seconds.
fn plays_on(player: &Player, id: &str, from: u64, to: u64) {
    for s in (from..=to).step_by(5) {
        at(player, id, s * 1000);
    }
}

fn counted(player: &Player, id: &str) -> (u32, u32) {
    let id = tid(id);
    let plays = player.db.read(|c| lib_repo::play_count(c, &id)).unwrap();
    let full = player
        .db
        .read(|c| Ok(c.query_row("SELECT coalesce(sum(full_play_count), 0) FROM play_stats WHERE track_id = ?1", [id.as_str()], |r| r.get(0))?))
        .unwrap();
    (plays, full)
}

fn listened_ms(player: &Player) -> i64 {
    player.db.read(|c| Ok(c.query_row("SELECT coalesce(sum(listened_ms), 0) FROM play_events", [], |r| r.get(0))?)).unwrap()
}

/// `t0..t3` streamed, `t0` audible.
fn muting_player() -> (tempfile::TempDir, Arc<Player>, Events, Arc<Scripted>) {
    let (dir, player, events, streams) = scripted_player(4);
    player.play_tracks(ids(4), 0, QueueContext::Library);
    started(&player, "t0");
    (dir, player, events, streams)
}

fn ends(player: &Player, id: &str) {
    player.on_engine(EngineEvent::Ended { id: id.into(), played_ms: 200_000, completed: true });
}

#[test]
fn muting_closes_the_play_and_nothing_counts_until_the_sound_is_back() {
    let (_dir, player, _events, _streams) = muting_player();
    plays_on(&player, "t0", 0, 40);
    player.set_muted(true);
    assert!(player.is_muted());
    assert_eq!((counted(&player, "t0"), play_event_rows(&player), listened_ms(&player)), ((1, 0), 1, 40_000));
    // It plays on to its end and the next one comes, unheard.
    plays_on(&player, "t0", 45, 200);
    ends(&player, "t0");
    assert_eq!(current_id(&player), "t1");
    started(&player, "t1");
    plays_on(&player, "t1", 0, 100);
    assert_eq!((counted(&player, "t0"), counted(&player, "t1"), play_event_rows(&player)), ((1, 0), (0, 0), 1));
    // Back: from here on it is listening again.
    player.set_muted(false);
    plays_on(&player, "t1", 100, 140);
    ends(&player, "t1");
    assert_eq!((play_event_rows(&player), listened_ms(&player)), (2, 40_000 + 40_000));
    assert_eq!(counted(&player, "t1"), (1, 0), "heard in part only");
    // The one after it is an ordinary play.
    started(&player, "t2");
    plays_on(&player, "t2", 0, 40);
    ends(&player, "t2");
    assert_eq!(counted(&player, "t2"), (1, 1));
}

#[test]
fn a_play_counted_at_muting_is_not_counted_again() {
    let (_dir, player, _events, _streams) = muting_player();
    plays_on(&player, "t0", 0, 40);
    player.set_muted(true);
    player.set_muted(true);
    player.set_muted(false);
    player.set_muted(false);
    plays_on(&player, "t0", 40, 80);
    ends(&player, "t0");
    assert_eq!(counted(&player, "t0"), (1, 0));
    assert_eq!(listened_ms(&player), 80_000, "the listening before and after, once each");
}

#[test]
fn a_play_too_short_at_muting_counts_later_as_a_partial_one() {
    let (_dir, player, _events, _streams) = muting_player();
    plays_on(&player, "t0", 0, 10);
    player.set_muted(true);
    assert_eq!((counted(&player, "t0"), play_event_rows(&player)), ((0, 0), 0));
    player.set_muted(false);
    plays_on(&player, "t0", 10, 60);
    ends(&player, "t0");
    assert_eq!((counted(&player, "t0"), listened_ms(&player)), ((1, 0), 50_000));
}

#[test]
fn muted_is_never_saved() {
    let (dir, player, _events, _streams) = muting_player();
    player.set_muted(true);
    player.set_volume(0.4);
    player.save_snapshot(true);
    let saved: serde_json::Value = settings::get(&player.db, SNAPSHOT_KEY).unwrap().unwrap();
    assert!(!saved.to_string().contains("muted"));
    assert_eq!(player.state().volume, 0.4, "the volume is apart");
    let again = Player::start(player.db.clone(), dir.path().to_path_buf(), Arc::new(|_| {}), None).unwrap();
    assert!(!again.is_muted());
}

#[test]
fn a_stop_by_the_user_or_the_timer_is_told_apart_from_a_change_of_track() {
    let (_dir, player, _events, _streams) = muting_player();
    let n = player.stops();
    player.set_muted(true);
    player.set_muted(false);
    ends(&player, "t0");
    player.next();
    player.seek(1_000);
    player.play();
    assert_eq!(player.stops(), n, "nobody stopped it");
    player.pause();
    assert_eq!(player.stops(), n + 1);
    player.play();
    player.set_sleep(SleepRequest::EndOfTrack).unwrap();
    let playing = current_id(&player);
    started(&player, &playing);
    ends(&player, &playing);
    assert_eq!(player.stops(), n + 2, "«until the end of the track»");
    // A timer that runs out while nothing plays has still stopped the music.
    player.apply_sleep(SleepAction::Clear);
    assert_eq!(player.stops(), n + 3);
}

#[test]
fn a_pause_while_a_muted_player_opens_a_track_keeps_it_silent() {
    let (_dir, player, _events, streams) = muting_player();
    player.next();
    assert_eq!(player.state().status, Status::Loading);
    player.set_muted(true);
    player.pause();
    player.set_muted(false);
    // The answer for the dropped load comes afterwards: nothing starts.
    answer(&streams, "t1", fixture_file("t1"));
    assert_eq!(player.state().status, Status::Paused);
    let asked = || streams.opened_ids().iter().filter(|t| *t == "t1").count();
    let before = asked();
    player.play();
    assert_eq!(asked(), before + 1, "asked for again");
}

#[test]
fn a_pause_is_kept_when_the_left_tracks_word_reads_paused_while_the_next_one_opens() {
    let (_dir, player, _events, streams) = muting_player();
    player.set_muted(true);
    player.next();
    player.on_engine(EngineEvent::StateChanged { playing: false });
    assert!(player.is_opening() && player.state().status != Status::Loading);
    player.pause();
    assert!(!player.is_opening());
    player.set_muted(false);
    answer(&streams, "t1", fixture_file("t1"));
    assert_eq!(player.state().status, Status::Paused, "nothing starts by itself");
}

#[test]
fn a_pause_while_a_guided_player_opens_a_track_keeps_it_silent() {
    let (_dir, player, _events, streams) = muting_player();
    assert!(player.guided_start(Arc::new(|_| {})));
    player.guided_queue(vec![crate::QueueItem { uid: 70, track_id: tid("t2"), origin: Origin::Context }]);
    assert!(player.guided_load(70, 5_000, true));
    assert_eq!(player.state().status, Status::Loading);
    player.guided_pause();
    answer(&streams, "t2", fixture_file("t2"));
    std::thread::sleep(std::time::Duration::from_millis(150));
    assert_eq!(player.state().status, Status::Paused);
    let asked = || streams.opened_ids().iter().filter(|t| *t == "t2").count();
    let before = asked();
    player.guided_play();
    assert_eq!(asked(), before, "it was fetched and waited (bug room-stutter)");
    assert_eq!(player.state().status, Status::Playing);
}

#[test]
fn a_track_is_opening_until_its_stream_answers_or_it_is_given_up() {
    let (_dir, player, _events, streams) = muting_player();
    // The helper only says that the engine plays it: its stream is answered here.
    answer(&streams, "t0", fixture_file("t0"));
    assert!(!player.is_opening());
    player.next();
    assert!(player.is_opening());
    // The engine's word about the track it left changes nothing of that.
    player.on_engine(EngineEvent::StateChanged { playing: false });
    assert!(player.is_opening());
    answer(&streams, "t1", fixture_file("t1"));
    assert!(!player.is_opening());
    // Dropped by a pause in a room: nothing is on its way any more.
    player.next();
    player.set_muted(true);
    player.pause();
    assert!(!player.is_opening());
}
