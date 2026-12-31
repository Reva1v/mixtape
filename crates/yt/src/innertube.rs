//! Authenticated InnerTube client for music.youtube.com (`WEB_REMIX`): the same requests
//! the web player makes, signed with SAPISIDHASH from the user's cookies. A second identity,
//! `ANDROID_MUSIC`, asks pages the web client gets only in part (a track's «Related» page);
//! it never carries the account.
//!
//! An account signed in through the browser ([`crate::google`]) has no cookies: only the TV
//! client (`TVHTML5`, [`InnerTube::call_tv`]) takes its token, so the web client asks as a
//! guest then.

use crate::auth::{Cookies, ORIGIN};
use crate::google::{self, GoogleApp, GoogleSession};
use crate::parse::find_all;
use crate::{Result, YtError};
use serde_json::{Value, json};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, OnceLock, RwLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const API_HOST: &str = "music.youtube.com";
/// Where the TV client is served.
const TV_ORIGIN: &str = "https://www.youtube.com";
const DATA_ORIGIN: &str = "https://www.googleapis.com";
/// An access token is renewed this long before its end.
const REFRESH_AHEAD_SECS: u64 = 5 * 60;
const ROTATE_HOST: &str = "accounts.youtube.com";
const ROTATE_ORIGIN: &str = "https://accounts.youtube.com";
const ROTATE_URL: &str = "https://accounts.youtube.com/RotateCookies";
/// The request body the web client sends; its values are placeholders.
const ROTATE_BODY: &str = r#"[000,"-0000000000000000000"]"#;

const CLIENT_VERSION: &str = "1.20261013.01.00";
pub const USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/141.0.0.0 Safari/537.36";

/// Upper bound on continuation pages for one list (100 rows each → 20k rows).
pub const MAX_PAGES: usize = 200;

/// An InnerTube client identity: what goes into `context.client` and the `X-Youtube-Client-*`
/// headers.
#[derive(Debug, Clone, Copy)]
pub struct ClientInfo {
    pub name: &'static str,
    pub version: &'static str,
    /// The `X-Youtube-Client-Name` number.
    pub id: &'static str,
    /// Replaces the HTTP client's default `User-Agent`.
    pub user_agent: Option<&'static str>,
    /// Requests carry the account (cookies, `Authorization`, `Origin`) and may refresh the jar.
    /// A client that is not signed in never sends them, even when cookies are set.
    pub signed_in: bool,
    /// More `context.client` entries.
    pub extra: &'static [(&'static str, ClientParam)],
}

/// A constant `context.client` entry.
#[derive(Debug, Clone, Copy)]
pub enum ClientParam {
    Int(i64),
    Str(&'static str),
}

/// The music.youtube.com web player, signed in when cookies are set.
pub const WEB_REMIX: ClientInfo = ClientInfo {
    name: "WEB_REMIX",
    version: CLIENT_VERSION,
    id: "67",
    user_agent: None,
    signed_in: true,
    extra: &[],
};

/// The YouTube Music Android app, always signed out: it sends the version badges and the song
/// details the web client leaves out. If YouTube stops answering this version, bump it here
/// (callers fall back to [`WEB_REMIX`]).
pub const ANDROID_MUSIC: ClientInfo = ClientInfo {
    name: "ANDROID_MUSIC",
    version: "7.27.52",
    id: "21",
    user_agent: Some("com.google.android.apps.youtube.music/7.27.52 (Linux; U; Android 14) gzip"),
    signed_in: false,
    extra: &[
        ("androidSdkVersion", ClientParam::Int(34)),
        ("osName", ClientParam::Str("Android")),
        ("osVersion", ClientParam::Str("14")),
    ],
};

/// The TV app: the one client that takes the token of a Google sign-in, which
/// [`InnerTube::call_tv`] adds; it never carries cookies.
pub const TVHTML5: ClientInfo = ClientInfo {
    name: "TVHTML5",
    version: "7.20261230.10.00",
    id: "7",
    user_agent: Some("Mozilla/5.0 (ChromiumStylePlatform) Cobalt/Version"),
    signed_in: false,
    extra: &[],
};

/// How the account is signed in: one way at a time.
#[derive(Debug, Clone)]
pub enum Credentials {
    /// The sign-in window's cookie jar: the web client carries the account.
    Cookies(Arc<Cookies>),
    /// The browser sign-in: only the TV client carries the account.
    Google(Arc<GoogleSession>),
}

/// The YouTube app of a VR headset: its `player` answer carries the loudness without an account.
pub const ANDROID_VR: ClientInfo = ClientInfo {
    name: "ANDROID_VR",
    version: "1.61.48",
    id: "28",
    user_agent: Some(
        "com.google.android.apps.youtube.vr.oculus/1.61.48 (Linux; U; Android 12; en_US; Quest 3; Build/SQ3A.220605.009.A1)",
    ),
    signed_in: false,
    extra: &[
        ("androidSdkVersion", ClientParam::Int(32)),
        ("osName", ClientParam::Str("Android")),
        ("osVersion", ClientParam::Str("12")),
        ("deviceMake", ClientParam::Str("Oculus")),
        ("deviceModel", ClientParam::Str("Quest 3")),
    ],
};

/// The `context` object of a request body for `client`, answered in `hl`/`gl`.
pub fn client_context(client: &ClientInfo, hl: &str, gl: &str) -> Value {
    let mut info = json!({
        "clientName": client.name,
        "clientVersion": client.version,
        "hl": hl,
        "gl": gl,
    });
    for (key, value) in client.extra {
        info[*key] = match value {
            ClientParam::Int(n) => json!(n),
            ClientParam::Str(s) => json!(s),
        };
    }
    json!({ "client": info, "user": {} })
}

/// The headers of a request as `client`: `(name, value)` pairs. The account (`Cookie`,
/// `Authorization`, `X-Goog-AuthUser`, `Origin`, `Referer`) goes only with a signed-in client.
pub fn request_headers(
    client: &ClientInfo,
    cookies: Option<&Cookies>,
    now: u64,
) -> Vec<(&'static str, String)> {
    let mut headers = Vec::new();
    if let Some(ua) = client.user_agent {
        headers.push(("User-Agent", ua.to_owned()));
    }
    if client.signed_in {
        headers.push(("Origin", ORIGIN.to_owned()));
        headers.push(("X-Origin", ORIGIN.to_owned()));
        headers.push(("Referer", format!("{ORIGIN}/")));
        headers.push(("X-Goog-AuthUser", "0".to_owned()));
    }
    headers.push(("X-Youtube-Client-Name", client.id.to_owned()));
    headers.push(("X-Youtube-Client-Version", client.version.to_owned()));
    if client.signed_in
        && let Some(cookies) = cookies
    {
        headers.push(("Cookie", cookies.header()));
        if let Some(auth) = cookies.authorization(now) {
            headers.push(("Authorization", auth));
        }
    }
    headers
}

/// What a request said about the network, for the app's online/offline status.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reach {
    /// YouTube answered (with any status).
    Answered,
    /// The connection could not be made: no network, DNS failure, refused.
    Unreachable,
    /// The request timed out: the network may be gone or just slow.
    TimedOut,
}

type ReachHook = Box<dyn Fn(Reach) + Send + Sync>;

pub struct InnerTube {
    http: reqwest::Client,
    credentials: RwLock<Option<Credentials>>,
    google_app: OnceLock<GoogleApp>,
    /// Held while a token is renewed: one refresh at a time.
    refreshing: tokio::sync::Mutex<()>,
    web_base: String,
    tv_base: String,
    data_base: String,
    /// Language YouTube answers in (shelf titles, chips, subtitles); follows the app's.
    hl: RwLock<String>,
    gl: String,
    on_reach: OnceLock<ReachHook>,
    /// Counts the sign-ins given to [`Self::set_credentials`]: an answer to an older one is
    /// dropped.
    generation: AtomicU64,
    /// The jar or the Google session changed since the last [`Self::take_changed`].
    changed: AtomicBool,
}

impl InnerTube {
    pub fn new(hl: &str, gl: &str) -> Result<Self> {
        let http = reqwest::Client::builder()
            .user_agent(USER_AGENT)
            .gzip(true)
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(30))
            .build()?;
        Ok(Self {
            http,
            credentials: RwLock::new(None),
            google_app: OnceLock::new(),
            refreshing: tokio::sync::Mutex::new(()),
            web_base: ORIGIN.to_owned(),
            tv_base: TV_ORIGIN.to_owned(),
            data_base: DATA_ORIGIN.to_owned(),
            hl: RwLock::new(hl.to_owned()),
            gl: gl.to_owned(),
            on_reach: OnceLock::new(),
            generation: AtomicU64::new(0),
            changed: AtomicBool::new(false),
        })
    }

    /// Switches the language of later answers (`en`, `uk`, `ru`).
    pub fn set_language(&self, hl: &str) {
        *self.hl.write().unwrap_or_else(|e| e.into_inner()) = hl.to_owned();
    }

    /// Called after every InnerTube request with what it said about the network; set once.
    pub fn set_reach_hook(&self, hook: impl Fn(Reach) + Send + Sync + 'static) {
        let _ = self.on_reach.set(Box::new(hook));
    }

    fn report(&self, reach: Reach) {
        if let Some(hook) = self.on_reach.get() {
            hook(reach);
        }
    }

    /// Shared HTTP client, also used for covers.
    pub fn http(&self) -> &reqwest::Client {
        &self.http
    }

    /// Sends the TV and web requests to a local server.
    #[cfg(test)]
    pub(crate) fn set_hosts(&mut self, base: &str) {
        self.web_base = base.to_owned();
        self.tv_base = base.to_owned();
        self.data_base = base.to_owned();
    }

    /// Mixtape's key at Google, without which a Google session cannot be renewed; set once.
    pub fn set_google_app(&self, app: GoogleApp) {
        let _ = self.google_app.set(app);
    }

    /// Replaces the sign-in, whatever kind it was; `None` signs out.
    pub fn set_credentials(&self, credentials: Option<Credentials>) {
        let mut slot = self.credentials.write().unwrap_or_else(|e| e.into_inner());
        self.generation.fetch_add(1, Ordering::SeqCst);
        self.changed.store(false, Ordering::SeqCst);
        *slot = credentials;
    }

    /// The sign-in in use, to put back when a new one is refused.
    pub fn credentials(&self) -> Option<Credentials> {
        self.credentials
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// [`Self::set_credentials`] with a cookie jar: `None` signs out a Google session too.
    pub fn set_cookies(&self, cookies: Option<Cookies>) {
        self.set_credentials(cookies.map(|c| Credentials::Cookies(Arc::new(c))));
    }

    /// The cookie jar; `None` for a Google session.
    pub fn cookies(&self) -> Option<Arc<Cookies>> {
        match self.credentials()? {
            Credentials::Cookies(c) => Some(c),
            Credentials::Google(_) => None,
        }
    }

    /// [`Self::set_credentials`] with a Google session: `None` signs out cookies too.
    pub fn set_google(&self, session: Option<GoogleSession>) {
        self.set_credentials(session.map(|s| Credentials::Google(Arc::new(s))));
    }

    pub fn google(&self) -> Option<Arc<GoogleSession>> {
        match self.credentials()? {
            Credentials::Google(s) => Some(s),
            Credentials::Cookies(_) => None,
        }
    }

    pub fn is_google(&self) -> bool {
        self.google().is_some()
    }

    /// Changes whenever [`Self::set_credentials`] (or a setter built on it) replaces the sign-in.
    pub fn generation(&self) -> u64 {
        self.generation.load(Ordering::SeqCst)
    }

    /// True once after YouTube changed the jar or the token was renewed: time to store it.
    pub fn take_changed(&self) -> bool {
        self.changed.swap(false, Ordering::SeqCst)
    }

    /// Takes the rotating cookies from a saved copy of this jar (see [`Cookies::merge_rotating`]).
    pub fn merge_rotating(&self, from: &Cookies) {
        self.update_jar(|jar| jar.merge_rotating(from));
    }

    /// Asks Google to refresh the session's short-lived cookies, as an open YouTube tab does
    /// every 10 minutes. Without this a stored session stops being signed in.
    pub async fn rotate(&self) -> Result<()> {
        let generation = self.generation();
        let Some(cookies) = self.cookies() else {
            return Ok(());
        };
        let resp = self
            .http
            .post(ROTATE_URL)
            .header("Origin", ROTATE_ORIGIN)
            .header("Content-Type", "application/json")
            .header("Cookie", cookies.header())
            .body(ROTATE_BODY)
            .send()
            .await?;
        let status = resp.status();
        match status.as_u16() {
            200..=299 => {}
            401 | 403 => return Err(YtError::Auth),
            429 => return Err(YtError::RateLimited),
            _ => return Err(YtError::Network(format!("RotateCookies: {status}"))),
        }
        self.absorb(generation, &set_cookie_headers(&resp), ROTATE_HOST);
        Ok(())
    }

    /// Stores what an answer set, unless the jar was replaced after the request went out.
    fn absorb(&self, generation: u64, headers: &[String], default_domain: &str) {
        if headers.is_empty() {
            return;
        }
        let now = unix_now();
        let values = headers.iter().map(String::as_str);
        self.update_jar_if(generation, |jar| {
            jar.merge_set_cookies(values, default_domain, now)
        });
    }

    /// As [`Self::absorb`] for an InnerTube answer: one served to a guest carries a session
    /// being cleared, and is not taken.
    fn absorb_answer(&self, generation: u64, headers: &[String], answer: &Value) {
        if logged_in(answer) != Some(false) {
            self.absorb(generation, headers, API_HOST);
        }
    }

    fn update_jar(&self, change: impl FnOnce(&mut Cookies) -> bool) {
        self.update_jar_if(self.generation(), change);
    }

    fn update_jar_if(&self, generation: u64, change: impl FnOnce(&mut Cookies) -> bool) {
        let mut slot = self.credentials.write().unwrap_or_else(|e| e.into_inner());
        if self.generation.load(Ordering::SeqCst) != generation {
            return;
        }
        let Some(Credentials::Cookies(current)) = slot.as_ref() else {
            return;
        };
        let mut next = (**current).clone();
        if change(&mut next) {
            *slot = Some(Credentials::Cookies(Arc::new(next)));
            self.changed.store(true, Ordering::SeqCst);
        }
    }

    pub fn is_authenticated(&self) -> bool {
        self.credentials().is_some()
    }

    /// The Google session, only while it is the one of `generation`.
    fn google_of(&self, generation: u64) -> Result<Arc<GoogleSession>> {
        let slot = self.credentials.read().unwrap_or_else(|e| e.into_inner());
        match slot.as_ref() {
            Some(Credentials::Google(s)) if self.generation() == generation => Ok(s.clone()),
            _ => Err(YtError::Auth),
        }
    }

    /// Takes a renewed session, unless the sign-in was replaced or removed meanwhile.
    fn store_refreshed(&self, generation: u64, session: GoogleSession) -> Result<()> {
        let mut slot = self.credentials.write().unwrap_or_else(|e| e.into_inner());
        if self.generation.load(Ordering::SeqCst) != generation {
            return Err(YtError::Auth);
        }
        *slot = Some(Credentials::Google(Arc::new(session)));
        self.changed.store(true, Ordering::SeqCst);
        Ok(())
    }

    /// The access token of the Google session of `generation`, renewed when it ends within
    /// five minutes or is `refused` (the token YouTube just answered 401 to).
    async fn access_token(&self, generation: u64, refused: Option<&str>) -> Result<String> {
        let _one = self.refreshing.lock().await;
        // Read under the lock: a call that waited sees the token the other one got.
        let session = self.google_of(generation)?;
        let now = unix_now();
        if refused != Some(session.access.as_str()) && session.expires_at > now + REFRESH_AHEAD_SECS
        {
            return Ok(session.access.clone());
        }
        let app = self.google_app.get().ok_or(YtError::Auth)?;
        let renewed =
            google::refresh_reported(&self.http, app, &session, &|r| self.report(r)).await;
        match renewed {
            Ok(next) => {
                let access = next.access.clone();
                self.store_refreshed(generation, next)?;
                Ok(access)
            }
            // Offline, or Google is unwell: the token in hand still works until its end.
            Err(e)
                if !matches!(e, YtError::Auth) && refused.is_none() && session.expires_at > now =>
            {
                self.google_of(generation).map(|s| s.access.clone())
            }
            Err(e) => Err(e),
        }
    }

    /// POST `/youtubei/v1/{endpoint}` as the TV app, with the Google session's token. A
    /// refused token is renewed once and the request sent again.
    pub async fn call_tv(&self, endpoint: &str, mut body: Value) -> Result<Value> {
        let generation = self.generation();
        body["context"] = client_context(&TVHTML5, &self.language(), &self.gl);
        let token = self.access_token(generation, None).await?;
        let mut resp = self.send_tv(endpoint, &body, &token).await?;
        if resp.status().as_u16() == 401 {
            let token = self.access_token(generation, Some(&token)).await?;
            resp = self.send_tv(endpoint, &body, &token).await?;
        }
        // Not the network's fault, and must not look so: a sync stops at a lost network.
        if let status @ (400 | 404) = resp.status().as_u16() {
            return Err(YtError::Unavailable(format!("{endpoint}: {status}")));
        }
        read_answer(endpoint, resp).await
    }

    /// A request to the YouTube Data API with the Google session: only for what the TV client
    /// cannot do, since all of Mixtape's users share one daily quota there.
    pub(crate) async fn call_data(
        &self,
        method: reqwest::Method,
        path: &str,
        body: &Value,
    ) -> Result<Value> {
        let generation = self.generation();
        let mut token = self.access_token(generation, None).await?;
        let url = format!("{}/youtube/v3/{path}", self.data_base);
        let mut again = true;
        let resp = loop {
            let mut req = self.http.request(method.clone(), &url).bearer_auth(&token);
            if !body.is_null() {
                req = req.json(body);
            }
            let resp = self.send(req).await?;
            if resp.status().as_u16() != 401 || !again {
                break resp;
            }
            again = false;
            token = self.access_token(generation, Some(&token)).await?;
        };
        match resp.status().as_u16() {
            // Nothing to read.
            204 => Ok(Value::Null),
            // The quota, or a list that is not the account's: the sign-in itself is fine.
            403 => {
                let text = read_limited(resp, MAX_ERROR_BYTES).await.unwrap_or_default();
                let text = String::from_utf8_lossy(&text).to_lowercase();
                Err(if text.contains("quota") || text.contains("ratelimit") {
                    YtError::RateLimited
                } else {
                    YtError::Unavailable("data api: 403".into())
                })
            }
            status @ (400 | 404) => Err(YtError::Unavailable(format!("data api: {status}"))),
            _ => read_answer("data api", resp).await,
        }
    }

    async fn send_tv(
        &self,
        endpoint: &str,
        body: &Value,
        token: &str,
    ) -> Result<reqwest::Response> {
        let mut req = self
            .http
            .post(format!(
                "{}/youtubei/v1/{endpoint}?prettyPrint=false",
                self.tv_base
            ))
            .bearer_auth(token)
            .json(body);
        for (name, value) in request_headers(&TVHTML5, None, unix_now()) {
            req = req.header(name, value);
        }
        self.send(req).await
    }

    /// Sends a request and reports what it said about the network.
    async fn send(&self, req: reqwest::RequestBuilder) -> Result<reqwest::Response> {
        match req.send().await {
            Ok(r) => {
                self.report(Reach::Answered);
                Ok(r)
            }
            Err(e) => {
                if e.is_connect() {
                    self.report(Reach::Unreachable);
                } else if e.is_timeout() {
                    self.report(Reach::TimedOut);
                }
                Err(e.into())
            }
        }
    }

    fn language(&self) -> String {
        self.hl.read().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// A call that acts on the account (like, save, playlist change), the way its sign-in
    /// is taken.
    pub(crate) async fn call_account(&self, endpoint: &str, body: Value) -> Result<Value> {
        if self.is_google() {
            self.call_tv(endpoint, body).await
        } else {
            self.call(endpoint, body).await
        }
    }

    /// POST `/youtubei/v1/{endpoint}` with the web client's context merged into `body`.
    pub async fn call(&self, endpoint: &str, body: Value) -> Result<Value> {
        self.call_as(&WEB_REMIX, endpoint, body).await
    }

    /// As [`Self::call`] for another client identity. Only a signed-in client carries the
    /// account and may change the cookie jar with the answer.
    pub async fn call_as(
        &self,
        client: &ClientInfo,
        endpoint: &str,
        mut body: Value,
    ) -> Result<Value> {
        body["context"] = client_context(client, &self.language(), &self.gl);
        let generation = self.generation();
        let cookies = self.cookies();
        let mut req = self
            .http
            .post(format!(
                "{}/youtubei/v1/{endpoint}?prettyPrint=false",
                self.web_base
            ))
            .json(&body);
        for (name, value) in request_headers(client, cookies.as_deref(), unix_now()) {
            req = req.header(name, value);
        }
        let resp = self.send(req).await?;
        let set_cookies = set_cookie_headers(&resp);
        let answer = read_answer(endpoint, resp).await?;
        if client.signed_in {
            self.absorb_answer(generation, &set_cookies, &answer);
        }
        Ok(answer)
    }

    /// `endpoint` as the web client with no account, whatever the sign-in; `None` for an entity
    /// YouTube says it does not have (a JSON 404 `NOT_FOUND`): an answer about what was asked,
    /// not a failure of the request.
    pub(crate) async fn call_guest(
        &self,
        endpoint: &str,
        mut body: Value,
    ) -> Result<Option<Value>> {
        body["context"] = client_context(&WEB_REMIX, &self.language(), &self.gl);
        let mut req = self
            .http
            .post(format!(
                "{}/youtubei/v1/{endpoint}?prettyPrint=false",
                self.web_base
            ))
            .json(&body);
        for (name, value) in request_headers(&WEB_REMIX, None, unix_now()) {
            req = req.header(name, value);
        }
        let resp = self.send(req).await?;
        if resp.status().as_u16() == 404 {
            let body = read_limited(resp, MAX_ERROR_BYTES)
                .await
                .unwrap_or_default();
            let body: Value = serde_json::from_slice(&body).unwrap_or_default();
            if body.pointer("/error/status").and_then(Value::as_str) == Some("NOT_FOUND") {
                return Ok(None);
            }
            // Not the service's own «no such thing»: the endpoint itself is gone.
            return Err(YtError::Network(format!("{endpoint}: 404 Not Found")));
        }
        read_answer(endpoint, resp).await.map(Some)
    }

    pub async fn browse(&self, browse_id: &str) -> Result<Value> {
        self.call("browse", json!({ "browseId": browse_id })).await
    }

    pub async fn browse_params(&self, browse_id: &str, params: &str) -> Result<Value> {
        self.call("browse", json!({ "browseId": browse_id, "params": params }))
            .await
    }

    pub async fn browse_continuation(&self, token: &str) -> Result<Value> {
        self.call("browse", json!({ "continuation": token })).await
    }

    /// A page of the account: the web client's with cookies, the TV's with a Google session.
    /// Fails with `Auth` if YouTube served it as to a guest: the sign-in is dead.
    pub async fn browse_signed_in(&self, browse_id: &str) -> Result<Value> {
        let page = self
            .call_account("browse", json!({ "browseId": browse_id }))
            .await?;
        if logged_in(&page) == Some(false) {
            return Err(YtError::Auth);
        }
        Ok(page)
    }

    /// Whether the account still lets Mixtape in: `Auth` when it does not.
    pub async fn check_session(&self) -> Result<()> {
        self.browse_signed_in("VLLM").await.map(drop)
    }
}

pub(crate) fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// An InnerTube answer as JSON, or what its status says went wrong.
async fn read_answer(endpoint: &str, resp: reqwest::Response) -> Result<Value> {
    let status = resp.status();
    match status.as_u16() {
        200..=299 => {}
        401 | 403 => return Err(YtError::Auth),
        429 => return Err(YtError::RateLimited),
        _ => {
            let msg = read_limited(resp, MAX_ERROR_BYTES)
                .await
                .unwrap_or_default();
            let msg = serde_json::from_slice::<Value>(&msg)
                .ok()
                .and_then(|v| {
                    v.pointer("/error/message")
                        .and_then(Value::as_str)
                        .map(str::to_owned)
                })
                .unwrap_or_else(|| status.to_string());
            return Err(YtError::Network(format!("{endpoint}: {msg}")));
        }
    }
    let body = read_limited(resp, MAX_JSON_BYTES)
        .await
        .map_err(|e| match e {
            BodyError::Http(e) => YtError::from(e),
            e @ BodyError::TooLarge(_) => YtError::Parse(format!("{endpoint}: {e}")),
        })?;
    serde_json::from_slice(&body).map_err(|e| YtError::Parse(format!("{endpoint}: {e}")))
}

/// Largest JSON answer read into memory: a long library page is a few megabytes.
pub const MAX_JSON_BYTES: usize = 20 * 1024 * 1024;
/// Largest image read into memory.
pub const MAX_IMAGE_BYTES: usize = 10 * 1024 * 1024;
/// Largest error page read for its message.
const MAX_ERROR_BYTES: usize = 256 * 1024;

#[derive(Debug, thiserror::Error)]
pub enum BodyError {
    #[error(transparent)]
    Http(#[from] reqwest::Error),
    #[error("response is larger than {0} bytes")]
    TooLarge(usize),
}

/// The response body, refused as soon as it grows past `max` bytes (or announces more), so
/// a broken or hostile server cannot make the app hold an unbounded answer in memory.
pub async fn read_limited(
    mut resp: reqwest::Response,
    max: usize,
) -> std::result::Result<Vec<u8>, BodyError> {
    if resp.content_length().is_some_and(|n| n > max as u64) {
        return Err(BodyError::TooLarge(max));
    }
    let mut body = Vec::new();
    while let Some(chunk) = resp.chunk().await? {
        if body.len() + chunk.len() > max {
            return Err(BodyError::TooLarge(max));
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

fn set_cookie_headers(resp: &reqwest::Response) -> Vec<String> {
    resp.headers()
        .get_all(reqwest::header::SET_COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok().map(str::to_owned))
        .collect()
}

/// `responseContext.serviceTrackingParams[*].params[logged_in]`.
pub fn logged_in(resp: &Value) -> Option<bool> {
    find_all(resp, "serviceTrackingParams")
        .into_iter()
        .find_map(|services| {
            services.as_array()?.iter().find_map(|s| {
                s.get("params")?.as_array()?.iter().find_map(|p| {
                    (p.get("key")?.as_str()? == "logged_in")
                        .then(|| p.get("value").and_then(Value::as_str) == Some("1"))
                })
            })
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    const JAR: &str = ".youtube.com\tTRUE\t/\tFALSE\t0\tSAPISID\tkey\n\
        .youtube.com\tTRUE\t/\tTRUE\t0\tSIDCC\told\n";

    fn client() -> InnerTube {
        let yt = InnerTube::new("ru", "RU").unwrap();
        yt.set_cookies(Some(Cookies::parse(JAR).unwrap()));
        yt
    }

    fn page(flag: &str) -> Value {
        json!({"responseContext": {"serviceTrackingParams": [
            {"service": "GFEEDBACK", "params": [{"key": "logged_in", "value": flag}]}]}})
    }

    fn sidcc(yt: &InnerTube) -> bool {
        yt.cookies().unwrap().header().contains("SIDCC=new")
    }

    const ROTATED: &str = "SIDCC=new; Domain=.youtube.com";

    #[test]
    fn a_signed_in_answer_updates_the_jar_once() {
        let yt = client();
        assert!(!yt.take_changed(), "a jar we were given is not a change");
        yt.absorb_answer(yt.generation(), &[ROTATED.to_owned()], &page("1"));
        assert!(sidcc(&yt));
        assert!(yt.take_changed());
        assert!(!yt.take_changed());
    }

    #[test]
    fn a_guest_answer_does_not_touch_the_jar() {
        let yt = client();
        yt.absorb_answer(yt.generation(), &[ROTATED.to_owned()], &page("0"));
        assert!(!sidcc(&yt));
        assert!(!yt.take_changed());
    }

    #[test]
    fn an_answer_to_a_replaced_jar_is_dropped() {
        let yt = client();
        let sent_with = yt.generation();
        yt.set_cookies(Some(Cookies::parse(JAR).unwrap()));
        yt.absorb_answer(sent_with, &[ROTATED.to_owned()], &page("1"));
        assert!(!sidcc(&yt));
        assert!(!yt.take_changed());
    }

    #[test]
    fn an_answer_after_sign_out_brings_nothing_back() {
        let yt = client();
        let sent_with = yt.generation();
        yt.set_cookies(None);
        yt.absorb_answer(sent_with, &[ROTATED.to_owned()], &page("1"));
        assert!(yt.cookies().is_none());
    }

    #[test]
    fn reads_logged_in_flag() {
        let page = json!({"responseContext": {"serviceTrackingParams": [
            {"service": "GFEEDBACK", "params": [{"key": "logged_in", "value": "1"}]}]}});
        assert_eq!(logged_in(&page), Some(true));
        let guest = json!({"responseContext": {"serviceTrackingParams": [
            {"service": "GFEEDBACK", "params": [{"key": "logged_in", "value": "0"}]}]}});
        assert_eq!(logged_in(&guest), Some(false));
    }

    fn names(headers: &[(&'static str, String)]) -> Vec<&'static str> {
        headers.iter().map(|(n, _)| *n).collect()
    }

    fn header<'a>(headers: &'a [(&'static str, String)], name: &str) -> Option<&'a str> {
        headers
            .iter()
            .find(|(n, _)| *n == name)
            .map(|(_, v)| v.as_str())
    }

    #[test]
    fn the_web_context_is_what_the_client_always_sent() {
        assert_eq!(
            client_context(&WEB_REMIX, "ru", "RU"),
            json!({
                "client": { "clientName": "WEB_REMIX", "clientVersion": CLIENT_VERSION, "hl": "ru", "gl": "RU" },
                "user": {}
            })
        );
    }

    #[test]
    fn the_android_context_names_the_app_and_the_device() {
        let ctx = client_context(&ANDROID_MUSIC, "uk", "UA");
        let client = &ctx["client"];
        assert_eq!(client["clientName"], "ANDROID_MUSIC");
        assert_eq!(client["clientVersion"], "7.27.52");
        assert_eq!(client["hl"], "uk");
        assert_eq!(client["gl"], "UA");
        assert_eq!(client["androidSdkVersion"], 34);
        assert_eq!(client["osName"], "Android");
        assert_eq!(client["osVersion"], "14");
        assert_eq!(ctx["user"], json!({}));
    }

    #[test]
    fn web_headers_are_what_the_client_always_sent() {
        let jar = Cookies::parse(JAR).unwrap();
        let guest = request_headers(&WEB_REMIX, None, 1_700_000_000);
        assert_eq!(
            names(&guest),
            [
                "Origin",
                "X-Origin",
                "Referer",
                "X-Goog-AuthUser",
                "X-Youtube-Client-Name",
                "X-Youtube-Client-Version"
            ]
        );
        assert_eq!(header(&guest, "Origin"), Some(ORIGIN));
        assert_eq!(header(&guest, "X-Origin"), Some(ORIGIN));
        assert_eq!(
            header(&guest, "Referer"),
            Some("https://music.youtube.com/")
        );
        assert_eq!(header(&guest, "X-Goog-AuthUser"), Some("0"));
        assert_eq!(header(&guest, "X-Youtube-Client-Name"), Some("67"));
        assert_eq!(
            header(&guest, "X-Youtube-Client-Version"),
            Some(CLIENT_VERSION)
        );
        let signed = request_headers(&WEB_REMIX, Some(&jar), 1_700_000_000);
        assert_eq!(
            names(&signed)[..6],
            names(&guest)[..],
            "the cookies only add to the guest headers"
        );
        assert_eq!(header(&signed, "Cookie"), Some(jar.header().as_str()));
        assert_eq!(
            header(&signed, "Authorization"),
            Some(jar.authorization(1_700_000_000).unwrap().as_str())
        );
        assert_eq!(names(&signed).len(), 8);
    }

    #[test]
    fn the_android_client_never_carries_the_account() {
        let jar = Cookies::parse(JAR).unwrap();
        for cookies in [None, Some(&jar)] {
            let headers = request_headers(&ANDROID_MUSIC, cookies, 1_700_000_000);
            assert_eq!(
                names(&headers),
                [
                    "User-Agent",
                    "X-Youtube-Client-Name",
                    "X-Youtube-Client-Version"
                ],
                "cookies {}",
                cookies.is_some()
            );
            assert_eq!(header(&headers, "X-Youtube-Client-Name"), Some("21"));
            assert_eq!(
                header(&headers, "X-Youtube-Client-Version"),
                Some("7.27.52")
            );
            assert!(
                header(&headers, "User-Agent")
                    .unwrap()
                    .starts_with("com.google.android.apps.youtube.music/7.27.52 ")
            );
        }
    }

    use crate::test_server::{Server, serve};
    use std::sync::atomic::AtomicUsize;

    fn session(access: &str, lives: u64) -> GoogleSession {
        GoogleSession {
            refresh: "refresh-1".into(),
            access: access.into(),
            expires_at: unix_now() + lives,
        }
    }

    /// A client signed in by Google whose requests all go to `server`.
    fn google_client(server: &Server, session: GoogleSession) -> InnerTube {
        let mut yt = InnerTube::new("en", "US").unwrap();
        yt.set_hosts(&server.base);
        yt.set_google_app(GoogleApp::new("id", "secret").with_base(&server.base));
        yt.set_google(Some(session));
        yt
    }

    /// Answers the token endpoint with the access token `new`, everything else with a page.
    fn token_and_page(path: &str) -> (u16, String) {
        if path == "/token" {
            (200, r#"{"access_token":"new","expires_in":3600}"#.into())
        } else {
            (200, r#"{"ok":true}"#.into())
        }
    }

    fn paths(server: &Server) -> Vec<String> {
        server
            .seen()
            .iter()
            .map(|s| s.path.split('?').next().unwrap().to_owned())
            .collect()
    }

    #[test]
    fn a_google_session_is_an_account_without_cookies() {
        let yt = client();
        let before = yt.generation();
        yt.set_google(Some(session("a", 3600)));
        assert!(yt.generation() > before);
        assert!(yt.is_authenticated() && yt.is_google());
        assert!(yt.cookies().is_none());
        assert!(
            !yt.take_changed(),
            "a session we were given is not a change"
        );
        assert!(!format!("{:?}", yt.credentials()).contains("refresh-1"));

        let held = yt.credentials();
        yt.set_cookies(Some(Cookies::parse(JAR).unwrap()));
        assert!(!yt.is_google() && yt.google().is_none());
        yt.set_credentials(held);
        assert!(yt.is_google(), "a refused sign-in puts the old one back");
        yt.set_google(None);
        assert!(!yt.is_authenticated());
    }

    #[test]
    fn an_answer_to_the_web_client_never_touches_a_google_session() {
        let yt = client();
        yt.set_google(Some(session("a", 3600)));
        yt.absorb_answer(yt.generation(), &[ROTATED.to_owned()], &page("1"));
        assert!(yt.is_google());
        assert!(!yt.take_changed());
    }

    #[tokio::test]
    async fn the_web_client_is_a_guest_and_the_tv_client_carries_the_token() {
        let server = serve(|r| token_and_page(&r.path)).await;
        let yt = google_client(&server, session("live", 3600));
        yt.browse("FEmusic_home").await.unwrap();
        yt.call_tv("like/like", json!({"a": 1})).await.unwrap();
        yt.rotate().await.unwrap();
        let seen = server.seen();
        assert_eq!(seen.len(), 2, "no rotation and no refresh: {seen:?}");
        assert_eq!(seen[0].header("authorization"), None);
        assert_eq!(seen[0].header("cookie"), None);
        assert_eq!(seen[1].header("authorization"), Some("Bearer live"));
        assert_eq!(seen[1].header("x-youtube-client-name"), Some("7"));
        assert_eq!(seen[1].path, "/youtubei/v1/like/like?prettyPrint=false");
        assert_eq!(seen[1].json()["context"]["client"]["clientName"], "TVHTML5");
        assert_eq!(seen[1].json()["context"]["client"]["hl"], "en");
        assert_eq!(seen[1].json()["a"], 1);
        assert!(!yt.take_changed());
    }

    #[tokio::test]
    async fn a_token_near_its_end_is_renewed_first_and_once_for_all_callers() {
        let server = serve(|r| token_and_page(&r.path)).await;
        let yt = google_client(&server, session("old", REFRESH_AHEAD_SECS - 1));
        let (a, b, c) = tokio::join!(
            yt.call_tv("browse", json!({})),
            yt.call_tv("browse", json!({})),
            yt.call_tv("browse", json!({})),
        );
        assert!(a.is_ok() && b.is_ok() && c.is_ok());
        assert_eq!(paths(&server).iter().filter(|p| *p == "/token").count(), 1);
        for r in server.seen().iter().filter(|r| r.path != "/token") {
            assert_eq!(r.header("authorization"), Some("Bearer new"));
        }
        assert_eq!(yt.google().unwrap().access, "new");
        assert_eq!(yt.google().unwrap().refresh, "refresh-1");
        assert!(yt.take_changed(), "the app stores the renewed session");
        assert!(!yt.take_changed());
    }

    #[tokio::test]
    async fn a_refused_token_is_renewed_once_and_the_request_repeated() {
        let server = serve(|r| {
            if r.path == "/token" {
                (200, r#"{"access_token":"new","expires_in":3600}"#.into())
            } else if r.header("authorization") == Some("Bearer new") {
                (200, r#"{"ok":true}"#.into())
            } else {
                (401, "{}".into())
            }
        })
        .await;
        let yt = google_client(&server, session("old", 3600));
        assert_eq!(yt.call_tv("browse", json!({})).await.unwrap()["ok"], true);
        assert_eq!(
            paths(&server),
            ["/youtubei/v1/browse", "/token", "/youtubei/v1/browse"]
        );
    }

    #[tokio::test]
    async fn a_second_refusal_is_a_lost_sign_in() {
        let server = serve(|r| {
            if r.path == "/token" {
                (200, r#"{"access_token":"new","expires_in":3600}"#.into())
            } else {
                (401, "{}".into())
            }
        })
        .await;
        let yt = google_client(&server, session("old", 3600));
        let got = yt.call_tv("browse", json!({})).await;
        assert!(matches!(got, Err(YtError::Auth)), "{got:?}");
        assert_eq!(server.seen().len(), 3, "one renewal, one repeat");
    }

    #[tokio::test]
    async fn an_ended_sign_in_is_auth_and_an_unreachable_google_is_not() {
        let server = serve(|_| (400, r#"{"error":"invalid_grant"}"#.into())).await;
        let yt = google_client(&server, session("old", 100));
        let got = yt.check_session().await;
        assert!(
            matches!(got, Err(YtError::Auth)),
            "even with time left on the token: {got:?}"
        );

        let server = serve(|r| {
            if r.path == "/token" {
                (503, String::new())
            } else {
                (200, r#"{"ok":true}"#.into())
            }
        })
        .await;
        let yt = google_client(&server, session("old", 100));
        yt.call_tv("browse", json!({})).await.unwrap();
        assert_eq!(
            server.seen().last().unwrap().header("authorization"),
            Some("Bearer old"),
            "a token with time left still serves"
        );

        let yt = google_client(&server, session("old", 0));
        let got = yt.call_tv("browse", json!({})).await;
        assert!(matches!(got, Err(YtError::Network(_))), "{got:?}");
        assert!(yt.is_google(), "still signed in");
    }

    #[tokio::test]
    async fn without_the_key_a_spent_token_cannot_be_renewed() {
        let server = serve(|r| token_and_page(&r.path)).await;
        let mut yt = InnerTube::new("en", "US").unwrap();
        yt.set_hosts(&server.base);
        yt.set_google(Some(session("old", 0)));
        let got = yt.call_tv("browse", json!({})).await;
        assert!(matches!(got, Err(YtError::Auth)), "{got:?}");
        assert!(server.seen().is_empty());
    }

    /// Runs one TV call whose sign-in is changed by `meanwhile` while Google renews the token.
    async fn refreshed_after(meanwhile: fn(&InnerTube)) -> (Arc<InnerTube>, Result<Value>) {
        let slot: Arc<OnceLock<Arc<InnerTube>>> = Arc::new(OnceLock::new());
        let held = slot.clone();
        let calls = AtomicUsize::new(0);
        let server = serve(move |r| {
            if r.path == "/token" && calls.fetch_add(1, Ordering::SeqCst) == 0 {
                meanwhile(held.get().unwrap());
            }
            token_and_page(&r.path)
        })
        .await;
        let yt = Arc::new(google_client(&server, session("old", 0)));
        slot.set(yt.clone()).ok().unwrap();
        let got = yt.call_tv("browse", json!({})).await;
        assert_eq!(
            paths(&server),
            ["/token"],
            "nothing sent for the old account"
        );
        (yt, got)
    }

    #[tokio::test]
    async fn a_refresh_finishing_after_sign_out_brings_nothing_back() {
        let (yt, got) = refreshed_after(|yt| yt.set_google(None)).await;
        assert!(matches!(got, Err(YtError::Auth)), "{got:?}");
        assert!(!yt.is_authenticated());
        assert!(!yt.take_changed());
    }

    #[tokio::test]
    async fn a_refresh_finishing_after_a_new_sign_in_does_not_overwrite_it() {
        let (yt, got) =
            refreshed_after(|yt| yt.set_google(Some(session("another account", 3600)))).await;
        assert!(matches!(got, Err(YtError::Auth)), "{got:?}");
        assert_eq!(yt.google().unwrap().access, "another account");
        assert!(!yt.take_changed());
    }

    #[tokio::test]
    async fn a_guest_page_is_a_lost_sign_in_only_where_the_account_was_asked() {
        let guest = page("0").to_string();
        let server = serve(move |_| (200, guest.clone())).await;
        let yt = google_client(&server, session("live", 3600));
        yt.browse("MPREb_x").await.unwrap();
        assert_eq!(server.seen()[0].header("authorization"), None);
        let got = yt.browse_signed_in("VLLM").await;
        assert!(matches!(got, Err(YtError::Auth)), "{got:?}");
        assert_eq!(
            server.seen()[1].header("authorization"),
            Some("Bearer live")
        );
    }

    #[test]
    fn only_the_web_client_is_signed_in() {
        const { assert!(!TVHTML5.signed_in) };
        const { assert!(WEB_REMIX.signed_in) };
        const { assert!(!ANDROID_MUSIC.signed_in) };
        assert!(WEB_REMIX.user_agent.is_none());
    }
}
