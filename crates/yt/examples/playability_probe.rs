//! Live capture of what the InnerTube `player` clients say about videos that cannot be played:
//! `cargo run -p mixtape-yt --example playability_probe -- [--hl ru,uk,en] [--json] <videoId>…`.
//! For each id, language and built-in client prints `playabilityStatus.status` and `reason`
//! (`--json`: the trimmed object `{status, reason, messages, reasonTitle}`, ready to become a
//! fixture `tests/fixtures/playability_<case>_<hl>.json`). Never downloads audio and sends
//! nothing but the request a player would send for a video it cannot play.

use mixtape_core::TrackId;
use mixtape_yt::direct::{DEFAULT_CLIENTS, Client, Endpoint, parse_clients};
use mixtape_yt::innertube::InnerTube;
use serde_json::{Value, json};

const API: &str = "https://youtubei.googleapis.com/youtubei/v1";

fn body(client: &Client, id: &TrackId, hl: &str) -> Value {
    let mut c = json!({
        "clientName": client.client_name,
        "clientVersion": client.client_version,
        "deviceMake": client.device_make,
        "deviceModel": client.device_model,
        "osName": client.os_name,
        "osVersion": client.os_version,
        "hl": hl,
        "gl": "UA",
    });
    if let Some(sdk) = &client.android_sdk_version {
        c["androidSdkVersion"] = json!(sdk);
    }
    let context = json!({ "client": c });
    match client.endpoint {
        Endpoint::Player => json!({
            "context": context, "videoId": id.as_str(),
            "contentCheckOk": true, "racyCheckOk": true,
        }),
        Endpoint::Reel => json!({
            "context": context,
            "playerRequest": { "videoId": id.as_str(), "contentCheckOk": true, "racyCheckOk": true },
            "disablePlayerResponse": false,
        }),
    }
}

/// `{status, reason, messages, reasonTitle}` only: the rest is noise for a fixture.
fn trimmed(ps: &Value) -> Value {
    let mut out = serde_json::Map::new();
    for key in ["status", "reason", "messages", "reasonTitle"] {
        if let Some(v) = ps.get(key) {
            out.insert(key.to_owned(), v.clone());
        }
    }
    Value::Object(out)
}

#[tokio::main]
async fn main() {
    let mut langs = vec!["ru".to_owned(), "uk".to_owned(), "en".to_owned()];
    let mut json_out = false;
    let mut ids = Vec::new();
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--json" => json_out = true,
            "--hl" => {
                langs = args.next().unwrap_or_default().split(',').map(str::to_owned).collect();
            }
            _ => ids.push(a),
        }
    }
    if ids.is_empty() {
        eprintln!("usage: playability_probe [--hl ru,uk,en] [--json] <videoId>…");
        std::process::exit(2);
    }
    let it = InnerTube::new("en", "UA").expect("http client");
    let clients = parse_clients(DEFAULT_CLIENTS).expect("clients.json");
    for id in ids {
        let id = TrackId::new(id.as_str());
        println!("== {id}");
        for hl in &langs {
            for c in &clients {
                let path = match c.endpoint {
                    Endpoint::Player => "player",
                    Endpoint::Reel => "reel/reel_item_watch",
                };
                let resp = it
                    .http()
                    .post(format!("{API}/{path}?prettyPrint=false"))
                    .header(reqwest::header::USER_AGENT, &c.user_agent)
                    .header("X-YouTube-Client-Name", c.client_id.to_string())
                    .header("X-YouTube-Client-Version", &c.client_version)
                    .json(&body(c, &id, hl))
                    .send()
                    .await;
                let v: Value = match resp {
                    Ok(r) => match r.json().await {
                        Ok(v) => v,
                        Err(e) => {
                            println!("   {hl} {:<16} unreadable: {e}", c.name);
                            continue;
                        }
                    },
                    Err(e) => {
                        println!("   {hl} {:<16} request failed: {e}", c.name);
                        continue;
                    }
                };
                let player = match c.endpoint {
                    Endpoint::Player => &v,
                    Endpoint::Reel => v.get("playerResponse").unwrap_or(&v),
                };
                let ps = &player["playabilityStatus"];
                if json_out {
                    println!("   {hl} {:<16} {}", c.name, trimmed(ps));
                } else {
                    println!(
                        "   {hl} {:<16} {} | {}",
                        c.name,
                        ps["status"].as_str().unwrap_or("-"),
                        ps["reason"].as_str().or_else(|| ps["messages"][0].as_str()).unwrap_or("-"),
                    );
                }
            }
        }
    }
}
