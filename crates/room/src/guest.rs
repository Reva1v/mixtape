//! A guest's side of a room: it keeps his player at the common place and turns what he presses
//! into requests. Times are milliseconds since he joined.

use crate::clock::ClockFilter;
use crate::deck::{GuestDeck, Note, Playing, Spot};
use crate::follow::{Correction, Follow, Tuning};
use crate::host::playable_everywhere;
use crate::plan::{self, Plan};
use crate::wire::{
    Action, AskResult, ByeReason, Listening, MAX_FRAME, Member, Message, QueueItem, REVISION, Refusal,
    Rights, Secret, compatible, encode,
};
use mixtape_core::TrackId;

/// Without a connection for this long the room is over for this guest.
/// Longer than the host keeps his place: he comes back as somebody the host lets in again.
pub const RETURN_MS: u64 = 5 * 60_000;
/// A track that could not be loaded is tried again after these pauses, then left alone.
pub const RETRY_MS: [u64; 5] = [2_000, 5_000, 15_000, 30_000, 60_000];
/// So many tries fail before the others are told that it is unavailable here.
const QUIET_TRIES: usize = 2;
/// While a stream is being found, the place asked for moves along with the room this often.
const MOVE_LOAD_EVERY_MS: u64 = 500;
/// Waiting to be let in, a little longer than the host waits.
pub const WAIT_MS: u64 = crate::host::ADMIT_MS + 10_000;
/// Near a track's border the player moves on by itself; the plan or the player may be first.
const STATUS_EVERY_MS: u64 = 1_000;
const SYNC_EVERY_MS: u64 = 2_000;
/// Tracks added in one go.
const MAX_ADD: usize = 50;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum End {
    /// The host closed it.
    Ended,
    Removed,
    /// Not let in.
    Refused(Refusal),
    /// The host did not answer the request.
    NoAnswer,
    /// The connection did not come back.
    Lost,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Out {
    Send(Message),
    /// Let in: the player is the room's from now on. Comes before anything is asked of the deck.
    Admitted,
    Note(Note),
    Changed,
    /// Nothing was heard for over [`crate::SILENCE_MS`]: drop the link and dial again. The guest
    /// already counts it as lost.
    Silent,
    Over(End),
}

/// What the guest pressed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Press {
    Toggle,
    Play,
    Pause,
    Next,
    Prev,
    Seek(u64),
    Jump(u64),
    Remove(u64),
    /// Put the item after another, or first of what follows.
    Place(u64, Option<u64>),
    Add { tracks: Vec<TrackId>, next: bool },
    /// Add and go to the first of them.
    PlayTracks(Vec<TrackId>),
    Other,
    /// The system takes the sound (a call, another app): this member only stops, whatever his
    /// rights, and nobody is asked.
    Aside,
    /// The system gives the sound back: his own pause of [`Press::Aside`] ends and he returns
    /// to the common place. Nobody is asked, so a room paused meanwhile stays paused.
    Back,
}

pub struct Guest {
    name: String,
    app: String,
    secret: [u8; 16],
    clock: ClockFilter,
    follow: Follow,
    plan: Option<Plan>,
    /// The first state came.
    admitted: bool,
    queue: Vec<QueueItem>,
    /// The item before the queue: this player may still be finishing it.
    before: Option<QueueItem>,
    members: Vec<Member>,
    me: Option<u32>,
    rights: Rights,
    since: u64,
    lost_at: Option<u64>,
    /// When the host was last heard.
    heard: u64,
    ticked: u64,
    /// Back after the host had let his place go: he waits to be let in again, in silence.
    knocking: bool,
    /// He stopped it for himself.
    own_pause: bool,
    /// The system did it for him: only then [`Press::Back`] ends it.
    aside: bool,
    /// The sound ran since the last command to play.
    ran: bool,
    status: Option<Listening>,
    status_at: u64,
    sync_at: Option<u64>,
    next_ask: u32,
    /// «Play this»: once the request with this number is done, leave this item for the next.
    then_skip: Option<(u32, u64)>,
    /// The path changed: the offset is measured anew, the old one serves meanwhile.
    offset: Option<i64>,
    /// The item that could not be loaded, how often it was tried again and when it failed last.
    broken: Option<(u64, usize, Option<u64>)>,
    /// When the player was last told where to begin an item that is still being loaded.
    begun: u64,
    /// The speed the player was told.
    speed: f32,
}

impl Guest {
    #[must_use]
    pub fn new(now: u64, name: String, app: String, secret: [u8; 16]) -> Self {
        Self {
            name,
            app,
            secret,
            clock: ClockFilter::new(),
            follow: Follow::new(),
            plan: None,
            admitted: false,
            queue: Vec::new(),
            before: None,
            members: Vec::new(),
            me: None,
            rights: Rights::HostOnly,
            since: now,
            lost_at: None,
            heard: now,
            ticked: now,
            knocking: false,
            own_pause: false,
            aside: false,
            ran: false,
            status: None,
            status_at: 0,
            sync_at: None,
            next_ask: 0,
            then_skip: None,
            offset: None,
            broken: None,
            begun: 0,
            speed: 1.0,
        }
    }

    /// Brought back by other rules than those of music; before the first tick.
    #[must_use]
    pub fn with_tuning(mut self, tuning: Tuning) -> Self {
        self.follow = Follow::with(tuning);
        self
    }

    // ---------- what the interface shows ----------

    /// Where the room is now; `None` before the clock is measured or without a plan.
    #[must_use]
    pub fn place(&self, now: u64) -> Option<u64> {
        Some(self.plan.as_ref()?.position(now.saturating_add_signed(self.offset?)))
    }

    /// What the room plays, as last heard.
    #[must_use]
    pub fn plan(&self) -> Option<&Plan> {
        self.plan.as_ref()
    }

    #[must_use]
    pub fn hello(&self) -> Message {
        Message::Hello {
            rev: REVISION,
            app: self.app.clone(),
            name: self.name.clone(),
            secret: Secret::new(self.secret),
            beats: true,
        }
    }

    #[must_use]
    pub fn is_admitted(&self) -> bool {
        self.admitted
    }

    #[must_use]
    pub fn is_away(&self) -> bool {
        self.lost_at.is_some()
    }

    #[must_use]
    pub fn members(&self) -> &[Member] {
        &self.members
    }

    /// This guest among the members.
    #[must_use]
    pub fn me(&self) -> Option<u32> {
        self.me
    }

    #[must_use]
    pub fn queue(&self) -> &[QueueItem] {
        &self.queue
    }

    #[must_use]
    pub fn may_control(&self) -> bool {
        self.rights == Rights::Everyone && !self.is_away()
    }

    #[must_use]
    pub fn host_only(&self) -> bool {
        self.rights != Rights::Everyone
    }

    #[must_use]
    pub fn is_unsynced(&self) -> bool {
        self.follow.is_unsynced()
    }

    #[must_use]
    pub fn is_unavailable(&self) -> bool {
        self.status == Some(Listening::Unavailable)
    }

    /// The system stopped him ([`Press::Aside`]) and he has not said otherwise.
    #[must_use]
    pub fn is_aside(&self) -> bool {
        self.aside
    }

    /// The pause of the system became his own (the sleep timer ran out meanwhile): nothing
    /// brings him back but himself.
    pub fn keep_pause(&mut self) {
        self.aside = false;
    }

    // ---------- the connection ----------

    /// A connection stands (again); [`hello`](Self::hello) went with it.
    pub fn connected(&mut self, now: u64) -> Vec<Out> {
        self.lost_at = None;
        self.heard = now;
        self.knocking = false;
        self.clock.reset(now);
        self.follow.reset();
        self.status = None;
        // On another network it may work.
        self.broken = None;
        vec![Out::Changed]
    }

    pub fn lost(&mut self, now: u64) -> Vec<Out> {
        if !self.admitted {
            return vec![Out::Over(End::Lost)];
        }
        self.lost_at.get_or_insert(now);
        vec![Out::Changed]
    }

    /// The path moved between direct and relay: other delays.
    pub fn path_changed(&mut self, now: u64) {
        self.clock.reset(now);
    }

    pub fn message(&mut self, now: u64, message: Message, deck: &dyn GuestDeck) -> Vec<Out> {
        self.heard = now;
        match message {
            // The first time nothing is judged anyway.
            Message::Wait { .. } => {
                self.knocking = self.admitted;
                Vec::new()
            }
            Message::Refused { reason, .. } => vec![Out::Over(End::Refused(reason))],
            Message::Bye { reason } => vec![Out::Over(match reason {
                ByeReason::Removed => End::Removed,
                _ => End::Ended,
            })],
            Message::State { rev, queue, plan, members, you, rights, .. } => {
                if !compatible(rev) {
                    return vec![Out::Over(End::Refused(Refusal::Version))];
                }
                self.knocking = false;
                let mut out = Vec::new();
                if !self.admitted {
                    self.admitted = true;
                    out.push(Out::Admitted);
                }
                self.members = members;
                self.me = you;
                self.rights = rights;
                if let Some(first) = self.queue.first().filter(|f| queue.iter().all(|q| q.item != f.item)) {
                    self.before = Some(first.clone());
                } else if self.before.as_ref().is_some_and(|b| queue.iter().any(|q| q.item == b.item)) {
                    self.before = None;
                }
                self.queue = queue;
                match plan {
                    Some(p) => {
                        plan::accept(&mut self.plan, p);
                    }
                    None => self.plan = None,
                }
                out.push(Out::Changed);
                out
            }
            Message::Plan(p) => {
                plan::accept(&mut self.plan, p);
                self.tick(now, deck)
            }
            Message::Pong { t1, t2, t3 } => {
                self.clock.add(t1, t2, t3, now);
                if let Some(e) = self.clock.estimate() {
                    self.offset = Some(e.offset_ms);
                }
                Vec::new()
            }
            Message::Answer { id, result } => match result {
                AskResult::Done if self.then_skip.is_some_and(|(ask, _)| ask == id) => {
                    let item = self.then_skip.take().map(|(_, item)| item);
                    item.map(|item| self.ask(Action::Skip { item })).into_iter().collect()
                }
                AskResult::Denied => vec![Out::Note(Note::HostOnly)],
                AskResult::Full => vec![Out::Note(Note::QueueFull)],
                AskResult::Unsupported => vec![Out::Note(Note::NotHere)],
                _ => Vec::new(),
            },
            _ => Vec::new(),
        }
    }

    /// The room's queue for the player, after [`Out::Admitted`] and with every state.
    #[must_use]
    pub fn deck_queue(&self) -> Vec<(u64, crate::wire::TrackInfo)> {
        self.before.iter().chain(&self.queue).map(|q| (q.item, q.track.clone())).collect()
    }

    // ---------- the player ----------

    /// A few times a second.
    pub fn tick(&mut self, now: u64, deck: &dyn GuestDeck) -> Vec<Out> {
        // Woken up: what the host sent meanwhile is read first.
        if now.saturating_sub(self.ticked) > crate::WAKE_GAP_MS {
            self.heard = self.heard.max(now.saturating_sub(crate::SILENCE_MS - crate::WAKE_GRACE_MS));
        }
        self.ticked = now;
        if let Some(at) = self.lost_at {
            // The player goes on with what it has.
            return if now.saturating_sub(at) >= RETURN_MS {
                vec![Out::Over(End::Lost)]
            } else {
                Vec::new()
            };
        }
        if !self.admitted {
            return if now.saturating_sub(self.since) >= WAIT_MS {
                vec![Out::Over(End::NoAnswer)]
            } else {
                Vec::new()
            };
        }
        if !self.knocking && now.saturating_sub(self.heard) > crate::SILENCE_MS {
            self.lost_at = Some(now);
            return vec![Out::Silent, Out::Changed];
        }
        let mut out = Vec::new();
        if self.clock.ping_due(now) {
            self.clock.ping_sent(now);
            out.push(Out::Send(Message::Ping { t1: now }));
        }
        let unsynced = self.follow.is_unsynced();
        if let Some(offset) = self.offset {
            out.extend(self.steer(now, offset, deck));
            let speed = self.follow.speed();
            // A hair's breadth is not worth telling.
            if (speed - self.speed).abs() > 0.000_5 || (speed == 1.0 && self.speed != 1.0) {
                self.speed = speed;
                deck.set_speed(speed);
            }
        }
        if unsynced != self.follow.is_unsynced() {
            out.push(Out::Changed);
        }
        out.extend(self.report(now, &deck.spot()));
        out
    }

    fn steer(&mut self, now: u64, offset: i64, deck: &dyn GuestDeck) -> Vec<Out> {
        let spot = deck.spot();
        let Some(plan) = self.plan.clone() else {
            if matches!(spot.state, Playing::Playing | Playing::Loading | Playing::Stalled) {
                self.ran = false;
                deck.pause();
            }
            return Vec::new();
        };
        let track = self.queue.iter().find(|q| q.item == plan.item).map(|q| &q.track);
        if track.is_none_or(|t| t.id != plan.track) {
            return self.ask_sync(now);
        }
        if track.is_some_and(|t| t.host_only) {
            // The host's own file: silence until the next one.
            if spot.item != Some(plan.item) {
                deck.load(plan.item, 0, false);
            }
            return Vec::new();
        }
        // Asleep by the timer, or a pause that did not come from here.
        // The timer may have stopped at the start of the next item already.
        if spot.state == Playing::Paused && self.ran && plan.playing {
            self.own_pause = true;
            self.ran = false;
        }
        if self.own_pause {
            return Vec::new();
        }
        let common = now.saturating_add_signed(offset);
        if spot.item != Some(plan.item) {
            if self.at_the_border(&spot, &plan, common) {
                return Vec::new();
            }
            self.load(now, offset, &plan, deck);
            return Vec::new();
        }
        if spot.state == Playing::Failed {
            if self.try_again(now, plan.item) {
                self.load(now, offset, &plan, deck);
            }
            return Vec::new();
        }
        if spot.live {
            // A broadcast has no common place: everyone plays its edge.
            match (plan.playing, spot.state) {
                (true, Playing::Paused | Playing::Idle) => deck.play(),
                (false, Playing::Playing | Playing::Loading | Playing::Stalled) => deck.pause(),
                _ => {}
            }
            return Vec::new();
        }
        if spot.state == Playing::Loading && plan.playing {
            // Finding the stream takes seconds: it is to begin where the room is by then.
            if now.saturating_sub(self.begun) >= MOVE_LOAD_EVERY_MS {
                self.begun = now;
                let at = self.follow.start(now, &plan, offset);
                if spot.duration_ms == 0 || at < spot.duration_ms {
                    deck.seek(at);
                }
            }
            return Vec::new();
        }
        let measured = (spot.state == Playing::Playing && spot.heard).then_some(spot.pos_ms);
        let measured = measured.or((spot.state == Playing::Paused).then_some(spot.pos_ms));
        if plan.playing {
            match spot.state {
                Playing::Paused => {
                    // From the common place at once, not from where the pause was.
                    self.ran = false;
                    let at = self.follow.resume(now, &plan, offset);
                    deck.seek(at);
                    deck.play();
                    return Vec::new();
                }
                // Played to its end a little before the host.
                Playing::Idle => {
                    if spot.duration_ms == 0 || plan.position(common) + crate::BORDER_MS < spot.duration_ms {
                        self.load(now, offset, &plan, deck);
                    }
                    return Vec::new();
                }
                Playing::Playing if spot.heard => self.ran = true,
                _ => {}
            }
        } else if matches!(spot.state, Playing::Playing | Playing::Stalled | Playing::Loading) {
            self.ran = false;
            deck.pause();
        }
        if let Correction::JumpTo(ms) = self.follow.step(now, measured, &plan, offset)
            && (spot.duration_ms == 0 || ms < spot.duration_ms)
        {
            tracing::info!(away_ms = self.away(common, &plan, &spot), "too far from the room: jumping");
            deck.seek(ms);
        }
        Vec::new()
    }

    fn away(&self, common: u64, plan: &Plan, spot: &Spot) -> i64 {
        let d = i128::from(spot.pos_ms) - i128::from(plan.position(common));
        i64::try_from(d).unwrap_or_default()
    }

    fn load(&mut self, now: u64, offset: i64, plan: &Plan, deck: &dyn GuestDeck) {
        self.ran = false;
        self.begun = now;
        let at = self.follow.start(now, plan, offset);
        deck.load(plan.item, at, plan.playing);
    }

    /// Whether it is time to load a failed item once more.
    fn try_again(&mut self, now: u64, item: u64) -> bool {
        let (tries, failed_at) = match self.broken {
            Some((broken, tries, at)) if broken == item => (tries, at.unwrap_or(now)),
            _ => (0, now),
        };
        let due = RETRY_MS.get(tries).is_some_and(|wait| now.saturating_sub(failed_at) >= *wait);
        self.broken = Some(if due { (item, tries + 1, None) } else { (item, tries, Some(failed_at)) });
        if due {
            tracing::info!(attempt = tries + 1, "a room's track did not load: trying again");
        }
        due
    }

    /// Whether the player and the plan are on two sides of the same track change, each moving on
    /// by itself: loading now would cut the gapless transition.
    fn at_the_border(&self, spot: &Spot, plan: &Plan, common: u64) -> bool {
        let place = |item: u64| self.queue.iter().position(|q| q.item == item);
        let Some(here) = spot.item else { return false };
        if !plan.playing || !matches!(spot.state, Playing::Playing | Playing::Stalled) {
            return false;
        }
        match (place(here), place(plan.item)) {
            // Already on the next one while the host finishes this.
            (Some(h), Some(p)) if h == p + 1 => self
                .queue
                .get(p)
                .and_then(|q| q.track.duration_ms)
                .is_some_and(|d| plan.position(common) + crate::BORDER_MS >= d)
                && spot.pos_ms < crate::BORDER_MS,
            // Still finishing the one before; the host's queue may have dropped it already.
            (None, Some(0)) | (Some(_), Some(_)) => {
                spot.duration_ms > 0
                    && spot.pos_ms + crate::BORDER_MS >= spot.duration_ms
                    && plan.position(common) < crate::BORDER_MS
                    && place(here).is_none_or(|h| place(plan.item) == Some(h + 1))
            }
            _ => false,
        }
    }

    fn ask_sync(&mut self, now: u64) -> Vec<Out> {
        if self.sync_at.is_some_and(|at| now.saturating_sub(at) < SYNC_EVERY_MS) {
            return Vec::new();
        }
        self.sync_at = Some(now);
        vec![self.ask(Action::Sync)]
    }

    fn report(&mut self, now: u64, spot: &Spot) -> Vec<Out> {
        let host_only = self
            .queue
            .iter()
            .any(|q| Some(q.item) == spot.item && q.track.host_only);
        let state = match spot.state {
            _ if self.own_pause => Listening::Paused,
            _ if host_only => Listening::Unavailable,
            Playing::Failed if self.broken.is_none_or(|(_, tries, _)| tries < QUIET_TRIES) => Listening::Loading,
            Playing::Failed => Listening::Unavailable,
            Playing::Playing => Listening::Listening,
            Playing::Loading | Playing::Stalled => Listening::Loading,
            Playing::Idle | Playing::Paused => Listening::Paused,
        };
        if self.status == Some(state) || (self.status.is_some() && now.saturating_sub(self.status_at) < STATUS_EVERY_MS) {
            return Vec::new();
        }
        self.status = Some(state);
        self.status_at = now;
        let diff = self.follow.difference_ms().unwrap_or(0).clamp(-60_000, 60_000);
        vec![
            Out::Send(Message::Status { state, diff_ms: i32::try_from(diff).unwrap_or(0) }),
            Out::Changed,
        ]
    }

    // ---------- what he presses ----------

    fn ask(&mut self, action: Action) -> Out {
        self.next_ask = self.next_ask.wrapping_add(1);
        Out::Send(Message::Ask { id: self.next_ask, action })
    }

    pub fn press(&mut self, now: u64, press: Press, deck: &dyn GuestDeck) -> Vec<Out> {
        match press {
            Press::Aside => return self.step_aside(now, deck),
            Press::Back => return self.come_back(now, deck),
            // His own word about playing or pausing: the system's pause is over.
            Press::Toggle | Press::Play | Press::Pause => self.aside = false,
            _ => {}
        }
        let spot = deck.spot();
        let playing = self.plan.as_ref().is_some_and(|p| p.playing);
        let press = match press {
            Press::Toggle if self.own_pause || !playing => Press::Play,
            Press::Toggle => Press::Pause,
            other => other,
        };
        // His own pause ends without asking anybody.
        if press == Press::Play && self.own_pause {
            self.own_pause = false;
            self.ran = false;
            if self.is_away() {
                deck.play();
                return vec![Out::Changed];
            }
            if playing {
                return self.tick(now, deck);
            }
        }
        let own = !self.may_control();
        let Some(item) = self.plan.as_ref().map(|p| p.item).or(spot.item) else {
            return match press {
                Press::Add { tracks, next } => self.add(&tracks, next, deck).into_iter().collect(),
                Press::PlayTracks(tracks) => self.add(&tracks, true, deck).into_iter().collect(),
                _ => Vec::new(),
            };
        };
        let action = match press {
            Press::Pause if own => return self.pause_alone(now, deck),
            Press::Add { tracks, next } => return self.add(&tracks, next, deck).into_iter().collect(),
            Press::PlayTracks(tracks) => {
                let Some(add) = self.add(&tracks, !own, deck) else {
                    return vec![Out::Note(Note::NotHere)];
                };
                // Only once they are in the queue, or the room would lose its track for nothing.
                self.then_skip = (!own).then_some((self.next_ask, item));
                return vec![add];
            }
            Press::Other => return vec![Out::Note(Note::NotHere)],
            // Handled above.
            Press::Aside | Press::Back => return Vec::new(),
            _ if own => return vec![Out::Note(Note::HostOnly)],
            Press::Play | Press::Toggle => Action::Play { item },
            Press::Pause => Action::Pause { item },
            Press::Next => Action::Skip { item },
            Press::Prev => Action::Seek { item, pos_ms: 0 },
            Press::Seek(pos_ms) => Action::Seek { item, pos_ms: pos_ms.min(crate::MAX_TIME_MS) },
            Press::Jump(to) => Action::Play { item: to },
            Press::Remove(item) => Action::Remove { item },
            Press::Place(item, after) => Action::Move { item, after },
        };
        vec![self.ask(action)]
    }

    /// Stops for himself; the others hear of it at once.
    fn pause_alone(&mut self, now: u64, deck: &dyn GuestDeck) -> Vec<Out> {
        self.own_pause = true;
        self.ran = false;
        deck.pause();
        self.report(now.max(self.status_at.saturating_add(STATUS_EVERY_MS)), &deck.spot())
    }

    fn step_aside(&mut self, now: u64, deck: &dyn GuestDeck) -> Vec<Out> {
        // Not let in, the player is his own; stopped already, his own pause stays his.
        if !self.admitted || self.own_pause {
            return Vec::new();
        }
        self.aside = true;
        self.pause_alone(now, deck)
    }

    fn come_back(&mut self, now: u64, deck: &dyn GuestDeck) -> Vec<Out> {
        if !std::mem::take(&mut self.aside) {
            return Vec::new();
        }
        self.own_pause = false;
        self.ran = false;
        if self.is_away() {
            // Without the host he goes on as the room did when last heard of.
            if self.plan.as_ref().is_some_and(|p| p.playing) {
                deck.play();
            }
            return vec![Out::Changed];
        }
        let mut out = self.tick(now, deck);
        out.push(Out::Changed);
        out
    }

    /// `None` when none of the tracks can be played by the others.
    fn add(&mut self, tracks: &[TrackId], next: bool, deck: &dyn GuestDeck) -> Option<Out> {
        let ids: Vec<TrackId> = tracks
            .iter()
            .filter(|t| playable_everywhere(t.as_str()))
            .take(MAX_ADD)
            .cloned()
            .collect();
        let mut tracks = deck.describe(&ids);
        for t in &mut tracks {
            t.artists.truncate(crate::wire::MAX_ARTISTS);
        }
        while !tracks.is_empty() {
            let ask = Message::Ask {
                id: self.next_ask.wrapping_add(1),
                action: Action::Add { tracks: tracks.clone(), next },
            };
            match encode(&ask) {
                Ok(b) if b.len() <= MAX_FRAME => {
                    self.next_ask = self.next_ask.wrapping_add(1);
                    return Some(Out::Send(ask));
                }
                _ => tracks.truncate(tracks.len() / 2),
            }
        }
        None
    }
}
