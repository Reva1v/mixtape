//! Direct audio URLs without yt-dlp, for Android: InnerTube `player` requests as clients
//! whose answers carry ready URLs (no signature to decipher, no PO token), tried in order.
//!
//! The client list is data ([`DEFAULT_CLIENTS`], `clients.json`), so a client YouTube breaks
//! is replaced without touching the logic. The clients and their parameters come from
//! ReVanced's "Spoof video streams" patch (GPL-3.0, see THIRD-PARTY-NOTICES).

use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard, RwLock};
use std::time::{SystemTime, UNIX_EPOCH};

use mixtape_core::{TrackId, Unplayable, tr};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::innertube::{MAX_JSON_BYTES, read_limited};
use crate::playability::{Verdict, classify_status};
use crate::resolver::{Container, Resolve, ResolveFuture, ResolvedStream, live_unavailable, parse_expire};
use crate::{Result, YtError};

/// The built-in client list, best first.
pub const DEFAULT_CLIENTS: &str = include_str!("clients.json");

const API: &str = "https://youtubei.googleapis.com/youtubei/v1";
/// Audio formats in order of preference: Opus 160k, AAC 128k, then the smaller ones.
const ITAGS: [u64; 5] = [251, 140, 250, 249, 139];
/// [`Quality::Normal`]: Opus ~70k first, to save space and data.
const ITAGS_NORMAL: [u64; 5] = [250, 249, 139, 251, 140];

/// Which audio format a resolver prefers.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Quality {
    /// Opus 160k (or AAC 128k).
    #[default]
    High,
    /// Opus ~70k: about half the size.
    Normal,
}

impl Quality {
    fn itags(self) -> &'static [u64] {
        match self {
            Self::High => &ITAGS,
            Self::Normal => &ITAGS_NORMAL,
        }
    }
}
/// Lifetime assumed when the URL carries no `expire=`.
const FALLBACK_TTL_SECS: u64 = 5 * 60 * 60;

/// One InnerTube client to pose as.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Client {
    /// For logs only.
    pub name: String,
    pub client_name: String,
    /// `X-YouTube-Client-Name`.
    pub client_id: u32,
    pub client_version: String,
    pub user_agent: String,
    pub device_make: String,
    pub device_model: String,
    pub os_name: String,
    pub os_version: String,
    #[serde(default)]
    pub android_sdk_version: Option<String>,
    pub endpoint: Endpoint,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Endpoint {
    /// `player`, answers the player response itself.
    Player,
    /// `reel/reel_item_watch`, answers it under `playerResponse`.
    Reel,
}

/// Parses a client list such as [`DEFAULT_CLIENTS`].
pub fn parse_clients(json: &str) -> Result<Vec<Client>> {
    serde_json::from_str(json).map_err(|e| YtError::Parse(e.to_string()))
}

/// Resolves video ids with the clients in order, caching the URLs in memory.
pub struct DirectResolver {
    http: reqwest::Client,
    clients: Vec<Client>,
    api: String,
    hl: String,
    gl: String,
    visitor_data: RwLock<Option<String>>,
    cache: Mutex<HashMap<TrackId, ResolvedStream>>,
    quality: Quality,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

impl DirectResolver {
    pub fn new(http: reqwest::Client, clients: Vec<Client>, hl: &str, gl: &str) -> Self {
        Self {
            http,
            clients,
            api: API.to_owned(),
            hl: hl.to_owned(),
            gl: gl.to_owned(),
            visitor_data: RwLock::new(None),
            cache: Mutex::new(HashMap::new()),
            quality: Quality::High,
        }
    }

    /// Prefers the formats of `quality` (downloads in «Обычное» quality).
    pub fn with_quality(mut self, quality: Quality) -> Self {
        self.quality = quality;
        self
    }

    /// Sends the requests to `api` instead of YouTube (tests).
    pub fn with_api(mut self, api: impl Into<String>) -> Self {
        self.api = api.into();
        self
    }

    /// The `visitorData` of an earlier InnerTube answer: without it these clients are more
    /// often asked to prove they are not a bot.
    pub fn set_visitor_data(&self, v: Option<String>) {
        *self.visitor_data.write().unwrap_or_else(|e| e.into_inner()) = v;
    }

    pub fn has_visitor_data(&self) -> bool {
        self.visitor_data
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .is_some()
    }

    /// A cached URL that is still fresh.
    pub fn cached(&self, id: &TrackId) -> Option<ResolvedStream> {
        lock(&self.cache)
            .get(id)
            .filter(|s| s.is_fresh(now_unix()))
            .cloned()
    }

    /// The stream of `id`, plus the name of the client that gave it.
    pub async fn resolve_with_client(&self, id: &TrackId) -> Result<(ResolvedStream, String)> {
        let mut last: Option<YtError> = None;
        for client in &self.clients {
            match self.ask(client, id).await {
                Ok(s) => {
                    lock(&self.cache).insert(id.clone(), s.clone());
                    return Ok((s, client.name.clone()));
                }
                Err(Refused { error: e, last: stop }) => {
                    tracing::debug!(client = %client.name, %id, "no stream: {e}");
                    // Keep the most telling reason; on a tie, the first client's.
                    if last.as_ref().is_none_or(|l| telling(&e) > telling(l)) {
                        last = Some(e);
                    }
                    // `ERROR` is the same for every client: asking the rest only costs requests.
                    if stop {
                        break;
                    }
                }
            }
        }
        Err(last.unwrap_or_else(no_direct_url))
    }

    async fn ask(&self, client: &Client, id: &TrackId) -> std::result::Result<ResolvedStream, Refused> {
        let visitor = self
            .visitor_data
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let body = request_body(client, id, &self.hl, &self.gl, visitor.as_deref());
        let path = match client.endpoint {
            Endpoint::Player => "player",
            Endpoint::Reel => "reel/reel_item_watch",
        };
        let mut req = self
            .http
            .post(format!("{}/{path}?prettyPrint=false", self.api))
            .header(reqwest::header::USER_AGENT, &client.user_agent)
            .header("X-YouTube-Client-Name", client.client_id.to_string())
            .header("X-YouTube-Client-Version", &client.client_version)
            .json(&body);
        if let Some(v) = &visitor {
            req = req.header("X-Goog-Visitor-Id", v);
        }
        let resp = req.send().await.map_err(YtError::from)?;
        let status = resp.status();
        if status.as_u16() == 429 {
            return Err(YtError::RateLimited.into());
        }
        let bytes = read_limited(resp, MAX_JSON_BYTES)
            .await
            .map_err(|e| YtError::Network(e.to_string()))?;
        if !status.is_success() {
            return Err(YtError::Network(format!("HTTP {status}")).into());
        }
        let v: Value = serde_json::from_slice(&bytes).map_err(|e| YtError::Parse(e.to_string()))?;
        let player = match client.endpoint {
            Endpoint::Player => &v,
            Endpoint::Reel => v.get("playerResponse").unwrap_or(&v),
        };
        parse_player_with(player, now_unix(), self.quality)
            .map_err(|error| Refused { error, last: is_error_status(player) })
    }
}

/// One client's refusal. `last`: no other client will answer differently (status `ERROR`).
struct Refused {
    error: YtError,
    last: bool,
}

impl From<YtError> for Refused {
    fn from(error: YtError) -> Self {
        Self { error, last: false }
    }
}

/// Whether the player response says `ERROR`, the status a takedown or a missing id gets from
/// every client.
fn is_error_status(player: &Value) -> bool {
    player["playabilityStatus"]["status"].as_str().is_some_and(|s| s.trim().eq_ignore_ascii_case("ERROR"))
}

impl Resolve for DirectResolver {
    fn resolve_one<'a>(&'a self, id: &'a TrackId) -> ResolveFuture<'a> {
        Box::pin(async move {
            if let Some(s) = self.cached(id) {
                return Ok(s);
            }
            self.resolve_with_client(id).await.map(|(s, _)| s)
        })
    }

    fn invalidate(&self, id: &TrackId) {
        lock(&self.cache).remove(id);
    }

    fn cached(&self, id: &TrackId) -> Option<ResolvedStream> {
        DirectResolver::cached(self, id)
    }
}

fn request_body(client: &Client, id: &TrackId, hl: &str, gl: &str, visitor: Option<&str>) -> Value {
    let mut c = json!({
        "clientName": client.client_name,
        "clientVersion": client.client_version,
        "deviceMake": client.device_make,
        "deviceModel": client.device_model,
        "osName": client.os_name,
        "osVersion": client.os_version,
        "hl": hl,
        "gl": gl,
    });
    if let Some(sdk) = &client.android_sdk_version {
        c["androidSdkVersion"] = json!(sdk);
    }
    if let Some(v) = visitor {
        c["visitorData"] = json!(v);
    }
    let context = json!({ "client": c });
    match client.endpoint {
        Endpoint::Player => json!({
            "context": context,
            "videoId": id.as_str(),
            "contentCheckOk": true,
            "racyCheckOk": true,
        }),
        Endpoint::Reel => json!({
            "context": context,
            "playerRequest": { "videoId": id.as_str(), "contentCheckOk": true, "racyCheckOk": true },
            "disablePlayerResponse": false,
        }),
    }
}

pub(crate) fn no_direct_url() -> YtError {
    YtError::Unavailable(
        tr(
            "YouTube gave no playable stream for this track",
            "YouTube не віддав потік для цього треку",
            "YouTube не отдал поток для этого трека",
        )
        .to_owned(),
    )
}

/// How much an error says about the track: a refusal for good beats YouTube's own reason it
/// cannot be played, which beats a bot check, which beats a network error, which beats "no
/// direct URL".
fn telling(e: &YtError) -> u8 {
    match e {
        YtError::Unplayable(_) => 4,
        YtError::Unavailable(r) if *r != no_direct_url().to_string() => 3,
        YtError::RateLimited => 2,
        YtError::Network(_) => 1,
        _ => 0,
    }
}

/// The longest YouTube text a mark keeps.
const MAX_REASON_CHARS: usize = 300;

/// The best audio stream of a player response, at `now` (unix seconds).
pub fn parse_player(v: &Value, now: u64) -> Result<ResolvedStream> {
    parse_player_with(v, now, Quality::High)
}

/// [`parse_player`] picking the format by `quality`.
pub fn parse_player_with(v: &Value, now: u64, quality: Quality) -> Result<ResolvedStream> {
    let itags = quality.itags();
    let ps = &v["playabilityStatus"];
    let status = ps["status"].as_str().unwrap_or("");
    if status != "OK" {
        let reason = ps["reason"]
            .as_str()
            .or_else(|| ps["messages"][0].as_str())
            .unwrap_or(status)
            .to_owned();
        return Err(match classify_status(status, &reason) {
            Verdict::BotCheck => YtError::RateLimited,
            Verdict::Unplayable(kind) => {
                // No words from YouTube (only the status): the kind's own label is the reason.
                let said = ps["reason"].as_str().or_else(|| ps["messages"][0].as_str()).unwrap_or("").trim();
                let reason = if said.is_empty() { kind.label().to_owned() } else { said.chars().take(MAX_REASON_CHARS).collect() };
                YtError::Unplayable(Unplayable { kind, reason })
            }
            Verdict::Transient if reason.is_empty() => no_direct_url(),
            Verdict::Transient => YtError::Unavailable(reason),
        });
    }
    let formats = v["streamingData"]["adaptiveFormats"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    if is_live_player(v, formats) {
        // A broadcast has no file to range-fetch: hand over the HLS master playlist. Without one
        // this client cannot play it; the chain asks the next tier.
        let master = v["streamingData"]["hlsManifestUrl"]
            .as_str()
            .ok_or_else(live_unavailable)?
            .to_owned();
        return Ok(ResolvedStream {
            expires_at: parse_expire(&master).unwrap_or(now + FALLBACK_TTL_SECS),
            itag: 0,
            container: Container::Hls,
            size: None,
            duration_ms: 0,
            url: master,
        });
    }
    let audio: Vec<&Value> = formats
        .iter()
        .filter(|f| f["url"].is_string())
        .filter(|f| container(f).is_some())
        .collect();
    let rank = |f: &Value| {
        let itag = f["itag"].as_u64().unwrap_or(0);
        itags.iter().position(|&t| t == itag).unwrap_or(itags.len())
    };
    let best = audio
        .into_iter()
        .min_by_key(|f| rank(f))
        .ok_or_else(no_direct_url)?;
    let url = best["url"].as_str().unwrap_or_default().to_owned();
    let num = |x: &Value| {
        x.as_str()
            .and_then(|s| s.parse::<u64>().ok())
            .or_else(|| x.as_u64())
    };
    let duration_ms = num(&best["approxDurationMs"])
        .or_else(|| num(&v["videoDetails"]["lengthSeconds"]).map(|s| s * 1000))
        .unwrap_or(0);
    Ok(ResolvedStream {
        expires_at: parse_expire(&url).unwrap_or(now + FALLBACK_TTL_SECS),
        itag: best["itag"].as_u64().unwrap_or(0) as u32,
        container: container(best).unwrap_or(Container::Webm),
        size: num(&best["contentLength"]),
        duration_ms,
        url,
    })
}

/// A broadcast on air: `isLive`, or live content that offers an HLS manifest and no format with
/// a `contentLength` (a finished broadcast has files, a live one does not).
fn is_live_player(v: &Value, formats: &[Value]) -> bool {
    let details = &v["videoDetails"];
    details["isLive"].as_bool() == Some(true)
        || (details["isLiveContent"].as_bool() == Some(true)
            && v["streamingData"]["hlsManifestUrl"].is_string()
            && !formats.iter().any(|f| f.get("contentLength").is_some()))
}

fn container(f: &Value) -> Option<Container> {
    let mime = f["mimeType"].as_str()?;
    if mime.starts_with("audio/webm") {
        Some(Container::Webm)
    } else if mime.starts_with("audio/mp4") {
        Some(Container::M4a)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mixtape_core::UnplayableKind;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    fn fixture(name: &str) -> Value {
        let path = format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"));
        serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
    }

    #[test]
    fn built_in_clients_parse() {
        let clients = parse_clients(DEFAULT_CLIENTS).unwrap();
        assert!(clients.len() >= 3);
        // visionOS first: the VR clients now mostly answer with the bot check.
        assert_eq!(clients[0].client_name, "VISIONOS");
        assert!(clients.iter().any(|c| c.client_name == "ANDROID_VR"));
        assert!(clients.iter().any(|c| c.endpoint == Endpoint::Reel));
    }

    #[test]
    fn normal_quality_prefers_the_smaller_opus() {
        let s = parse_player_with(&fixture("player_ok.json"), 0, Quality::Normal).unwrap();
        assert_eq!(s.itag, 249);
    }

    #[test]
    fn picks_opus_with_expiry_and_size() {
        let s = parse_player(&fixture("player_ok.json"), 0).unwrap();
        assert_eq!(s.itag, 251);
        assert_eq!(s.container, Container::Webm);
        assert_eq!(s.expires_at, 1761170000);
        assert_eq!(s.size, Some(3_456_789));
        assert_eq!(s.duration_ms, 213_041);
        assert!(s.url.contains("itag=251"));
    }

    #[test]
    fn cipher_only_is_no_direct_url() {
        let e = parse_player(&fixture("player_cipher.json"), 0).unwrap_err();
        assert!(matches!(e, YtError::Unavailable(_)));
    }

    #[test]
    fn private_video_is_unplayable_with_youtubes_words() {
        match parse_player(&fixture("player_unplayable.json"), 0) {
            Err(YtError::Unplayable(u)) => {
                assert_eq!(u.kind, UnplayableKind::Private);
                assert_eq!(u.reason, "This video is private");
            }
            other => panic!("{other:?}"),
        }
    }

    /// The `playabilityStatus` each client gave in a capture (`playability_*` fixtures).
    fn captured(case: &str, hl: &str) -> Vec<(String, Value)> {
        let f = fixture(&format!("playability_{case}_{hl}.json"));
        f["clients"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| (c["client"].as_str().unwrap().to_owned(), json!({ "playabilityStatus": c["playabilityStatus"] })))
            .collect()
    }

    #[test]
    fn the_captured_takedown_is_copyright_for_every_client_and_language() {
        let words = [
            ("ru", "Оно было удалено в связи с нарушением авторских прав по запросу, отправленному пользователем Believe Distribution Service."),
            ("uk", "Його вилучено через запит Believe Distribution Service на видалення відео через порушення авторських прав."),
            ("en", "It was removed following a copyright removal request by Believe Distribution Service"),
        ];
        for (hl, text) in words {
            let all = captured("takedown", hl);
            assert_eq!(all.len(), 4);
            for (client, v) in all {
                match parse_player(&v, 0) {
                    Err(YtError::Unplayable(u)) => {
                        assert_eq!((u.kind, u.reason.as_str()), (UnplayableKind::Copyright, text), "{hl} {client}");
                    }
                    other => panic!("{hl} {client}: {other:?}"),
                }
            }
        }
    }

    #[test]
    fn a_captured_missing_id_is_removed_and_the_reel_client_says_nothing() {
        for hl in ["ru", "uk", "en"] {
            for (client, v) in captured("missing", hl) {
                match parse_player(&v, 0) {
                    Err(YtError::Unplayable(u)) => {
                        assert_eq!(u.kind, UnplayableKind::Removed, "{hl} {client}");
                        assert!(!u.reason.is_empty());
                    }
                    // The Reel endpoint answers a missing id with no player response at all.
                    Err(YtError::Unavailable(r)) if client == "Android Reel" => {
                        assert_eq!(r, no_direct_url().to_string());
                    }
                    other => panic!("{hl} {client}: {other:?}"),
                }
            }
        }
    }

    #[test]
    fn captured_bot_checks_are_rate_limits_in_every_language() {
        for hl in ["ru", "uk", "en"] {
            let mut seen = 0;
            for (client, v) in captured("botcheck", hl) {
                // visionOS gave no status in the English capture; OK is not a refusal.
                if !matches!(v["playabilityStatus"]["status"].as_str(), Some(s) if s != "OK") {
                    continue;
                }
                seen += 1;
                let e = parse_player(&v, 0).unwrap_err();
                assert!(matches!(e, YtError::RateLimited), "{hl} {client}: {e:?}");
            }
            assert!(seen >= 2, "{hl}");
        }
    }

    #[test]
    fn a_captured_age_gate_is_age_where_a_client_says_so_and_never_a_mark_elsewhere() {
        for hl in ["ru", "uk", "en"] {
            let mut ages = 0;
            for (client, v) in captured("age", hl) {
                match parse_player(&v, 0) {
                    Err(YtError::Unplayable(u)) => {
                        assert_eq!(u.kind, UnplayableKind::Age, "{hl} {client}");
                        ages += 1;
                    }
                    // visionOS: «This video is unavailable» with UNPLAYABLE; the Russian VR
                    // clients only say «Sign in to your account».
                    Err(YtError::Unavailable(_)) => {}
                    other => panic!("{hl} {client}: {other:?}"),
                }
            }
            assert!(ages >= 1, "{hl}: at least one client (the Reel one) names the age gate");
        }
    }

    #[test]
    fn age_status_and_odd_wording() {
        let age = |status: &str, reason: &str| {
            parse_player(&json!({"playabilityStatus": {"status": status, "reason": reason}}), 0).unwrap_err()
        };
        assert!(matches!(age("AGE_VERIFICATION_REQUIRED", ""), YtError::Unplayable(u) if u.kind == UnplayableKind::Age));
        assert!(matches!(age("UNPLAYABLE", "not on this app"), YtError::Unavailable(_)));
        assert!(matches!(age("UNPLAYABLE", "Sign in to confirm you’re not a bot"), YtError::RateLimited));
    }

    #[test]
    fn the_reason_is_cut_at_300_chars_and_a_missing_one_falls_back_to_the_label() {
        let long = "й".repeat(1000);
        let v = json!({"playabilityStatus": {"status": "ERROR", "reason": long}});
        match parse_player(&v, 0) {
            Err(YtError::Unplayable(u)) => assert_eq!(u.reason.chars().count(), 300),
            other => panic!("{other:?}"),
        }
        for v in [json!({"playabilityStatus": {"status": "ERROR"}}), json!({"playabilityStatus": {"status": "ERROR", "reason": "  "}})] {
            match parse_player(&v, 0) {
                Err(YtError::Unplayable(u)) => {
                    assert_eq!(u.kind, UnplayableKind::Removed);
                    assert_eq!(u.reason, UnplayableKind::Removed.label());
                }
                other => panic!("{other:?}"),
            }
        }
    }

    #[test]
    fn telling_puts_a_refusal_for_good_above_everything() {
        let u = YtError::Unplayable(Unplayable { kind: UnplayableKind::Age, reason: "x".into() });
        let order = [
            telling(&u),
            telling(&YtError::Unavailable("why".into())),
            telling(&YtError::RateLimited),
            telling(&YtError::Network("n".into())),
            telling(&no_direct_url()),
        ];
        assert_eq!(order, [4, 3, 2, 1, 0]);
    }

    #[test]
    fn bot_check_is_rate_limited() {
        let e = parse_player(&fixture("player_bot.json"), 0).unwrap_err();
        assert!(matches!(e, YtError::RateLimited));
    }

    #[test]
    fn reel_body_nests_the_player_request() {
        let clients = parse_clients(DEFAULT_CLIENTS).unwrap();
        let reel = clients
            .iter()
            .find(|c| c.endpoint == Endpoint::Reel)
            .unwrap();
        let b = request_body(reel, &TrackId::new("dQw4w9WgXcQ"), "en", "US", Some("vd"));
        assert_eq!(b["playerRequest"]["videoId"], "dQw4w9WgXcQ");
        assert_eq!(b["context"]["client"]["visitorData"], "vd");
    }

    /// Answers each request with the next body of `bodies` (the last one repeats).
    async fn serve(bodies: Vec<Value>) -> (String, Arc<AtomicUsize>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let hits = Arc::new(AtomicUsize::new(0));
        let count = hits.clone();
        tokio::spawn(async move {
            loop {
                let Ok((mut sock, _)) = listener.accept().await else {
                    return;
                };
                let n = count.fetch_add(1, Ordering::SeqCst);
                let body = bodies[n.min(bodies.len() - 1)].to_string();
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 8192];
                    let _ = sock.read(&mut buf).await;
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = sock.write_all(resp.as_bytes()).await;
                });
            }
        });
        (format!("http://{addr}"), hits)
    }

    #[tokio::test]
    async fn falls_through_to_the_next_client_and_caches() {
        let (api, hits) = serve(vec![
            fixture("player_cipher.json"),
            fixture("player_ok.json"),
        ])
        .await;
        let clients = parse_clients(DEFAULT_CLIENTS).unwrap();
        let second = clients[1].name.clone();
        let r = DirectResolver::new(reqwest::Client::new(), clients, "en", "US").with_api(api);
        let id = TrackId::new("dQw4w9WgXcQ");
        let (s, client) = r.resolve_with_client(&id).await.unwrap();
        assert_eq!(s.itag, 251);
        assert_eq!(client, second);
        assert_eq!(hits.load(Ordering::SeqCst), 2);
        // The fixture's URL expires in the past, so it is not served from the cache.
        assert!(r.cached(&id).is_none());
    }

    #[tokio::test]
    async fn every_client_failing_keeps_the_unavailable_reason() {
        let (api, hits) = serve(vec![
            fixture("player_unplayable.json"),
            fixture("player_cipher.json"),
        ])
        .await;
        let clients = parse_clients(DEFAULT_CLIENTS).unwrap();
        let n = clients.len();
        let r = DirectResolver::new(reqwest::Client::new(), clients, "en", "US").with_api(api);
        match r.resolve_one(&TrackId::new("dQw4w9WgXcQ")).await {
            Err(YtError::Unplayable(u)) => {
                assert_eq!(u.kind, UnplayableKind::Private);
                assert!(u.reason.contains("private"));
            }
            other => panic!("{other:?}"),
        }
        assert_eq!(hits.load(Ordering::SeqCst), n, "LOGIN_REQUIRED may differ per client: all are asked");
    }

    fn status(status: &str, reason: &str) -> Value {
        json!({"playabilityStatus": {"status": status, "reason": reason}})
    }

    #[tokio::test]
    async fn the_client_loop_stops_at_the_first_error_status() {
        let (api, hits) = serve(vec![
            status("UNPLAYABLE", "This video is not available on this app"),
            status("ERROR", "It was removed following a copyright removal request by X"),
            fixture("player_ok.json"),
        ])
        .await;
        let clients = parse_clients(DEFAULT_CLIENTS).unwrap();
        assert!(clients.len() >= 3);
        let r = DirectResolver::new(reqwest::Client::new(), clients, "en", "US").with_api(api);
        match r.resolve_one(&TrackId::new("dQw4w9WgXcQ")).await {
            Err(YtError::Unplayable(u)) => assert_eq!(u.kind, UnplayableKind::Copyright),
            other => panic!("{other:?}"),
        }
        assert_eq!(hits.load(Ordering::SeqCst), 2, "the third client is never asked");
    }

    #[tokio::test]
    async fn an_odd_unplayable_refusal_is_not_final_another_client_plays() {
        let (api, hits) = serve(vec![
            status("UNPLAYABLE", "something this client says"),
            fixture("player_ok.json"),
        ])
        .await;
        let clients = parse_clients(DEFAULT_CLIENTS).unwrap();
        let r = DirectResolver::new(reqwest::Client::new(), clients, "en", "US").with_api(api);
        let s = r.resolve_one(&TrackId::new("dQw4w9WgXcQ")).await.unwrap();
        assert_eq!(s.itag, 251);
        assert_eq!(hits.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn a_bot_check_in_every_client_is_a_rate_limit_not_a_mark() {
        let (api, hits) = serve(vec![fixture("player_bot.json")]).await;
        let clients = parse_clients(DEFAULT_CLIENTS).unwrap();
        let n = clients.len();
        let r = DirectResolver::new(reqwest::Client::new(), clients, "ru", "UA").with_api(api);
        let e = r.resolve_one(&TrackId::new("dQw4w9WgXcQ")).await.unwrap_err();
        assert!(matches!(e, YtError::RateLimited), "{e:?}");
        assert_eq!(hits.load(Ordering::SeqCst), n);
    }

    fn without_hls(mut v: Value) -> Value {
        v["streamingData"]
            .as_object_mut()
            .unwrap()
            .remove("hlsManifestUrl");
        v
    }

    #[test]
    fn a_live_answer_is_the_hls_master() {
        let v = fixture("player_live.json");
        let master = v["streamingData"]["hlsManifestUrl"]
            .as_str()
            .unwrap()
            .to_owned();
        let s = parse_player(&v, 0).unwrap();
        assert_eq!(s.container, Container::Hls);
        assert!(s.is_live());
        assert_eq!(s.url, master);
        assert_eq!((s.itag, s.duration_ms, s.size), (0, 0, None));
        assert_eq!(
            Some(s.expires_at),
            parse_expire(&master),
            "from /expire/ in the master URL"
        );
    }

    #[test]
    fn a_live_answer_without_an_hls_manifest_names_the_broadcast() {
        let e = parse_player(&without_hls(fixture("player_live.json")), 0).unwrap_err();
        assert_eq!(e.to_string(), live_unavailable().to_string());
        // Not a file either: the adaptive URLs of a broadcast must never be range-fetched.
        assert!(matches!(e, YtError::Unavailable(_)));
    }

    #[test]
    fn live_content_with_a_manifest_and_no_files_is_live_even_without_is_live() {
        let mut v = fixture("player_live.json");
        v["videoDetails"].as_object_mut().unwrap().remove("isLive");
        v["videoDetails"]["isLiveContent"] = json!(true);
        assert_eq!(parse_player(&v, 0).unwrap().container, Container::Hls);
        // A broadcast that ended has files with a length: a normal answer again.
        let mut ended = fixture("player_ok.json");
        ended["videoDetails"]["isLiveContent"] = json!(true);
        ended["streamingData"]["hlsManifestUrl"] =
            json!("https://manifest.googlevideo.com/api/manifest/hls_variant/expire/1/x");
        let s = parse_player(&ended, 0).unwrap();
        assert_ne!(s.container, Container::Hls);
        assert_eq!(s.itag, 251);
    }

    #[test]
    fn a_vod_is_not_live() {
        let s = parse_player(&fixture("player_ok.json"), 0).unwrap();
        assert!(!s.is_live());
    }

    #[test]
    fn every_live_fixture_of_a_client_is_hls_or_a_refusal_never_a_file() {
        let dir = format!("{}/tests/fixtures", env!("CARGO_MANIFEST_DIR"));
        let mut seen = 0;
        for e in std::fs::read_dir(dir).unwrap() {
            let name = e.unwrap().file_name().into_string().unwrap();
            if !name.starts_with("player_live_") {
                continue;
            }
            seen += 1;
            match parse_player(&fixture(&name), 0) {
                Ok(s) => assert_eq!(s.container, Container::Hls, "{name}"),
                Err(e) => assert!(
                    matches!(e, YtError::Unavailable(_) | YtError::RateLimited),
                    "{name}: {e:?}"
                ),
            }
        }
        assert!(seen >= 3, "one fixture per client, {seen} found");
    }

    #[tokio::test]
    async fn the_second_client_answers_hls_when_the_first_has_no_manifest() {
        // FR-019: a client that sees the broadcast but has no `hlsManifestUrl` is not the end.
        let (api, hits) = serve(vec![
            without_hls(fixture("player_live.json")),
            fixture("player_live.json"),
        ])
        .await;
        let clients = parse_clients(DEFAULT_CLIENTS).unwrap();
        let second = clients[1].name.clone();
        let r = DirectResolver::new(reqwest::Client::new(), clients, "en", "US").with_api(api);
        let (s, client) = r
            .resolve_with_client(&TrackId::new("rFZHOHl-L8A"))
            .await
            .unwrap();
        assert_eq!(s.container, Container::Hls);
        assert_eq!(client, second);
        assert_eq!(hits.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn a_live_answer_from_no_client_says_so() {
        let (api, hits) = serve(vec![without_hls(fixture("player_live.json"))]).await;
        let clients = parse_clients(DEFAULT_CLIENTS).unwrap();
        let n = clients.len();
        let r = DirectResolver::new(reqwest::Client::new(), clients, "en", "US").with_api(api);
        let e = r
            .resolve_one(&TrackId::new("rFZHOHl-L8A"))
            .await
            .unwrap_err();
        assert_eq!(e.to_string(), live_unavailable().to_string());
        assert_eq!(hits.load(Ordering::SeqCst), n);
    }

    // --- Fixture capture for live broadcasts (feature 014, T002). Network; run by hand once. ---

    /// Path keys / query keys whose values stay in a scrubbed googlevideo URL; every other value
    /// (ip, signatures, tokens, hosts) becomes `x`. `/itag/<n>/` and `/expire/<n>/` must survive.
    const KEEP_KEYS: [&str; 13] = [
        "itag",
        "expire",
        "id",
        "source",
        "live",
        "requiressl",
        "ratebypass",
        "playlist_type",
        "playlist",
        "sq",
        "dur",
        "file",
        "mime",
    ];

    fn scrub_url(url: &str) -> String {
        let (base, query) = match url.split_once('?') {
            Some((b, q)) => (b, Some(q)),
            None => (url, None),
        };
        let Some(rest) = base.strip_prefix("https://") else {
            return url.to_owned();
        };
        let (host, path) = rest.split_once('/').unwrap_or((rest, ""));
        if !host.ends_with("googlevideo.com") {
            return url.to_owned();
        }
        let host = if host.starts_with("manifest.") {
            host
        } else {
            "rr1---sn-example.googlevideo.com"
        };
        let segs: Vec<&str> = path.split('/').collect();
        // `api/manifest/<kind>/` and `videoplayback/` precede the key/value pairs.
        let skip = if segs.first() == Some(&"api") { 3 } else { 1 };
        let mut out: Vec<String> = segs.iter().take(skip).map(|s| (*s).to_owned()).collect();
        let mut i = skip;
        while i < segs.len() {
            let key = segs[i];
            match segs.get(i + 1) {
                Some(v) => {
                    out.push(key.to_owned());
                    out.push(if KEEP_KEYS.contains(&key) {
                        (*v).to_owned()
                    } else {
                        "x".to_owned()
                    });
                }
                None => out.push(key.to_owned()),
            }
            i += 2;
        }
        let mut s = format!("https://{host}/{}", out.join("/"));
        if let Some(q) = query {
            let q: Vec<String> = q
                .split('&')
                .map(|kv| match kv.split_once('=') {
                    Some((k, v)) if KEEP_KEYS.contains(&k) => format!("{k}={v}"),
                    Some((k, _)) => format!("{k}=x"),
                    None => kv.to_owned(),
                })
                .collect();
            s = format!("{s}?{}", q.join("&"));
        }
        s
    }

    /// Scrubs every googlevideo URL inside `text` (a playlist or serialized JSON).
    fn scrub_text(text: &str) -> String {
        let mut out = String::new();
        let mut rest = text;
        while let Some(i) = rest.find("https://") {
            out.push_str(&rest[..i]);
            let tail = &rest[i..];
            let end = tail
                .find(|c: char| c == '"' || c == '\\' || c.is_whitespace())
                .unwrap_or(tail.len());
            out.push_str(&scrub_url(&tail[..end]));
            rest = &tail[end..];
        }
        out.push_str(rest);
        out
    }

    fn scrub_value(v: &mut Value) {
        match v {
            Value::String(s) => *s = scrub_text(s),
            Value::Array(a) => a.iter_mut().for_each(scrub_value),
            Value::Object(o) => o.values_mut().for_each(scrub_value),
            _ => {}
        }
    }

    /// Header lines plus the last `n` segments of a media playlist; the sequence number moves up
    /// by the dropped count and the wall-clock line goes (it would no longer match).
    fn trim_media_playlist(text: &str, n: usize) -> String {
        let lines: Vec<&str> = text.lines().collect();
        let first = lines
            .iter()
            .position(|l| l.starts_with("#EXTINF"))
            .expect("a segment");
        let entries: Vec<&[&str]> = lines[first..].chunks(2).collect();
        let dropped = entries.len().saturating_sub(n);
        let mut out = Vec::new();
        for l in &lines[..first] {
            if l.starts_with("#EXT-X-PROGRAM-DATE-TIME") {
                continue;
            }
            if let Some(seq) = l.strip_prefix("#EXT-X-MEDIA-SEQUENCE:") {
                let seq: u64 = seq.trim().parse().unwrap();
                out.push(format!("#EXT-X-MEDIA-SEQUENCE:{}", seq + dropped as u64));
            } else {
                out.push((*l).to_owned());
            }
        }
        for e in &entries[dropped..] {
            out.extend(e.iter().map(|l| (*l).to_owned()));
        }
        scrub_text(&out.join("\n")) + "\n"
    }

    fn trim_player(mut v: Value) -> Value {
        let mut out = json!({});
        out["playabilityStatus"] = v["playabilityStatus"].take();
        if let Some(d) = v["videoDetails"].as_object() {
            let keep = [
                "videoId",
                "title",
                "lengthSeconds",
                "isLive",
                "isLiveContent",
                "isLowLatencyLiveStream",
                "liveChunkReadahead",
                "author",
                "channelId",
            ];
            out["videoDetails"] = Value::Object(
                d.iter()
                    .filter(|(k, _)| keep.contains(&k.as_str()))
                    .map(|(k, v)| (k.clone(), v.clone()))
                    .collect(),
            );
        }
        if let Some(sd) = v["streamingData"].as_object() {
            let mut s = json!({});
            for k in ["expiresInSeconds", "hlsManifestUrl"] {
                if let Some(x) = sd.get(k) {
                    s[k] = x.clone();
                }
            }
            // Audio formats and one video, without the codec/quality ladder.
            let formats: Vec<Value> = sd
                .get("adaptiveFormats")
                .and_then(Value::as_array)
                .map(|a| {
                    let mut video = 0;
                    a.iter()
                        .filter(|f| {
                            let audio = f["mimeType"]
                                .as_str()
                                .is_some_and(|m| m.starts_with("audio/"));
                            if !audio {
                                video += 1;
                            }
                            audio || video == 1
                        })
                        .cloned()
                        .collect()
                })
                .unwrap_or_default();
            s["adaptiveFormats"] = Value::Array(formats);
            out["streamingData"] = s;
        }
        scrub_value(&mut out);
        out
    }

    fn write_fixture(dir: &str, name: &str, bytes: &[u8]) {
        let path = format!(
            "{}/{dir}/tests/fixtures/{name}",
            env!("CARGO_MANIFEST_DIR"),
            dir = dir
        )
        .replace("/crates/yt/../", "/crates/");
        std::fs::write(&path, bytes).unwrap_or_else(|e| panic!("{path}: {e}"));
        println!("wrote {path} ({} bytes)", bytes.len());
    }

    fn write_json(name: &str, v: &Value) {
        let path = format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"));
        std::fs::write(&path, serde_json::to_vec_pretty(v).unwrap()).unwrap();
        println!("wrote {path}");
    }

    async fn get_text(http: &reqwest::Client, url: &str) -> String {
        let r = http.get(url).send().await.unwrap();
        assert!(r.status().is_success(), "GET {url}: {}", r.status());
        r.text().await.unwrap()
    }

    /// `MIXTAPE_LIVE_ID=<a live video id> [MIXTAPE_YTDLP=<yt-dlp exe>] cargo test -p mixtape-yt
    /// live_capture_live_fixtures -- --ignored --nocapture`. Fetches the player answers of every
    /// client for a live video, its HLS playlists and two audio segments, and yt-dlp's JSON;
    /// scrubs signatures, tokens and addresses; writes the fixtures of feature 014 (T002).
    #[tokio::test]
    #[ignore = "needs network and a currently live broadcast"]
    async fn live_capture_live_fixtures() {
        let id = std::env::var("MIXTAPE_LIVE_ID").unwrap_or_else(|_| "rFZHOHl-L8A".to_owned());
        let tid = TrackId::new(id.as_str());
        let http = reqwest::Client::new();
        // A visitor id from an InnerTube answer, as the app has: without it the clients are bot-checked.
        let next: Value = http
            .post("https://music.youtube.com/youtubei/v1/next?prettyPrint=false")
            .json(&json!({"context": {"client": {"clientName": "WEB_REMIX", "clientVersion": "1.20250101.01.00", "hl": "en"}}, "videoId": id}))
            .send().await.unwrap().json().await.unwrap();
        let visitor = next["responseContext"]["visitorData"]
            .as_str()
            .expect("visitorData")
            .to_owned();

        let clients = parse_clients(DEFAULT_CLIENTS).unwrap();
        let mut master_url = None;
        for c in &clients {
            let body = request_body(c, &tid, "en", "US", Some(&visitor));
            let path = match c.endpoint {
                Endpoint::Player => "player",
                Endpoint::Reel => "reel/reel_item_watch",
            };
            let v: Value = http
                .post(format!("{API}/{path}?prettyPrint=false"))
                .header(reqwest::header::USER_AGENT, &c.user_agent)
                .header("X-YouTube-Client-Name", c.client_id.to_string())
                .header("X-YouTube-Client-Version", &c.client_version)
                .header("X-Goog-Visitor-Id", &visitor)
                .json(&body)
                .send()
                .await
                .unwrap()
                .json()
                .await
                .unwrap();
            let p = match c.endpoint {
                Endpoint::Player => v,
                Endpoint::Reel => v.get("playerResponse").cloned().unwrap_or(v),
            };
            let status = p["playabilityStatus"]["status"]
                .as_str()
                .unwrap_or("?")
                .to_owned();
            let hls = p["streamingData"]["hlsManifestUrl"]
                .as_str()
                .map(str::to_owned);
            println!(
                "client {:<16} status {status:<14} isLive {:?} hlsManifestUrl {}",
                c.name,
                p["videoDetails"]["isLive"],
                hls.is_some()
            );
            let slug: String = c
                .name
                .to_lowercase()
                .chars()
                .map(|ch| if ch.is_ascii_alphanumeric() { ch } else { '_' })
                .collect();
            let trimmed = trim_player(p);
            write_json(&format!("player_live_{slug}.json"), &trimmed);
            if hls.is_some() && master_url.is_none() {
                write_json("player_live.json", &trimmed);
                master_url = hls;
            }
        }
        let master_url = master_url.expect("no client returned hlsManifestUrl");

        // Plain GETs, no headers, no cookies: what `yt.http()` does.
        let master = get_text(&http, &master_url).await;
        let media_uri = |text: &str, itag: &str| -> String {
            text.lines()
                .filter_map(|l| l.split("URI=\"").nth(1))
                .filter_map(|r| r.split('"').next())
                .find(|u| u.contains(&format!("/itag/{itag}/")))
                .unwrap_or_else(|| panic!("no audio rendition {itag}"))
                .to_owned()
        };
        let media_url = media_uri(&master, "234");
        let media = get_text(&http, &media_url).await;
        let segs: Vec<&str> = media
            .lines()
            .filter(|l| !l.starts_with('#') && !l.is_empty())
            .collect();
        assert!(segs.len() >= 6, "{} segments", segs.len());
        std::fs::write(
            format!(
                "{}/../sync/tests/fixtures/live_master.m3u8",
                env!("CARGO_MANIFEST_DIR")
            ),
            scrub_text(&master),
        )
        .unwrap();
        std::fs::write(
            format!(
                "{}/../sync/tests/fixtures/live_media_234.m3u8",
                env!("CARGO_MANIFEST_DIR")
            ),
            trim_media_playlist(&media, 8),
        )
        .unwrap();
        for (n, seg) in [segs[segs.len() - 4], segs[segs.len() - 3]]
            .iter()
            .enumerate()
        {
            let r = http.get(*seg).send().await.unwrap();
            assert!(r.status().is_success(), "segment: {}", r.status());
            let bytes = r.bytes().await.unwrap();
            println!(
                "audio segment {n}: {} bytes, head {:02x?}",
                bytes.len(),
                &bytes[..4.min(bytes.len())]
            );
            write_fixture("../sync", &format!("live_seg_234_{n}.aac"), &bytes);
        }
        // The first variant's video playlist: a TS segment without audio (no muxed rendition is offered).
        if let Some(v_url) = master
            .lines()
            .find(|l| l.starts_with("https://") && l.contains("/itag/229/"))
        {
            let vm = get_text(&http, v_url).await;
            let vsegs: Vec<&str> = vm
                .lines()
                .filter(|l| !l.starts_with('#') && !l.is_empty())
                .collect();
            let bytes = http
                .get(vsegs[vsegs.len() - 3])
                .send()
                .await
                .unwrap()
                .bytes()
                .await
                .unwrap();
            println!(
                "video segment: {} bytes, head {:02x?}",
                bytes.len(),
                &bytes[..4]
            );
            write_fixture("../sync", "live_seg_229_video.ts", &bytes);
        }

        // yt-dlp: `-J` with the app's format selector and `--ignore-no-formats-error`.
        let exe = std::env::var("MIXTAPE_YTDLP").unwrap_or_else(|_| "yt-dlp".to_owned());
        let out = std::process::Command::new(exe)
            .args([
                "-f",
                "251/140/250/249/139/bestaudio[ext=webm]/bestaudio[ext=m4a]",
                "-J",
                "--no-warnings",
                "--no-playlist",
                "--ignore-no-formats-error",
                "--encoding",
                "utf-8",
                "--",
            ])
            .arg(format!("https://www.youtube.com/watch?v={id}"))
            .output()
            .expect("yt-dlp");
        let mut info: Value = serde_json::from_slice(&out.stdout).expect("yt-dlp JSON");
        let formats: Vec<Value> = info["formats"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .filter(|f| {
                f["protocol"]
                    .as_str()
                    .is_some_and(|p| p.starts_with("m3u8"))
            })
            .map(|f| {
                let mut o = json!({});
                for k in [
                    "format_id",
                    "format_note",
                    "ext",
                    "protocol",
                    "vcodec",
                    "acodec",
                    "abr",
                    "tbr",
                    "vbr",
                    "audio_ext",
                    "video_ext",
                    "resolution",
                    "url",
                    "manifest_url",
                ] {
                    if let Some(x) = f.get(k) {
                        o[k] = x.clone();
                    }
                }
                o
            })
            .collect();
        let mut slim = json!({"id": info["id"], "title": "Live broadcast", "is_live": info["is_live"], "live_status": info["live_status"], "was_live": info["was_live"], "formats": formats});
        let _ = &mut info;
        scrub_value(&mut slim);
        write_json("ytdlp_live.json", &slim);

        // The home page: anonymous (no live card there today), plus a card built like the others
        // with the badge YouTube Music uses for «Live» (copied from a real search result).
        let search: Value = http
            .post("https://music.youtube.com/youtubei/v1/search?prettyPrint=false")
            .json(&json!({"context": {"client": {"clientName": "WEB_REMIX", "clientVersion": "1.20250101.01.00", "hl": "en"}}, "query": "lofi hip hop radio 24/7 live"}))
            .send().await.unwrap().json().await.unwrap();
        println!(
            "search has liveBadgeRenderer: {}",
            search.to_string().contains("liveBadgeRenderer")
        );
    }

    #[tokio::test]
    async fn a_client_specific_error_status_after_an_unplayable_refusal_keeps_the_first_kind() {
        let (api, _) = serve(vec![
            status("LOGIN_REQUIRED", "This video is private"),
            status("ERROR", "This video is unavailable"),
        ])
        .await;
        let clients = parse_clients(DEFAULT_CLIENTS).unwrap();
        let r = DirectResolver::new(reqwest::Client::new(), clients, "en", "US").with_api(api);
        match r.resolve_one(&TrackId::new("dQw4w9WgXcQ")).await {
            Err(YtError::Unplayable(u)) => assert_eq!(u.kind, UnplayableKind::Private, "a tie keeps the first"),
            other => panic!("{other:?}"),
        }
    }
}
