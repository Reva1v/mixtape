//! Google's sign-in for a device without a keyboard (RFC 8628): the person allows access in
//! their normal browser while Mixtape asks for the answer, so it never sees a password. Gives
//! an access token for an hour and a refresh token that lasts until the access is withdrawn.
//! Nothing secret here is printed: not by `Debug`, not in errors.

use crate::innertube::{Reach, read_limited, unix_now};
use crate::{Result, YtError};
use mixtape_core::tr;
use serde_json::{Value, json};

const BASE: &str = "https://oauth2.googleapis.com";
const SCOPE: &str = "https://www.googleapis.com/auth/youtube";
const DEVICE_GRANT: &str = "urn:ietf:params:oauth:grant-type:device_code";
/// The first line of a saved session, so that it is never taken for a cookie jar.
const MAGIC: &str = "mixtape-google-1";
/// What `slow_down` adds to the time between two polls (RFC 8628, 3.5).
const SLOW_DOWN_SECS: u64 = 5;
const MAX_ANSWER_BYTES: usize = 64 * 1024;

/// Mixtape's key at Google (an OAuth client of the «TVs and Limited Input devices» type).
#[derive(Clone)]
pub struct GoogleApp {
    pub id: String,
    pub secret: String,
    base: String,
}

impl GoogleApp {
    pub fn new(id: impl Into<String>, secret: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            secret: secret.into(),
            base: BASE.to_owned(),
        }
    }

    /// The token endpoints somewhere else: a local server in tests.
    pub fn with_base(mut self, base: &str) -> Self {
        self.base = base.to_owned();
        self
    }
}

impl std::fmt::Debug for GoogleApp {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GoogleApp").finish_non_exhaustive()
    }
}

/// One attempt to sign in: what the person is shown and what Mixtape asks with.
#[derive(Clone)]
pub struct DeviceCode {
    /// The short code to compare or type in the browser.
    pub user_code: String,
    /// Google's page for the code.
    pub url: String,
    /// The page with the code already in it; [`Self::url`] when Google gives no such address.
    pub url_complete: String,
    /// Seconds to wait between two polls; grows when Google asks to slow down.
    pub interval: u64,
    /// Unix seconds after which the code is no good.
    pub expires_at: u64,
    device_code: String,
}

impl std::fmt::Debug for DeviceCode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DeviceCode")
            .field("interval", &self.interval)
            .field("expires_at", &self.expires_at)
            .finish_non_exhaustive()
    }
}

/// A signed-in account: the refresh token and the access token in hand.
#[derive(Clone, PartialEq, Eq)]
pub struct GoogleSession {
    pub refresh: String,
    pub access: String,
    /// Unix seconds when [`Self::access`] ends.
    pub expires_at: u64,
}

impl std::fmt::Debug for GoogleSession {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GoogleSession")
            .field("expires_at", &self.expires_at)
            .finish_non_exhaustive()
    }
}

impl GoogleSession {
    /// The text to seal and store.
    pub fn to_sealed(&self) -> String {
        let body = json!({ "refresh": self.refresh, "access": self.access, "expires_at": self.expires_at });
        format!("{MAGIC}\n{body}\n")
    }

    /// The session of a text made by [`Self::to_sealed`]; `None` for anything else, a cookie
    /// jar included.
    pub fn from_sealed(text: &str) -> Option<Self> {
        let (first, rest) = text.trim_start_matches('\u{feff}').split_once('\n')?;
        if first.trim_end() != MAGIC {
            return None;
        }
        let v: Value = serde_json::from_str(rest).ok()?;
        let field = |k: &str| v.get(k).and_then(Value::as_str).map(str::to_owned);
        Some(Self {
            refresh: field("refresh").filter(|s| !s.is_empty())?,
            access: field("access")?,
            expires_at: v.get("expires_at")?.as_u64()?,
        })
    }
}

/// What Google said about a code being waited for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Poll {
    /// The person has not answered yet.
    Pending,
    /// Asked too often; [`DeviceCode::interval`] is already longer.
    SlowDown,
    /// The person refused access.
    Refused,
    /// The code's time ran out.
    Expired,
    Done(GoogleSession),
}

/// Asks for a new code.
pub async fn start(http: &reqwest::Client, app: &GoogleApp) -> Result<DeviceCode> {
    let form = [("client_id", app.id.as_str()), ("scope", SCOPE)];
    let (status, body) = post(http, app, "device/code", &form, &|_| {}).await?;
    if !ok(status) {
        return Err(failure(status, &body));
    }
    let field = |k: &str| {
        body.get(k)
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
    };
    let incomplete = || YtError::Parse("google: answer without a code".into());
    let url = field("verification_url")
        .or_else(|| field("verification_uri"))
        .ok_or_else(incomplete)?;
    Ok(DeviceCode {
        user_code: field("user_code").ok_or_else(incomplete)?,
        url_complete: field("verification_url_complete")
            .or_else(|| field("verification_uri_complete"))
            .unwrap_or_else(|| url.clone()),
        url,
        interval: body.get("interval").and_then(Value::as_u64).unwrap_or(5),
        expires_at: unix_now()
            + body
                .get("expires_in")
                .and_then(Value::as_u64)
                .unwrap_or(1800),
        device_code: field("device_code").ok_or_else(incomplete)?,
    })
}

/// Asks once whether the person has answered. A code past its time is [`Poll::Expired`]
/// without asking, so a caller that waits out a lost network still ends.
pub async fn poll(http: &reqwest::Client, app: &GoogleApp, code: &mut DeviceCode) -> Result<Poll> {
    if unix_now() >= code.expires_at {
        return Ok(Poll::Expired);
    }
    let form = [
        ("client_id", app.id.as_str()),
        ("client_secret", app.secret.as_str()),
        ("device_code", code.device_code.as_str()),
        ("grant_type", DEVICE_GRANT),
    ];
    let (status, body) = post(http, app, "token", &form, &|_| {}).await?;
    if ok(status) {
        return session(&body, None).map(Poll::Done);
    }
    Ok(match error_code(&body) {
        Some("authorization_pending") => Poll::Pending,
        Some("slow_down") => {
            code.interval += SLOW_DOWN_SECS;
            Poll::SlowDown
        }
        Some("access_denied") => Poll::Refused,
        Some("expired_token" | "invalid_grant") => Poll::Expired,
        _ => return Err(failure(status, &body)),
    })
}

/// A new access token. `Auth` when Google has ended the sign-in (`invalid_grant`); no network
/// and Google being unwell are not.
pub async fn refresh(
    http: &reqwest::Client,
    app: &GoogleApp,
    old: &GoogleSession,
) -> Result<GoogleSession> {
    refresh_reported(http, app, old, &|_| {}).await
}

/// [`refresh`] that also says what the request learned about the network.
pub(crate) async fn refresh_reported(
    http: &reqwest::Client,
    app: &GoogleApp,
    old: &GoogleSession,
    on_reach: &(dyn Fn(Reach) + Send + Sync),
) -> Result<GoogleSession> {
    let form = [
        ("client_id", app.id.as_str()),
        ("client_secret", app.secret.as_str()),
        ("refresh_token", old.refresh.as_str()),
        ("grant_type", "refresh_token"),
    ];
    let (status, body) = post(http, app, "token", &form, on_reach).await?;
    if ok(status) {
        return session(&body, Some(&old.refresh));
    }
    Err(match error_code(&body) {
        Some("invalid_grant") => YtError::Auth,
        _ => failure(status, &body),
    })
}

/// Withdraws Mixtape's access at Google. An access already withdrawn counts as done.
pub async fn revoke(
    http: &reqwest::Client,
    app: &GoogleApp,
    session: &GoogleSession,
) -> Result<()> {
    let form = [("token", session.refresh.as_str())];
    let (status, body) = post(http, app, "revoke", &form, &|_| {}).await?;
    if ok(status) || error_code(&body) == Some("invalid_token") {
        return Ok(());
    }
    Err(failure(status, &body))
}

/// A form POST to a token endpoint: the status and the JSON body (`Null` when it is none).
/// The secrets go in the body only, so an error that names the address gives nothing away.
async fn post(
    http: &reqwest::Client,
    app: &GoogleApp,
    path: &str,
    form: &[(&str, &str)],
    on_reach: &(dyn Fn(Reach) + Send + Sync),
) -> Result<(u16, Value)> {
    let sent = http
        .post(format!("{}/{path}", app.base))
        .header("Content-Type", "application/x-www-form-urlencoded")
        .body(encode(form))
        .send()
        .await;
    let resp = match sent {
        Ok(r) => {
            on_reach(Reach::Answered);
            r
        }
        Err(e) => {
            if e.is_connect() {
                on_reach(Reach::Unreachable);
            } else if e.is_timeout() {
                on_reach(Reach::TimedOut);
            }
            return Err(e.into());
        }
    };
    let status = resp.status().as_u16();
    let body = read_limited(resp, MAX_ANSWER_BYTES)
        .await
        .map_err(|e| YtError::Network(e.to_string()))?;
    Ok((status, serde_json::from_slice(&body).unwrap_or(Value::Null)))
}

fn encode(form: &[(&str, &str)]) -> String {
    let mut url = reqwest::Url::parse("http://form.invalid/").expect("a constant address");
    url.query_pairs_mut().extend_pairs(form);
    url.query().unwrap_or_default().to_owned()
}

fn ok(status: u16) -> bool {
    (200..300).contains(&status)
}

fn error_code(body: &Value) -> Option<&str> {
    body.get("error").and_then(Value::as_str)
}

/// An error answer that is none of the expected ones. Only Google's error word is repeated,
/// and only when it looks like one, never the rest of the answer.
fn failure(status: u16, body: &Value) -> YtError {
    match status {
        429 => YtError::RateLimited,
        500.. => YtError::Network(format!("google: HTTP {status}")),
        _ => {
            let word = error_code(body)
                .filter(|w| w.len() <= 40 && w.bytes().all(|b| b.is_ascii_lowercase() || b == b'_'))
                .map_or_else(|| format!("HTTP {status}"), str::to_owned);
            YtError::Unavailable(format!(
                "{}: {word}",
                tr(
                    "Google didn't allow the sign-in",
                    "Google не дозволив вхід",
                    "Google не разрешил вход",
                )
            ))
        }
    }
}

/// The session of a token answer; a refresh keeps the refresh token it was made with.
fn session(body: &Value, refresh: Option<&str>) -> Result<GoogleSession> {
    let field = |k: &str| {
        body.get(k)
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
    };
    let incomplete = || YtError::Parse("google: answer without a token".into());
    Ok(GoogleSession {
        access: field("access_token").ok_or_else(incomplete)?.to_owned(),
        refresh: field("refresh_token")
            .or(refresh)
            .ok_or_else(incomplete)?
            .to_owned(),
        expires_at: unix_now()
            + body
                .get("expires_in")
                .and_then(Value::as_u64)
                .unwrap_or(3600),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::auth::Cookies;
    use crate::test_server::{Server, serve};
    use mixtape_core::AppError;

    fn client() -> reqwest::Client {
        reqwest::Client::new()
    }

    fn app(server: &Server) -> GoogleApp {
        GoogleApp::new("made-up id", "SECRET&=1").with_base(&server.base)
    }

    fn old() -> GoogleSession {
        GoogleSession {
            refresh: "REFRESH-TOKEN".into(),
            access: "ACCESS-TOKEN".into(),
            expires_at: 0,
        }
    }

    fn code() -> DeviceCode {
        DeviceCode {
            user_code: "USER-CODE".into(),
            url: "https://example.com/device".into(),
            url_complete: "https://example.com/device?user_code=USER-CODE".into(),
            interval: 5,
            expires_at: unix_now() + 600,
            device_code: "DEVICE-CODE".into(),
        }
    }

    const SECRETS: [&str; 5] = [
        "REFRESH-TOKEN",
        "ACCESS-TOKEN",
        "USER-CODE",
        "DEVICE-CODE",
        "SECRET",
    ];

    fn clean(text: &str) {
        for s in SECRETS {
            assert!(!text.contains(s), "{s} in {text}");
        }
    }

    #[tokio::test]
    async fn start_reads_the_code_and_sends_the_scope() {
        let server = serve(|_| {
            (
                200,
                r#"{"device_code":"DEVICE-CODE","user_code":"ABCD-EFGH","expires_in":900,"interval":7,
                    "verification_url":"https://example.com/device"}"#
                    .into(),
            )
        })
        .await;
        let before = unix_now();
        let c = start(&client(), &app(&server)).await.unwrap();
        assert_eq!(c.user_code, "ABCD-EFGH");
        assert_eq!(c.url, "https://example.com/device");
        assert_eq!(c.url_complete, c.url, "none given: the plain page");
        assert_eq!(c.interval, 7);
        assert!(c.expires_at >= before + 900);
        let seen = server.seen();
        assert_eq!(seen[0].path, "/device/code");
        assert_eq!(seen[0].form("client_id").as_deref(), Some("made-up id"));
        assert_eq!(seen[0].form("scope").as_deref(), Some(SCOPE));
        assert_eq!(seen[0].form("client_secret"), None);
    }

    #[tokio::test]
    async fn start_takes_the_complete_address_and_refuses_an_empty_answer() {
        let server = serve(|r| {
            if r.form("client_id").as_deref() == Some("made-up id") {
                (200, r#"{"device_code":"d","user_code":"u","verification_uri":"a","verification_uri_complete":"b"}"#.into())
            } else {
                (200, "{}".into())
            }
        })
        .await;
        let c = start(&client(), &app(&server)).await.unwrap();
        assert_eq!((c.url.as_str(), c.url_complete.as_str()), ("a", "b"));
        assert_eq!(c.interval, 5);
        let other = GoogleApp::new("other", "s").with_base(&server.base);
        assert!(matches!(
            start(&client(), &other).await,
            Err(YtError::Parse(_))
        ));
    }

    #[tokio::test]
    async fn poll_maps_every_answer() {
        for (status, error, expected) in [
            (428, "authorization_pending", Poll::Pending),
            (403, "access_denied", Poll::Refused),
            (400, "expired_token", Poll::Expired),
            (400, "invalid_grant", Poll::Expired),
        ] {
            let body = format!(r#"{{"error":"{error}"}}"#);
            let server = serve(move |_| (status, body.clone())).await;
            let got = poll(&client(), &app(&server), &mut code()).await.unwrap();
            assert_eq!(got, expected, "{error}");
        }
    }

    #[tokio::test]
    async fn slow_down_adds_five_seconds_each_time() {
        let server = serve(|_| (403, r#"{"error":"slow_down"}"#.into())).await;
        let mut c = code();
        for interval in [10, 15] {
            let got = poll(&client(), &app(&server), &mut c).await.unwrap();
            assert_eq!(got, Poll::SlowDown);
            assert_eq!(c.interval, interval);
        }
    }

    #[tokio::test]
    async fn poll_that_was_allowed_gives_the_session() {
        let server = serve(|_| {
            (
                200,
                r#"{"access_token":"a1","refresh_token":"r1","expires_in":3599}"#.into(),
            )
        })
        .await;
        let before = unix_now();
        let got = poll(&client(), &app(&server), &mut code()).await.unwrap();
        let Poll::Done(s) = got else {
            panic!("{got:?}")
        };
        assert_eq!((s.access.as_str(), s.refresh.as_str()), ("a1", "r1"));
        assert!(s.expires_at >= before + 3599);
        let seen = server.seen();
        assert_eq!(seen[0].path, "/token");
        assert_eq!(seen[0].form("device_code").as_deref(), Some("DEVICE-CODE"));
        assert_eq!(seen[0].form("client_secret").as_deref(), Some("SECRET&=1"));
        assert_eq!(seen[0].form("grant_type").as_deref(), Some(DEVICE_GRANT));
    }

    #[tokio::test]
    async fn a_code_past_its_time_is_expired_without_asking() {
        let server = serve(|_| (500, String::new())).await;
        let mut c = code();
        c.expires_at = unix_now();
        assert_eq!(
            poll(&client(), &app(&server), &mut c).await.unwrap(),
            Poll::Expired
        );
        assert!(server.seen().is_empty());
    }

    #[tokio::test]
    async fn refresh_keeps_the_refresh_token_unless_a_new_one_comes() {
        let server = serve(|_| (200, r#"{"access_token":"a2","expires_in":3600}"#.into())).await;
        let s = refresh(&client(), &app(&server), &old()).await.unwrap();
        assert_eq!(
            (s.access.as_str(), s.refresh.as_str()),
            ("a2", "REFRESH-TOKEN")
        );
        assert_eq!(
            server.seen()[0].form("refresh_token").as_deref(),
            Some("REFRESH-TOKEN")
        );
        let server = serve(|_| (200, r#"{"access_token":"a3","refresh_token":"r3"}"#.into())).await;
        let s = refresh(&client(), &app(&server), &old()).await.unwrap();
        assert_eq!(s.refresh, "r3");
    }

    #[tokio::test]
    async fn invalid_grant_is_a_lost_sign_in_and_nothing_else_is() {
        let server = serve(|_| (400, r#"{"error":"invalid_grant"}"#.into())).await;
        let got = refresh(&client(), &app(&server), &old()).await;
        assert!(matches!(got, Err(YtError::Auth)), "{got:?}");

        let server = serve(|_| (503, "<html>".into())).await;
        let got = refresh(&client(), &app(&server), &old()).await;
        assert!(matches!(got, Err(YtError::Network(_))), "{got:?}");

        let server = serve(|_| (429, "{}".into())).await;
        let got = refresh(&client(), &app(&server), &old()).await;
        assert!(matches!(got, Err(YtError::RateLimited)), "{got:?}");

        let server = serve(|_| (401, r#"{"error":"invalid_client"}"#.into())).await;
        let got = refresh(&client(), &app(&server), &old()).await;
        assert!(matches!(got, Err(YtError::Unavailable(_))), "{got:?}");
    }

    #[tokio::test]
    async fn no_network_is_not_a_lost_sign_in() {
        let closed = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", closed.local_addr().unwrap());
        drop(closed);
        let app = GoogleApp::new("id", "SECRET").with_base(&base);
        let got = refresh(&client(), &app, &old()).await;
        assert!(matches!(got, Err(YtError::Network(_))), "{got:?}");
        let e = got.unwrap_err();
        clean(&format!("{e:?} {e}"));
    }

    #[tokio::test]
    async fn revoke_sends_the_refresh_token_and_accepts_an_already_withdrawn_one() {
        let server = serve(|_| (200, "{}".into())).await;
        revoke(&client(), &app(&server), &old()).await.unwrap();
        let seen = server.seen();
        assert_eq!(seen[0].path, "/revoke");
        assert_eq!(seen[0].form("token").as_deref(), Some("REFRESH-TOKEN"));

        let server = serve(|_| (400, r#"{"error":"invalid_token"}"#.into())).await;
        revoke(&client(), &app(&server), &old()).await.unwrap();

        let server = serve(|_| (500, String::new())).await;
        assert!(revoke(&client(), &app(&server), &old()).await.is_err());
    }

    #[test]
    fn debug_shows_no_token_code_or_secret() {
        let app = GoogleApp::new("made-up id", "SECRET");
        clean(&format!("{app:?} {app:#?}"));
        clean(&format!("{:?} {:#?}", old(), old()));
        clean(&format!("{:?}", code()));
        clean(&format!("{:?}", Poll::Done(old())));
    }

    #[tokio::test]
    async fn errors_repeat_no_secret_even_when_the_server_does() {
        // A broken or hostile answer that echoes the request back.
        let server = serve(|r| {
            (
                400,
                serde_json::json!({ "error": r.body, "error_description": r.body }).to_string(),
            )
        })
        .await;
        let app = app(&server);
        let errors = [
            refresh(&client(), &app, &old()).await.unwrap_err(),
            poll(&client(), &app, &mut code()).await.unwrap_err(),
            start(&client(), &app).await.unwrap_err(),
            revoke(&client(), &app, &old()).await.unwrap_err(),
        ];
        for e in errors {
            clean(&format!("{e} {e:?}"));
            let shown: AppError = e.into();
            clean(&format!("{shown:?}"));
        }
    }

    #[test]
    fn a_sealed_session_comes_back_and_is_never_a_cookie_jar() {
        let text = old().to_sealed();
        assert!(text.starts_with("mixtape-google-1\n"));
        assert_eq!(GoogleSession::from_sealed(&text), Some(old()));
        assert_eq!(
            GoogleSession::from_sealed(&format!("\u{feff}{}", text.replace('\n', "\r\n"))),
            Some(old())
        );
        assert!(Cookies::parse(&text).is_err());
    }

    #[test]
    fn other_texts_are_not_a_sealed_session() {
        for text in [
            "",
            "mixtape-google-1",
            "mixtape-google-1\n",
            "mixtape-google-1\n{}",
            "mixtape-google-1\n{\"refresh\":\"\",\"access\":\"a\",\"expires_at\":1}",
            "mixtape-google-2\n{\"refresh\":\"r\",\"access\":\"a\",\"expires_at\":1}",
            ".youtube.com\tTRUE\t/\tFALSE\t0\tSAPISID\tkey\n",
        ] {
            assert_eq!(GoogleSession::from_sealed(text), None, "{text:?}");
        }
    }
}
