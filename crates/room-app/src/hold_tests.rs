//! A pause the system makes (plan-phone D2), over two shells and a real link. The first tracks
//! have a file, so the host's player says «playing» without a sound device.

use super::shell_tests::{Fake, alone, open_findable, quit, two};
use super::tests::{id, until};
use super::*;
use mixtape_library::repo::{self, FileLocation, MediaFile};
use mixtape_player::{QueueContext, Status};

/// Gives the side the audio of these tracks, so that they play without a stream; another one
/// stays «loading» for ever.
fn with_files(s: &Arc<Fake>, tracks: std::ops::Range<usize>) {
    let dir = s.side._dir.path().join("music");
    std::fs::create_dir_all(&dir).unwrap();
    let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../audio/tests/fixtures/sine_opus.webm");
    std::fs::copy(fixture, dir.join("a.webm")).unwrap();
    s.side
        .db
        .write(move |t| {
            tracks.clone().try_for_each(|n| {
                // The guest does not know the host's tracks yet: a file needs its track.
                repo::upsert_track(t, &super::tests::meta(n))?;
                let file = MediaFile {
                    track_id: id(n),
                    path: "music/a.webm".into(),
                    container: "webm".into(),
                    itag: None,
                    size_bytes: 1,
                    sample_rate: None,
                    location: FileLocation::Library,
                };
                repo::put_media_file(t, &file)
            })
        })
        .unwrap();
}

/// The host opens with tracks that play, the guest joins and waits.
async fn knocking() -> (Arc<Fake>, Arc<Fake>) {
    knocking_with(0..5).await
}

/// `hosts`: the tracks the host has audio for.
async fn knocking_with(hosts: std::ops::Range<usize>) -> (Arc<Fake>, Arc<Fake>) {
    let (host, guest) = two();
    with_files(&host, hosts);
    with_files(&guest, 0..5);
    host.side.player.play_tracks((0..5).map(id).collect(), 0, QueueContext::Library);
    let view = open_findable(&host, &guest).await;
    join(guest.clone(), view.invite.unwrap(), "Anna".into()).await.unwrap();
    until("a request", || !status(&*host).requests.is_empty()).await;
    (host, guest)
}

/// A host and a guest who listens, both playing.
async fn listening() -> (Arc<Fake>, Arc<Fake>) {
    let_in(knocking().await).await
}

async fn let_in((host, guest): (Arc<Fake>, Arc<Fake>)) -> (Arc<Fake>, Arc<Fake>) {
    host.state.admit(status(&*host).requests[0].id, true);
    until("following", || status(&*guest).phase == RoomPhase::Following).await;
    until("the host plays", || host.status() == Status::Playing).await;
    until("the guest plays", || guest.status() == Status::Playing).await;
    (host, guest)
}

/// The room's calls block: not on the runtime's thread.
async fn call(s: &Arc<Fake>, f: fn(&RoomState) -> bool) -> bool {
    let s = s.clone();
    tokio::task::spawn_blocking(move || f(&s.state)).await.unwrap()
}

/// Long enough for a plan to go out and be followed.
async fn a_while() {
    tokio::time::sleep(Duration::from_millis(600)).await;
}

fn muted(s: &Arc<Fake>) -> bool {
    s.side.player.is_muted()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_held_host_plays_on_muted_and_the_guest_follows() {
    let (host, guest) = listening().await;
    assert!(call(&host, RoomState::system_pause).await);
    assert!(host.state.is_held() && status(&*host).held && muted(&host));
    assert!(call(&host, RoomState::system_pause).await, "asked twice, held once");
    assert!(!status(&*guest).held && !muted(&guest));
    a_while().await;
    assert_eq!((host.status(), guest.status()), (Status::Playing, Status::Playing), "the plan plays on");
    let before = host.side.player.spot().current;
    host.side.player.next();
    until("the next track comes", || {
        let now = host.side.player.spot().current;
        now != before && guest.side.player.spot().current == now
    })
    .await;
    // Without a device no «started» comes for a track that follows while playing: this stands
    // in for it.
    host.side.player.play();
    until("both play it", || host.status() == Status::Playing && guest.status() == Status::Playing).await;
    assert!(host.state.is_held() && muted(&host));
    assert!(call(&host, RoomState::system_resume).await);
    assert!(!host.state.is_held() && !muted(&host));
    assert_eq!(host.status(), Status::Playing);
    assert!(!call(&host, RoomState::system_resume).await, "nothing left to resume");
    quit(&guest).await;
    quit(&host).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn play_pressed_while_held_brings_the_member_back() {
    let (host, guest) = listening().await;
    assert!(!call(&host, RoomState::unhold).await, "nobody is held");
    assert!(call(&host, RoomState::system_pause).await);
    assert!(call(&host, RoomState::unhold).await);
    assert!(!muted(&host) && !host.state.is_held());
    assert_eq!(host.status(), Status::Playing);
    assert!(call(&host, RoomState::system_resume).await, "the room took the pause, so it takes this too");

    assert!(call(&guest, RoomState::system_pause).await);
    assert!(call(&guest, RoomState::unhold).await);
    assert!(!guest.state.is_held());
    until("the guest plays", || guest.status() == Status::Playing).await;
    assert_eq!(host.status(), Status::Playing, "nobody was asked for anything");
    quit(&guest).await;
    quit(&host).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_held_guest_stops_alone() {
    let (host, guest) = listening().await;
    assert!(call(&guest, RoomState::system_pause).await);
    assert!(guest.state.is_held() && status(&*guest).held);
    assert_eq!(guest.status(), Status::Paused);
    a_while().await;
    assert_eq!((host.status(), guest.status()), (Status::Playing, Status::Paused));
    assert!(status(&*guest).can_control, "his rights changed nothing");
    assert!(call(&guest, RoomState::system_resume).await);
    until("the guest plays", || guest.status() == Status::Playing).await;
    assert!(!guest.state.is_held());
    quit(&guest).await;
    quit(&host).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_guests_pause_that_is_kept_outlasts_the_resume() {
    let (host, guest) = listening().await;
    assert!(call(&guest, RoomState::system_pause).await);
    // What the sleep timer does: the player is told to stop, past the gate.
    guest.side.player.guided_pause();
    a_while().await;
    assert!(!guest.state.is_held());
    assert!(call(&guest, RoomState::system_resume).await, "the shell resumes nothing by itself");
    a_while().await;
    assert_eq!(guest.status(), Status::Paused);
    quit(&guest).await;
    quit(&host).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn without_somebody_to_play_for_the_shell_pauses_as_always() {
    let none = alone();
    assert!(!call(&none, RoomState::system_pause).await, "no room");
    assert!(!call(&none, RoomState::system_resume).await);
    assert!(!call(&none, RoomState::unhold).await);

    let (host, guest) = knocking().await;
    until("the host plays", || host.status() == Status::Playing).await;
    assert!(!call(&host, RoomState::system_pause).await, "the host is alone");
    host.side.player.pause();
    assert!(!call(&host, RoomState::system_pause).await, "alone and paused");
    assert!(!call(&host, RoomState::system_resume).await);
    host.side.player.play();
    until("the host plays again", || host.status() == Status::Playing).await;
    assert!(!call(&guest, RoomState::system_pause).await, "not let in");
    assert!(!muted(&host) && !guest.side.player.is_guided());

    host.state.admit(status(&*host).requests[0].id, true);
    until("following", || status(&*guest).phase == RoomPhase::Following).await;
    until("the guest plays", || guest.status() == Status::Playing).await;
    host.side.player.pause();
    until("the room pauses", || guest.status() == Status::Paused).await;
    a_while().await;
    // With somebody listening the host is held in a paused room too.
    assert!(call(&host, RoomState::system_pause).await, "a paused room");
    assert!(muted(&host) && host.state.is_held());
    assert!(call(&host, RoomState::system_resume).await);
    assert!(!muted(&host) && !host.state.is_held());
    // A guest's is the room's all the same: the shell's «pause» would be asked of everybody.
    assert!(call(&guest, RoomState::system_pause).await, "a paused room");
    assert!(call(&guest, RoomState::system_resume).await);
    a_while().await;
    assert_eq!((host.status(), guest.status()), (Status::Paused, Status::Paused));
    quit(&guest).await;
    quit(&host).await;
}

/// The hold is over with the player paused: the order (pause, then unmute) is the engine's.
fn stopped_silently(host: &Arc<Fake>) {
    assert_eq!(host.status(), Status::Paused);
    assert!(!muted(host) && !host.state.is_held());
}

#[tokio::test(flavor = "multi_thread")]
async fn the_last_guest_leaving_pauses_a_held_host() {
    let (host, guest) = listening().await;
    assert!(call(&host, RoomState::system_pause).await);
    quit(&guest).await;
    until("released", || !host.state.is_held()).await;
    stopped_silently(&host);
    assert!(call(&host, RoomState::system_resume).await, "so the shell does not start it");
    stopped_silently(&host);
    quit(&host).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_end_of_the_room_pauses_a_held_host() {
    let (host, guest) = listening().await;
    assert!(call(&host, RoomState::system_pause).await);
    quit(&host).await;
    stopped_silently(&host);
    assert!(call(&host, RoomState::system_resume).await);
    stopped_silently(&host);
    quit(&guest).await;
}

/// The room paused by `pause`, both sides having heard of it.
async fn room_paused(host: &Arc<Fake>, guest: &Arc<Fake>, pause: impl FnOnce()) {
    pause();
    until("the room pauses", || host.status() == Status::Paused && guest.status() == Status::Paused).await;
    a_while().await;
}

/// The guest's «play» starts the room, the held host in silence.
async fn guest_plays(host: &Arc<Fake>, guest: &Arc<Fake>) {
    assert!(guest.state.press(|| Press::Play));
    until("the room plays", || host.status() == Status::Playing && guest.status() == Status::Playing).await;
    a_while().await;
    assert!(muted(host) && host.state.is_held() && status(&**host).held, "still silent here");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_pause_made_meanwhile_leaves_the_host_held() {
    let (host, guest) = listening().await;
    assert!(call(&host, RoomState::system_pause).await);
    // A guest's.
    room_paused(&host, &guest, || assert!(guest.state.press(|| Press::Pause))).await;
    assert!(muted(&host) && host.state.is_held() && status(&*host).held);
    guest_plays(&host, &guest).await;
    // His own, or the sleep timer's.
    room_paused(&host, &guest, || host.side.player.pause()).await;
    assert!(muted(&host) && host.state.is_held());
    guest_plays(&host, &guest).await;
    assert!(call(&host, RoomState::system_resume).await);
    assert!(!muted(&host) && !host.state.is_held());
    assert_eq!(host.status(), Status::Playing);
    quit(&guest).await;
    quit(&host).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_call_to_a_paused_host_keeps_him_silent_when_a_guest_plays() {
    let (host, guest) = listening().await;
    room_paused(&host, &guest, || host.side.player.pause()).await;
    assert!(call(&host, RoomState::system_pause).await);
    assert!(muted(&host) && host.state.is_held() && status(&*host).held);
    assert_eq!(host.status(), Status::Paused);
    guest_plays(&host, &guest).await;
    quit(&guest).await;
    quit(&host).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_resume_of_a_paused_room_only_unmutes() {
    let (host, guest) = listening().await;
    assert!(call(&host, RoomState::system_pause).await);
    room_paused(&host, &guest, || assert!(guest.state.press(|| Press::Pause))).await;
    assert!(call(&host, RoomState::system_resume).await);
    assert!(!muted(&host) && !host.state.is_held());
    a_while().await;
    assert_eq!((host.status(), guest.status()), (Status::Paused, Status::Paused), "nothing starts");
    quit(&guest).await;
    quit(&host).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn play_pressed_by_a_held_host_of_a_paused_room_plays_with_sound() {
    let (host, guest) = listening().await;
    room_paused(&host, &guest, || host.side.player.pause()).await;
    assert!(call(&host, RoomState::system_pause).await);
    assert!(call(&host, RoomState::unhold).await);
    assert!(!muted(&host) && !host.state.is_held());
    until("both play", || host.status() == Status::Playing && guest.status() == Status::Playing).await;
    quit(&guest).await;
    quit(&host).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_last_guest_leaving_a_held_paused_room_starts_nothing() {
    let (host, guest) = listening().await;
    room_paused(&host, &guest, || host.side.player.pause()).await;
    assert!(call(&host, RoomState::system_pause).await);
    quit(&guest).await;
    until("released", || !host.state.is_held()).await;
    stopped_silently(&host);
    assert!(call(&host, RoomState::system_resume).await, "so the shell does not start it");
    a_while().await;
    stopped_silently(&host);
    quit(&host).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_network_change_leaves_the_room_as_it_is() {
    let (host, guest) = listening().await;
    for _ in 0..10 {
        host.state.network_changed();
        guest.state.network_changed();
    }
    a_while().await;
    assert_eq!(status(&*guest).phase, RoomPhase::Following);
    assert!(status(&*host).requests.is_empty());
    let before = host.side.player.spot().current;
    host.side.player.next();
    until("still followed", || {
        let now = host.side.player.spot().current;
        now != before && guest.side.player.spot().current == now
    })
    .await;
    quit(&guest).await;
    quit(&host).await;
    // After the end nothing happens.
    host.state.network_changed();
    guest.state.network_changed();
    assert!(!host.state.is_open() && !guest.state.is_open());
}

fn member_state(host: &Arc<Fake>) -> Option<RoomMemberState> {
    status(&**host).members.get(1).map(|m| m.state)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_guests_call_while_the_host_opens_a_track_pauses_nobody_else() {
    // No audio for the host's second track: it loads for ever.
    let (host, guest) = let_in(knocking_with(0..1).await).await;
    host.side.player.next();
    until("the guest holds", || guest.status() == Status::Paused).await;
    assert!(host.side.player.is_opening() && host.status() != Status::Playing);
    let before = host.status();
    assert!(call(&guest, RoomState::system_pause).await);
    assert!(guest.state.is_held());
    a_while().await;
    assert!(host.side.player.is_opening(), "nothing was asked of the room");
    assert!(call(&guest, RoomState::system_resume).await);
    a_while().await;
    assert_eq!((host.status(), host.side.player.is_opening()), (before, true));
    quit(&guest).await;
    quit(&host).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_call_after_a_guests_sleep_timer_pauses_nobody_else() {
    let (host, guest) = listening().await;
    assert!(status(&*guest).can_control);
    // What the sleep timer does.
    guest.side.player.guided_pause();
    assert!(call(&guest, RoomState::system_pause).await, "so that the shell pauses nothing");
    a_while().await;
    assert_eq!(host.status(), Status::Playing);
    assert!(call(&guest, RoomState::system_resume).await);
    a_while().await;
    assert_eq!(host.status(), Status::Playing);
    quit(&guest).await;
    quit(&host).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_guest_stays_silent_through_a_call_though_the_room_is_resumed_meanwhile() {
    let (host, guest) = listening().await;
    host.side.player.pause();
    until("the room pauses", || guest.status() == Status::Paused).await;
    assert!(call(&guest, RoomState::system_pause).await);
    host.side.player.play();
    until("the host plays", || host.status() == Status::Playing).await;
    a_while().await;
    assert_eq!(guest.status(), Status::Paused);
    assert!(call(&guest, RoomState::system_resume).await);
    until("the guest plays", || guest.status() == Status::Playing).await;
    quit(&guest).await;
    quit(&host).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_second_call_before_the_first_ends_starts_nothing() {
    let (host, guest) = listening().await;
    assert!(call(&host, RoomState::system_pause).await);
    quit(&guest).await;
    until("released", || !host.state.is_held()).await;
    stopped_silently(&host);
    // The sound is taken again, and only then given back.
    assert!(call(&host, RoomState::system_pause).await, "the shell has nothing to pause");
    assert!(call(&host, RoomState::system_resume).await, "and nothing to start");
    stopped_silently(&host);
    quit(&host).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn music_started_again_between_two_calls_is_the_shells_to_pause_and_resume() {
    let (host, guest) = listening().await;
    assert!(call(&host, RoomState::system_pause).await);
    quit(&guest).await;
    until("released", || !host.state.is_held()).await;
    host.side.player.play();
    until("playing", || host.status() == Status::Playing).await;
    assert!(!call(&host, RoomState::system_pause).await, "alone and playing");
    assert!(!call(&host, RoomState::system_resume).await);
    quit(&host).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn play_pressed_on_a_held_host_who_opens_a_track_does_not_call_it_playing() {
    let (host, guest) = let_in(knocking_with(0..1).await).await;
    assert!(call(&host, RoomState::system_pause).await);
    host.side.player.next();
    until("the host opens the next", || host.side.player.is_opening()).await;
    a_while().await;
    let before = host.status();
    assert!(before != Status::Playing);
    assert!(call(&host, RoomState::unhold).await);
    assert!(!muted(&host));
    assert_eq!(host.status(), before, "it starts by itself when it is there");
    quit(&guest).await;
    quit(&host).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_call_while_the_hosts_next_track_opens_is_taken_by_the_room() {
    let (host, guest) = let_in(knocking_with(0..1).await).await;
    host.side.player.next();
    until("the host opens the next", || host.side.player.is_opening()).await;
    a_while().await;
    assert!(call(&host, RoomState::system_pause).await, "it would start in the middle of the call");
    assert!(host.state.is_held() && muted(&host));
    quit(&guest).await;
    quit(&host).await;
}
