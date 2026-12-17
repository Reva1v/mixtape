//! Live capture of a track's «Related» tab (what YouTube Music shows under «Похожие» on the
//! now-playing screen), signed out, `WEB_REMIX`:
//! `cargo run -p mixtape-yt --example related_probe -- <out_dir> <hl> <videoId|"q:search text">...`.
//! For each id: `next` → the tab whose browseEndpoint id starts with `MPTRt_` → `browse` of it.
//! Writes `<out_dir>/next_<id>_<hl>.json` (the tabs part only) and
//! `<out_dir>/related_<id>_<hl>.json` (the whole browse answer), prints section kinds/titles.
//! `RELATED_CLIENT=ANDROID_MUSIC:7.27.52:21` also browses the same related id as that client
//! (raw POST, no cookies) into `related_<id>_<hl>_<client>.json`: the Android app's answer has
//! the badges and «Информация о композиции» that `WEB_REMIX` leaves out.
//! After each capture it prints what `InnerTube::related` parses from the live answers (the
//! parsed page the apps show): section sizes, the details line, counts and badge kinds.

use mixtape_yt::innertube::InnerTube;
use mixtape_yt::parse::{find_first, text};
use mixtape_yt::related::TrackRelated;
use mixtape_yt::search::{SearchItem, SearchKind};
use serde_json::{Value, json};

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [out, hl, ids @ ..] = args.as_slice() else {
        return Err("usage: related_probe <out_dir> <hl> <videoId|q:text>...".into());
    };
    std::fs::create_dir_all(out)?;
    let yt = InnerTube::new(hl, "RU")?;
    for raw in ids {
        let id = if let Some(q) = raw.strip_prefix("q:") {
            let page = yt.search(q, SearchKind::Tracks).await?;
            let Some(t) = page.tracks.first().cloned().or(match page.top {
                Some(SearchItem::Track(t)) => Some(t),
                _ => None,
            }) else {
                println!("{q}: no track found");
                continue;
            };
            println!("{q} -> {} {} ({:?})", t.id.as_str(), t.title, t.kind);
            t.id.as_str().to_owned()
        } else {
            raw.clone()
        };
        let next = yt
            .call("next", json!({ "videoId": id, "isAudioOnly": true }))
            .await?;
        let tabs = find_first(&next, "tabs").cloned().unwrap_or(Value::Null);
        std::fs::write(
            format!("{out}/next_{id}_{hl}.json"),
            serde_json::to_string_pretty(&json!({ "tabs": tabs }))?,
        )?;
        let related = tabs.as_array().into_iter().flatten().find_map(|t| {
            t.pointer("/tabRenderer/endpoint/browseEndpoint/browseId")
                .and_then(Value::as_str)
                .filter(|b| b.starts_with("MPTRt_"))
                .map(str::to_owned)
        });
        let Some(browse_id) = related else {
            println!("{id}: no related tab");
            continue;
        };
        if let Ok(client) = std::env::var("RELATED_CLIENT") {
            other_client(&yt, &client, out, hl, &id, &browse_id).await?;
        }
        let resp = yt.browse(&browse_id).await?;
        std::fs::write(
            format!("{out}/related_{id}_{hl}.json"),
            serde_json::to_string_pretty(&resp)?,
        )?;
        println!("{id} [{hl}] browse {browse_id}");
        let sections = find_first(&resp, "sectionListRenderer")
            .and_then(|s| s.get("contents"))
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        for s in &sections {
            let key = s
                .as_object()
                .and_then(|o| o.keys().next().cloned())
                .unwrap_or_default();
            let title = find_first(s, "title")
                .map(|t| text(Some(t)))
                .unwrap_or_default();
            println!("  section {key} {title:?}");
        }
        summary(&yt, &id).await;
    }
    Ok(())
}

/// The related browse as another InnerTube client, saved whole.
async fn other_client(
    yt: &InnerTube,
    client: &str,
    out: &str,
    hl: &str,
    id: &str,
    browse_id: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    let [name, version, num] = client.split(':').collect::<Vec<_>>()[..] else {
        return Err("RELATED_CLIENT=NAME:VERSION:ID".into());
    };
    let body = json!({
        "browseId": browse_id,
        "context": { "client": {
            "clientName": name, "clientVersion": version, "hl": hl, "gl": "RU",
            "androidSdkVersion": 34, "osName": "Android", "osVersion": "14" } }
    });
    let resp: Value = yt
        .http()
        .post("https://music.youtube.com/youtubei/v1/browse?prettyPrint=false")
        .header("X-Youtube-Client-Name", num)
        .header("X-Youtube-Client-Version", version)
        .header(
            "User-Agent",
            format!("com.google.android.apps.youtube.music/{version} (Linux; U; Android 14) gzip"),
        )
        .json(&body)
        .send()
        .await?
        .json()
        .await?;
    std::fs::write(
        format!("{out}/related_{id}_{hl}_{name}.json"),
        serde_json::to_string_pretty(&resp)?,
    )?;
    let models: Vec<String> = find_all_keys(&resp, "model");
    println!("{id} [{name}] browse {browse_id}: models {models:?}");
    Ok(())
}

/// The first key of every `key` object, in document order (the Android app's section models).
fn find_all_keys(v: &Value, key: &str) -> Vec<String> {
    let mut found = Vec::new();
    match v {
        Value::Object(o) => {
            for (k, x) in o {
                if k == key {
                    if let Some(first) = x.as_object().and_then(|m| m.keys().next()) {
                        found.push(first.clone());
                    }
                    continue;
                }
                found.extend(find_all_keys(x, key));
            }
        }
        Value::Array(a) => a.iter().for_each(|x| found.extend(find_all_keys(x, key))),
        _ => {}
    }
    found
}

/// What the library makes of the live answers: the same call the apps make.
async fn summary(yt: &InnerTube, id: &str) {
    match yt.related(&mixtape_core::TrackId::new(id)).await {
        Ok(r) => print_related(id, &r),
        Err(e) => println!("  related: error {e}"),
    }
}

fn print_related(id: &str, r: &TrackRelated) {
    println!(
        "  parsed {id} from {:?}: similar {}, playlists {}, versions {}, artists {}, more_from {}, about {}",
        r.source,
        r.similar.len(),
        r.playlists.len(),
        r.versions.len(),
        r.artists.len(),
        r.more_from.as_ref().map_or(0, |m| m.albums.len()),
        r.about.is_some(),
    );
    if let Some(d) = &r.details {
        println!(
            "  details: album {:?}, line {:?}, plays {:?}, year {:?}, likes {:?}",
            d.album.as_ref().map(|a| a.title.as_str()),
            d.line,
            d.plays,
            d.year,
            d.likes
        );
    }
    let kinds: Vec<String> = r
        .versions
        .iter()
        .map(|v| {
            v.badge
                .as_ref()
                .map_or("-".to_owned(), |b| format!("{:?}", b.kind))
        })
        .collect();
    println!("  version badges: {kinds:?}");
    if let Some(p) = r.playlists.first() {
        println!("  first playlist: {:?} views {:?}", p.card.title, p.views);
    }
    if let Some(a) = r.artists.first() {
        println!(
            "  first artist: {:?} subscribers {:?}",
            a.card.name, a.subscribers
        );
    }
}
