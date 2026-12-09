//! Which way serves each track, how long it takes, and does googlevideo hand out bytes?
//!
//! `cargo run -p mixtape-yt --example chain_probe -- [--ytdlp <exe>] [--deno <exe>]
//! [--cookies <cookies.txt>] <videoId>…`
//!
//! Defaults: `src-tauri/binaries/yt-dlp-x86_64-pc-windows-msvc.exe` and the deno next to it.
//! Per id it prints each direct client on its own (time, itag, size, lifetime), the direct
//! path as the chain uses it (all clients in order), yt-dlp anonymous and, with `--cookies`,
//! yt-dlp signed (time, itag), then the choice of the chain and a 64 KiB range GET of the
//! chosen link (status, bytes, time). It ends with a table: served directly n/N and the median
//! time to a link per way. It reads bytes only and plays nothing.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use mixtape_core::TrackId;
use mixtape_yt::chain::{ChainResolver, Way};
use mixtape_yt::direct::{DEFAULT_CLIENTS, DirectResolver, parse_clients};
use mixtape_yt::innertube::InnerTube;
use mixtape_yt::resolver::{Resolve, StreamResolver};
use mixtape_yt::visitor::{VisitedDirect, Visitor};

struct Args {
    ytdlp: PathBuf,
    deno: PathBuf,
    cookies: Option<PathBuf>,
    ids: Vec<String>,
}

fn parse_args() -> Args {
    let bin = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../src-tauri/binaries");
    let mut a = Args {
        ytdlp: bin.join("yt-dlp-x86_64-pc-windows-msvc.exe"),
        deno: bin.join("deno-x86_64-pc-windows-msvc.exe"),
        cookies: None,
        ids: Vec::new(),
    };
    let mut it = std::env::args().skip(1);
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--ytdlp" => a.ytdlp = it.next().map(PathBuf::from).unwrap_or_else(|| usage()),
            "--deno" => a.deno = it.next().map(PathBuf::from).unwrap_or_else(|| usage()),
            "--cookies" => a.cookies = Some(it.next().map(PathBuf::from).unwrap_or_else(|| usage())),
            id => a.ids.push(id.to_owned()),
        }
    }
    if a.ids.is_empty() {
        usage();
    }
    a
}

fn usage() -> ! {
    eprintln!(
        "usage: chain_probe [--ytdlp <exe>] [--deno <exe>] [--cookies <cookies.txt>] <videoId>…"
    );
    std::process::exit(2)
}

fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn ms(d: Duration) -> u128 {
    d.as_millis()
}

fn median(v: &mut [Duration]) -> Option<Duration> {
    if v.is_empty() {
        return None;
    }
    v.sort();
    Some(v[v.len() / 2])
}

fn ytdlp_resolver(args: &Args, tmp: &Path, cookies: Option<&str>) -> StreamResolver {
    let r = StreamResolver::new(args.ytdlp.clone(), args.deno.clone(), tmp.to_owned());
    r.set_cookies(cookies.map(str::to_owned));
    r
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args = parse_args();
    let cookies = match &args.cookies {
        Some(p) => Some(std::fs::read_to_string(p)?),
        None => None,
    };
    let tmp = std::env::temp_dir().join(format!("mixtape-chain-probe-{}", std::process::id()));
    let clients = parse_clients(DEFAULT_CLIENTS)?;
    // The visitor comes from an InnerTube that never gets cookies, as in the app.
    let it = Arc::new(InnerTube::new("ru", "RU")?);
    let plain = reqwest::Client::new();

    let mut direct_times: Vec<Duration> = Vec::new();
    let mut anon_times: Vec<Duration> = Vec::new();
    let mut signed_times: Vec<Duration> = Vec::new();
    let mut served_directly = 0usize;
    let total = args.ids.len();

    for raw in &args.ids {
        let id = TrackId::new(raw.as_str());
        println!("== {id}");

        // Each direct client on its own, with a visitorData taken for this track.
        let visitor = it.track_info(&id).await.ok().and_then(|i| i.visitor_data);
        for c in &clients {
            let one = DirectResolver::new(it.http().clone(), vec![c.clone()], "ru", "RU");
            one.set_visitor_data(visitor.clone());
            let t = Instant::now();
            match one.resolve_with_client(&id).await {
                Ok((s, _)) => println!(
                    "   direct {:<16} {:>5} ms  itag {} {:?} bytes, lives {} min",
                    c.name,
                    ms(t.elapsed()),
                    s.itag,
                    s.size,
                    s.expires_at.saturating_sub(now_unix()) / 60
                ),
                Err(e) => println!("   direct {:<16} {:>5} ms  {e}", c.name, ms(t.elapsed())),
            }
        }

        // The direct path as the chain uses it: every client in order, shared visitorData.
        let make_direct = || {
            let direct = DirectResolver::new(it.http().clone(), clients.clone(), "ru", "RU");
            VisitedDirect::new(direct, Visitor::from_innertube(it.clone()))
        };
        let t = Instant::now();
        match make_direct().resolve(&id).await {
            Ok((s, client)) => {
                direct_times.push(t.elapsed());
                println!(
                    "   direct (in order) {:>5} ms  {client}, itag {}",
                    ms(t.elapsed()),
                    s.itag
                );
            }
            Err(e) => println!("   direct (in order) {:>5} ms  {e}", ms(t.elapsed())),
        }

        // yt-dlp anonymous and, with cookies, signed (fresh resolvers: nothing cached).
        let t = Instant::now();
        match ytdlp_resolver(&args, &tmp, None).resolve_one(&id).await {
            Ok(s) => {
                anon_times.push(t.elapsed());
                println!(
                    "   yt-dlp anonymous  {:>5} ms  itag {}",
                    ms(t.elapsed()),
                    s.itag
                );
            }
            Err(e) => println!("   yt-dlp anonymous  {:>5} ms  {e}", ms(t.elapsed())),
        }
        if let Some(c) = &cookies {
            let signed = ytdlp_resolver(&args, &tmp, Some(c));
            let t = Instant::now();
            match signed.resolve_one(&id).await {
                Ok(s) => {
                    signed_times.push(t.elapsed());
                    println!(
                        "   yt-dlp signed     {:>5} ms  itag {} (served by {:?})",
                        ms(t.elapsed()),
                        s.itag,
                        signed.served_by(&id)
                    );
                }
                Err(e) => println!("   yt-dlp signed     {:>5} ms  {e}", ms(t.elapsed())),
            }
        }

        // The chain's choice, then the first bytes of its link.
        let fallback = Arc::new(ytdlp_resolver(&args, &tmp, cookies.as_deref()));
        let chain = ChainResolver::new(Arc::new(make_direct()), fallback);
        let t = Instant::now();
        match chain.resolve_one(&id).await {
            Ok(s) => {
                let took = t.elapsed();
                let way = chain.way_of(&id);
                if matches!(way, Some(Way::Direct { .. })) {
                    served_directly += 1;
                }
                println!(
                    "   chain             {:>5} ms  {}",
                    ms(took),
                    way.map_or("?".to_owned(), |w| w.to_string())
                );
                let t = Instant::now();
                match plain
                    .get(&s.url)
                    .header(reqwest::header::RANGE, "bytes=0-65535")
                    .send()
                    .await
                {
                    Ok(resp) => {
                        let status = resp.status();
                        let n = resp.bytes().await.map(|b| b.len()).unwrap_or(0);
                        println!(
                            "   range GET         {:>5} ms  HTTP {status}, {n} bytes",
                            ms(t.elapsed())
                        );
                    }
                    Err(e) => println!("   range GET         {:>5} ms  {e}", ms(t.elapsed())),
                }
            }
            Err(e) => println!("   chain             {:>5} ms  {e}", ms(t.elapsed())),
        }
    }

    println!("\nserved directly: {served_directly}/{total}");
    for (label, times) in [
        ("direct", &mut direct_times),
        ("yt-dlp anonymous", &mut anon_times),
        ("yt-dlp signed", &mut signed_times),
    ] {
        match median(times) {
            Some(m) => println!(
                "median time to a link, {label:<17} {} ms (n = {})",
                ms(m),
                times.len()
            ),
            None => println!("median time to a link, {label:<17} -"),
        }
    }
    std::fs::remove_dir_all(&tmp).ok();
    Ok(())
}
