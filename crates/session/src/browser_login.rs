//! Sign-in through the person's own browser (spec 022): Google's page opens in the browser, the
//! account is chosen there, and the browser comes back to an address on this computer that only
//! this attempt listens on. Mixtape never sees a password.

use crate::state::Session;
use mixtape_core::{AppError, ErrorKind, tr};
use mixtape_yt::google::{self, Answer, GoogleApp, SignIn};
use serde::Serialize;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;
use ts_rs::TS;

/// How long Mixtape waits for the browser.
const WAIT: Duration = Duration::from_secs(10 * 60);
/// A cancelled attempt stops listening within this.
const LOOK: Duration = Duration::from_millis(500);
/// A connection that says nothing (browsers open some in advance) is dropped after this.
const READ: Duration = Duration::from_secs(10);
const MAX_HEAD: usize = 16 * 1024;

/// Mixtape's key at Google; without it the build has no browser sign-in.
pub fn google_app() -> Option<GoogleApp> {
    let id = option_env!("MIXTAPE_GOOGLE_ID").filter(|s| !s.is_empty())?;
    let secret = option_env!("MIXTAPE_GOOGLE_SECRET").filter(|s| !s.is_empty())?;
    Some(GoogleApp::new(id, secret))
}

/// An attempt under way.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct BrowserSignInStart {
    /// Google's page, for the case that the browser did not open.
    pub url: String,
    /// Unix ms.
    #[ts(type = "number")]
    pub expires_at: u64,
}

/// The payload of `account:browser`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct BrowserSignInFailure {
    pub reason: BrowserSignInReason,
    #[ts(optional)]
    pub message: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum BrowserSignInReason {
    Refused,
    Expired,
    Failed,
}

/// The one attempt that is waiting for the browser.
#[derive(Default)]
pub struct BrowserLogin {
    waiting: Mutex<Option<(u64, BrowserSignInStart)>>,
    runs: AtomicU64,
    /// Held while an attempt starts: two presses share one.
    starting: tokio::sync::Mutex<()>,
}

impl BrowserLogin {
    fn waiting(&self) -> MutexGuard<'_, Option<(u64, BrowserSignInStart)>> {
        self.waiting.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The attempt already on screen, while it is waited for.
    fn current(&self, now_ms: u64) -> Option<BrowserSignInStart> {
        self.waiting().as_ref().filter(|(_, s)| s.expires_at > now_ms).map(|(_, s)| s.clone())
    }

    fn begin(&self, start: BrowserSignInStart) -> u64 {
        let run = self.runs.fetch_add(1, Ordering::SeqCst) + 1;
        *self.waiting() = Some((run, start));
        run
    }

    fn is_current(&self, run: u64) -> bool {
        self.waiting().as_ref().is_some_and(|(r, _)| *r == run)
    }

    /// Ends attempt `run`; false if it was cancelled or replaced, and its outcome is nobody's.
    fn finish(&self, run: u64) -> bool {
        let mut slot = self.waiting();
        let mine = slot.as_ref().is_some_and(|(r, _)| *r == run);
        if mine {
            *slot = None;
        }
        mine
    }

    pub fn cancel(&self) {
        *self.waiting() = None;
    }
}

/// Opens Google's page in the browser and starts waiting for its answer. While an attempt
/// waits, returns that one without another browser tab.
pub async fn start(st: &Arc<Session>) -> Result<BrowserSignInStart, AppError> {
    let app = google_app().ok_or_else(|| AppError::new(ErrorKind::Internal, "no Google key"))?;
    let _one = st.browser_login.starting.lock().await;
    if let Some(now) = st.browser_login.current(now_ms()) {
        return Ok(now);
    }
    // Any free port: Google allows them all for an address on this computer.
    let listener = TcpListener::bind("127.0.0.1:0").await.map_err(no_port)?;
    let port = listener.local_addr().map_err(no_port)?.port();
    let hl = mixtape_core::l10n::lang().code();
    let attempt = SignIn::new(&app, &format!("http://127.0.0.1:{port}"), hl)?;
    let shown = BrowserSignInStart {
        url: attempt.url.clone(),
        expires_at: now_ms() + WAIT.as_millis() as u64,
    };
    let run = st.browser_login.begin(shown.clone());
    if !mixtape_win::open_url(&shown.url) {
        // The dialog has the address to copy.
        tracing::warn!("browser did not open for the Google sign-in");
    }
    tauri::async_runtime::spawn(wait(st.clone(), app, attempt, listener, run));
    Ok(shown)
}

fn no_port(e: std::io::Error) -> AppError {
    AppError::new(ErrorKind::Internal, e.to_string())
}

async fn wait(st: Arc<Session>, app: GoogleApp, attempt: SignIn, listener: TcpListener, run: u64) {
    let attempt = Arc::new(attempt);
    let wanted = || st.browser_login.is_current(run);
    let answer = match listen(listener, attempt.clone(), WAIT, wanted).await {
        Some(Answer::Code(code)) => {
            Some(Ok(google::exchange(st.yt.http(), &app, &attempt, &code).await))
        }
        Some(other) => Some(Err(other)),
        None => None,
    };
    // Cancelled in the dialog, also while the code was being exchanged: nobody is signed in.
    if !st.browser_login.finish(run) {
        return;
    }
    let answered = answer.is_some();
    let failure = match answer {
        Some(Ok(exchanged)) => {
            let done = match exchanged {
                Ok(session) => crate::account::connect_google(&st, session).await,
                Err(e) => Err(e.into()),
            };
            match done {
                Ok(_) => {
                    tracing::info!("signed in to YouTube through the browser");
                    crate::host::emit(&st.app, "account:changed", ());
                    None
                }
                Err(e) => {
                    tracing::warn!(error = %e.message, "browser sign-in: the account was not connected");
                    Some((BrowserSignInReason::Failed, Some(e.message)))
                }
            }
        }
        Some(Err(Answer::Refused)) => Some((BrowserSignInReason::Refused, None)),
        Some(Err(_)) => Some((BrowserSignInReason::Failed, None)),
        None => Some((BrowserSignInReason::Expired, None)),
    };
    if let Some((reason, message)) = failure {
        crate::host::emit(&st.app, "account:browser", BrowserSignInFailure { reason, message });
    }
    // The person is in the browser: bring them back to where they began.
    if answered {
        st.host.show_ui(&st.app, None);
    }
}

/// Waits on `listener` for the browser's answer to `attempt`. `None` once `time` is over or the
/// attempt is no longer `wanted`.
async fn listen(
    listener: TcpListener,
    attempt: Arc<SignIn>,
    time: Duration,
    wanted: impl Fn() -> bool,
) -> Option<Answer> {
    let (tell, mut told) = mpsc::channel(1);
    let end = tokio::time::Instant::now() + time;
    let mut look = tokio::time::interval(LOOK);
    loop {
        tokio::select! {
            answer = told.recv() => return answer,
            _ = tokio::time::sleep_until(end) => return None,
            _ = look.tick() => {
                if !wanted() {
                    return None;
                }
            }
            // Each connection on its own: a silent one must not hold the answer up.
            Ok((stream, _)) = listener.accept() => {
                tauri::async_runtime::spawn(serve(stream, attempt.clone(), tell.clone()));
            }
        }
    }
}

/// One request of the browser. Only the answer to this attempt counts; anything else on this
/// computer that finds the port gets «not found».
async fn serve(mut stream: TcpStream, attempt: Arc<SignIn>, tell: mpsc::Sender<Answer>) {
    let Ok(Some(target)) = tokio::time::timeout(READ, target_of(&mut stream)).await else {
        return;
    };
    let answer = target.strip_prefix("/?").and_then(|query| attempt.answer(query));
    let page = match &answer {
        None => "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_owned(),
        Some(answer) => {
            let body = page(matches!(answer, Answer::Code(_)));
            format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\n\
                 Cache-Control: no-store\r\nReferrer-Policy: no-referrer\r\n\
                 Content-Security-Policy: default-src 'none'; style-src 'unsafe-inline'\r\n\
                 Connection: close\r\n\r\n{body}",
                body.len()
            )
        }
    };
    let _ = stream.write_all(page.as_bytes()).await;
    let _ = stream.shutdown().await;
    if let Some(answer) = answer {
        // The first one counts; the channel is gone after it.
        let _ = tell.try_send(answer);
    }
}

/// The address in the first line of a GET request.
async fn target_of(stream: &mut TcpStream) -> Option<String> {
    let mut head = Vec::new();
    let mut chunk = [0u8; 2048];
    while !head.windows(4).any(|w| w == b"\r\n\r\n") {
        let n = stream.read(&mut chunk).await.ok()?;
        if n == 0 || head.len() + n > MAX_HEAD {
            return None;
        }
        head.extend_from_slice(&chunk[..n]);
    }
    let head = String::from_utf8(head).ok()?;
    let mut line = head.lines().next()?.split(' ');
    (line.next()? == "GET").then_some(())?;
    line.next().map(str::to_owned)
}

/// What the browser shows in the end.
fn page(allowed: bool) -> String {
    let (title, text) = if allowed {
        (
            tr("Almost done", "Майже готово", "Почти готово"),
            tr(
                "Go back to Mixtape: it is connecting your account. This tab can be closed.",
                "Поверніться в Mixtape: він підключає ваш акаунт. Цю вкладку можна закрити.",
                "Вернитесь в Mixtape: он подключает ваш аккаунт. Эту вкладку можно закрыть.",
            ),
        )
    } else {
        (
            tr("Not signed in", "Вхід не виконано", "Вход не выполнен"),
            tr(
                "Google gave Mixtape no access. Go back to Mixtape to try again.",
                "Google не дав Mixtape доступу. Поверніться в Mixtape, щоб спробувати ще раз.",
                "Google не дал Mixtape доступа. Вернитесь в Mixtape, чтобы попробовать снова.",
            ),
        )
    };
    format!(
        "<!doctype html><meta charset=utf-8><meta name=viewport content='width=device-width'><title>Mixtape</title>\
         <style>body{{margin:0;height:100vh;display:grid;place-content:center;text-align:center;background:#0b0b0c;\
         color:#f2f2f2;font:16px/1.5 system-ui}}h1{{font-size:28px;margin:0 0 8px}}p{{margin:0 24px;color:#a5a5a8}}</style>\
         <h1>{title}</h1><p>{text}</p>"
    )
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shown(url: &str, expires_at: u64) -> BrowserSignInStart {
        BrowserSignInStart { url: url.into(), expires_at }
    }

    #[test]
    fn the_window_may_call_the_commands() {
        let allowed = include_str!("../../../src-tauri/capabilities/default.json");
        let built = include_str!("../build.rs");
        for name in ["account_connect_browser", "account_connect_cancel"] {
            assert!(built.contains(&format!("\"{name}\"")), "{name}: build.rs");
            let entry = format!("\"mixtape:allow-{}\"", name.replace('_', "-"));
            assert!(allowed.contains(&entry), "{name}: capabilities");
        }
    }

    #[test]
    fn a_waiting_attempt_is_shown_again_until_its_time() {
        let login = BrowserLogin::default();
        assert_eq!(login.current(0), None);
        login.begin(shown("AAAA", 100));
        assert_eq!(login.current(99).unwrap().url, "AAAA");
        assert_eq!(login.current(100), None);
    }

    #[test]
    fn only_the_attempt_on_screen_has_an_outcome() {
        let login = BrowserLogin::default();
        let first = login.begin(shown("AAAA", 100));
        let second = login.begin(shown("BBBB", 100));
        assert!(!login.is_current(first));
        assert!(!login.finish(first), "a replaced attempt says nothing");
        assert!(login.is_current(second), "and does not end the new one");
        assert!(login.finish(second));
        assert!(!login.finish(second), "an outcome is told once");
    }

    #[test]
    fn a_cancelled_attempt_has_no_outcome() {
        let login = BrowserLogin::default();
        let run = login.begin(shown("AAAA", 100));
        login.cancel();
        assert!(!login.is_current(run) && !login.finish(run));
        assert_eq!(login.current(0), None, "the next start is a new attempt");
    }

    /// A listening attempt, its port and the `state` it expects.
    async fn listening() -> (TcpListener, Arc<SignIn>, u16, String) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let attempt = SignIn::new(&GoogleApp::new("id", "s"), &format!("http://127.0.0.1:{port}"), "en").unwrap();
        let state = attempt.url.split("state=").nth(1).unwrap().split('&').next().unwrap().to_owned();
        (listener, Arc::new(attempt), port, state)
    }

    async fn ask(port: u16, request: &str) -> String {
        let mut s = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        s.write_all(request.as_bytes()).await.unwrap();
        let mut answer = String::new();
        let _ = s.read_to_string(&mut answer).await;
        answer
    }

    fn block_on<T>(f: impl Future<Output = T>) -> T {
        tauri::async_runtime::block_on(f)
    }

    #[test]
    fn the_answer_is_taken_past_strangers_and_silent_connections() {
        block_on(async {
            let (listener, attempt, port, state) = listening().await;
            let waiting = tauri::async_runtime::spawn(listen(listener, attempt, WAIT, || true));
            let _silent = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
            for stranger in ["/favicon.ico", "/", "/?code=4&state=other", "/x?code=4"] {
                let got = ask(port, &format!("GET {stranger} HTTP/1.1\r\n\r\n")).await;
                assert!(got.starts_with("HTTP/1.1 404"), "{stranger}: {got}");
            }
            let post = ask(port, &format!("POST /?code=4&state={state} HTTP/1.1\r\n\r\n")).await;
            assert_eq!(post, "", "only a page load is an answer");
            let got = ask(port, &format!("GET /?state={state}&code=4%2Fa HTTP/1.1\r\nHost: x\r\n\r\n")).await;
            assert!(got.starts_with("HTTP/1.1 200"), "{got}");
            assert!(!got.contains("4/a") && !got.contains(&state), "the page repeats nothing");
            assert_eq!(waiting.await.unwrap(), Some(Answer::Code("4/a".into())));
        });
    }

    #[test]
    fn a_refusal_ends_the_waiting() {
        block_on(async {
            let (listener, attempt, port, state) = listening().await;
            let waiting = tauri::async_runtime::spawn(listen(listener, attempt, WAIT, || true));
            ask(port, &format!("GET /?error=access_denied&state={state} HTTP/1.1\r\n\r\n")).await;
            assert_eq!(waiting.await.unwrap(), Some(Answer::Refused));
        });
    }

    #[test]
    fn the_port_is_closed_when_the_time_is_over_or_the_attempt_cancelled() {
        block_on(async {
            for (time, wanted) in [(Duration::from_millis(50), true), (WAIT, false)] {
                let (listener, attempt, port, _) = listening().await;
                assert_eq!(listen(listener, attempt, time, || wanted).await, None);
                assert!(TcpStream::connect(("127.0.0.1", port)).await.is_err());
            }
        });
    }
}
