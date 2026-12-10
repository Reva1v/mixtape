//! Live look at the discovery pool without playing anything (specs/012-discovery-game).
//!
//! `cargo run -p mixtape-sync --example discover_probe -- <cookies.txt> [library.db] [round size]`
//!
//! Builds the pool the game would build (at most 14 YouTube requests), then prints the ranked
//! songs with the reason each card would show, the drop report and the first round. Without
//! `library.db` the taste is empty and the pool is what is popular; pass **a copy** of the
//! library file to see what the owner's history changes (opening a database migrates it, so never
//! point this at the live one). Nothing is stored and no sound is played. This is an owner or
//! after-merge check: the test suite never runs it and agents do not run it on a real account.

use mixtape_library::Db;
use mixtape_library::discover::{RESERVE, Reason, preview_window, round};
use mixtape_sync::discover::build_pool;
use mixtape_yt::auth::Cookies;
use mixtape_yt::innertube::InnerTube;
use std::path::PathBuf;
use std::time::Instant;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().collect();
    let Some(cookies_path) = args.get(1) else {
        eprintln!("usage: discover_probe <cookies.txt> [library.db copy] [round size]");
        std::process::exit(2);
    };
    let n: usize = args.get(3).and_then(|s| s.parse().ok()).unwrap_or(10);

    let scratch =
        std::env::temp_dir().join(format!("mixtape-discover-probe-{}", std::process::id()));
    std::fs::create_dir_all(&scratch)?;
    let db_path: PathBuf = args
        .get(2)
        .map_or_else(|| scratch.join("empty.db"), PathBuf::from);
    let db = Db::open(&db_path)?;

    let yt = InnerTube::new("ru", "RU")?;
    yt.set_cookies(Some(Cookies::parse(&std::fs::read_to_string(
        cookies_path,
    )?)?));

    let now = mixtape_library::repo::now_ms();
    let started = Instant::now();
    let pool = build_pool(&yt, &db, now, now as u64, n).await?;
    println!(
        "pool in {:?}: {} songs, {} calls ({} failed), widened: {}, empty history: {}",
        started.elapsed(),
        pool.ranked.len(),
        pool.stats.calls,
        pool.stats.failed,
        pool.widened,
        pool.empty_history,
    );
    println!("dropped: {:?}", pool.report);

    println!("\nranked (top 40):");
    for (i, r) in pool.ranked.iter().take(40).enumerate() {
        let c = &r.candidate;
        let hits: Vec<String> = c
            .hits
            .iter()
            .map(|h| format!("{:?}#{}", h.kind, h.rank))
            .collect();
        println!(
            "{:>3}. {:.3} {:<28} {} - {} [{}s{}] {}",
            i + 1,
            r.score,
            reason(&r.reason),
            c.artists.join(", "),
            c.title,
            c.duration_ms / 1000,
            if c.is_video { ", clip" } else { "" },
            hits.join(" "),
        );
    }

    let (cards, spare) = round(&pool.ranked, n, RESERVE, pool.rules.per_artist);
    println!(
        "\nround of {n}: {} cards and {} in reserve",
        cards.len(),
        spare.len()
    );
    for r in &cards {
        let (start, len) = preview_window(r.candidate.duration_ms);
        println!(
            "  {} - {}  (fragment {}s + {}s)  {}",
            r.candidate.artists.join(", "),
            r.candidate.title,
            start / 1000,
            len / 1000,
            reason(&r.reason)
        );
    }
    std::fs::remove_dir_all(&scratch).ok();
    Ok(())
}

fn reason(r: &Reason) -> String {
    match r {
        Reason::LikeArtist(a) => format!("like {a}"),
        Reason::NewRelease => "new release".into(),
        Reason::Chart(n) => format!("chart #{n}"),
        Reason::ForYou => "for you".into(),
        Reason::Popular => "popular".into(),
    }
}
