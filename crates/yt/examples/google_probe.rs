//! Live check of the browser sign-in against a real account, reading only:
//! `cargo run -p mixtape-yt --example google_probe -- <client.json> <token.json>`.
//! `client.json` is the key as Google gives it, `token.json` has a `refresh_token`. Prints
//! counts and ok/failed, never a title, a name, an id or a token; writes nothing.

use mixtape_yt::api::{YtMusic, YtTrack};
use mixtape_yt::google::{GoogleApp, GoogleSession};
use mixtape_yt::home::HomeItem;
use mixtape_yt::innertube::InnerTube;
use mixtape_yt::{Result, YtError};
use serde_json::Value;
use std::time::Instant;

/// The kind of failure only: a message may repeat what the account holds.
fn why(e: &YtError) -> &'static str {
    match e {
        YtError::Network(_) => "network",
        YtError::Auth => "auth",
        YtError::RateLimited => "rate limited",
        YtError::Unavailable(_) => "unavailable",
        YtError::Unplayable(_) => "unplayable",
        YtError::Parse(_) => "parse",
        YtError::Tool(_) => "tool",
    }
}

fn report<T>(name: &str, started: Instant, got: Result<T>) -> Option<T> {
    match got {
        Ok(v) => {
            println!("{name}: ok ({:?})", started.elapsed());
            Some(v)
        }
        Err(e) => {
            println!("{name}: failed, {}", why(&e));
            None
        }
    }
}

fn songs(tracks: &[YtTrack]) {
    let linked = tracks
        .iter()
        .filter(|t| t.artists.iter().any(|a| a.id.is_some()))
        .count();
    let albums = tracks.iter().filter(|t| t.album.is_some()).count();
    println!(
        "  {} songs, {linked} with an artist link, {albums} with an album",
        tracks.len()
    );
}

fn json(path: &str) -> std::result::Result<Value, Box<dyn std::error::Error>> {
    // A parse error names a place, not the contents.
    Ok(serde_json::from_str(&std::fs::read_to_string(path)?)?)
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> std::result::Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [client, token] = args.as_slice() else {
        return Err("usage: google_probe <client.json> <token.json>".into());
    };
    let client = json(client)?;
    let key = client
        .get("installed")
        .or_else(|| client.get("web"))
        .unwrap_or(&client);
    let token = json(token)?;
    let field = |v: &Value, k: &str| v.get(k).and_then(Value::as_str).map(str::to_owned);

    let yt = InnerTube::new("en", "US")?;
    yt.set_google_app(GoogleApp::new(
        field(key, "client_id").ok_or("no client_id")?,
        field(key, "client_secret").ok_or("no client_secret")?,
    ));
    // No access token: the first call renews it, which checks that too.
    yt.set_google(Some(GoogleSession {
        refresh: field(&token, "refresh_token").ok_or("no refresh_token")?,
        access: String::new(),
        expires_at: 0,
    }));

    let t = Instant::now();
    if report("sign-in", t, yt.check_session().await).is_none() {
        return Ok(());
    }
    println!("  token renewed: {}", yt.take_changed());

    let t = Instant::now();
    if let Some(a) = report("account", t, yt.account().await) {
        println!(
            "  handle: {}, picture: {}",
            a.handle.is_some(),
            a.avatar.is_some()
        );
    }

    let t = Instant::now();
    if let Some(liked) = report("liked", t, yt.liked_tracks().await) {
        songs(&liked);
    }
    let t = Instant::now();
    report("liked fingerprint", t, yt.liked_fingerprint().await);

    let t = Instant::now();
    let playlists = report("playlists", t, yt.library_playlists().await).unwrap_or_default();
    println!("  {} playlists", playlists.len());
    let t = Instant::now();
    if let Some(albums) = report("albums", t, yt.library_albums().await) {
        println!("  {} albums", albums.len());
    }
    let t = Instant::now();
    if let Some(artists) = report("artists", t, yt.library_artists().await) {
        println!("  {} artists", artists.len());
    }

    let (mut read, mut failed, mut rows, mut own) = (0, 0, 0, 0);
    for p in &playlists {
        match yt.playlist(&p.id).await {
            Ok(full) => {
                read += 1;
                rows += full.tracks.len();
            }
            Err(e) => {
                failed += 1;
                println!("  a playlist failed, {}", why(&e));
            }
        }
        if yt
            .playlist_set_ids(&p.id)
            .await
            .is_ok_and(|r| !r.is_empty())
        {
            own += 1;
        }
    }
    println!("playlist pages: {read} ok, {failed} failed, {rows} songs, {own} with row ids");

    let t = Instant::now();
    if let Some(shelves) = report("home", t, yt.home(12).await) {
        let items: Vec<&HomeItem> = shelves.iter().flat_map(|s| &s.items).collect();
        let count = |f: fn(&HomeItem) -> bool| items.iter().filter(|i| f(i)).count();
        println!(
            "  {} shelves: {} songs, {} live, {} albums, {} playlists, {} mixes, {} artists",
            shelves.len(),
            count(|i| matches!(i, HomeItem::Track(_))),
            count(|i| matches!(i, HomeItem::Live(_))),
            count(|i| matches!(i, HomeItem::Album(_))),
            count(|i| matches!(i, HomeItem::Playlist(_))),
            count(|i| matches!(i, HomeItem::Mix { .. })),
            count(|i| matches!(i, HomeItem::Artist(_))),
        );
    }
    Ok(())
}
