//! The public functions over a fake shell: two of them make a room on 127.0.0.1.

use super::tests::{Side, side, until};
use super::*;
use mixtape_player::QueueContext;
use std::sync::atomic::{AtomicBool, Ordering};

pub(super) struct Fake {
    pub(super) state: RoomState,
    pub(super) side: Side,
    runtime: Handle,
    off: AtomicBool,
    views: Mutex<Vec<RoomView>>,
    completed: Mutex<Vec<TrackId>>,
    /// Leaves the room as soon as this phase is shown.
    give_up_at: Mutex<Option<RoomPhase>>,
    network: Mutex<Network>,
    /// The setting «Direct connection».
    direct: AtomicBool,
}

impl Shell for Fake {
    fn room(&self) -> &RoomState {
        &self.state
    }
    fn deck(&self) -> Result<Deck, AppError> {
        if self.off.load(Ordering::SeqCst) {
            return Err(turned_off());
        }
        Deck::for_room(self.side.player.clone(), self.side.db.clone(), Default::default())
    }
    fn runtime(&self) -> Handle {
        self.runtime.clone()
    }
    fn show(&self, view: RoomView) {
        let now = view.phase;
        self.views.lock().unwrap().push(view);
        let leaving = self.give_up_at.lock().unwrap().take_if(|p| *p == now);
        if leaving.is_some() {
            leave(self);
        }
    }
    fn toast(&self, _text: String) {}
    fn complete(&self, tracks: Vec<TrackId>) {
        self.completed.lock().unwrap().extend(tracks);
    }
    fn direct(&self) -> bool {
        self.direct.load(Ordering::SeqCst)
    }
    fn network(&self) -> Network {
        self.network.lock().unwrap().clone()
    }
}

impl Fake {
    /// A side that comes late to the plan loads the track already playing, and «playing» is then
    /// said by the sound device, which the tests have not: a file that is open counts as playing.
    /// A track without a file is still being asked for and stays «loading».
    pub(super) fn status(&self) -> mixtape_player::Status {
        use mixtape_player::Status;
        match self.side.player.state().status {
            Status::Loading if !self.side.player.is_opening() => Status::Playing,
            status => status,
        }
    }

    fn views(&self) -> Vec<RoomView> {
        self.views.lock().unwrap().clone()
    }
}

/// Opens the host's room on a port a guest of the same test is told. A free port is picked and
/// given up again, so another test's endpoint can take it first: then another one.
pub(super) async fn open_findable(host: &Arc<Fake>, guest: &Arc<Fake>) -> RoomView {
    for _ in 0..10 {
        let at = std::net::UdpSocket::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
        host.network.lock().unwrap().link.local = Some(at);
        guest.network.lock().unwrap().host_at = Some(at);
        match open(host.clone(), "Ivan".into()).await {
            Ok(view) => {
                host.views.lock().unwrap().retain(|v| v.phase != RoomPhase::None);
                return view;
            }
            Err(e) => assert_eq!(e.kind, ErrorKind::Network),
        }
    }
    panic!("no port could be bound");
}

fn fake(tracks: std::ops::Range<usize>) -> Arc<Fake> {
    let first = tracks.start;
    let (side, _rx, _deck) = side(tracks.clone());
    side.player.play_tracks(tracks.map(super::tests::id).collect(), 0, QueueContext::Library);
    assert_eq!(side.player.current_track().unwrap().id, super::tests::id(first));
    Arc::new(Fake {
        state: RoomState::default(),
        side,
        runtime: Handle::current(),
        off: AtomicBool::new(false),
        views: Mutex::default(),
        completed: Mutex::default(),
        give_up_at: Mutex::default(),
        network: Mutex::new(Network {
            link: LinkOptions { local: Some(([127, 0, 0, 1], 0).into()), ..Default::default() },
            host_at: None,
        }),
        direct: AtomicBool::new(false),
    })
}

pub(super) fn alone() -> Arc<Fake> {
    fake(0..3)
}

pub(super) fn two() -> (Arc<Fake>, Arc<Fake>) {
    (fake(0..5), fake(100..103))
}

pub(super) async fn quit(s: &Arc<Fake>) {
    let s = s.clone();
    tokio::task::spawn_blocking(move || leave(&*s)).await.unwrap();
}

/// The host opens, the guest joins with the invitation and waits.
pub(super) async fn knocking() -> (Arc<Fake>, Arc<Fake>) {
    let (host, guest) = two();
    let view = open_findable(&host, &guest).await;
    assert_eq!(view.phase, RoomPhase::Hosting);
    let view = join(guest.clone(), view.invite.unwrap(), "Anna".into()).await.unwrap();
    assert!(matches!(view.phase, RoomPhase::Waiting), "{view:?}");
    assert_eq!(view.host_name.as_deref(), Some("Ivan"));
    until("a request", || !status(&*host).requests.is_empty()).await;
    (host, guest)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_room_is_opened_joined_and_left_through_the_shells() {
    let (host, guest) = knocking().await;
    host.state.admit(status(&*host).requests[0].id, true);
    until("following", || status(&*guest).phase == RoomPhase::Following).await;
    until("tracks to complete", || !guest.completed.lock().unwrap().is_empty()).await;
    assert!(guest.state.press(|| Press::Other), "what he presses is the room's");
    assert!(!host.state.press(|| Press::Other), "the host's player is his own");
    host.state.rights(true);
    until("host only", || status(&*guest).host_only).await;
    let member = status(&*host).members[1].id;
    host.state.remove(member);
    until("removed", || !guest.state.is_open()).await;
    assert!(status(&*guest).phase == RoomPhase::None && !guest.side.player.is_guided());
    quit(&host).await;
    assert_eq!(host.views().last().unwrap(), &RoomView::default());
    assert!(!host.state.is_open());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_second_room_is_refused_while_one_is_open() {
    let s = alone();
    open(s.clone(), "Ivan".into()).await.unwrap();
    let invite = status(&*s).invite.unwrap();
    let link = invite_link(&*s).unwrap();
    assert!(invite.contains(&link) && link.starts_with("https://"));
    assert_eq!(open(s.clone(), "Ivan".into()).await.unwrap_err().kind, ErrorKind::Invalid);
    assert_eq!(join(s.clone(), invite, "Anna".into()).await.unwrap_err().kind, ErrorKind::Invalid);
    assert_eq!(status(&*s).phase, RoomPhase::Hosting, "the open one stays");
    quit(&s).await;
    assert_eq!(invite_link(&*s), None);
    assert_eq!(open(s.clone(), "Ivan".into()).await.unwrap().phase, RoomPhase::Hosting);
    quit(&s).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn leaving_while_a_room_opens_leaves_nothing_open() {
    let s = alone();
    *s.give_up_at.lock().unwrap() = Some(RoomPhase::Opening);
    assert_eq!(open(s.clone(), "Ivan".into()).await.unwrap(), RoomView::default());
    assert!(!s.state.is_open());
    assert_eq!(invite_link(&*s), None);
    assert_eq!(s.views().last().unwrap(), &RoomView::default());
}

#[tokio::test(flavor = "multi_thread")]
async fn leaving_while_joining_leaves_nothing_open() {
    let (host, guest) = two();
    let invite = open_findable(&host, &guest).await.invite.unwrap();
    *guest.give_up_at.lock().unwrap() = Some(RoomPhase::Connecting);
    assert_eq!(join(guest.clone(), invite, "Anna".into()).await.unwrap(), RoomView::default());
    assert!(!guest.state.is_open() && !guest.side.player.is_guided());
    assert_eq!(guest.views().last().unwrap(), &RoomView::default());
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(status(&*host).requests.is_empty(), "nobody waits at the door");
    quit(&host).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_preference_and_a_running_game_refuse() {
    let s = alone();
    s.off.store(true, Ordering::SeqCst);
    let e = open(s.clone(), "Ivan".into()).await.unwrap_err();
    assert_eq!((e.kind, e.message), (ErrorKind::Invalid, turned_off().message));
    s.off.store(false, Ordering::SeqCst);
    s.side.player.preview(super::tests::id(1), 0, 10_000);
    assert!(s.side.player.is_previewing());
    assert_eq!(open(s.clone(), "Ivan".into()).await.unwrap_err().kind, ErrorKind::Invalid);
    assert!(!s.state.is_open());
    assert_eq!(status(&*s), RoomView::default());
    assert!(s.views().is_empty(), "nothing was shown");
}

#[tokio::test(flavor = "multi_thread")]
async fn why_a_room_ended_is_shown_once() {
    let (host, guest) = knocking().await;
    host.state.admit(status(&*host).requests[0].id, false);
    until("the refusal", || guest.views().iter().any(|v| v.ended.is_some())).await;
    until("over", || !guest.state.is_open()).await;
    assert_eq!(status(&*guest), RoomView::default());
    assert_eq!(guest.views().iter().filter(|v| v.ended.is_some()).count(), 1);
    quit(&host).await;
    assert_eq!(host.views().iter().filter(|v| v.ended.is_some()).count(), 0, "his own end needs no reason");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_room_hides_addresses_unless_its_host_allows_direct_connections() {
    for direct in [false, true] {
        let (host, guest) = two();
        host.direct.store(direct, Ordering::SeqCst);
        let text = open_findable(&host, &guest).await.invite.unwrap();
        assert_eq!(check(&text).unwrap().hidden, !direct);
        // The guest gets in with either setting of his own.
        guest.direct.store(true, Ordering::SeqCst);
        assert_eq!(join(guest.clone(), text, "Anna".into()).await.unwrap().phase, RoomPhase::Waiting);
        quit(&guest).await;
        quit(&host).await;
    }
}

#[test]
fn a_guest_connects_directly_only_when_both_sides_allow_it() {
    let invite = |hidden| Invite { host_key: [5; 32], secret: [6; 16], relay: None, host_name: None, hidden };
    assert!(!guest_hides(&invite(false), true));
    assert!(guest_hides(&invite(false), false) && guest_hides(&invite(true), true) && guest_hides(&invite(true), false));
    let network = Network { link: LinkOptions { portmap: true, ..Default::default() }, host_at: None };
    assert!(link_options(&network, true).relay_only && link_options(&network, true).portmap);
    assert!(!link_options(&network, false).relay_only);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_open_that_fails_leaves_no_room() {
    let s = alone();
    // Refused before anything is bound or looked up.
    s.network.lock().unwrap().link = LinkOptions { relay: Some("not a url".into()), local: Some(([127, 0, 0, 1], 0).into()), ..Default::default() };
    assert_eq!(open(s.clone(), "Ivan".into()).await.unwrap_err().kind, ErrorKind::Network);
    assert_eq!((status(&*s), s.state.is_open()), (RoomView::default(), false));
    assert_eq!(s.views().iter().map(|v| v.phase).collect::<Vec<_>>(), [RoomPhase::Opening, RoomPhase::None]);
    s.network.lock().unwrap().link.relay = None;
    assert_eq!(open(s.clone(), "Ivan".into()).await.unwrap().phase, RoomPhase::Hosting);
    quit(&s).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_code_is_the_hosts_invitation_link_alone() {
    let (host, guest) = two();
    assert_eq!(invite_qr(&*host).unwrap(), None, "no room");
    // Nothing while the room is still being opened.
    host.state.begin(RoomPhase::Opening).unwrap();
    assert_eq!(invite_qr(&*host).unwrap(), None);
    host.state.leave();
    let invite = open_findable(&host, &guest).await.invite.unwrap();
    let svg = invite_qr(&*host).unwrap().unwrap();
    assert!(svg.starts_with("<svg"));
    let held = super::qr_read::read(&svg);
    assert_eq!(Some(&held), invite_link(&*host).as_ref());
    assert!(held.starts_with("https://") && held.contains("#room="), "not mixtape://");
    assert_eq!(invite, held, "the copied text is the link alone");
    assert!(!held.contains(char::is_whitespace));
    assert_eq!(check(&held).unwrap().host_name.as_deref(), Some("Ivan"));

    join(guest.clone(), held, "Anna".into()).await.unwrap();
    assert_eq!(invite_qr(&*guest).unwrap(), None, "a guest has none");
    quit(&guest).await;
    quit(&host).await;
    assert_eq!(invite_qr(&*host).unwrap(), None, "gone with the room");
}
