//! A host and a guest in virtual time: an hour of natural track changes, 10 seeks, 10 skips and
//! 3 pauses, over a network with delay, jitter, loss and unequal directions, with both
//! monotonic clocks and both sound cards off by 100 ppm. The limits are SC-002 and measure D of
//! design.md: within 300 ms for 95 % of the playing time, and after the first 5 s of a track at
//! most one correcting jump in 5 minutes.

use mixtape_core::TrackId;
use mixtape_room::clock::ClockFilter;
use mixtape_room::follow::{Correction, Follow};
use mixtape_room::plan::{Plan, accept};
use mixtape_room::wire::{Message, decode, encode};
use std::collections::VecDeque;

const HOUR_MS: u64 = 60 * 60 * 1000;
const TICK_MS: u64 = 10;
/// How often the guest's app asks the correction rules.
const STEP_MS: u64 = 200;
const PLAN_EVERY_MS: u64 = 10_000;

/// xorshift64*: the same run for the same seed.
struct Random(u64);

impl Random {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    fn between(&mut self, low: u64, high: u64) -> u64 {
        low + self.next() % (high - low + 1)
    }

    /// In `-spread..=spread`.
    fn noise(&mut self, spread: u64) -> f64 {
        self.between(0, 2 * spread) as f64 - spread as f64
    }
}

#[derive(Debug, Clone, Copy)]
struct Network {
    /// One-way delay from the guest to the host.
    up_ms: u64,
    down_ms: u64,
    jitter_ms: u64,
    /// Messages in a hundred lost once: the reliable stream sends them again later, and
    /// everything behind them waits.
    loss: u64,
}

/// One direction of the stream: in order, as QUIC gives it.
#[derive(Default)]
struct Pipe {
    queue: VecDeque<(u64, Vec<u8>)>,
    last: u64,
}

impl Pipe {
    fn send(
        &mut self,
        now: u64,
        delay: u64,
        network: Network,
        rng: &mut Random,
        message: &Message,
    ) {
        let mut at = now + delay + rng.between(0, network.jitter_ms);
        if rng.between(1, 100) <= network.loss {
            at += rng.between(300, 1_200);
        }
        self.last = self.last.max(at);
        self.queue.push_back((self.last, encode(message).unwrap()));
    }

    fn receive(&mut self, now: u64) -> Option<Message> {
        if self.queue.front().is_some_and(|(at, _)| *at <= now) {
            return self
                .queue
                .pop_front()
                .map(|(_, body)| decode(&body).unwrap());
        }
        None
    }
}

struct Tracks {
    length: Vec<u64>,
    /// Where each starts on one line through the whole queue.
    start: Vec<u64>,
}

impl Tracks {
    fn new(rng: &mut Random) -> Self {
        let length: Vec<u64> = (0..100).map(|_| rng.between(150_000, 300_000)).collect();
        let start = length.iter().scan(0, |at, l| {
            let start = *at;
            *at += l;
            Some(start)
        });
        Self {
            start: start.collect(),
            length,
        }
    }
}

struct Player {
    item: usize,
    pos: f64,
    playing: bool,
    /// Silent until this moment, then heard from `pos`.
    loading_until: Option<u64>,
}

struct Latency {
    load_ms: u64,
    seek_ms: u64,
    jitter_ms: u64,
}

#[derive(Debug, Default)]
struct Report {
    /// Share of the host's playing time with the guest heard within 300 ms.
    within: f64,
    /// Of the time both are heard on the same track.
    p50: f64,
    p95: f64,
    p99: f64,
    loads: u32,
    jumps: u32,
    /// Correcting jumps later than 5 s after a track start, seek or resume, at minutes.
    late_jumps: Vec<f64>,
    marked_unsynced: u32,
}

#[derive(Clone, Copy)]
enum Event {
    Seek,
    Skip,
    Pause,
}

fn run(seed: u64, network: Network, host_fast: bool) -> Report {
    let rng = &mut Random(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
    let tracks = Tracks::new(rng);
    let drift = if host_fast { 1e-4 } else { -1e-4 };
    // Monotonic clocks: the host's starts with the room, the guest's long before it.
    let host_clock = |t: u64| (t as f64 * (1.0 + drift)) as u64;
    let guest_clock = |t: u64| 7_654_321 + (t as f64 * (1.0 - drift)) as u64;
    let latency = Latency {
        load_ms: 700,
        seek_ms: 250,
        jitter_ms: 80,
    };

    let mut events: Vec<(u64, Event)> = [(Event::Seek, 10), (Event::Skip, 10), (Event::Pause, 3)]
        .into_iter()
        .flat_map(|(event, n)| std::iter::repeat_n(event, n))
        .map(|event| (rng.between(60_000, HOUR_MS - 60_000), event))
        .collect();
    events.sort_by_key(|(at, _)| *at);
    let mut events: VecDeque<_> = events.into();

    let mut host = Player {
        item: 0,
        pos: 0.0,
        playing: true,
        loading_until: None,
    };
    let mut revision = 1;
    let mut resume_at = None;
    let mut next_plan_at = 0;
    // A track start, seek or resume: the 5 seconds allowed count from here.
    let mut changed_at = 0;

    let mut guest = Player {
        item: usize::MAX,
        pos: 0.0,
        playing: true,
        loading_until: None,
    };
    let mut clock = ClockFilter::new();
    clock.reset(guest_clock(0));
    let mut follow = Follow::new();
    let mut plan: Option<Plan> = None;
    let (mut up, mut down) = (Pipe::default(), Pipe::default());

    let mut report = Report::default();
    let mut differences = Vec::new();
    let (mut counted, mut within) = (0u64, 0u64);
    let mut heard_once = false;

    for t in (0..HOUR_MS).step_by(TICK_MS as usize) {
        let dt = TICK_MS as f64;
        // The host.
        let mut changed = false;
        if host.playing {
            host.pos += dt * (1.0 + drift);
            if host.pos >= tracks.length[host.item] as f64 {
                host.pos -= tracks.length[host.item] as f64;
                host.item += 1;
                changed = true;
            }
        }
        if resume_at.is_some_and(|at| t >= at) {
            resume_at = None;
            host.playing = true;
            changed = true;
        }
        if events.front().is_some_and(|(at, _)| *at <= t) && host.playing {
            let (_, event) = events.pop_front().unwrap();
            match event {
                Event::Seek => host.pos = rng.between(0, tracks.length[host.item] - 20_000) as f64,
                Event::Skip => (host.item, host.pos) = (host.item + 1, 0.0),
                Event::Pause => {
                    host.playing = false;
                    resume_at = Some(t + rng.between(5_000, 40_000));
                }
            }
            changed = true;
        }
        if changed {
            revision += 1;
            changed_at = t;
        }
        if changed || t >= next_plan_at {
            next_plan_at = t + PLAN_EVERY_MS;
            let message = Message::Plan(Plan {
                epoch: 1,
                revision,
                item: host.item as u64,
                track: TrackId::new(format!("track{}", host.item)),
                anchor_pos_ms: (host.pos + rng.noise(10)).max(0.0) as u64,
                anchor_at: host_clock(t),
                playing: host.playing,
            });
            down.send(t, network.down_ms, network, rng, &message);
        }
        while let Some(message) = up.receive(t) {
            if let Message::Ping { t1 } = message {
                // The wire allows a day: the guest's times are since it joined.
                let pong = Message::Pong {
                    t1,
                    t2: host_clock(t),
                    t3: host_clock(t) + 1,
                };
                down.send(t, network.down_ms, network, rng, &pong);
            }
        }

        // The guest's player.
        if guest.loading_until.is_some_and(|at| t >= at) {
            guest.loading_until = None;
        }
        if guest.loading_until.is_none() && guest.playing && guest.item != usize::MAX {
            guest.pos += dt * (1.0 - drift) * f64::from(follow.speed());
            // Gapless: the next track is prepared.
            if guest.pos >= tracks.length[guest.item] as f64 {
                guest.pos -= tracks.length[guest.item] as f64;
                guest.item += 1;
            }
        }

        // The guest's link and clock.
        let local = guest_clock(t);
        let joined = local - 7_654_321;
        if clock.ping_due(local) {
            clock.ping_sent(local);
            up.send(
                t,
                network.up_ms,
                network,
                rng,
                &Message::Ping { t1: joined },
            );
        }
        let mut new_plan = false;
        while let Some(message) = down.receive(t) {
            match message {
                Message::Plan(new) => new_plan |= accept(&mut plan, new),
                Message::Pong { t1, t2, t3 } => {
                    clock.add(t1 + 7_654_321, t2, t3, local);
                }
                _ => {}
            }
        }
        let (Some(plan), Some(estimate)) = (&plan, clock.estimate()) else {
            continue;
        };
        let offset = estimate.offset_ms;

        // The guest's app.
        let item = plan.item as usize;
        let expected = plan.position(local.saturating_add_signed(offset));
        let first = guest.item == usize::MAX;
        if (new_plan || first) && guest.item != item {
            let ending = !first
                && item == guest.item + 1
                && tracks.length[guest.item] as f64 - guest.pos < 3_000.0;
            let ahead = !first
                && guest.item == item + 1
                && guest.pos < 3_000.0
                && expected + 3_000 > tracks.length[item];
            if !ending && !ahead {
                let pos = follow.start(local, plan, offset);
                let delay = latency.load_ms + rng.between(0, 2 * latency.jitter_ms);
                guest = Player {
                    item,
                    pos: pos as f64,
                    playing: plan.playing,
                    loading_until: Some(t + delay - latency.jitter_ms),
                };
                report.loads += 1;
            }
        }
        if guest.item == item {
            guest.playing = plan.playing;
        }
        if t % STEP_MS == 0 {
            let measured = (guest.item == item && guest.loading_until.is_none())
                .then(|| (guest.pos + rng.noise(15)).max(0.0) as u64);
            match follow.step(local, measured, plan, offset) {
                Correction::Nothing => {}
                Correction::MarkUnsynced => report.marked_unsynced += 1,
                Correction::JumpTo(pos) => {
                    report.jumps += 1;
                    if t - changed_at > 5_000 {
                        report.late_jumps.push(t as f64 / 60_000.0);
                    }
                    let delay = latency.seek_ms + rng.between(0, 2 * latency.jitter_ms);
                    guest = Player {
                        item,
                        pos: pos as f64,
                        playing: plan.playing,
                        loading_until: Some(t + delay - latency.jitter_ms),
                    };
                }
            }
        }

        // What is heard, on one line through the queue.
        let heard = guest.loading_until.is_none() && guest.playing;
        heard_once |= heard;
        if heard_once && host.playing {
            counted += 1;
            let line = |p: &Player| tracks.start[p.item] as f64 + p.pos;
            let difference = (line(&guest) - line(&host)).abs();
            if heard && difference <= 300.0 {
                within += 1;
            }
            if heard && guest.item == host.item {
                differences.push(difference);
            }
        }
    }

    differences.sort_by(f64::total_cmp);
    let at = |share: f64| differences[((differences.len() - 1) as f64 * share) as usize];
    report.within = within as f64 / counted as f64;
    (report.p50, report.p95, report.p99) = (at(0.5), at(0.95), at(0.99));
    assert!(events.len() <= 1, "the scenario ran");
    assert!(counted > HOUR_MS / TICK_MS * 8 / 10, "the guest listened");
    report
}

fn check(name: &str, network: Network) {
    for seed in 1..=4 {
        let r = run(seed, network, seed % 2 == 0);
        println!(
            "{name} seed {seed}: within 300 ms {:.2} %, p50 {:.0} ms, p95 {:.0} ms, p99 {:.0} ms, \
             loads {}, jumps {}, of them late {:?} (min), unsynced {}",
            r.within * 100.0,
            r.p50,
            r.p95,
            r.p99,
            r.loads,
            r.jumps,
            r.late_jumps,
            r.marked_unsynced
        );
        assert!(r.within >= 0.95, "{name} seed {seed}: {r:?}");
        // At most one in any five minutes.
        assert!(
            r.late_jumps.windows(2).all(|w| w[1] - w[0] >= 5.0),
            "{name} seed {seed}: {r:?}"
        );
    }
}

#[test]
fn an_hour_over_an_ordinary_network() {
    check(
        "ordinary",
        Network {
            up_ms: 40,
            down_ms: 90,
            jitter_ms: 30,
            loss: 2,
        },
    );
}

#[test]
fn an_hour_with_very_unequal_directions() {
    check(
        "unequal",
        Network {
            up_ms: 220,
            down_ms: 40,
            jitter_ms: 60,
            loss: 3,
        },
    );
}

#[test]
fn an_hour_over_a_bad_network() {
    check(
        "bad",
        Network {
            up_ms: 180,
            down_ms: 250,
            jitter_ms: 250,
            loss: 8,
        },
    );
}
