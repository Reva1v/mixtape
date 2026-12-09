//! Live check of the audio-version rule (spec 008) without writing anything or playing anything:
//! for each clip id, asks YouTube Music for its queue panel (and, without a pairing, for a songs
//! search) and prints what `decide` would do.
//! `cargo run -p mixtape-sync --example audio_e2e -- <cookies.txt> <clip id>...`
//! The cookies are optional: pass `-` to ask as a guest.

use mixtape_library::audio_source::Candidate;
use mixtape_sync::audio_source::{Decision, Lookup, decide, search_query};
use mixtape_yt::api::YtMusic;
use mixtape_yt::auth::Cookies;
use mixtape_yt::innertube::InnerTube;
use std::time::Duration;

fn secs(ms: u64) -> String {
    format!("{}:{:02}", ms / 60_000, ms / 1000 % 60)
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().collect();
    if args.len() < 3 {
        eprintln!("usage: audio_e2e <cookies.txt | -> <clip id>...");
        std::process::exit(2);
    }
    let yt = InnerTube::new("ru", "RU")?;
    if args[1] != "-" {
        yt.set_cookies(Some(Cookies::parse(&std::fs::read_to_string(&args[1])?)?));
    }
    for (i, raw) in args[2..].iter().enumerate() {
        if i > 0 {
            // The checker's own pacing: 1-3 s between requests.
            tokio::time::sleep(Duration::from_millis(1500)).await;
        }
        let id = mixtape_core::TrackId(raw.clone());
        let track = match yt.track(&id).await {
            Ok(t) => t,
            Err(e) => {
                println!("{id}: cannot read the track: {e}");
                continue;
            }
        };
        let clip = Candidate {
            id: id.clone(),
            title: track.title.clone(),
            first_artist: track
                .artists
                .first()
                .map(|a| a.name.clone())
                .unwrap_or_default(),
            duration_ms: track.duration_ms,
        };
        println!(
            "{id}  {} - {} [{}] kind {:?}",
            clip.first_artist,
            clip.title,
            secs(clip.duration_ms),
            track.kind
        );
        let seed = match Lookup::seed_versions(&yt, &id).await {
            Ok(s) => s,
            Err(e) => {
                println!("    queue panel: {e} (nothing would be written)");
                continue;
            }
        };
        match &seed.audio {
            Some(a) => println!(
                "    paired: {} {} - {} [{}]",
                a.id,
                a.artists.first().map_or("", |x| x.name.as_str()),
                a.title,
                secs(a.duration_ms)
            ),
            None => println!("    paired: none (seed kind {:?})", seed.seed_kind),
        }
        let mut decision = decide(&clip, &seed, None);
        if decision == Decision::NeedSearch {
            let query = search_query(&clip);
            match Lookup::search_songs(&yt, &query).await {
                Ok(songs) => {
                    println!("    search \"{query}\": {} hits", songs.len());
                    for s in songs.iter().take(5) {
                        println!(
                            "      {} {:?} {} - {} [{}]",
                            s.id,
                            s.kind,
                            s.artists.first().map_or("", |x| x.name.as_str()),
                            s.title,
                            secs(s.duration_ms)
                        );
                    }
                    decision = decide(&clip, &seed, Some(&songs));
                }
                Err(e) => {
                    println!("    search failed: {e} (nothing would be written)");
                    continue;
                }
            }
        }
        match decision {
            Decision::IsAudio => println!("    => it is a song itself"),
            Decision::Found(a) => {
                println!("    => audio version {} [{}]", a.id, secs(a.duration_ms))
            }
            Decision::NotFound | Decision::NeedSearch => println!("    => no audio version"),
        }
    }
    Ok(())
}
