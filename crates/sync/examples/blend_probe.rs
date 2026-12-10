//! Live check of a mix from several seeds (spec 011), without playing anything: fetches the radio
//! of each seed, blends them, prints what came out and runs one continuation round.
//! `cargo run -p mixtape-sync --example blend_probe -- <cookies.txt> <video id> [<video id> ...]`
//! (1 to 5 ids). Owner / after-merge check: it talks to YouTube Music with the account's cookies,
//! so agents and tests never run it. It writes to a throw-away library in the temp directory.

use mixtape_artwork::CoverStore;
use mixtape_core::TrackId;
use mixtape_library::{DataPaths, Db, repo};
use mixtape_player::MixSession;
use mixtape_sync::radio_mix::{self, MAX_SEEDS};
use mixtape_yt::auth::Cookies;
use mixtape_yt::innertube::InnerTube;
use std::time::Instant;

/// How many blended titles are listed.
const SHOWN: usize = 30;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().collect();
    if args.len() < 3 || args.len() > 2 + MAX_SEEDS {
        return Err(format!("usage: blend_probe <cookies.txt> <1..={MAX_SEEDS} video ids>").into());
    }
    let text = std::fs::read_to_string(&args[1])?;
    let seeds: Vec<TrackId> = args[2..].iter().map(|s| TrackId(s.clone())).collect();

    let dir = std::env::temp_dir().join(format!("mixtape-blend-probe-{}", std::process::id()));
    let paths = DataPaths::at(&dir)?;
    let db = Db::open(&paths.db)?;
    let covers = CoverStore::new(&paths.covers);
    let yt = InnerTube::new("ru", "RU")?;
    yt.set_cookies(Some(Cookies::parse(&text)?));
    let source_of = |id: &TrackId| id.clone();

    // The raw radios, only to say which feed each blended track came from.
    let mut raw: Vec<Vec<TrackId>> = Vec::new();
    for seed in &seeds {
        let t = Instant::now();
        match yt.radio(seed).await {
            Ok(page) => {
                println!(
                    "radio {seed}: {} tracks, {} chips, continues {} ({:?})",
                    page.tracks.len(),
                    page.chips.len(),
                    page.continuation.is_some(),
                    t.elapsed()
                );
                raw.push(page.tracks.into_iter().map(|t| t.id).collect());
            }
            Err(e) => {
                println!("radio {seed}: failed: {e}");
                raw.push(Vec::new());
            }
        }
    }
    let feed_of = |id: &TrackId| raw.iter().position(|r| r.contains(id));

    let t = Instant::now();
    let blend = match radio_mix::start(&yt, yt.http(), &db, &covers, &seeds, &source_of).await {
        Ok(b) => b,
        Err(e) => {
            println!(
                "start failed ({:?}): {e}, failed seeds {:?}",
                e.kind, e.failed
            );
            return Ok(());
        }
    };
    println!(
        "\nblend in {:?}: seeds {:?}, failed {:?}, {} tracks, chips {}, extra feeds {}",
        t.elapsed(),
        blend.seeds,
        blend.failed,
        blend.page.tracks.len(),
        blend.page.chips.len(),
        blend.page.more_feeds.len()
    );
    let titles = |ids: &[TrackId]| -> Result<Vec<String>, Box<dyn std::error::Error>> {
        let rows = db.read(|c| repo::tracks_by_ids(c, ids))?;
        Ok(ids
            .iter()
            .map(|id| {
                let row = rows.iter().find(|t| &t.id == id);
                let who = row
                    .and_then(|t| t.artists.first())
                    .map_or("?", |a| a.name.as_str());
                let what = row.map_or("?", |t| t.title.as_str());
                let feed = feed_of(id).map_or("-".to_string(), |f| f.to_string());
                format!("[{feed}] {who} - {what}")
            })
            .collect())
    };
    for line in titles(&blend.page.tracks[..blend.page.tracks.len().min(SHOWN)])? {
        println!("  {line}");
    }

    // One continuation round through a session, as the player does it.
    let queue_seeds = blend.queue_order(&seeds);
    let Some((mut session, queued)) = MixSession::start_seeds(queue_seeds, blend.page, None) else {
        return Ok(());
    };
    let Some(req) = session.begin_more(0) else {
        println!("\nno feed continues");
        return Ok(());
    };
    let t = Instant::now();
    let page = radio_mix::more(&yt, yt.http(), &db, &covers, &req, &queued, &source_of).await?;
    println!(
        "\nmore in {:?}: {} cursors asked, {} answered, {} new tracks",
        t.elapsed(),
        req.cursors.len(),
        page.updates.len(),
        page.tracks.len()
    );
    let fresh = session.accept_more(req.generation, page);
    for line in titles(&fresh[..fresh.len().min(10)])? {
        println!("  {line}");
    }
    println!("still continuing: {}", session.can_continue());
    std::fs::remove_dir_all(&dir).ok();
    Ok(())
}
