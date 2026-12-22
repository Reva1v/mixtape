//! Joins a real broadcast and decodes what arrived, headless (no sound, no files, no account):
//! `cargo run -p mixtape-sync --example live_probe -- [video id] [seconds]`
//!
//! Resolves with the direct clients, like the phone, first with a `visitorData` as the apps do
//! (`NO_VISITOR=1`: without); prints the time to the first playable moment, what arrived and when,
//! and the decoded frames. A segment is about 5 s; 233 and the lightest muxed streams are HE-AAC,
//! which decodes at half the rate.

use mixtape_audio::LiveBuffer;
use mixtape_core::TrackId;
use mixtape_sync::live::LiveFill;
use mixtape_yt::innertube::InnerTube;
use mixtape_yt::direct::{DEFAULT_CLIENTS, DirectResolver, parse_clients};
use std::time::{Duration, Instant};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let id = TrackId::new(args.next().unwrap_or_else(|| "rFZHOHl-L8A".into()));
    let secs: u64 = args.next().and_then(|s| s.parse().ok()).unwrap_or(40);

    let start = Instant::now();
    let resolver = DirectResolver::new(reqwest::Client::new(), parse_clients(DEFAULT_CLIENTS)?, "en", "US");
    if std::env::var_os("NO_VISITOR").is_none() {
        let info = InnerTube::new("en", "US")?.track_info(&id).await?;
        println!("visitorData: {}", info.visitor_data.is_some());
        resolver.set_visitor_data(info.visitor_data);
    }
    let (stream, client) = resolver.resolve_with_client(&id).await?;
    println!("resolved by {client} in {} ms, live: {}", start.elapsed().as_millis(), stream.is_live());
    if !stream.is_live() {
        return Err("not a broadcast now".into());
    }

    if let Ok(path) = std::env::var("LIVE_PROBE_URL_FILE") {
        std::fs::write(path, &stream.url)?;
    }

    let buffer = LiveBuffer::new();
    // Holds everything that arrives, so the whole run can be decoded.
    let hold = buffer.reader();
    let fill = LiveFill::start(reqwest::Client::new(), stream.url, buffer.clone(), || println!("link expired"));
    while !buffer.can_open() {
        if fill.done() || start.elapsed() > Duration::from_secs(30) {
            return Err(format!("nothing to play: {:?}", buffer.state()).into());
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let ready = Instant::now();
    let mut had = 0;
    println!("playable after {} ms", start.elapsed().as_millis());
    for _ in 0..secs {
        tokio::time::sleep(Duration::from_secs(1)).await;
        let bytes = buffer.len();
        if bytes != had {
            println!("  {:>5.1} s: {bytes} bytes, {} segments", ready.elapsed().as_secs_f64(), buffer.segments());
            had = bytes;
        }
    }
    fill.cancel();
    buffer.finish();
    let (bytes, segments) = (buffer.len(), buffer.segments() as f64);
    let frames = mixtape_audio::decode_live_to_end(&buffer)?;
    drop(hold);
    println!(
        "{bytes} bytes ({:.0} kbit/s), {frames} frames ({:.1} s at 44.1 kHz) in {:.1} s of listening",
        bytes as f64 * 8.0 / 1000.0 / (segments * 5.0),
        frames as f64 / 44_100.0,
        ready.elapsed().as_secs_f64(),
    );
    Ok(())
}
