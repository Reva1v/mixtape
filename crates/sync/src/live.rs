//! Fills a [`LiveBuffer`] from an HLS broadcast: reload the playlist, fetch the new segments in
//! order, turn each into ADTS ([`crate::ts::to_adts`]) and push it.
//!
//! The loop follows the broadcast, not the clock: a reload without news is retried after half a
//! target duration, a segment that fails three times is skipped, an expired link
//! (`403`/`404`/`410`, or an `expire` stamp within [`EXPIRY_MARGIN`]) asks the owner for a fresh
//! one through `on_expired` and carries on after [`LiveFill::retarget`]. An outage that let
//! playback run dry rejoins at the newest segments, so a listener comes back to the live edge,
//! not to where the network dropped. No new segment for [`LIVE_OFFLINE_GIVE_UP`] fails the
//! broadcast; nobody listening for [`LIVE_IDLE_STOP`] ends the fill.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use mixtape_audio::LiveBuffer;
use mixtape_core::tr;
use mixtape_yt::resolver::parse_expire;
use tokio::sync::watch;
use tokio::task::JoinHandle;
use tokio::time::{Instant, sleep, timeout};
use url::Url;

use crate::fetch::{Cancel, FetchError};
use crate::hls::{Fetch, MediaPlaylist, Playlist, Segment, parse_playlist, pick_variant, plan_fetch, reload_delay};
use crate::ts::to_adts;

/// No new segment for this long (the network is gone, the broadcast is dead): the fill fails.
pub const LIVE_OFFLINE_GIVE_UP: Duration = Duration::from_secs(60);
/// No reader for this long: nobody listens any more, the fill ends.
pub const LIVE_IDLE_STOP: Duration = Duration::from_secs(10);
/// A playlist whose newest segment stays the same for this many target durations is stalled.
pub const LIVE_STALL: u32 = 6;
/// Attempts at one segment before it is skipped.
const RETRIES: u32 = 3;
/// A link that expires within this many seconds is refreshed ahead of time.
const EXPIRY_MARGIN: u64 = 10 * 60;
/// One request, whatever the client's own timeouts say.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(20);
/// How often a waiting fill looks at the readers and the cancel flag.
const TICK: Duration = Duration::from_secs(1);
/// Target duration assumed until a media playlist states it.
const DEFAULT_TARGET_MS: u64 = 5000;

/// How a fill ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LiveEnd {
    /// `#EXT-X-ENDLIST`: the broadcast is over; the buffer was finished.
    Ended,
    /// Gave up; the buffer's readers got the reason through `LiveBuffer::fail`.
    Failed(String),
    Cancelled,
    /// Nobody listened for [`LIVE_IDLE_STOP`]. The buffer is left as it is.
    Idle,
}

/// A running fill; dropping it cancels it.
pub struct LiveFill {
    cancel: Cancel,
    url: watch::Sender<String>,
    task: Option<JoinHandle<()>>,
    /// `None` while running.
    ended: watch::Receiver<Option<LiveEnd>>,
}

impl LiveFill {
    /// Starts filling `buffer` from the playlist at `url` (a master or a media playlist) on the
    /// current Tokio runtime. `on_expired` runs when the link is (about to be) no good: the
    /// owner resolves a fresh one and calls [`LiveFill::retarget`].
    pub fn start(
        client: reqwest::Client,
        url: String,
        buffer: Arc<LiveBuffer>,
        on_expired: impl Fn() + Send + Sync + 'static,
    ) -> Self {
        Self::start_with(Arc::new(Reqwest(client)), url, buffer, Box::new(on_expired))
    }

    pub(crate) fn start_with(
        http: Arc<dyn Http>,
        url: String,
        buffer: Arc<LiveBuffer>,
        on_expired: Box<dyn Fn() + Send + Sync>,
    ) -> Self {
        let cancel = Cancel::new();
        let (tx, rx) = watch::channel(url);
        let (end_tx, ended) = watch::channel(None);
        let now = Instant::now();
        let mut job = Job {
            http,
            url: rx,
            buffer,
            cancel: cancel.clone(),
            on_expired,
            media_url: None,
            last: None,
            seen_newest: None,
            target_ms: DEFAULT_TARGET_MS,
            last_new: now,
            last_advance: now,
            idle_since: None,
            notified: false,
            outage: false,
        };
        let task = tokio::spawn(async move {
            let end = job.run().await;
            end_tx.send_replace(Some(end));
        });
        Self {
            cancel,
            url: tx,
            task: Some(task),
            ended,
        }
    }

    /// Continues with a fresh playlist URL of the same broadcast (after `on_expired`, or at any
    /// time). The new link may be a master playlist again.
    pub fn retarget(&self, url: String) {
        self.url.send_replace(url);
    }

    /// Stops the fill; what is buffered stays.
    pub fn cancel(&self) {
        self.cancel.cancel();
    }

    /// Whether the fill has ended, whatever the way.
    pub fn done(&self) -> bool {
        self.ended.borrow().is_some() || self.task.as_ref().is_none_or(JoinHandle::is_finished)
    }

    /// Waits for the end without taking the fill.
    pub async fn ended(&self) -> LiveEnd {
        let mut rx = self.ended.clone();
        rx.wait_for(Option::is_some)
            .await
            .ok()
            .and_then(|v| v.clone())
            // The task is gone without a word (it panicked or the runtime shut down).
            .unwrap_or(LiveEnd::Cancelled)
    }
}

impl Drop for LiveFill {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

pub(crate) type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

#[derive(Debug)]
pub(crate) enum GetError {
    Status(u16),
    Network(String),
}

/// What the fill needs of the network: one GET returning the whole body. Tests answer it
/// without sockets.
pub(crate) trait Http: Send + Sync + 'static {
    fn get<'a>(&'a self, url: &'a str) -> BoxFuture<'a, Result<Vec<u8>, GetError>>;
}

struct Reqwest(reqwest::Client);

impl Http for Reqwest {
    fn get<'a>(&'a self, url: &'a str) -> BoxFuture<'a, Result<Vec<u8>, GetError>> {
        Box::pin(async move {
            let resp = self.0.get(url).send().await.map_err(net)?;
            let status = resp.status();
            if !status.is_success() {
                return Err(GetError::Status(status.as_u16()));
            }
            resp.bytes().await.map(|b| b.to_vec()).map_err(net)
        })
    }
}

/// Network failure text without the URL (googlevideo URLs carry the user's IP).
fn net(e: reqwest::Error) -> GetError {
    GetError::Network(FetchError::from(e).to_string())
}

fn unreachable_text() -> String {
    tr(
        "The broadcast is unreachable: no network",
        "Ефір недоступний: немає мережі",
        "Эфир недоступен: нет сети",
    )
    .into()
}

fn format_text() -> String {
    tr(
        "This broadcast's format isn't supported",
        "Формат цього ефіру не підтримується",
        "Формат этого эфира не поддерживается",
    )
    .into()
}

/// What stopped one request.
enum Stop {
    Cancelled,
    /// 403 (a segment or playlist link that expired).
    Expired,
    /// 404/410 of a segment: it left the window.
    Gone,
    Net(String),
}

/// One pass over a playlist.
enum Cycle {
    /// Sleep this long, or until retargeted.
    Next(Duration),
    /// Go round again at once (the master just resolved).
    Again,
    /// The broadcast is over for this fill.
    Done(LiveEnd),
}

struct Job {
    http: Arc<dyn Http>,
    url: watch::Receiver<String>,
    buffer: Arc<LiveBuffer>,
    cancel: Cancel,
    on_expired: Box<dyn Fn() + Send + Sync>,
    /// The media playlist chosen from a master; reloads go here, not to the master.
    media_url: Option<String>,
    /// Sequence number of the last segment taken (pushed or skipped).
    last: Option<u64>,
    /// Newest sequence number the playlist showed last.
    seen_newest: Option<u64>,
    target_ms: u64,
    /// When a segment was last pushed (or the fill started).
    last_new: Instant,
    /// When the playlist's newest segment last changed.
    last_advance: Instant,
    idle_since: Option<Instant>,
    /// `on_expired` already ran for the current link.
    notified: bool,
    /// Something failed since the last segment was pushed.
    outage: bool,
}

impl Job {
    async fn run(&mut self) -> LiveEnd {
        let end = self.run_loop().await;
        match &end {
            LiveEnd::Ended => self.buffer.finish(),
            LiveEnd::Failed(reason) => self.buffer.fail(reason.clone()),
            LiveEnd::Cancelled | LiveEnd::Idle => {}
        }
        end
    }

    async fn run_loop(&mut self) -> LiveEnd {
        loop {
            if let Some(end) = self.check_stop() {
                return end;
            }
            if self.url.has_changed().unwrap_or(false) {
                self.url.borrow_and_update();
                self.adopt_retarget();
            }
            match self.cycle().await {
                Cycle::Done(end) => return end,
                Cycle::Again => {}
                Cycle::Next(delay) => {
                    if let Some(end) = self.pause(delay).await {
                        return end;
                    }
                }
            }
        }
    }

    /// A fresh link replaces everything known about the old one.
    fn adopt_retarget(&mut self) {
        self.media_url = None;
        self.notified = false;
        self.last_advance = Instant::now();
    }

    /// Cancelled, or nobody has listened for [`LIVE_IDLE_STOP`].
    fn check_stop(&mut self) -> Option<LiveEnd> {
        if self.cancel.is_cancelled() {
            return Some(LiveEnd::Cancelled);
        }
        if self.buffer.had_reader() && self.buffer.readers() == 0 {
            let since = *self.idle_since.get_or_insert_with(Instant::now);
            if since.elapsed() >= LIVE_IDLE_STOP {
                return Some(LiveEnd::Idle);
            }
        } else {
            self.idle_since = None;
        }
        None
    }

    /// Sleeps `delay`, waking early on a retarget; `Some` when the fill must end meanwhile.
    async fn pause(&mut self, delay: Duration) -> Option<LiveEnd> {
        let deadline = Instant::now() + delay;
        loop {
            if let Some(end) = self.check_stop() {
                return Some(end);
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return None;
            }
            let retargeted = tokio::select! {
                changed = self.url.changed() => changed.is_ok(),
                _ = self.cancel.cancelled() => return Some(LiveEnd::Cancelled),
                _ = sleep(left.min(TICK)) => false,
            };
            if retargeted {
                self.adopt_retarget();
                return None;
            }
        }
    }

    fn give_up_after(&self) -> Duration {
        let stall = Duration::from_millis(self.target_ms) * LIVE_STALL;
        LIVE_OFFLINE_GIVE_UP.max(stall + Duration::from_secs(30))
    }

    fn fail_unreachable(&self) -> LiveEnd {
        LiveEnd::Failed(unreachable_text())
    }

    /// Tells the owner once per link that it needs replacing.
    fn notify_expired(&mut self) {
        if !self.notified {
            self.notified = true;
            (self.on_expired)();
        }
    }

    /// A link about to expire is refreshed while it still works.
    fn check_expiry(&mut self, url: &str) {
        if let Some(at) = parse_expire(url) {
            let now = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |d| d.as_secs());
            if at <= now + EXPIRY_MARGIN {
                self.notify_expired();
            }
        }
    }

    async fn get(&self, url: &str) -> Result<Vec<u8>, Stop> {
        let req = timeout(REQUEST_TIMEOUT, self.http.get(url));
        let res = tokio::select! {
            r = req => r,
            _ = self.cancel.cancelled() => return Err(Stop::Cancelled),
        };
        match res {
            Err(_) => Err(Stop::Net(
                tr(
                    "the server didn't answer in time",
                    "сервер не відповів вчасно",
                    "сервер не ответил вовремя",
                )
                .into(),
            )),
            Ok(Ok(body)) => Ok(body),
            Ok(Err(GetError::Status(403))) => Err(Stop::Expired),
            Ok(Err(GetError::Status(404 | 410))) => Err(Stop::Gone),
            Ok(Err(GetError::Status(code))) => Err(Stop::Net(format!("HTTP {code}"))),
            Ok(Err(GetError::Network(e))) => Err(Stop::Net(e)),
        }
    }

    /// The playlist at `url`; a link that no longer works (403, 404, 410) is `Expired`.
    async fn playlist(&self, url: &str) -> Result<Playlist, Stop> {
        let body = match self.get(url).await {
            Err(Stop::Gone) => return Err(Stop::Expired),
            other => other?,
        };
        let base = Url::parse(url).map_err(|e| Stop::Net(e.to_string()))?;
        parse_playlist(&String::from_utf8_lossy(&body), &base).map_err(|e| Stop::Net(e.to_string()))
    }

    /// One segment, retried: 403 is an expired link, 404/410 a segment that is gone (skip it).
    async fn segment(&self, seg: &Segment) -> Result<Vec<u8>, Stop> {
        let mut failures = 0;
        loop {
            match self.get(&seg.url).await {
                Err(Stop::Net(e)) => {
                    failures += 1;
                    tracing::debug!("segment {} failed ({failures}): {e}", seg.seq);
                    if failures >= RETRIES {
                        return Err(Stop::Net(e));
                    }
                    tokio::select! {
                        _ = sleep(Duration::from_millis(500) * failures) => {}
                        _ = self.cancel.cancelled() => return Err(Stop::Cancelled),
                    }
                }
                other => return other,
            }
        }
    }

    async fn cycle(&mut self) -> Cycle {
        let url = match &self.media_url {
            Some(u) => u.clone(),
            None => self.url.borrow().clone(),
        };
        self.check_expiry(&url);
        let playlist = match self.playlist(&url).await {
            Ok(p) => p,
            Err(Stop::Cancelled) => return Cycle::Done(LiveEnd::Cancelled),
            Err(Stop::Expired | Stop::Gone) => return self.wait_for_retarget().await,
            Err(Stop::Net(e)) => {
                tracing::debug!("playlist failed: {e}");
                return self.offline();
            }
        };
        match playlist {
            Playlist::Master(variants) if self.media_url.is_none() => {
                // Validated non-empty by the parser.
                let Some(v) = pick_variant(&variants) else {
                    return self.offline();
                };
                self.media_url = Some(v.url.clone());
                Cycle::Again
            }
            // A media playlist that turns out to be a master: not something to follow.
            Playlist::Master(_) => self.offline(),
            Playlist::Media(pl) => {
                if self.media_url.is_none() {
                    self.media_url = Some(url);
                }
                self.follow(pl).await
            }
        }
    }

    /// The playlist could not be had: count it, give up after a minute.
    fn offline(&mut self) -> Cycle {
        self.outage = true;
        if self.last_new.elapsed() >= self.give_up_after() {
            return Cycle::Done(self.fail_unreachable());
        }
        Cycle::Next(reload_delay(self.target_ms, false))
    }

    /// The link is dead: ask for another and wait for it, up to the give-up time.
    async fn wait_for_retarget(&mut self) -> Cycle {
        self.outage = true;
        self.notify_expired();
        let deadline = self.last_new + self.give_up_after();
        loop {
            if let Some(end) = self.check_stop() {
                return Cycle::Done(end);
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Cycle::Done(self.fail_unreachable());
            }
            let retargeted = tokio::select! {
                changed = self.url.changed() => Some(changed.is_ok()),
                _ = self.cancel.cancelled() => return Cycle::Done(LiveEnd::Cancelled),
                _ = sleep(left.min(TICK)) => None,
            };
            match retargeted {
                Some(true) => {
                    self.adopt_retarget();
                    return Cycle::Again;
                }
                Some(false) => return Cycle::Done(LiveEnd::Cancelled),
                None => {}
            }
        }
    }

    async fn follow(&mut self, pl: MediaPlaylist) -> Cycle {
        self.target_ms = pl.target_ms;
        let newest = pl.segments.last().map(|s| s.seq);
        if newest != self.seen_newest {
            self.seen_newest = newest;
            self.last_advance = Instant::now();
        }
        let mut plan = plan_fetch(self.last, &pl);
        // After an outage that let playback run dry the old position is long gone: join the
        // newest segments again, as on a first join.
        if self.outage
            && self.last.is_some()
            && self.buffer.starved()
            && matches!(plan, Fetch::Segments(_))
        {
            // (Not what was already taken: that part of the newest three was heard.)
            if let Fetch::Segments(mut newest) = plan_fetch(None, &pl) {
                let last = self.last;
                newest.retain(|s| Some(s.seq) > last);
                plan = Fetch::Behind(newest);
            }
        }
        let segments = match plan {
            Fetch::Segments(s) | Fetch::Behind(s) => s,
            Fetch::Nothing => Vec::new(),
        };
        let mut got_new = false;
        for seg in segments {
            if let Some(end) = self.check_stop() {
                return Cycle::Done(end);
            }
            match self.segment(&seg).await {
                Ok(bytes) => match to_adts(&bytes) {
                    Ok(adts) => {
                        self.buffer.push_segment(&adts);
                        self.last = Some(seg.seq);
                        self.last_new = Instant::now();
                        self.outage = false;
                        got_new = true;
                    }
                    Err(e) => {
                        tracing::warn!("segment {} is not playable: {e}", seg.seq);
                        return Cycle::Done(LiveEnd::Failed(format_text()));
                    }
                },
                Err(Stop::Cancelled) => return Cycle::Done(LiveEnd::Cancelled),
                Err(Stop::Expired) => return self.wait_for_retarget().await,
                Err(Stop::Gone) => self.last = Some(seg.seq),
                Err(Stop::Net(e)) => {
                    // Skipped after its retries: the broadcast moves on without it.
                    tracing::debug!("skipping segment {}: {e}", seg.seq);
                    self.last = Some(seg.seq);
                    self.outage = true;
                }
            }
        }
        if pl.ended {
            return Cycle::Done(LiveEnd::Ended);
        }
        let now = Instant::now();
        let stall = Duration::from_millis(self.target_ms) * LIVE_STALL;
        if now.duration_since(self.last_advance) >= stall {
            // The sequence has stood still: the link may be dead without saying so.
            self.notify_expired();
        }
        if !got_new && now.duration_since(self.last_new) >= self.give_up_after() {
            return Cycle::Done(self.fail_unreachable());
        }
        Cycle::Next(reload_delay(self.target_ms, got_new))
    }
}

#[cfg(test)]
#[path = "live_tests.rs"]
mod tests;
