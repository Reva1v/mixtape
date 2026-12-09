//! Live capture of the `next` response for a seed, in several request shapes (spec 008 bug:
//! the queue panel shows no audio counterpart for a clip).
//! `cargo run -p mixtape-yt --example seed_capture -- <cookies.txt | -> <out dir> <variant> <id>...`
//! Variants: radio (what `seed_versions` sends), bare, web (RDAMVM + params wAEB + tuner),
//! persistent, noaudio. Writes RAW responses to `<out dir>/<variant>_<id>.json`: they hold session
//! data, so keep them out of the repo. Never prints cookie values.

use mixtape_yt::auth::Cookies;
use mixtape_yt::innertube::InnerTube;
use serde_json::{Value, json};
use std::time::Duration;

fn body(variant: &str, id: &str) -> Value {
    match variant {
        "radio" => json!({"videoId": id, "playlistId": format!("RDAMVM{id}"), "isAudioOnly": true}),
        "bare" => json!({"videoId": id}),
        "web" => json!({"videoId": id, "playlistId": format!("RDAMVM{id}"), "params": "wAEB",
            "isAudioOnly": true, "tunerSettingValue": "AUTOMIX_SETTING_NORMAL",
            "watchEndpointMusicSupportedConfigs": {"watchEndpointMusicConfig": {"hasPersistentPlaylistPanel": true, "musicVideoType": "MUSIC_VIDEO_TYPE_OMV"}}}),
        "persistent" => {
            json!({"videoId": id, "enablePersistentPlaylistPanel": true, "isAudioOnly": true,
            "tunerSettingValue": "AUTOMIX_SETTING_NORMAL"})
        }
        "full" => json!({"videoId": id, "playlistId": format!("RDAMVM{id}"), "params": "wAEB",
            "enablePersistentPlaylistPanel": true, "isAudioOnly": true,
            "tunerSettingValue": "AUTOMIX_SETTING_NORMAL", "queueContextParams": "",
            "responsiveSignals": {"videoInteraction": [{"queueImpress": {}, "videoInteractionType": "VIDEO_INTERACTION_TYPE_QUEUE_IMPRESS"}]}}),
        "video" => json!({"videoId": id, "playlistId": format!("RDAMVM{id}"), "isAudioOnly": false,
            "enablePersistentPlaylistPanel": true, "tunerSettingValue": "AUTOMIX_SETTING_NORMAL"}),
        "noaudio" => json!({"videoId": id, "playlistId": format!("RDAMVM{id}")}),
        other => panic!("unknown variant {other}"),
    }
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let a: Vec<String> = std::env::args().collect();
    if a.len() < 5 {
        eprintln!("usage: seed_capture <cookies.txt | -> <out dir> <variant> <id>...");
        std::process::exit(2);
    }
    let yt = InnerTube::new("ru", "RU")?;
    if a[1] != "-" {
        yt.set_cookies(Some(Cookies::parse(&std::fs::read_to_string(&a[1])?)?));
    }
    for (i, id) in a[4..].iter().enumerate() {
        if i > 0 {
            tokio::time::sleep(Duration::from_millis(2500)).await;
        }
        match yt.call("next", body(&a[3], id)).await {
            Ok(resp) => {
                let bytes = serde_json::to_vec(&resp)?;
                let path = format!("{}/{}_{id}.json", a[2], a[3]);
                std::fs::write(&path, &bytes)?;
                println!("{id}: {} bytes -> {path}", bytes.len());
            }
            Err(e) => {
                println!("{id}: {e}");
                if matches!(e, mixtape_yt::YtError::RateLimited) {
                    break;
                }
            }
        }
    }
    Ok(())
}
