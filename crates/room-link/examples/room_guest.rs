//! A guest without a player, the other half of `room_host`: knocks at a real room, prints the
//! room's plan and the members' states, and asks what is written into a file. No sound, no windows.
//!
//! ```text
//! cargo run -p mixtape-room-link --example room_guest -- <file with the invitation> <command file>
//! ```
//!
//! Commands, a line each, are read as they are appended: `play`, `pause`, `leave`.

use mixtape_core::TrackId;
use mixtape_room::deck::{GuestDeck, Spot};
use mixtape_room::guest::{Guest, Out, Press};
use mixtape_room::wire::{self, Message, TrackInfo};
use mixtape_room::invite;
use mixtape_room_link as link;
use std::time::{Duration, Instant};

/// Hears nothing: only what the room says is of interest.
struct Deaf;

impl GuestDeck for Deaf {
    fn spot(&self) -> Spot {
        Spot::default()
    }
    fn set_queue(&self, _items: Vec<(u64, TrackInfo)>) {}
    fn load(&self, _item: u64, _ms: u64, _play: bool) -> bool {
        true
    }
    fn play(&self) {}
    fn pause(&self) {}
    fn seek(&self, _ms: u64) {}
    fn set_speed(&self, _speed: f32) {}
    fn describe(&self, _tracks: &[TrackId]) -> Vec<TrackInfo> {
        Vec::new()
    }
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [invitation, commands] = args.as_slice() else {
        return Err("needs the file with the invitation and the command file".into());
    };
    let to = invite::find_in_text(&std::fs::read_to_string(invitation)?).map_err(|e| format!("{e:?}"))?;
    let endpoint = link::Guest::open(&link::Options { relay_only: true, ..Default::default() }).await?;
    let opened = Instant::now();
    let now = || opened.elapsed().as_millis() as u64;
    let mut me = Guest::new(0, "PC guest".into(), "probe".into(), to.secret);
    let hello = wire::encode(&me.hello())?;
    let link = endpoint.connect(&to.host_key, to.relay.as_deref(), &hello, Duration::from_secs(30)).await?;
    println!("connected");
    let (mut tx, mut link) = link.split();
    // On its own: a read that is dropped halfway loses its frame.
    let (heard, mut rx) = tokio::sync::mpsc::unbounded_channel();
    tokio::spawn(async move {
        while let Ok(body) = link.recv().await {
            if heard.send(body).is_err() {
                break;
            }
        }
    });
    let mut out = me.connected(now());
    let mut done = std::fs::read_to_string(commands).unwrap_or_default().lines().count();
    let mut tick = tokio::time::interval(Duration::from_millis(100));
    loop {
        for o in out.drain(..) {
            match o {
                // The greeting went with the connection.
                Out::Send(Message::Hello { .. }) => {}
                Out::Send(m) => tx.send(&wire::encode(&m)?).await?,
                Out::Over(end) => {
                    println!("over: {end:?}");
                    return Ok(());
                }
                Out::Admitted => println!("admitted"),
                Out::Note(n) => println!("note: {n:?}"),
                Out::Silent => println!("silent"),
                Out::Changed => {}
            }
        }
        out = tokio::select! {
            body = rx.recv() => {
                let Some(body) = body else { println!("cut off"); return Ok(()) };
                let m = wire::decode(&body)?;
                match &m {
                    Message::State { plan, members, .. } => println!("[{:>6} ms] state: {plan:?} members {:?}", now(), members.iter().map(|m| m.state).collect::<Vec<_>>()),
                    Message::Plan(plan) => println!("[{:>6} ms] {plan:?}", now()),
                    _ => {}
                }
                me.message(now(), m, &Deaf)
            }
            _ = tick.tick() => {
                let text = std::fs::read_to_string(commands).unwrap_or_default();
                let mut out = me.tick(now(), &Deaf);
                for line in text.lines().skip(done) {
                    println!("[{:>6} ms] > {line}", now());
                    match line.trim() {
                        "play" => out.extend(me.press(now(), Press::Play, &Deaf)),
                        "pause" => out.extend(me.press(now(), Press::Pause, &Deaf)),
                        "leave" => return Ok(()),
                        other => println!("unknown: {other}"),
                    }
                }
                done = done.max(text.lines().count());
                out
            }
        };
    }
}
