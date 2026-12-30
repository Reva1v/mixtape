//! Sign-in through the person's own browser (spec 022): Google gives a short code, its page
//! opens in the browser with the code filled in, the account is chosen there, and the session
//! asks Google until the answer comes. Mixtape never sees a password.

use crate::state::Session;
use mixtape_core::{AppError, ErrorKind};
use mixtape_yt::YtError;
use mixtape_yt::google::{self, DeviceCode, GoogleApp, GoogleSession, Poll};
use serde::Serialize;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;
use ts_rs::TS;

/// Mixtape's key at Google; without it the build has no browser sign-in.
pub fn google_app() -> Option<GoogleApp> {
    let id = option_env!("MIXTAPE_GOOGLE_ID").filter(|s| !s.is_empty())?;
    let secret = option_env!("MIXTAPE_GOOGLE_SECRET").filter(|s| !s.is_empty())?;
    Some(GoogleApp::new(id, secret))
}

/// The code to compare on Google's page.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct BrowserSignInStart {
    pub code: String,
    /// The page with the code filled in.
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
    /// Held while a code is asked for: two presses share one.
    starting: tokio::sync::Mutex<()>,
}

impl BrowserLogin {
    fn waiting(&self) -> MutexGuard<'_, Option<(u64, BrowserSignInStart)>> {
        self.waiting.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The code already on screen, while it is good.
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

/// Asks Google for a code, opens its page and starts waiting. While an attempt waits, returns
/// its code again without another browser tab.
pub async fn start(st: &Arc<Session>) -> Result<BrowserSignInStart, AppError> {
    let app = google_app().ok_or_else(|| AppError::new(ErrorKind::Internal, "no Google key"))?;
    let _one = st.browser_login.starting.lock().await;
    if let Some(now) = st.browser_login.current(now_ms()) {
        return Ok(now);
    }
    let code = google::start(st.yt.http(), &app).await?;
    let shown = BrowserSignInStart {
        code: code.user_code.clone(),
        url: code.url_complete.clone(),
        expires_at: code.expires_at.saturating_mul(1000),
    };
    let run = st.browser_login.begin(shown.clone());
    if !mixtape_win::open_url(&shown.url) {
        // The dialog has the address to copy.
        tracing::warn!("browser did not open for the Google sign-in");
    }
    tauri::async_runtime::spawn(wait(st.clone(), app, code, run));
    Ok(shown)
}

async fn wait(st: Arc<Session>, app: GoogleApp, mut code: DeviceCode, run: u64) {
    let end = loop {
        tokio::time::sleep(Duration::from_secs(code.interval)).await;
        if !st.browser_login.is_current(run) {
            return;
        }
        if let Some(end) = step(google::poll(st.yt.http(), &app, &mut code).await) {
            break end;
        }
    };
    if !st.browser_login.finish(run) {
        return;
    }
    let failure = match end {
        End::Allowed(session) => match crate::account::connect_google(&st, session).await {
            Ok(_) => {
                tracing::info!("signed in to YouTube through the browser");
                crate::host::emit(&st.app, "account:changed", ());
                return;
            }
            Err(e) => {
                tracing::warn!(error = %e.message, "browser sign-in: the account was not connected");
                BrowserSignInFailure { reason: BrowserSignInReason::Failed, message: Some(e.message) }
            }
        },
        End::Failed(reason) => BrowserSignInFailure { reason, message: None },
    };
    crate::host::emit(&st.app, "account:browser", failure);
}

enum End {
    Allowed(GoogleSession),
    Failed(BrowserSignInReason),
}

/// What an answer of Google means for the waiting; `None`: ask again.
fn step(answer: mixtape_yt::Result<Poll>) -> Option<End> {
    Some(match answer {
        Ok(Poll::Pending | Poll::SlowDown) => return None,
        // The network may come back while the code is good; its time ends the waiting anyway.
        Err(YtError::Network(_) | YtError::RateLimited) => return None,
        Ok(Poll::Done(session)) => End::Allowed(session),
        Ok(Poll::Refused) => End::Failed(BrowserSignInReason::Refused),
        Ok(Poll::Expired) => End::Failed(BrowserSignInReason::Expired),
        Err(e) => {
            tracing::warn!(error = %e, "browser sign-in failed");
            End::Failed(BrowserSignInReason::Failed)
        }
    })
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shown(code: &str, expires_at: u64) -> BrowserSignInStart {
        BrowserSignInStart { code: code.into(), url: "https://example.test/".into(), expires_at }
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
    fn a_waiting_code_is_shown_again_until_its_time() {
        let login = BrowserLogin::default();
        assert_eq!(login.current(0), None);
        login.begin(shown("AAAA", 100));
        assert_eq!(login.current(99).unwrap().code, "AAAA");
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
        assert_eq!(login.current(0), None, "the next start asks for a new code");
    }

    #[test]
    fn waiting_goes_on_without_a_network_and_ends_on_an_answer() {
        assert!(step(Ok(Poll::Pending)).is_none());
        assert!(step(Ok(Poll::SlowDown)).is_none());
        assert!(step(Err(YtError::Network("down".into()))).is_none());
        assert!(step(Err(YtError::RateLimited)).is_none());
        let reason = |a| match step(a) {
            Some(End::Failed(r)) => r,
            _ => panic!("not a failure"),
        };
        assert_eq!(reason(Ok(Poll::Refused)), BrowserSignInReason::Refused);
        assert_eq!(reason(Ok(Poll::Expired)), BrowserSignInReason::Expired);
        assert_eq!(reason(Err(YtError::Parse("x".into()))), BrowserSignInReason::Failed);
        let session = GoogleSession { refresh: "r".into(), access: "a".into(), expires_at: 1 };
        assert!(matches!(step(Ok(Poll::Done(session))), Some(End::Allowed(_))));
    }
}
