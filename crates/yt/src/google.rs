//! Google's sign-in for installed apps (OAuth 2.0 with PKCE, RFC 7636 and 8252): the person
//! chooses the account and allows access in their normal browser, which then opens an address of
//! Mixtape with a one-time code, so Mixtape never sees a password. The code is exchanged for
//! an access token for an hour and a refresh token that lasts until the access is withdrawn.
//! Nothing secret here is printed: not by `Debug`, not in errors.

use crate::innertube::{Reach, read_limited, unix_now};
use crate::{Result, YtError};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use mixtape_core::tr;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

const BASE: &str = "https://oauth2.googleapis.com";
const SCOPE: &str = "https://www.googleapis.com/auth/youtube";
const AUTH_URL: &str = "https://accounts.google.com/o/oauth2/v2/auth";
/// The first line of a saved session, so that it is never taken for a cookie jar.
const MAGIC: &str = "mixtape-google-1";
const MAX_ANSWER_BYTES: usize = 64 * 1024;

/// Mixtape's key at Google: an OAuth client of the «Desktop app» type, or of the «Android» type,
/// which has no secret (empty here).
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

/// One attempt to sign in.
#[derive(Clone)]
pub struct SignIn {
    /// Google's page to open in the browser.
    pub url: String,
    redirect: String,
    /// Proves that the code is exchanged by the app that asked for it.
    verifier: String,
    /// Comes back with the answer: an answer to nobody's question is not taken.
    state: String,
}

impl std::fmt::Debug for SignIn {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SignIn").finish_non_exhaustive()
    }
}

/// What the browser brought back.
#[derive(Clone, PartialEq, Eq)]
pub enum Answer {
    /// Allowed: the code for [`exchange`].
    Code(String),
    /// The person refused access.
    Refused,
    /// Google ended the attempt for another reason.
    Failed,
}

impl std::fmt::Debug for Answer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Code(_) => "Code(..)",
            Self::Refused => "Refused",
            Self::Failed => "Failed",
        })
    }
}

impl SignIn {
    /// An attempt that comes back to `redirect`; the page is in the language `hl`.
    pub fn new(app: &GoogleApp, redirect: &str, hl: &str) -> Result<Self> {
        let verifier = random_hex()?;
        let state = random_hex()?;
        let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
        let query = encode(&[
            ("client_id", app.id.as_str()),
            ("redirect_uri", redirect),
            ("response_type", "code"),
            ("scope", SCOPE),
            ("code_challenge", challenge.as_str()),
            ("code_challenge_method", "S256"),
            ("state", state.as_str()),
            // The choice of the account, also when the browser has one only.
            ("prompt", "select_account"),
            ("access_type", "offline"),
            ("hl", hl),
        ]);
        Ok(Self {
            url: format!("{AUTH_URL}?{query}"),
            redirect: redirect.to_owned(),
            verifier,
            state,
        })
    }

    /// Reads the query of the address the browser opened; `None` when it is not an answer to
    /// this attempt.
    pub fn answer(&self, query: &str) -> Option<Answer> {
        let mut url = reqwest::Url::parse("http://answer.invalid/").expect("a constant address");
        url.set_query(Some(query));
        let field = |name: &str| {
            let found = url.query_pairs().find(|(k, _)| k == name);
            found.map(|(_, v)| v.into_owned()).filter(|v| !v.is_empty())
        };
        if field("state")? != self.state {
            return None;
        }
        Some(match (field("code"), field("error").as_deref()) {
            (Some(code), None) => Answer::Code(code),
            (_, Some("access_denied")) => Answer::Refused,
            _ => Answer::Failed,
        })
    }
}

/// 256 random bits as 64 characters, all allowed in a verifier.
fn random_hex() -> Result<String> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).map_err(|e| YtError::Tool(format!("random: {e}")))?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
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

/// The session for the `code` of [`Answer::Code`].
pub async fn exchange(
    http: &reqwest::Client,
    app: &GoogleApp,
    attempt: &SignIn,
    code: &str,
) -> Result<GoogleSession> {
    let form = [
        ("client_id", app.id.as_str()),
        ("client_secret", app.secret.as_str()),
        ("code", code),
        ("code_verifier", attempt.verifier.as_str()),
        ("grant_type", "authorization_code"),
        ("redirect_uri", attempt.redirect.as_str()),
    ];
    let (status, body) = post(http, app, "token", &form, &|_| {}).await?;
    if ok(status) {
        return session(&body, None);
    }
    Err(failure(status, &body))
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

/// Empty fields are left out: a key of the «Android» type has no secret to send.
fn encode(form: &[(&str, &str)]) -> String {
    let mut url = reqwest::Url::parse("http://form.invalid/").expect("a constant address");
    url.query_pairs_mut().extend_pairs(form.iter().filter(|(_, v)| !v.is_empty()));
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

    fn attempt() -> SignIn {
        SignIn {
            url: "https://example.com/?state=STATE".into(),
            redirect: "http://127.0.0.1:1".into(),
            verifier: "VERIFIER".into(),
            state: "STATE".into(),
        }
    }

    const SECRETS: [&str; 5] = [
        "REFRESH-TOKEN",
        "ACCESS-TOKEN",
        "VERIFIER",
        "STATE",
        "SECRET",
    ];

    fn clean(text: &str) {
        for s in SECRETS {
            assert!(!text.contains(s), "{s} in {text}");
        }
    }

    #[test]
    fn the_page_is_asked_for_with_a_proof_and_the_account_choice() {
        let one = SignIn::new(&GoogleApp::new("made-up id", "SECRET"), "http://127.0.0.1:5", "uk").unwrap();
        let url = reqwest::Url::parse(&one.url).unwrap();
        assert!(one.url.starts_with("https://accounts.google.com/o/oauth2/v2/auth?"));
        let field = |k: &str| url.query_pairs().find(|(n, _)| n == k).map(|(_, v)| v.into_owned()).unwrap();
        assert_eq!(field("client_id"), "made-up id");
        assert_eq!(field("redirect_uri"), "http://127.0.0.1:5");
        assert_eq!(field("scope"), SCOPE);
        assert_eq!((field("prompt"), field("hl")), ("select_account".into(), "uk".into()));
        assert_eq!(field("state"), one.state);
        let proof = URL_SAFE_NO_PAD.encode(Sha256::digest(one.verifier.as_bytes()));
        assert_eq!(field("code_challenge"), proof);
        assert_eq!(field("code_challenge").len(), 43);
        assert_eq!(one.verifier.len(), 64);
        for hidden in [one.verifier.as_str(), "SECRET"] {
            assert!(!one.url.contains(hidden), "{hidden} in the address");
        }
        let two = SignIn::new(&GoogleApp::new("i", "s"), "http://127.0.0.1:5", "uk").unwrap();
        assert!(one.state != two.state && one.verifier != two.verifier && one.state != one.verifier);
    }

    #[test]
    fn only_an_answer_to_this_attempt_is_read() {
        let a = attempt();
        assert_eq!(a.answer("state=STATE&code=4%2Fabc&scope=x"), Some(Answer::Code("4/abc".into())));
        assert_eq!(a.answer("error=access_denied&state=STATE"), Some(Answer::Refused));
        assert_eq!(a.answer("error=server_error&state=STATE"), Some(Answer::Failed));
        assert_eq!(a.answer("error=x&code=y&state=STATE"), Some(Answer::Failed));
        assert_eq!(a.answer("state=STATE&code="), Some(Answer::Failed));
        for foreign in ["", "code=4", "state=&code=4", "state=OTHER&code=4", "state=STATE2&error=access_denied"] {
            assert_eq!(a.answer(foreign), None, "{foreign}");
        }
    }

    #[tokio::test]
    async fn the_code_is_exchanged_with_the_proof() {
        let server = serve(|_| (200, r#"{"access_token":"A","refresh_token":"R","expires_in":100}"#.into())).await;
        let got = exchange(&client(), &app(&server), &attempt(), "CODE").await.unwrap();
        assert_eq!((got.access.as_str(), got.refresh.as_str()), ("A", "R"));
        assert!(got.expires_at > unix_now() + 90);
        let seen = server.seen();
        assert_eq!(seen[0].path, "/token");
        for (k, v) in [
            ("grant_type", "authorization_code"),
            ("code", "CODE"),
            ("code_verifier", "VERIFIER"),
            ("redirect_uri", "http://127.0.0.1:1"),
            ("client_secret", "SECRET&=1"),
        ] {
            assert_eq!(seen[0].form(k).as_deref(), Some(v), "{k}");
        }

        let bare = GoogleApp::new("id", "").with_base(&server.base);
        exchange(&client(), &bare, &attempt(), "CODE").await.unwrap();
        assert_eq!(server.seen()[1].form("client_secret"), None, "an Android key has none");
    }

    #[tokio::test]
    async fn a_refused_exchange_gives_no_session() {
        let server = serve(|_| (400, r#"{"error":"invalid_grant"}"#.into())).await;
        let got = exchange(&client(), &app(&server), &attempt(), "CODE").await;
        assert!(matches!(got, Err(YtError::Unavailable(_))), "{got:?}");
        let server = serve(|_| (200, r#"{"access_token":"A"}"#.into())).await;
        let got = exchange(&client(), &app(&server), &attempt(), "CODE").await;
        assert!(matches!(got, Err(YtError::Parse(_))), "nothing to renew with: {got:?}");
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

    #[test]
    fn debug_shows_no_token_code_or_secret() {
        let app = GoogleApp::new("made-up id", "SECRET");
        clean(&format!("{app:?} {app:#?}"));
        clean(&format!("{:?} {:#?}", old(), old()));
        clean(&format!("{:?} {:?}", attempt(), Answer::Code("SECRET".into())));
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
            exchange(&client(), &app, &attempt(), "SECRET").await.unwrap_err(),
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
