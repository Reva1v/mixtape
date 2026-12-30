//! The loudness YouTube Music normalises a track with, from the `player` answer's
//! `playerConfig.audioConfig`: `trackAbsoluteLoudnessLkfs` is the integrated loudness (LUFS,
//! it matches an EBU R128 measurement of the downloaded audio), `loudnessDb` the same relative
//! to `loudnessTargetLkfs`. The target is the web player's and changes over time (−7 in
//! 2026), so the absolute value is what gets stored. yt-dlp does not pass any of it through.
//!
//! The call is metadata only: without a proof-of-origin token the answer carries no usable
//! stream, but the signed-in `WEB_REMIX` client still gets the player config (a guest gets
//! UNPLAYABLE and no config, hence `None`).

use crate::Result;
use crate::innertube::{ANDROID_VR, InnerTube};
use mixtape_core::TrackId;
use serde_json::{Value, json};

/// Values outside this range are not loudness measurements.
const PLAUSIBLE_LUFS: std::ops::RangeInclusive<f64> = -70.0..=10.0;

/// Integrated loudness in LUFS: `trackAbsoluteLoudnessLkfs`, else `loudnessDb` (of the player
/// config or an audio format) plus `loudnessTargetLkfs`.
pub fn parse_loudness(player: &Value) -> Option<f64> {
    let num = |v: Option<&Value>| v.and_then(Value::as_f64).filter(|x| x.is_finite());
    let plausible = |lufs: f64| PLAUSIBLE_LUFS.contains(&lufs).then_some(lufs);
    let config = player.pointer("/playerConfig/audioConfig");
    if let Some(lufs) = num(config.and_then(|c| c.get("trackAbsoluteLoudnessLkfs"))) {
        return plausible(lufs);
    }
    // The same number under another name: all that `ANDROID_VR` sends for some tracks.
    if let Some(lufs) = num(config.and_then(|c| c.get("perceptualLoudnessDb"))) {
        return plausible(lufs);
    }
    let target = num(config.and_then(|c| c.get("loudnessTargetLkfs")))?;
    let relative = num(config.and_then(|c| c.get("loudnessDb"))).or_else(|| {
        player
            .pointer("/streamingData/adaptiveFormats")?
            .as_array()?
            .iter()
            .filter(|f| {
                f.get("mimeType")
                    .and_then(Value::as_str)
                    .is_some_and(|m| m.starts_with("audio/"))
            })
            .find_map(|f| num(f.get("loudnessDb")))
    })?;
    plausible(relative + target)
}

impl InnerTube {
    /// YouTube's integrated loudness of `id` (LUFS), or `None` when the answer has none (a
    /// guest session, an unavailable video).
    pub async fn loudness(&self, id: &TrackId) -> Result<Option<f64>> {
        // The web client tells it to a signed-in person only, and a Google session is none there.
        let player = if self.cookies().is_some() {
            self.player_meta(id).await?
        } else {
            self.call_as(&ANDROID_VR, "player", json!({ "videoId": id.as_str() })).await?
        };
        Ok(parse_loudness(&player))
    }

    /// The raw `player` answer for `id`; no stream is requested or used.
    pub async fn player_meta(&self, id: &TrackId) -> Result<Value> {
        self.call("player", json!({ "videoId": id.as_str() })).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn without_cookies_the_loudness_comes_from_the_client_that_tells_it_to_guests() {
        let server = crate::test_server::serve(|_| (200, PLAYER.into())).await;
        let mut yt = InnerTube::new("en", "US").unwrap();
        yt.set_hosts(&server.base);
        yt.set_google(Some(crate::google::GoogleSession {
            refresh: "r".into(),
            access: "a".into(),
            expires_at: u64::MAX,
        }));
        assert_eq!(yt.loudness(&TrackId::new("vid00000001")).await.unwrap(), Some(-8.86));
        yt.set_cookies(Some(crate::auth::Cookies::parse(".youtube.com\tTRUE\t/\tTRUE\t0\tSAPISID\tx").unwrap()));
        yt.loudness(&TrackId::new("vid00000001")).await.unwrap();
        let clients: Vec<String> = server
            .seen()
            .iter()
            .map(|r| r.json()["context"]["client"]["clientName"].as_str().unwrap().to_owned())
            .collect();
        assert_eq!(clients, ["ANDROID_VR", "WEB_REMIX"]);
        assert_eq!(server.seen()[0].header("authorization"), None);
    }

    /// A signed-in `WEB_REMIX` answer, trimmed to the fields read here.
    const PLAYER: &str = include_str!("../tests/fixtures/player_loudness.json");

    #[test]
    fn reads_absolute_loudness() {
        let v: Value = serde_json::from_str(PLAYER).unwrap();
        assert_eq!(parse_loudness(&v), Some(-8.86));
    }

    #[test]
    fn falls_back_to_relative_plus_target() {
        let v = json!({ "playerConfig": { "audioConfig": { "loudnessDb": -1.86, "loudnessTargetLkfs": -7 } } });
        assert!((parse_loudness(&v).unwrap() - -8.86).abs() < 1e-9);
        let v = json!({ "playerConfig": { "audioConfig": { "loudnessDb": 0.99, "perceptualLoudnessDb": -13.01 } } });
        assert_eq!(parse_loudness(&v), Some(-13.01));
        let v = json!({
            "playerConfig": { "audioConfig": { "loudnessTargetLkfs": -14 } },
            "streamingData": { "adaptiveFormats": [
                { "itag": 137, "mimeType": "video/mp4; codecs=\"avc1\"", "loudnessDb": 9.0 },
                { "itag": 251, "mimeType": "audio/webm; codecs=\"opus\"", "loudnessDb": 2.5 },
            ]},
        });
        assert_eq!(parse_loudness(&v), Some(-11.5));
        // A relative value without its target means nothing.
        let v = json!({ "playerConfig": { "audioConfig": { "loudnessDb": -1.86 } } });
        assert_eq!(parse_loudness(&v), None);
    }

    #[test]
    fn missing_or_bogus_is_none() {
        assert_eq!(
            parse_loudness(&json!({ "playabilityStatus": { "status": "UNPLAYABLE" } })),
            None
        );
        let bogus =
            json!({ "playerConfig": { "audioConfig": { "trackAbsoluteLoudnessLkfs": "loud" } } });
        assert_eq!(parse_loudness(&bogus), None);
        let huge =
            json!({ "playerConfig": { "audioConfig": { "trackAbsoluteLoudnessLkfs": 1e9 } } });
        assert_eq!(parse_loudness(&huge), None);
    }
}
