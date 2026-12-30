//! Direct audio URLs through the yt-dlp sidecar.
//!
//! yt-dlp runs once per batch of up to five videos with `-f 251/140/… -J` (see `FORMATS`). It prints one
//! JSON object per video (`null` for a failed one) and `ERROR: [youtube] <id>: …` lines
//! on stderr, which become reasons in the app language. URLs live about six hours and are cached in
//! memory. yt-dlp rewrites its cookie file on exit, so every call gets a fresh temporary
//! copy of the cookies that is deleted right after the call. An id that is being resolved
//! already is not passed to a second yt-dlp: later callers wait for the first one's answer.

use std::collections::HashMap;
use std::ffi::OsString;
use std::fmt;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use mixtape_core::{TrackId, Unplayable, UnplayableKind, tr, trf};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::process::{Child, Command};
use tokio::sync::watch;

use crate::{Result, YtError};

/// Videos per yt-dlp process.
pub const BATCH_SIZE: usize = 5;
/// Wall-clock limit for one yt-dlp process.
pub const CALL_TIMEOUT: Duration = Duration::from_secs(30);
/// A cached URL is not handed out when it expires sooner than this.
const EXPIRY_MARGIN_SECS: u64 = 10 * 60;
/// Lifetime assumed when the URL carries no `expire=`.
const FALLBACK_TTL_SECS: u64 = 5 * 60 * 60;
const COOKIE_PREFIX: &str = "ytdlp-cookies-";
const NETSCAPE_HEADER: &str = "# Netscape HTTP Cookie File";
#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Container {
    /// itag 251, Opus in WebM.
    Webm,
    /// itag 140, AAC in MP4.
    M4a,
    /// A live broadcast: `url` is an HLS playlist (master or media), not a file.
    Hls,
}

impl Container {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Webm => "webm",
            Self::M4a => "m4a",
            Self::Hls => "hls",
        }
    }

    fn detect(ext: Option<&str>, itag: u32) -> Option<Self> {
        match (ext, itag) {
            (Some("webm"), _) => Some(Self::Webm),
            (Some("m4a" | "mp4"), _) => Some(Self::M4a),
            (_, 251) => Some(Self::Webm),
            (_, 140) => Some(Self::M4a),
            _ => None,
        }
    }
}

/// Opus 160k, then AAC 128k, then the smaller Opus/AAC streams and any audio in a
/// container the library accepts — some videos lack 251/140.
/// How long runs start without cookies after cookies failed where an anonymous run worked.
const ANON_FIRST_SECS: u64 = 30 * 60;

const FORMATS: &str = "251/140/250/249/139/bestaudio[ext=webm]/bestaudio[ext=m4a]";

/// Which kind of yt-dlp run gave a link: with the account's cookies or without them. A run
/// with no cookies set is `Anonymous`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum YtdlpRun {
    Signed,
    Anonymous,
}

/// A direct, time-limited audio URL for one video. For a live broadcast ([`Container::Hls`]) the
/// URL is an HLS playlist, `duration_ms` is 0 and `size` is `None`; `itag` is the chosen
/// format's, 0 for a master playlist.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedStream {
    pub url: String,
    pub itag: u32,
    pub container: Container,
    /// Exact `filesize`, else yt-dlp's `filesize_approx`.
    pub size: Option<u64>,
    pub duration_ms: u64,
    /// Unix seconds after which googlevideo rejects the URL.
    pub expires_at: u64,
}

impl ResolvedStream {
    /// A live broadcast: `url` is an HLS playlist to follow, not a file to fetch.
    pub fn is_live(&self) -> bool {
        self.container == Container::Hls
    }

    /// Whether the URL is still good enough to start a download at `now` (unix seconds).
    pub fn is_fresh(&self, now: u64) -> bool {
        now + EXPIRY_MARGIN_SECS < self.expires_at
    }
}

/// The answer of [`Resolve::resolve_batch`]: each id with its result, in order.
pub type BatchFuture<'a> =
    Pin<Box<dyn Future<Output = Vec<(TrackId, Result<ResolvedStream>)>> + Send + 'a>>;

/// The answer of [`Resolve::resolve_one`].
pub type ResolveFuture<'a> = Pin<Box<dyn Future<Output = Result<ResolvedStream>> + Send + 'a>>;

/// Something that turns a video id into a direct audio URL: yt-dlp on the desktop,
/// [`crate::direct::DirectResolver`] on Android.
pub trait Resolve: Send + Sync {
    fn resolve_one<'a>(&'a self, id: &'a TrackId) -> ResolveFuture<'a>;
    /// Forgets the cached URL, e.g. after googlevideo answered 403.
    fn invalidate(&self, id: &TrackId);
    /// A URL still in memory, without asking YouTube.
    fn cached(&self, _id: &TrackId) -> Option<ResolvedStream> {
        None
    }
    /// Several ids in one go where the resolver can batch them (one yt-dlp run); by default
    /// only the first id is resolved and the rest are left for later calls.
    fn resolve_batch<'a>(&'a self, ids: &'a [TrackId]) -> BatchFuture<'a> {
        Box::pin(async move {
            match ids.first() {
                Some(id) => vec![(id.clone(), self.resolve_one(id).await)],
                None => Vec::new(),
            }
        })
    }
}

impl Resolve for StreamResolver {
    fn resolve_one<'a>(&'a self, id: &'a TrackId) -> ResolveFuture<'a> {
        Box::pin(StreamResolver::resolve_one(self, id))
    }

    fn invalidate(&self, id: &TrackId) {
        StreamResolver::invalidate(self, id);
    }

    fn cached(&self, id: &TrackId) -> Option<ResolvedStream> {
        StreamResolver::cached(self, id)
    }

    fn resolve_batch<'a>(&'a self, ids: &'a [TrackId]) -> BatchFuture<'a> {
        Box::pin(StreamResolver::resolve(self, ids))
    }
}

/// Resolves video ids to audio URLs with yt-dlp, caching the results in memory.
pub struct StreamResolver {
    ytdlp: PathBuf,
    /// An updated yt-dlp (see `ytdlp_update`) that runs instead of the bundled one.
    ytdlp_override: Mutex<Option<OverrideExe>>,
    /// Counts every switch of the override; a batch is tagged with the one it ran with.
    override_generation: AtomicU64,
    /// Told after each batch which ids failed in every run (rollback of an updated yt-dlp).
    batch_hook: OnceLock<BatchHook>,
    deno: PathBuf,
    tmp_dir: PathBuf,
    timeout: Duration,
    cookies: Mutex<Option<String>>,
    cache: Mutex<HashMap<TrackId, CacheEntry>>,
    /// Ids a yt-dlp process is resolving right now; the answer arrives through the channel.
    inflight: Mutex<HashMap<TrackId, Pending>>,
    seq: AtomicU64,
    /// Gets the cookie file as yt-dlp left it, so what it refreshed is not lost with the copy.
    cookie_return: OnceLock<CookieReturn>,
    /// Unix seconds until which runs start without cookies (see `run_batch`); 0: with them.
    anon_until: AtomicU64,
}

type CookieReturn = Box<dyn Fn(&str) + Send + Sync>;

/// A cached URL and the kind of yt-dlp run that gave it (`None`: not known), dropped together.
struct CacheEntry {
    stream: ResolvedStream,
    run: Option<YtdlpRun>,
}

/// The ids of a batch that failed in every run, with a retryable error (empty: all fine), and
/// the generation of the updated yt-dlp the batch ran with (`None`: the bundled one ran).
type BatchHook = Box<dyn Fn(&[TrackId], Option<u64>) + Send + Sync>;

/// An updated yt-dlp the app verified, as the file looked then: if its size or time changes
/// (or it vanishes) the bundled one runs instead, until the app has verified it again.
#[derive(Debug, Clone)]
struct OverrideExe {
    path: PathBuf,
    size: u64,
    modified: Option<SystemTime>,
    generation: u64,
}

impl OverrideExe {
    fn intact(&self) -> bool {
        std::fs::metadata(&self.path).is_ok_and(|m| {
            m.is_file() && m.len() == self.size && m.modified().ok() == self.modified
        })
    }
}

/// The executable one batch runs with.
#[derive(Debug, Clone)]
struct ExeChoice {
    path: PathBuf,
    /// Set when it is the updated yt-dlp.
    generation: Option<u64>,
}

/// The answer for one id in flight: `None` until its yt-dlp process ends.
type Pending = watch::Receiver<Option<Result<ResolvedStream>>>;

impl fmt::Debug for StreamResolver {
    // Hand-written so cookie values never end up in logs.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("StreamResolver")
            .field("ytdlp", &self.ytdlp)
            .field("deno", &self.deno)
            .field("tmp_dir", &self.tmp_dir)
            .field("has_cookies", &lock(&self.cookies).is_some())
            .finish_non_exhaustive()
    }
}

impl StreamResolver {
    /// `tmp_dir` receives the short-lived cookie copies; leftovers from a crashed run are
    /// removed here.
    pub fn new(ytdlp: PathBuf, deno: PathBuf, tmp_dir: PathBuf) -> Self {
        purge_cookie_copies(&tmp_dir);
        Self {
            ytdlp,
            ytdlp_override: Mutex::new(None),
            override_generation: AtomicU64::new(0),
            batch_hook: OnceLock::new(),
            deno,
            tmp_dir,
            timeout: CALL_TIMEOUT,
            cookies: Mutex::new(None),
            cache: Mutex::new(HashMap::new()),
            inflight: Mutex::new(HashMap::new()),
            seq: AtomicU64::new(0),
            cookie_return: OnceLock::new(),
            anon_until: AtomicU64::new(0),
        }
    }

    /// Called after each yt-dlp run with its cookie file; set once.
    pub fn set_cookie_return(&self, hook: impl Fn(&str) + Send + Sync + 'static) {
        let _ = self.cookie_return.set(Box::new(hook));
    }

    /// Overrides the per-process limit (tests).
    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    /// The yt-dlp executable in use (also for SoundCloud / Bandcamp imports): the updated
    /// one if set and still exactly as it was verified, else the bundled one. Read again by
    /// every run, so a switch needs no restart.
    pub fn ytdlp(&self) -> PathBuf {
        self.current_exe().path
    }

    fn current_exe(&self) -> ExeChoice {
        let guard = lock(&self.ytdlp_override);
        match guard.as_ref() {
            Some(o) if o.intact() => ExeChoice {
                path: o.path.clone(),
                generation: Some(o.generation),
            },
            Some(o) => {
                tracing::warn!(path = %o.path.display(), "the updated yt-dlp changed or vanished, using the bundled one");
                ExeChoice {
                    path: self.ytdlp.clone(),
                    generation: None,
                }
            }
            None => ExeChoice {
                path: self.ytdlp.clone(),
                generation: None,
            },
        }
    }

    /// The generation of the updated yt-dlp that runs now; `None` when the bundled one does.
    pub fn override_generation(&self) -> Option<u64> {
        self.current_exe().generation
    }

    /// The yt-dlp that ships with the app.
    pub fn bundled_ytdlp(&self) -> &Path {
        &self.ytdlp
    }

    /// Runs `exe` (which the caller has just verified) instead of the bundled yt-dlp from
    /// now on; `None`: the bundled one again. Returns the new generation.
    pub fn set_ytdlp_override(&self, exe: Option<PathBuf>) -> u64 {
        let generation = self.override_generation.fetch_add(1, Ordering::Relaxed) + 1;
        let o = exe.and_then(|path| {
            let m = std::fs::metadata(&path).ok()?;
            Some(OverrideExe {
                size: m.len(),
                modified: m.modified().ok(),
                path,
                generation,
            })
        });
        *lock(&self.ytdlp_override) = o;
        generation
    }

    /// Called after each batch; set once.
    pub fn set_batch_hook(&self, hook: impl Fn(&[TrackId], Option<u64>) + Send + Sync + 'static) {
        let _ = self.batch_hook.set(Box::new(hook));
    }

    /// One anonymous run of `exe` on `ids`, bypassing the cache (smoke test of a candidate
    /// yt-dlp, and the check whether the previous one still works).
    pub async fn probe(
        &self,
        exe: &Path,
        ids: &[TrackId],
    ) -> Vec<(TrackId, Result<ResolvedStream>)> {
        let out = self.run_ytdlp_with(exe, ids, None).await;
        if let Some(f) = &out.failure {
            tracing::info!("yt-dlp probe: {f}");
        }
        attribute(ids, &out, now_unix())
    }

    /// Netscape `cookies.txt` text passed to yt-dlp, or `None` to resolve anonymously.
    pub fn set_cookies(&self, netscape: Option<String>) {
        *lock(&self.cookies) = netscape;
    }

    /// Resolves every id, at most [`BATCH_SIZE`] per yt-dlp process, cache first. Ids
    /// another call is resolving already are awaited instead of resolved twice.
    /// The result has one entry per input id, in input order.
    pub async fn resolve(&self, ids: &[TrackId]) -> Vec<(TrackId, Result<ResolvedStream>)> {
        let mut done: HashMap<TrackId, Result<ResolvedStream>> = HashMap::new();
        let mut todo: Vec<TrackId> = Vec::new();
        for id in ids {
            if !todo.contains(id) {
                todo.push(id.clone());
            }
        }
        while !todo.is_empty() {
            let now = now_unix();
            let mut claim = Claim {
                resolver: self,
                ids: Vec::new(),
            };
            let mut waits: Vec<(TrackId, Pending)> = Vec::new();
            {
                let mut inflight = lock(&self.inflight);
                for id in todo.drain(..) {
                    if let Some(s) = self.cache_get(&id, now) {
                        done.insert(id, Ok(s));
                    } else if let Some(rx) = inflight.get(&id) {
                        waits.push((id, rx.clone()));
                    } else {
                        let (tx, rx) = watch::channel(None);
                        inflight.insert(id.clone(), rx);
                        claim.ids.push((id, tx));
                    }
                }
            }
            let mine: Vec<TrackId> = claim.ids.iter().map(|(id, _)| id.clone()).collect();
            for chunk in mine.chunks(BATCH_SIZE) {
                let (results, runs) = self.run_batch(chunk).await;
                for (id, res) in results {
                    if let Ok(s) = &res {
                        self.cache_put_run(id.clone(), s.clone(), runs.get(&id).copied());
                    }
                    claim.publish(&id, &res);
                    done.insert(id, res);
                }
            }
            drop(claim);
            for (id, mut rx) in waits {
                let answer = rx
                    .wait_for(Option::is_some)
                    .await
                    .ok()
                    .and_then(|v| v.as_ref().map(clone_result));
                match answer {
                    Some(res) => {
                        done.insert(id, res);
                    }
                    // The call resolving it was dropped before the answer: try again.
                    None => todo.push(id),
                }
            }
        }
        ids.iter()
            .map(|id| {
                let res = match done.get(id) {
                    Some(r) => clone_result(r),
                    None => Err(no_data()),
                };
                (id.clone(), res)
            })
            .collect()
    }

    pub async fn resolve_one(&self, id: &TrackId) -> Result<ResolvedStream> {
        self.resolve(std::slice::from_ref(id))
            .await
            .pop()
            .map(|(_, r)| r)
            .unwrap_or_else(|| Err(no_data()))
    }

    /// A cached URL that is still fresh, without running yt-dlp.
    pub fn cached(&self, id: &TrackId) -> Option<ResolvedStream> {
        self.cache_get(id, now_unix())
    }

    /// The kind of yt-dlp run that gave the URL in the cache for `id`; `None` when there is
    /// no entry (never resolved, failed, invalidated, cleared, pruned as stale).
    pub fn served_by(&self, id: &TrackId) -> Option<YtdlpRun> {
        lock(&self.cache).get(id).and_then(|e| e.run)
    }

    /// Forgets the cached URL (and the run that gave it), e.g. after googlevideo answered 403.
    pub fn invalidate(&self, id: &TrackId) {
        lock(&self.cache).remove(id);
    }

    pub fn clear_cache(&self) {
        lock(&self.cache).clear();
    }

    fn cache_get(&self, id: &TrackId, now: u64) -> Option<ResolvedStream> {
        let mut cache = lock(&self.cache);
        match cache.get(id) {
            Some(e) if e.stream.is_fresh(now) => Some(e.stream.clone()),
            Some(_) => {
                cache.remove(id);
                None
            }
            None => None,
        }
    }

    /// Stores a URL of unknown run and drops the entries that went stale meanwhile.
    #[cfg(test)]
    fn cache_put(&self, id: TrackId, stream: ResolvedStream) {
        self.cache_put_run(id, stream, None);
    }

    fn cache_put_run(&self, id: TrackId, stream: ResolvedStream, run: Option<YtdlpRun>) {
        let now = now_unix();
        let mut cache = lock(&self.cache);
        cache.retain(|_, e| e.stream.is_fresh(now));
        cache.insert(id, CacheEntry { stream, run });
    }

    /// One pass over `ids` (at most [`BATCH_SIZE`]): the results, and for every id that
    /// succeeded the kind of run that gave it.
    async fn run_batch(
        &self,
        ids: &[TrackId],
    ) -> (
        Vec<(TrackId, Result<ResolvedStream>)>,
        HashMap<TrackId, YtdlpRun>,
    ) {
        // Ids go into yt-dlp's arguments; one that is not a plain id never gets there.
        if ids.iter().any(|id| !id.is_safe()) {
            let (safe, bad): (Vec<TrackId>, Vec<TrackId>) =
                ids.iter().cloned().partition(TrackId::is_safe);
            let mut out: Vec<(TrackId, Result<ResolvedStream>)> = bad
                .into_iter()
                .map(|id| {
                    let reason = trf!(
                        "invalid id {id}",
                        "неправильний id {id}",
                        "неверный id {id}"
                    );
                    (id, Err(YtError::Unavailable(reason)))
                })
                .collect();
            let mut runs = HashMap::new();
            if !safe.is_empty() {
                let (rest, rest_runs) = Box::pin(self.run_batch(&safe)).await;
                out.extend(rest);
                runs = rest_runs;
            }
            return (out, runs);
        }
        let started = Instant::now();
        let exe = self.current_exe();
        let has_cookies = lock(&self.cookies).is_some();
        // YouTube keeps breaking the signed-in clients yt-dlp picks with cookies («The page
        // needs to be reloaded», a player whose challenge fails so only images are left and the
        // format «is not available»), while the same track resolves anonymously. So a failure
        // of one kind of run is retried with the other; only a refused sign-in, a rate limit
        // and a dead network are final. After cookies failed where an anonymous run worked,
        // runs start anonymous for a while, so a track doesn't wait for a run bound to fail.
        let anon_first = has_cookies && now_unix() < self.anon_until.load(Ordering::Relaxed);
        let mut results = if anon_first {
            self.run_plain(&exe, ids).await
        } else {
            self.run_signed(&exe, ids).await
        };
        // With no cookies set, the "signed" run is anonymous too.
        let first_run = if anon_first || !has_cookies {
            YtdlpRun::Anonymous
        } else {
            YtdlpRun::Signed
        };
        let mut runs: HashMap<TrackId, YtdlpRun> = results
            .iter()
            .filter(|(_, r)| r.is_ok())
            .map(|(id, _)| (id.clone(), first_run))
            .collect();
        if has_cookies {
            let retry_ids: Vec<TrackId> = results
                .iter()
                .filter(|(_, r)| matches!(r, Err(e) if retry_other_run(e, anon_first)))
                .map(|(id, _)| id.clone())
                .collect();
            if !retry_ids.is_empty() {
                tracing::warn!(
                    retried = retry_ids.len(),
                    anon_first,
                    "yt-dlp failed, retrying {}",
                    if anon_first {
                        "with cookies"
                    } else {
                        "anonymously"
                    }
                );
                let second = if anon_first {
                    self.run_signed(&exe, &retry_ids).await
                } else {
                    self.run_plain(&exe, &retry_ids).await
                };
                let second_run = if anon_first {
                    YtdlpRun::Signed
                } else {
                    YtdlpRun::Anonymous
                };
                let mut rescued = 0;
                for (id, res) in second {
                    if res.is_ok()
                        && let Some(slot) = results.iter_mut().find(|(rid, _)| *rid == id)
                    {
                        slot.1 = res;
                        runs.insert(id, second_run);
                        rescued += 1;
                    }
                }
                if !anon_first && rescued > 0 {
                    self.anon_until
                        .store(now_unix() + ANON_FIRST_SECS, Ordering::Relaxed);
                    tracing::info!(
                        minutes = ANON_FIRST_SECS / 60,
                        "yt-dlp runs start without cookies for a while"
                    );
                }
            }
        }
        if let Some(hook) = self.batch_hook.get() {
            let failed: Vec<TrackId> = results
                .iter()
                .filter(|(_, r)| matches!(r, Err(e) if retry_anonymously(e)))
                .map(|(id, _)| id.clone())
                .collect();
            hook(&failed, exe.generation);
        }
        let ok = results.iter().filter(|(_, r)| r.is_ok()).count();
        tracing::debug!(
            batch = ids.len(),
            ok,
            elapsed_ms = started.elapsed().as_millis() as u64,
            "yt-dlp batch resolved"
        );
        (results, runs)
    }

    /// One yt-dlp run without cookies.
    async fn run_plain(
        &self,
        exe: &ExeChoice,
        ids: &[TrackId],
    ) -> Vec<(TrackId, Result<ResolvedStream>)> {
        let out = self.run_ytdlp_with(&exe.path, ids, None).await;
        if let Some(f) = &out.failure {
            tracing::warn!("yt-dlp: {f}");
        }
        attribute(ids, &out, now_unix())
    }

    /// One yt-dlp run with a copy of the cookies (none set: an anonymous run), handing the
    /// copy as yt-dlp left it to the cookie hook.
    async fn run_signed(
        &self,
        exe: &ExeChoice,
        ids: &[TrackId],
    ) -> Vec<(TrackId, Result<ResolvedStream>)> {
        let cookies = match self.write_cookie_copy().await {
            Ok(c) => c,
            Err(e) => {
                let reason = trf!(
                    "couldn't prepare cookies: {e}",
                    "не вдалося підготувати cookies: {e}",
                    "не удалось подготовить cookies для yt-dlp: {e}",
                );
                return ids
                    .iter()
                    .map(|id| (id.clone(), Err(YtError::Tool(reason.clone()))))
                    .collect();
            }
        };
        let out = self
            .run_ytdlp_with(&exe.path, ids, cookies.as_ref().map(CookieCopy::path))
            .await;
        if let (Some(copy), Some(hook)) = (&cookies, self.cookie_return.get())
            && let Ok(text) = tokio::fs::read_to_string(copy.path()).await
        {
            hook(&text);
        }
        drop(cookies);
        if let Some(f) = &out.failure {
            tracing::warn!("yt-dlp: {f}");
        }
        attribute(ids, &out, now_unix())
    }

    async fn write_cookie_copy(&self) -> std::io::Result<Option<CookieCopy>> {
        let Some(text) = lock(&self.cookies).clone() else {
            return Ok(None);
        };
        tokio::fs::create_dir_all(&self.tmp_dir).await?;
        let n = self.seq.fetch_add(1, Ordering::Relaxed);
        let name = format!(
            "{COOKIE_PREFIX}{}-{n}-{:08x}.txt",
            std::process::id(),
            fastrand::u32(..)
        );
        // The guard exists before the write, so even a partial file is removed.
        let copy = CookieCopy(self.tmp_dir.join(name));
        let body = if text.trim_start().starts_with('#') {
            text
        } else {
            format!("{NETSCAPE_HEADER}\n{text}")
        };
        tokio::fs::write(copy.path(), body).await?;
        Ok(Some(copy))
    }

    async fn run_ytdlp_with(
        &self,
        exe: &Path,
        ids: &[TrackId],
        cookies: Option<&Path>,
    ) -> RunOutput {
        if let Err(e) = tokio::fs::create_dir_all(&self.tmp_dir).await {
            return RunOutput::failed(trf!(
                "couldn't create the temporary folder: {e}",
                "не вдалося створити тимчасову папку: {e}",
                "не удалось создать временную папку: {e}",
            ));
        }
        let mut cmd = ytdlp_command(exe, &self.tmp_dir);
        if let Some(path) = cookies {
            cmd.arg("--cookies").arg(path);
        }
        let mut runtime = OsString::from("deno:");
        runtime.push(&self.deno);
        cmd.arg("--js-runtimes")
            .arg(runtime)
            .args([
                "-f",
                FORMATS,
                "-J",
                "--no-warnings",
                "--no-playlist",
                "--ignore-errors",
                // A live broadcast has no format the selector names: answer it anyway (live HLS).
                "--ignore-no-formats-error",
            ])
            .args(["--encoding", "utf-8", "--"])
            .args(
                ids.iter()
                    .map(|id| format!("https://www.youtube.com/watch?v={id}")),
            )
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        #[cfg(windows)]
        cmd.creation_flags(CREATE_NO_WINDOW);

        let mut child = match cmd.spawn() {
            Ok(c) => c,
            Err(e) => {
                return RunOutput::failed(trf!(
                    "couldn't start: {e}",
                    "не вдалося запустити: {e}",
                    "не удалось запустить yt-dlp: {e}",
                ));
            }
        };
        spawned(&child);
        let pid = child.id();
        let mut guard = TreeGuard(pid);
        let mut stdout = child.stdout.take();
        let mut stderr = child.stderr.take();
        let mut out = Vec::new();
        let mut err = Vec::new();
        let finished = tokio::time::timeout(self.timeout, async {
            let (_, _, status) = tokio::join!(
                read_all(&mut stdout, &mut out),
                read_all(&mut stderr, &mut err),
                child.wait()
            );
            status
        })
        .await;
        guard.disarm();
        let failure = match finished {
            Ok(Ok(_)) => None,
            Ok(Err(e)) => Some(trf!(
                "wait failed: {e}",
                "помилка очікування: {e}",
                "ошибка ожидания yt-dlp: {e}"
            )),
            Err(_) => {
                kill_tree(pid, &mut child).await;
                let secs = self.timeout.as_secs();
                Some(trf!(
                    "no answer in {secs} s",
                    "немає відповіді за {secs} с",
                    "yt-dlp не ответил за {secs} с",
                ))
            }
        };
        RunOutput {
            stdout: String::from_utf8_lossy(&out).into_owned(),
            stderr: String::from_utf8_lossy(&err).into_owned(),
            failure,
        }
    }
}

/// Ids one `resolve` call took on. Whatever it did not answer leaves the in-flight map when
/// the call ends or is dropped, so the waiters retry instead of hanging.
struct Claim<'a> {
    resolver: &'a StreamResolver,
    ids: Vec<(TrackId, watch::Sender<Option<Result<ResolvedStream>>>)>,
}

impl Claim<'_> {
    /// Hands the answer for `id` to everyone waiting for it.
    fn publish(&mut self, id: &TrackId, res: &Result<ResolvedStream>) {
        let Some(i) = self.ids.iter().position(|(c, _)| c == id) else {
            return;
        };
        let (id, tx) = self.ids.swap_remove(i);
        lock(&self.resolver.inflight).remove(&id);
        tx.send_replace(Some(clone_result(res)));
    }
}

impl Drop for Claim<'_> {
    fn drop(&mut self) {
        let mut inflight = lock(&self.resolver.inflight);
        for (id, _) in &self.ids {
            inflight.remove(id);
        }
    }
}

/// What one yt-dlp process left behind.
#[derive(Debug, Default)]
struct RunOutput {
    stdout: String,
    stderr: String,
    /// The process did not start or did not finish in time.
    failure: Option<String>,
}

impl RunOutput {
    fn failed(reason: String) -> Self {
        Self {
            failure: Some(reason),
            ..Self::default()
        }
    }
}

/// Temporary cookie file, removed when dropped.
struct CookieCopy(PathBuf);

impl CookieCopy {
    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for CookieCopy {
    fn drop(&mut self) {
        if let Err(e) = std::fs::remove_file(&self.0)
            && e.kind() != std::io::ErrorKind::NotFound
        {
            tracing::warn!("не удалось удалить временную копию cookies: {e}");
        }
    }
}

fn purge_cookie_copies(dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        if entry
            .file_name()
            .to_string_lossy()
            .starts_with(COOKIE_PREFIX)
        {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

async fn read_all<R: AsyncRead + Unpin>(src: &mut Option<R>, buf: &mut Vec<u8>) {
    if let Some(r) = src {
        let _ = r.read_to_end(buf).await;
    }
}

/// Told about every yt-dlp process as it starts (Mixtape's engine puts them into its job,
/// so they end with it). Set once per process; no-op when nobody set it.
#[cfg(windows)]
static SPAWN_HOOK: OnceLock<SpawnHook> = OnceLock::new();

#[cfg(windows)]
pub type SpawnHook = fn(std::os::windows::io::RawHandle);

#[cfg(windows)]
pub fn set_spawn_hook(hook: SpawnHook) {
    let _ = SPAWN_HOOK.set(hook);
}

fn spawned(child: &Child) {
    #[cfg(windows)]
    if let (Some(hook), Some(handle)) = (SPAWN_HOOK.get(), child.raw_handle()) {
        hook(handle);
    }
}

/// A yt-dlp command hardened against the user's environment: no config files
/// (a `yt-dlp.conf` next to the exe, in `%APPDATA%` or in the working directory could add
/// `--exec` or change output paths) and no plugins, run in `work_dir` (the app's own
/// temporary folder, which must exist) instead of whatever directory the app started in.
/// Callers put `--` before URLs and ids.
pub fn ytdlp_command(exe: &Path, work_dir: &Path) -> Command {
    let mut cmd = Command::new(exe);
    cmd.args(["--ignore-config", "--no-plugin-dirs"])
        .current_dir(work_dir);
    cmd
}

/// `%SystemRoot%\System32\<name>`, so a same-named program in the working directory or on
/// `PATH` never runs instead.
#[cfg(windows)]
pub fn system32(name: &str) -> PathBuf {
    let root = std::env::var_os("SystemRoot")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
    root.join("System32").join(name)
}

/// Kills the child's whole process tree if dropped while armed: when the future that runs
/// yt-dlp is cancelled, `kill_on_drop` alone would stop only the PyInstaller launcher and
/// leave Python (and deno) running.
struct TreeGuard(Option<u32>);

impl TreeGuard {
    /// The process has exited or is handled elsewhere: its PID may be reused, never kill by it.
    fn disarm(&mut self) {
        self.0 = None;
    }
}

impl Drop for TreeGuard {
    fn drop(&mut self) {
        #[cfg(windows)]
        if let Some(pid) = self.0.take() {
            use std::os::windows::process::CommandExt as _;
            // Waits (taskkill takes tens of milliseconds): the tree must be walked before
            // `kill_on_drop` takes the launcher down and orphans its children. Only cancelled
            // calls get here.
            let _ = std::process::Command::new(system32("taskkill.exe"))
                .args(["/T", "/F", "/PID", &pid.to_string()])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .creation_flags(CREATE_NO_WINDOW)
                .status();
        }
    }
}

/// yt-dlp.exe is a PyInstaller bundle that runs Python (and deno) as child processes,
/// so the whole tree is killed by PID, not just the launcher.
async fn kill_tree(pid: Option<u32>, child: &mut Child) {
    #[cfg(windows)]
    if let Some(pid) = pid {
        let mut taskkill = Command::new(system32("taskkill.exe"));
        taskkill
            .args(["/T", "/F", "/PID", &pid.to_string()])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW);
        let _ = tokio::time::timeout(Duration::from_secs(5), taskkill.status()).await;
    }
    #[cfg(not(windows))]
    let _ = pid;
    let _ = child.kill().await;
}

/// Runs a prepared sidecar command (see [`ytdlp_command`]) without a console window and
/// collects its output. After `timeout`, or when the returned future is dropped, the whole
/// process tree is killed. `Err` carries a reason in the app
/// language when the process did not start or did not finish; the exit code is not checked.
pub async fn run_capture(
    mut cmd: Command,
    timeout: Duration,
) -> std::result::Result<(String, String), String> {
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);
    let mut child = cmd.spawn().map_err(|e| {
        trf!(
            "couldn't start yt-dlp: {e}",
            "не вдалося запустити yt-dlp: {e}",
            "не удалось запустить yt-dlp: {e}"
        )
    })?;
    spawned(&child);
    let pid = child.id();
    let mut guard = TreeGuard(pid);
    let mut stdout = child.stdout.take();
    let mut stderr = child.stderr.take();
    let mut out = Vec::new();
    let mut err = Vec::new();
    let finished = tokio::time::timeout(timeout, async {
        let (_, _, status) = tokio::join!(
            read_all(&mut stdout, &mut out),
            read_all(&mut stderr, &mut err),
            child.wait()
        );
        status
    })
    .await;
    // From here on the timeout branch kills the tree itself, and an exited process's PID
    // could soon belong to someone else.
    guard.disarm();
    match finished {
        Ok(Ok(_)) => Ok((
            String::from_utf8_lossy(&out).into_owned(),
            String::from_utf8_lossy(&err).into_owned(),
        )),
        Ok(Err(e)) => Err(trf!(
            "yt-dlp wait failed: {e}",
            "помилка очікування yt-dlp: {e}",
            "ошибка ожидания yt-dlp: {e}"
        )),
        Err(_) => {
            kill_tree(pid, &mut child).await;
            let secs = timeout.as_secs();
            Err(trf!(
                "yt-dlp didn't answer in {secs} s",
                "yt-dlp не відповів за {secs} с",
                "yt-dlp не ответил за {secs} с"
            ))
        }
    }
}

/// Matches yt-dlp's JSON lines and error lines to the requested ids.
fn attribute(ids: &[TrackId], out: &RunOutput, now: u64) -> Vec<(TrackId, Result<ResolvedStream>)> {
    let mut streams: HashMap<String, Result<ResolvedStream>> = HashMap::new();
    for line in out.stdout.lines().map(str::trim) {
        if line.is_empty() || line == "null" {
            continue;
        }
        match serde_json::from_str::<Value>(line) {
            Ok(v) => {
                if let Some(id) = v.get("id").and_then(Value::as_str) {
                    streams.insert(id.to_owned(), parse_info(&v, now));
                }
            }
            Err(e) => tracing::warn!("yt-dlp вывел не JSON: {e}"),
        }
    }

    let mut by_id: HashMap<String, String> = HashMap::new();
    let mut general: Option<String> = None;
    for line in out.stderr.lines() {
        match parse_error_line(line) {
            Some((Some(id), msg)) => {
                by_id.entry(id.to_owned()).or_insert_with(|| msg.to_owned());
            }
            Some((None, msg)) => general = Some(msg.to_owned()),
            None => {}
        }
    }
    if general.is_none() {
        // A crash prints a traceback instead of an ERROR line; its last line says the most.
        general = out
            .stderr
            .lines()
            .map(str::trim)
            .rfind(|l| !l.is_empty() && !l.starts_with("ERROR:"))
            .map(str::to_owned);
    }

    ids.iter()
        .map(|id| {
            let res = if let Some(r) = streams.remove(id.as_str()) {
                r
            } else if let Some(msg) = by_id.get(id.as_str()) {
                Err(classify(msg))
            } else if let Some(f) = &out.failure {
                Err(YtError::Tool(f.clone()))
            } else if let Some(msg) = &general {
                // Not attributed to a video: it may not be about this one, so it never marks.
                Err(without_verdict(classify(msg)))
            } else {
                Err(no_data())
            };
            (id.clone(), res)
        })
        .collect()
}

/// A refusal read from a line that names no video says nothing for good about any one video:
/// it stays a transient `Unavailable` with the kind's label.
fn without_verdict(e: YtError) -> YtError {
    match e {
        YtError::Unplayable(u) => YtError::Unavailable(u.kind.label().to_owned()),
        other => other,
    }
}

/// yt-dlp printed nothing about a video.
pub fn no_data() -> YtError {
    YtError::Tool(
        tr(
            "returned no video data",
            "не повернув даних про відео",
            "не вернул данные о видео",
        )
        .into(),
    )
}

/// Builds a [`ResolvedStream`] from one `-J` object.
fn parse_info(v: &Value, now: u64) -> Result<ResolvedStream> {
    if is_live_info(v) {
        return parse_live_info(v, now);
    }
    let f = selected_format(v).ok_or_else(|| {
        // The run passes `--ignore-no-formats-error` (a live video has no format the `-f`
        // selector knows), so what used to be an `ERROR:` line arrives as an object with no
        // selected format: say what the line said.
        if v.get("formats").is_some_and(Value::is_array) {
            return classify(if v["live_status"].as_str() == Some("is_upcoming") {
                "This live event will begin soon"
            } else {
                "Requested format is not available"
            });
        }
        YtError::Parse(
            tr(
                "yt-dlp picked no format",
                "у відповіді yt-dlp немає вибраного формату",
                "в ответе yt-dlp нет выбранного формата",
            )
            .into(),
        )
    })?;
    let url = f
        .get("url")
        .and_then(Value::as_str)
        .ok_or_else(|| {
            YtError::Parse(
                tr(
                    "yt-dlp gave no stream link",
                    "у відповіді yt-dlp немає посилання на потік",
                    "в ответе yt-dlp нет ссылки на поток",
                )
                .into(),
            )
        })?
        .to_owned();
    let format_id = f
        .get("format_id")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let digits: String = format_id.chars().take_while(char::is_ascii_digit).collect();
    let itag: u32 = digits.parse().map_err(|_| {
        YtError::Parse(trf!(
            "unknown yt-dlp format: {format_id:?}",
            "незрозумілий формат yt-dlp: {format_id:?}",
            "непонятный формат yt-dlp: {format_id:?}",
        ))
    })?;
    let container =
        Container::detect(f.get("ext").and_then(Value::as_str), itag).ok_or_else(|| {
            YtError::Parse(trf!(
                "unexpected format {format_id}",
                "неочікуваний формат {format_id}",
                "неожиданный формат {format_id}",
            ))
        })?;
    let size = as_u64(f.get("filesize")).or_else(|| as_u64(f.get("filesize_approx")));
    let duration_ms = v
        .get("duration")
        .and_then(Value::as_f64)
        .map(|d| (d * 1000.0).round() as u64)
        .unwrap_or(0);
    let expires_at = parse_expire(&url).unwrap_or(now + FALLBACK_TTL_SECS);
    Ok(ResolvedStream {
        url,
        itag,
        container,
        size,
        duration_ms,
        expires_at,
    })
}

/// yt-dlp describes a broadcast that is on air now.
fn is_live_info(v: &Value) -> bool {
    v["is_live"].as_bool() == Some(true) || v["live_status"].as_str() == Some("is_live")
}

pub(crate) fn live_unavailable() -> YtError {
    YtError::Unavailable(
        tr(
            "No playable stream for this broadcast",
            "Немає потоку для цієї трансляції",
            "Нет потока для этой трансляции",
        )
        .to_owned(),
    )
}

/// A live broadcast: its HLS format, picked by [`pick_live_format`], becomes a
/// [`Container::Hls`] stream (a playlist to follow, no duration, no size).
fn parse_live_info(v: &Value, now: u64) -> Result<ResolvedStream> {
    let f =
        pick_live_format(v.get("formats").unwrap_or(&Value::Null)).ok_or_else(live_unavailable)?;
    let url = f["url"].as_str().ok_or_else(live_unavailable)?.to_owned();
    let digits: String = f["format_id"]
        .as_str()
        .unwrap_or_default()
        .chars()
        .take_while(char::is_ascii_digit)
        .collect();
    Ok(ResolvedStream {
        expires_at: parse_expire(&url).unwrap_or(now + FALLBACK_TTL_SECS),
        itag: digits.parse().unwrap_or(0),
        container: Container::Hls,
        size: None,
        duration_ms: 0,
        url,
    })
}

/// The HLS format to follow for a broadcast: an audio-only one (`vcodec == "none"`) with the
/// highest `abr`, ties (and a missing `abr`, which YouTube leaves out) to itag 234; else the
/// `m3u8*` format with the lowest `tbr`, whose video the demuxer drops. Formats without a URL
/// are not considered.
pub(crate) fn pick_live_format(formats: &Value) -> Option<&Value> {
    let hls: Vec<&Value> = formats
        .as_array()?
        .iter()
        .filter(|f| f["url"].as_str().is_some())
        .filter(|f| {
            f["protocol"]
                .as_str()
                .is_some_and(|p| p.starts_with("m3u8"))
        })
        .collect();
    let itag = |f: &Value| -> u32 {
        f["format_id"]
            .as_str()
            .unwrap_or_default()
            .chars()
            .take_while(char::is_ascii_digit)
            .collect::<String>()
            .parse()
            .unwrap_or(0)
    };
    let abr = |f: &Value| f["abr"].as_f64().unwrap_or(0.0);
    let audio = hls
        .iter()
        .copied()
        .filter(|f| f["vcodec"].as_str() == Some("none"))
        .max_by(|a, b| {
            abr(a)
                .total_cmp(&abr(b))
                .then((itag(a) == 234).cmp(&(itag(b) == 234)))
        });
    audio.or_else(|| {
        hls.into_iter().min_by(|a, b| {
            let tbr = |f: &Value| f["tbr"].as_f64().unwrap_or(f64::MAX);
            // HE-AAC last: our decoder plays only its lower half of the frequencies.
            let he = |f: &Value| matches!(f["acodec"].as_str(), Some("mp4a.40.5" | "mp4a.40.29"));
            he(a).cmp(&he(b)).then(tbr(a).total_cmp(&tbr(b)))
        })
    })
}

/// The format yt-dlp picked: the top level for a single format, else the first
/// downloadable entry of `requested_downloads` / `requested_formats` (audio first).
fn selected_format(v: &Value) -> Option<&Value> {
    let has_url = |f: &Value| f.get("url").and_then(Value::as_str).is_some();
    if has_url(v) && v.get("format_id").is_some() {
        return Some(v);
    }
    for key in ["requested_downloads", "requested_formats"] {
        let Some(list) = v.get(key).and_then(Value::as_array) else {
            continue;
        };
        let audio = list
            .iter()
            .find(|f| has_url(f) && f.get("vcodec").and_then(Value::as_str) == Some("none"));
        if let Some(f) = audio.or_else(|| list.iter().find(|f| has_url(f))) {
            return Some(f);
        }
    }
    None
}

fn as_u64(v: Option<&Value>) -> Option<u64> {
    let v = v?;
    v.as_u64()
        .or_else(|| v.as_f64().filter(|f| *f >= 0.0).map(|f| f as u64))
}

/// Unix seconds from googlevideo's `expire=` query parameter (or the older `/expire/<n>/`).
pub fn parse_expire(url: &str) -> Option<u64> {
    if let Some((_, query)) = url.split_once('?') {
        let found = query
            .split('&')
            .find_map(|kv| kv.strip_prefix("expire="))
            .and_then(|n| n.parse().ok());
        if found.is_some() {
            return found;
        }
    }
    let rest = &url[url.find("/expire/")? + "/expire/".len()..];
    rest.split('/').next()?.parse().ok()
}

/// Splits `ERROR: [youtube] <id>: <message>` into the video id (when present) and message.
fn parse_error_line(line: &str) -> Option<(Option<&str>, &str)> {
    let rest = line.trim().strip_prefix("ERROR:")?.trim_start();
    if let Some(after) = rest.strip_prefix('[')
        && let Some(end) = after.find(']')
    {
        let tail = after[end + 1..].trim_start();
        if let Some((id, msg)) = tail.split_once(": ")
            && is_video_id(id)
        {
            return Some((Some(id), msg.trim()));
        }
        return Some((None, tail));
    }
    Some((None, rest))
}

fn is_video_id(s: &str) -> bool {
    s.len() == 11
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// The text a mark keeps for a yt-dlp message: the message without its `Video unavailable.`
/// lead-in (yt-dlp's own English words), at most 300 characters.
fn reason_text(message: &str) -> String {
    let line = message.trim();
    let rest = match line.get(..18) {
        Some(head) if head.eq_ignore_ascii_case("video unavailable.") => line[18..].trim(),
        _ => "",
    };
    let text = if rest.is_empty() { line } else { rest };
    text.chars().take(300).collect()
}

/// Turns a yt-dlp error message into an error with a reason people understand. Only the
/// messages that name a permanent refusal become [`YtError::Unplayable`]; «not available on
/// this app» (one client's refusal), «requested format is not available» and a bare «is not
/// available» stay the transient `Unavailable`.
pub fn classify(message: &str) -> YtError {
    let m = message.to_lowercase();
    let has = |needles: &[&str]| needles.iter().any(|n| m.contains(n));
    let unavailable = |s: &str| YtError::Unavailable(s.to_owned());
    let unplayable = |kind| YtError::Unplayable(Unplayable { kind, reason: reason_text(message) });

    if has(&[
        "not a bot",
        "http error 429",
        "too many requests",
        "rate-limited",
        "try again later",
    ]) {
        YtError::RateLimited
    } else if has(&["copyright", "umg", "content id", "who has blocked it"]) {
        unplayable(UnplayableKind::Copyright)
    } else if has(&["in your country", "geo restricted", "geo-restricted"]) {
        unplayable(UnplayableKind::Region)
    } else if has(&["requested format is not available"]) {
        unavailable(tr(
            "No suitable audio track",
            "Немає відповідної аудіодоріжки",
            "Нет подходящей аудиодорожки",
        ))
    } else if has(&["on this app", "latest version of youtube"]) {
        // One client's refusal; another client or yt-dlp's next try may play it.
        unavailable(tr("Video unavailable", "Відео недоступне", "Видео недоступно"))
    } else if has(&["private video"]) {
        unplayable(UnplayableKind::Private)
    } else if has(&["members-only", "join this channel"]) {
        unplayable(UnplayableKind::MembersOnly)
    } else if has(&["premium"]) {
        unplayable(UnplayableKind::Premium)
    } else if has(&[
        "removed by the uploader",
        "has been removed",
        "was removed",
        "account associated with this video has been terminated",
        "terminated",
    ]) {
        unplayable(UnplayableKind::Removed)
    } else if has(&["premieres in", "live event will begin", "this live event"]) {
        unavailable(tr(
            "The stream or premiere hasn't started yet",
            "Трансляція або прем'єра ще не почалася",
            "Трансляция или премьера ещё не началась",
        ))
    } else if has(&["confirm your age", "age-restricted", "inappropriate for some users"]) {
        unplayable(UnplayableKind::Age)
    } else if has(&["video is unavailable", "no longer available"])
        || (has(&["video unavailable"]) && !has(&["not available", "isn't available"]))
    {
        unplayable(UnplayableKind::Removed)
    } else if has(&["video unavailable", "is not available", "isn't available"]) {
        unavailable(tr(
            "Video unavailable",
            "Відео недоступне",
            "Видео недоступно",
        ))
    } else if has(&[
        "sign in",
        "cookies are no longer valid",
        "login required",
        "--cookies",
    ]) {
        YtError::Auth
    } else {
        let line = message.trim();
        let short: String = line.chars().take(300).collect();
        YtError::Tool(if short.is_empty() {
            tr("unknown error", "невідома помилка", "неизвестная ошибка").into()
        } else {
            short
        })
    }
}

/// Whether a failure of the first run is worth a second run of the other kind. After a run
/// with cookies, an `Unplayable` is final: the takedown is the same for everyone, and region,
/// age, members and Premium get no better without the account. After an anonymous run (the
/// window after cookies failed) the account may be what the track needs, so it is tried.
fn retry_other_run(e: &YtError, anon_first: bool) -> bool {
    retry_anonymously(e) || (anon_first && matches!(e, YtError::Unplayable(_)))
}

/// A failure of a run with cookies that a run without them may not share. An `Unplayable`
/// is not one.
fn retry_anonymously(e: &YtError) -> bool {
    matches!(
        e,
        YtError::Tool(_) | YtError::Unavailable(_) | YtError::Parse(_)
    )
}

pub(crate) fn clone_result(r: &Result<ResolvedStream>) -> Result<ResolvedStream> {
    match r {
        Ok(s) => Ok(s.clone()),
        Err(e) => Err(clone_err(e)),
    }
}

fn clone_err(e: &YtError) -> YtError {
    match e {
        YtError::Network(s) => YtError::Network(s.clone()),
        YtError::Auth => YtError::Auth,
        YtError::RateLimited => YtError::RateLimited,
        YtError::Unavailable(s) => YtError::Unavailable(s.clone()),
        YtError::Unplayable(u) => YtError::Unplayable(u.clone()),
        YtError::Parse(s) => YtError::Parse(s.clone()),
        YtError::Tool(s) => YtError::Tool(s.clone()),
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    const BATCH_JSONL: &str = include_str!("../tests/fixtures/ytdlp_batch.jsonl");
    const NOW: u64 = 1_792_200_000;

    fn ids(list: &[&str]) -> Vec<TrackId> {
        list.iter().map(|s| TrackId::new(*s)).collect()
    }

    fn unavailable(e: &YtError) -> &str {
        match e {
            YtError::Unavailable(s) => s,
            other => panic!("expected Unavailable, got {other:?}"),
        }
    }

    fn live_format(
        id: &str,
        protocol: &str,
        vcodec: &str,
        abr: Option<f64>,
        tbr: Option<f64>,
    ) -> Value {
        let mut f = serde_json::json!({
            "format_id": id,
            "protocol": protocol,
            "vcodec": vcodec,
            "url": format!("https://manifest.googlevideo.com/api/manifest/hls_playlist/expire/1796956484/itag/{id}/playlist/index.m3u8"),
        });
        if let Some(a) = abr {
            f["abr"] = a.into();
        }
        if let Some(t) = tbr {
            f["tbr"] = t.into();
        }
        f
    }

    fn live_info(formats: Vec<Value>) -> Value {
        serde_json::json!({ "id": "rFZHOHl-L8A", "is_live": true, "live_status": "is_live", "formats": formats })
    }

    #[test]
    fn a_live_ytdlp_answer_becomes_an_hls_stream() {
        let path = format!("{}/tests/fixtures/ytdlp_live.json", env!("CARGO_MANIFEST_DIR"));
        let v: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        let s = parse_info(&v, NOW).unwrap();
        assert_eq!(s.container, Container::Hls);
        assert_eq!(s.container.as_str(), "hls");
        assert!(s.is_live());
        assert_eq!(
            s.itag, 234,
            "the audio-only rendition, whatever the selector left unselected"
        );
        assert_eq!(s.duration_ms, 0);
        assert_eq!(s.size, None);
        assert!(
            s.url.contains("/itag/234/") && s.url.ends_with("index.m3u8"),
            "{}",
            s.url
        );
        assert_eq!(Some(s.expires_at), parse_expire(&s.url));
        assert!(s.expires_at > 1_700_000_000);
    }

    #[test]
    fn a_vod_is_not_live() {
        let out = RunOutput {
            stdout: BATCH_JSONL.to_owned(),
            ..Default::default()
        };
        let res = attribute(&ids(&["dQw4w9WgXcQ"]), &out, NOW);
        let s = res[0].1.as_ref().unwrap();
        assert!(!s.is_live());
        assert_ne!(s.container, Container::Hls);
    }

    #[test]
    fn only_muxed_hls_formats_take_the_lowest_bitrate() {
        let v = live_info(vec![
            live_format("96", "m3u8_native", "avc1.640028", Some(0.0), Some(5000.0)),
            live_format("94", "m3u8_native", "avc1.4D401F", Some(0.0), Some(900.0)),
            live_format("93", "m3u8_native", "avc1.4D401E", None, Some(1500.0)),
            live_format("251", "https", "none", Some(160.0), None),
        ]);
        let s = parse_info(&v, NOW).unwrap();
        assert_eq!((s.container, s.itag), (Container::Hls, 94));
        // A lighter HE-AAC one gives way, unless it is all there is.
        let mut he = live_format("91", "m3u8_native", "avc1.42C00B", None, Some(200.0));
        he["acodec"] = "mp4a.40.5".into();
        let lc = live_format("93", "m3u8_native", "avc1.4D401E", None, Some(900.0));
        assert_eq!(parse_info(&live_info(vec![he.clone(), lc]), NOW).unwrap().itag, 93);
        assert_eq!(parse_info(&live_info(vec![he]), NOW).unwrap().itag, 91);
    }

    #[test]
    fn audio_only_beats_muxed_and_234_wins_a_tie() {
        let v = live_info(vec![
            live_format("91", "m3u8_native", "avc1.4D400C", Some(0.0), Some(100.0)),
            live_format("233", "m3u8_native", "none", None, None),
            live_format("234", "m3u8_native", "none", None, None),
        ]);
        assert_eq!(parse_info(&v, NOW).unwrap().itag, 234);
        // The order does not matter.
        let v = live_info(vec![
            live_format("234", "m3u8_native", "none", None, None),
            live_format("233", "m3u8_native", "none", None, None),
        ]);
        assert_eq!(parse_info(&v, NOW).unwrap().itag, 234);
        // A higher bitrate wins over the preferred itag.
        let v = live_info(vec![
            live_format("234", "m3u8_native", "none", Some(48.0), None),
            live_format("999", "m3u8_native", "none", Some(128.0), None),
        ]);
        assert_eq!(parse_info(&v, NOW).unwrap().itag, 999);
    }

    #[test]
    fn a_live_answer_without_an_hls_format_is_unavailable() {
        let v = live_info(vec![live_format("251", "https", "none", Some(160.0), None)]);
        let e = parse_info(&v, NOW).unwrap_err();
        assert!(unavailable(&e).contains("broadcast"), "{e:?}");
        // No formats at all, or an HLS format without a URL.
        assert!(matches!(
            parse_info(&live_info(vec![]), NOW),
            Err(YtError::Unavailable(_))
        ));
        let mut f = live_format("234", "m3u8_native", "none", None, None);
        f.as_object_mut().unwrap().remove("url");
        assert!(matches!(
            parse_info(&live_info(vec![f]), NOW),
            Err(YtError::Unavailable(_))
        ));
    }

    #[test]
    fn live_status_alone_marks_a_broadcast_and_is_upcoming_keeps_its_error() {
        let mut v = live_info(vec![live_format("234", "m3u8_native", "none", None, None)]);
        v.as_object_mut().unwrap().remove("is_live");
        assert_eq!(parse_info(&v, NOW).unwrap().container, Container::Hls);
        // `--ignore-no-formats-error` lets an upcoming broadcast through without formats: today's error.
        let up = serde_json::json!({ "id": "x", "is_live": false, "live_status": "is_upcoming", "formats": [] });
        assert_eq!(
            parse_info(&up, NOW).unwrap_err().to_string(),
            classify("This live event will begin in 2 hours").to_string()
        );
        // A finished broadcast with no matching format: the same error as any video without one.
        let done = serde_json::json!({ "id": "x", "is_live": false, "live_status": "post_live", "formats": [] });
        assert_eq!(
            parse_info(&done, NOW).unwrap_err().to_string(),
            classify("Requested format is not available").to_string()
        );
    }

    #[test]
    fn parses_fixture_batch() {
        let out = RunOutput {
            stdout: BATCH_JSONL.to_owned(),
            stderr: "ERROR: [youtube] xxxxxxxxxxx: Video unavailable. This video is unavailable\n"
                .into(),
            failure: None,
        };
        let res = attribute(
            &ids(&["dQw4w9WgXcQ", "xxxxxxxxxxx", "aaaaaaaaaaa"]),
            &out,
            NOW,
        );
        assert_eq!(res.len(), 3);

        let opus = res[0].1.as_ref().unwrap();
        assert_eq!(res[0].0.as_str(), "dQw4w9WgXcQ");
        assert_eq!(opus.itag, 251);
        assert_eq!(opus.container, Container::Webm);
        assert_eq!(opus.container.as_str(), "webm");
        assert_eq!(opus.size, Some(3_433_755));
        assert_eq!(opus.duration_ms, 213_000);
        assert_eq!(opus.expires_at, 1_792_223_306);
        assert!(
            opus.url
                .starts_with("https://rr1---sn-test.googlevideo.com/videoplayback?")
        );

        match res[1].1.as_ref().unwrap_err() {
            YtError::Unplayable(u) => {
                assert_eq!(u.kind, UnplayableKind::Removed);
                assert_eq!(u.reason, "This video is unavailable", "the lead-in is cut");
            }
            other => panic!("{other:?}"),
        }

        // No top-level url: taken from requested_downloads, size from filesize_approx.
        let aac = res[2].1.as_ref().unwrap();
        assert_eq!(aac.itag, 140);
        assert_eq!(aac.container, Container::M4a);
        assert_eq!(aac.size, Some(2_000_000));
        assert_eq!(aac.duration_ms, 180_500);
        assert_eq!(aac.expires_at, NOW + FALLBACK_TTL_SECS);
    }

    #[test]
    fn missing_ids_get_failure_or_general_error() {
        let ids = ids(&["dQw4w9WgXcQ", "bbbbbbbbbbb"]);
        let timeout = RunOutput::failed("no answer in 30 s".into());
        for (_, r) in attribute(&ids, &timeout, NOW) {
            assert!(matches!(r, Err(YtError::Tool(ref s)) if s.contains("30 s")));
        }
        let general = RunOutput {
            stderr: "ERROR: Unable to download API page: HTTP Error 429: Too Many Requests\n"
                .into(),
            ..RunOutput::default()
        };
        for (_, r) in attribute(&ids, &general, NOW) {
            assert!(matches!(r, Err(YtError::RateLimited)));
        }
        let crash = RunOutput {
            stderr: "Traceback (most recent call last):\n  ...\nKeyError: 'formats'\n".into(),
            ..RunOutput::default()
        };
        let res = attribute(&ids, &crash, NOW);
        assert!(matches!(&res[0].1, Err(YtError::Tool(s)) if s == "KeyError: 'formats'"));
    }

    #[test]
    fn error_lines_are_attributed() {
        assert_eq!(
            parse_error_line("ERROR: [youtube] dQw4w9WgXcQ: Private video. Sign in"),
            Some((Some("dQw4w9WgXcQ"), "Private video. Sign in"))
        );
        assert_eq!(
            parse_error_line("ERROR: [youtube:tab] Something odd: here"),
            Some((None, "Something odd: here"))
        );
        assert_eq!(
            parse_error_line("ERROR: plain failure"),
            Some((None, "plain failure"))
        );
        assert_eq!(parse_error_line("WARNING: ignored"), None);
    }

    /// The kind and reason of a permanent refusal; panics for anything else.
    fn gone(msg: &str) -> (UnplayableKind, String) {
        match classify(msg) {
            YtError::Unplayable(u) => (u.kind, u.reason),
            other => panic!("{msg}: expected Unplayable, got {other:?}"),
        }
    }

    #[test]
    fn classifies_errors() {
        use UnplayableKind::*;
        // Rate limits and the transient ones first; then permanent refusals with their kind.
        for msg in [
            "Sign in to confirm you're not a bot. Use --cookies-from-browser",
            "Sign in to confirm you\u{2019}re not a bot",
            "Unable to download webpage: HTTP Error 429: Too Many Requests",
            "This content isn't available, try again later. Your account has been rate-limited",
        ] {
            assert!(matches!(classify(msg), YtError::RateLimited), "{msg}");
        }
        let permanent = [
            (
                "Video unavailable. This video contains content from UMG, who has blocked it in your country on copyright grounds",
                Copyright,
            ),
            (
                "This video is no longer available due to a copyright claim by SomeLabel",
                Copyright,
            ),
            (
                "Video unavailable. The uploader has not made this video available in your country",
                Region,
            ),
            (
                "Private video. Sign in if you've been granted access to this video",
                Private,
            ),
            (
                "Join this channel to get access to members-only content like this video",
                MembersOnly,
            ),
            (
                "This video is only available to Music Premium members",
                Premium,
            ),
            (
                "Video unavailable. This video has been removed by the uploader",
                Removed,
            ),
            (
                "The uploader account associated with this video has been terminated",
                Removed,
            ),
            ("Video unavailable. The video was removed", Removed),
            ("Video unavailable", Removed),
            ("This video is unavailable", Removed),
            ("Sign in to confirm your age. This video may be inappropriate for some users.", Age),
            ("This video is age-restricted and only available on YouTube", Age),
        ];
        for (msg, kind) in permanent {
            assert_eq!(gone(msg).0, kind, "{msg}");
        }
        // Transient: another try, client or format may play it.
        for (msg, want) in [
            (
                "Requested format is not available. Use --list-formats",
                "No suitable audio track",
            ),
            ("Premieres in 3 hours", "The stream or premiere hasn't started yet"),
            ("This video is not available", "Video unavailable"),
            ("Video unavailable. This video is not available", "Video unavailable"),
            ("Video unavailable. This video is not available on this app", "Video unavailable"),
            ("This content is not available on this app. Watch on the latest version of YouTube.", "Video unavailable"),
            ("This video isn't available", "Video unavailable"),
        ] {
            match classify(msg) {
                YtError::Unavailable(got) => assert_eq!(got, want, "{msg}"),
                other => panic!("{msg}: expected a transient Unavailable, got {other:?}"),
            }
        }
        assert!(matches!(
            classify("The provided YouTube account cookies are no longer valid"),
            YtError::Auth
        ));
        assert!(matches!(classify("Sign in"), YtError::Auth), "a plain sign-in is still a dead sign-in");
        assert!(
            matches!(classify("Some new breakage"), YtError::Tool(s) if s == "Some new breakage")
        );
    }

    #[test]
    fn the_owners_takedown_line_keeps_yt_dlps_words() {
        let line = "Video unavailable. It was removed following a copyright removal request by Believe Distribution Service";
        let (kind, reason) = gone(line);
        assert_eq!(kind, UnplayableKind::Copyright);
        assert_eq!(reason, "It was removed following a copyright removal request by Believe Distribution Service");
        // The same line as the whole ERROR line yt-dlp prints.
        let full = format!("ERROR: [youtube] baAsUR851Eg: {line}");
        let (id, msg) = parse_error_line(&full).unwrap();
        assert_eq!(id, Some("baAsUR851Eg"));
        assert_eq!(gone(msg).1, reason);
    }

    #[test]
    fn age_is_an_age_gate_not_a_dead_sign_in() {
        assert_eq!(gone("Sign in to confirm your age").0, UnplayableKind::Age);
        assert!(matches!(classify("Sign in to confirm you're not a bot"), YtError::RateLimited));
    }

    #[test]
    fn the_reason_is_cut_at_300_chars_and_keeps_the_text_without_a_lead_in() {
        let long = format!("Video unavailable. {}", "ы".repeat(500));
        assert_eq!(gone(&format!("{long} private video")).1.chars().count(), 300);
        assert_eq!(gone("Private video").1, "Private video", "nothing to cut: the whole message");
        assert_eq!(gone("VIDEO UNAVAILABLE. Private video").1, "Private video", "the lead-in is matched without case");
    }

    #[test]
    fn a_line_without_a_video_id_never_marks() {
        let out = RunOutput {
            stderr: "ERROR: Video unavailable. This video has been removed by the uploader\n".into(),
            ..RunOutput::default()
        };
        let res = attribute(&ids(&["dQw4w9WgXcQ"]), &out, NOW);
        match &res[0].1 {
            Err(YtError::Unavailable(s)) => assert_eq!(s, UnplayableKind::Removed.label()),
            other => panic!("{other:?}"),
        }
        // With the id on the line, it is a verdict.
        let out = RunOutput {
            stderr: "ERROR: [youtube] dQw4w9WgXcQ: Video unavailable. This video has been removed by the uploader\n".into(),
            ..RunOutput::default()
        };
        let res = attribute(&ids(&["dQw4w9WgXcQ"]), &out, NOW);
        assert!(matches!(&res[0].1, Err(YtError::Unplayable(_))), "{:?}", res[0].1);
    }

    #[test]
    fn parses_expire() {
        assert_eq!(
            parse_expire("https://x.googlevideo.com/videoplayback?expire=1792223306&ei=abc"),
            Some(1_792_223_306)
        );
        assert_eq!(
            parse_expire("https://x.googlevideo.com/videoplayback?ei=abc&expire=17&id=1"),
            Some(17)
        );
        assert_eq!(
            parse_expire("https://x.googlevideo.com/videoplayback/expire/1700000000/ei/abc"),
            Some(1_700_000_000)
        );
        assert_eq!(
            parse_expire("https://x.googlevideo.com/videoplayback?ei=abc&noexpire=5"),
            None
        );
        assert_eq!(
            parse_expire("https://x.googlevideo.com/videoplayback?expire=soon"),
            None
        );
    }

    fn stream(expires_at: u64) -> ResolvedStream {
        ResolvedStream {
            url: "https://example.invalid/a".into(),
            itag: 251,
            container: Container::Webm,
            size: None,
            duration_ms: 1000,
            expires_at,
        }
    }

    fn scratch_resolver() -> StreamResolver {
        let dir = std::env::temp_dir().join(format!("mixtape-yt-test-{}", fastrand::u64(..)));
        StreamResolver::new("yt-dlp.exe".into(), "deno.exe".into(), dir)
    }

    #[test]
    fn cache_respects_expiry_margin_and_invalidate() {
        let r = scratch_resolver();
        let id = TrackId::new("dQw4w9WgXcQ");
        r.cache_put(id.clone(), stream(NOW + 3600));
        assert!(r.cache_get(&id, NOW).is_some());
        // Within ten minutes of expiry the URL is no longer handed out, and is dropped.
        assert!(r.cache_get(&id, NOW + 3600 - 600).is_none());
        assert!(r.cache_get(&id, NOW).is_none());

        r.cache_put(id.clone(), stream(NOW + 3600));
        r.invalidate(&id);
        assert!(r.cache_get(&id, NOW).is_none());
    }

    #[test]
    fn debug_hides_cookies() {
        let r = scratch_resolver();
        r.set_cookies(Some(
            ".youtube.com\tTRUE\t/\tTRUE\t0\tSECRETNAME\tsecretvalue".into(),
        ));
        let s = format!("{r:?}");
        assert!(s.contains("has_cookies: true"));
        assert!(!s.contains("secretvalue"));
    }

    #[test]
    fn override_is_used_only_while_it_is_as_verified() {
        let dir = std::env::temp_dir().join(format!("mixtape-yt-ovr-{}", fastrand::u64(..)));
        std::fs::create_dir_all(&dir).unwrap();
        let bundled = dir.join("bundled.exe");
        let updated = dir.join("updated.exe");
        std::fs::write(&updated, b"verified bytes").unwrap();
        let r = StreamResolver::new(bundled.clone(), "deno.exe".into(), dir.join("tmp"));
        assert_eq!(r.ytdlp(), bundled);
        assert_eq!(r.override_generation(), None);

        let g1 = r.set_ytdlp_override(Some(updated.clone()));
        assert_eq!(r.ytdlp(), updated);
        assert_eq!(r.override_generation(), Some(g1));

        // Same size, new content and time: still refused if the time moved.
        std::fs::write(&updated, b"verified bytes+").unwrap();
        assert_eq!(r.ytdlp(), bundled, "size changed");
        assert_eq!(r.override_generation(), None);

        let g2 = r.set_ytdlp_override(Some(updated.clone()));
        assert!(g2 > g1, "every switch is a new generation");
        assert_eq!(r.ytdlp(), updated);
        std::fs::remove_file(&updated).unwrap();
        assert_eq!(r.ytdlp(), bundled, "deleted");

        let g3 = r.set_ytdlp_override(Some(dir.join("missing.exe")));
        assert!(g3 > g2);
        assert_eq!(r.ytdlp(), bundled, "never existed");
        r.set_ytdlp_override(None);
        assert_eq!(r.ytdlp(), bundled);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn override_with_a_new_modified_time_is_refused() {
        let dir = std::env::temp_dir().join(format!("mixtape-yt-ovr2-{}", fastrand::u64(..)));
        std::fs::create_dir_all(&dir).unwrap();
        let updated = dir.join("updated.exe");
        std::fs::write(&updated, b"abcd").unwrap();
        let r = StreamResolver::new(dir.join("bundled.exe"), "deno.exe".into(), dir.join("tmp"));
        r.set_ytdlp_override(Some(updated.clone()));
        assert_eq!(r.ytdlp(), updated);
        let f = std::fs::OpenOptions::new()
            .write(true)
            .open(&updated)
            .unwrap();
        f.set_modified(SystemTime::now() + Duration::from_secs(3600))
            .unwrap();
        drop(f);
        assert_eq!(r.ytdlp(), dir.join("bundled.exe"), "modified time changed");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A temp dir with a fake `yt-dlp.cmd` that prints the fixture, reports one error and
    /// copies the cookie file it got (argument 2) aside.
    #[cfg(windows)]
    fn fake_ytdlp(body: &str) -> (PathBuf, PathBuf) {
        let dir = std::env::temp_dir().join(format!("mixtape-yt-fake-{}", fastrand::u64(..)));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("batch.jsonl"), BATCH_JSONL).unwrap();
        let script = dir.join("yt-dlp.cmd");
        std::fs::write(&script, format!("@echo off\r\n{body}\r\n")).unwrap();
        (dir, script)
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn runs_process_with_temporary_cookie_copy() {
        let (dir, script) = fake_ytdlp(
            "copy /y \"%~4\" \"%~dp0seen.txt\" >nul\r\n\
             type \"%~dp0batch.jsonl\"\r\n\
             echo ERROR: [youtube] xxxxxxxxxxx: Private video. Sign in 1>&2\r\n\
             exit /b 1",
        );
        let tmp = dir.join("tmp");
        let r = StreamResolver::new(script, "deno.exe".into(), tmp.clone());
        r.set_cookies(Some(".youtube.com\tTRUE\t/\tTRUE\t0\tNAME\tfake".into()));

        let res = r
            .resolve(&ids(&["dQw4w9WgXcQ", "xxxxxxxxxxx", "dQw4w9WgXcQ"]))
            .await;
        assert_eq!(res.len(), 3);
        assert_eq!(res[0].1.as_ref().unwrap().itag, 251);
        assert!(
            matches!(res[1].1.as_ref().unwrap_err(), YtError::Unplayable(u) if u.kind == UnplayableKind::Private && u.reason == "Private video. Sign in"),
            "{:?}",
            res[1].1
        );
        assert_eq!(res[2].1.as_ref().unwrap().itag, 251);

        let seen = std::fs::read_to_string(dir.join("seen.txt")).unwrap();
        assert!(seen.starts_with(NETSCAPE_HEADER));
        assert!(seen.contains("\tNAME\tfake"));
        let left = std::fs::read_dir(&tmp).unwrap().count();
        assert_eq!(left, 0, "cookie copy must not outlive the call");

        // Cached now: a second call does not need the process. The fixture URL carries a real
        // `expire`, so once that date passes the entry counts as stale.
        let fresh = res[0].1.as_ref().unwrap().expires_at > now_unix() + EXPIRY_MARGIN_SECS;
        assert_eq!(r.cached(&TrackId::new("dQw4w9WgXcQ")).is_some(), fresh);
        std::fs::remove_dir_all(&dir).ok();
    }

    /// Logs its arguments, then answers after about a second so concurrent calls overlap.
    #[cfg(windows)]
    const SLOW_LOGGING: &str = "echo %* >> \"%~dp0calls.txt\"\r\n\
                                ping -n 2 127.0.0.1 >nul\r\n\
                                type \"%~dp0batch.jsonl\"";

    #[cfg(windows)]
    #[tokio::test]
    async fn concurrent_calls_share_one_process_per_id() {
        let (dir, script) = fake_ytdlp(SLOW_LOGGING);
        let r = StreamResolver::new(script, "deno.exe".into(), dir.join("tmp"));
        let id = TrackId::new("dQw4w9WgXcQ");
        let batch = ids(&["aaaaaaaaaaa", "dQw4w9WgXcQ"]);
        let (a, b, c) = tokio::join!(r.resolve_one(&id), r.resolve_one(&id), r.resolve(&batch));
        assert_eq!(a.unwrap().itag, 251);
        assert_eq!(b.unwrap().itag, 251);
        assert_eq!(c[0].1.as_ref().unwrap().itag, 140);
        assert_eq!(c[1].1.as_ref().unwrap().itag, 251);

        let calls = std::fs::read_to_string(dir.join("calls.txt")).unwrap();
        assert_eq!(calls.lines().count(), 2, "one process per new id: {calls}");
        assert_eq!(calls.matches("dQw4w9WgXcQ").count(), 1, "{calls}");
        assert_eq!(calls.matches("aaaaaaaaaaa").count(), 1, "{calls}");
        assert!(lock(&r.inflight).is_empty());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn dropped_call_lets_waiters_retry() {
        let (dir, script) = fake_ytdlp(SLOW_LOGGING);
        let r = StreamResolver::new(script, "deno.exe".into(), dir.join("tmp"));
        let id = TrackId::new("dQw4w9WgXcQ");
        let first = tokio::time::timeout(Duration::from_millis(300), r.resolve_one(&id));
        let waiter = async {
            // Joins once the first call has claimed the id.
            tokio::task::yield_now().await;
            assert!(lock(&r.inflight).contains_key(&id));
            r.resolve_one(&id).await
        };
        let (first, waited) = tokio::join!(first, waiter);
        assert!(first.is_err(), "the first call is cut off");
        assert_eq!(waited.unwrap().itag, 251);
        assert!(lock(&r.inflight).is_empty());
        std::fs::remove_dir_all(&dir).ok();
    }

    /// The script starts a grandchild that writes `late.txt` after ~3 s; dropping the call
    /// must kill it too, not only the direct child (`kill_on_drop`).
    #[cfg(windows)]
    #[tokio::test]
    async fn dropped_call_kills_the_process_tree() {
        let (dir, script) = fake_ytdlp(
            "start \"\" /b cmd /c \"ping -n 4 127.0.0.1 >nul & echo late > \"%~dp0late.txt\"\"\r\n\
             ping -n 30 127.0.0.1 >nul",
        );
        let r = StreamResolver::new(script, "deno.exe".into(), dir.join("tmp"));
        let id = TrackId::new("dQw4w9WgXcQ");
        let call = tokio::time::timeout(Duration::from_millis(700), r.resolve_one(&id));
        assert!(call.await.is_err(), "the call is cut off");
        tokio::time::sleep(Duration::from_secs(5)).await;
        assert!(
            !dir.join("late.txt").exists(),
            "a grandchild outlived the call"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn hardened_arguments_and_bad_ids() {
        let (dir, script) = fake_ytdlp(SLOW_LOGGING);
        let r = StreamResolver::new(script, "deno.exe".into(), dir.join("tmp"));
        let res = r.resolve(&ids(&["dQw4w9WgXcQ", "../evil"])).await;
        assert_eq!(res[0].1.as_ref().unwrap().itag, 251);
        assert!(
            matches!(res[1].1, Err(YtError::Unavailable(_))),
            "{:?}",
            res[1].1
        );
        let calls = std::fs::read_to_string(dir.join("calls.txt")).unwrap();
        assert!(
            calls.starts_with("--ignore-config --no-plugin-dirs "),
            "{calls}"
        );
        assert!(
            calls.contains(" -- \"https://www.youtube.com/watch?v=dQw4w9WgXcQ\""),
            "{calls}"
        );
        assert!(!calls.contains("evil"), "{calls}");
        std::fs::remove_dir_all(&dir).ok();
    }

    /// Fake yt-dlp for the anonymous retry: logs its arguments; a run with `--cookies`
    /// prints `with_cookies`, a run without prints `without`.
    #[cfg(windows)]
    fn retry_script(with_cookies: &str, without: &str) -> String {
        format!(
            "echo %* >> \"%~dp0calls.txt\"\r\n\
             echo %* | findstr /c:\"--cookies\" >nul\r\n\
             if errorlevel 1 goto anon\r\n\
             {with_cookies}\r\n\
             exit /b 1\r\n\
             :anon\r\n\
             {without}\r\n\
             exit /b 0"
        )
    }

    #[cfg(windows)]
    const RELOAD_ERR: &str =
        "echo ERROR: [youtube] dQw4w9WgXcQ: The page needs to be reloaded. 1>&2";
    #[cfg(windows)]
    const TYPE_BATCH: &str = "type \"%~dp0batch.jsonl\"";

    #[cfg(windows)]
    fn call_lines(dir: &Path) -> Vec<String> {
        std::fs::read_to_string(dir.join("calls.txt"))
            .unwrap()
            .lines()
            .map(str::to_owned)
            .collect()
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn tool_error_with_cookies_is_retried_anonymously() {
        let (dir, script) = fake_ytdlp(&retry_script(RELOAD_ERR, TYPE_BATCH));
        let r = StreamResolver::new(script, "deno.exe".into(), dir.join("tmp"));
        r.set_cookies(Some(".youtube.com\tTRUE\t/\tTRUE\t0\tNAME\tfake".into()));
        let res = r.resolve_one(&TrackId::new("dQw4w9WgXcQ")).await.unwrap();
        assert_eq!(res.itag, 251);
        let calls = call_lines(&dir);
        assert_eq!(calls.len(), 2, "{calls:?}");
        assert!(calls[0].contains("--cookies"), "{calls:?}");
        assert!(!calls[1].contains("--cookies"), "{calls:?}");
        assert_eq!(std::fs::read_dir(dir.join("tmp")).unwrap().count(), 0);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn rate_limit_with_cookies_is_not_retried() {
        let err = "echo ERROR: [youtube] dQw4w9WgXcQ: Sign in to confirm you're not a bot 1>&2";
        let (dir, script) = fake_ytdlp(&retry_script(err, TYPE_BATCH));
        let r = StreamResolver::new(script, "deno.exe".into(), dir.join("tmp"));
        r.set_cookies(Some(".youtube.com\tTRUE\t/\tTRUE\t0\tNAME\tfake".into()));
        let e = r
            .resolve_one(&TrackId::new("dQw4w9WgXcQ"))
            .await
            .unwrap_err();
        assert!(!matches!(e, YtError::Tool(_)), "{e:?}");
        assert_eq!(call_lines(&dir).len(), 1);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn missing_format_with_cookies_is_retried_anonymously() {
        let err = "echo ERROR: [youtube] dQw4w9WgXcQ: Requested format is not available. Use --list-formats for a list of available formats 1>&2";
        let (dir, script) = fake_ytdlp(&retry_script(err, TYPE_BATCH));
        let r = StreamResolver::new(script, "deno.exe".into(), dir.join("tmp"));
        r.set_cookies(Some(".youtube.com	TRUE	/	TRUE	0	NAME	fake".into()));
        let res = r.resolve_one(&TrackId::new("dQw4w9WgXcQ")).await.unwrap();
        assert_eq!(res.itag, 251);
        let calls = call_lines(&dir);
        assert_eq!(calls.len(), 2, "{calls:?}");
        assert!(!calls[1].contains("--cookies"), "{calls:?}");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn a_takedown_with_cookies_is_final_and_not_retried_anonymously() {
        let err = "echo ERROR: [youtube] dQw4w9WgXcQ: Video unavailable. It was removed following a copyright removal request by Believe Distribution Service 1>&2";
        let (dir, script) = fake_ytdlp(&retry_script(err, TYPE_BATCH));
        let r = StreamResolver::new(script, "deno.exe".into(), dir.join("tmp"));
        r.set_cookies(Some(".youtube.com\tTRUE\t/\tTRUE\t0\tNAME\tfake".into()));
        let e = r.resolve_one(&TrackId::new("dQw4w9WgXcQ")).await.unwrap_err();
        match e {
            YtError::Unplayable(u) => {
                assert_eq!(u.kind, UnplayableKind::Copyright);
                assert!(u.reason.starts_with("It was removed following a copyright"), "{}", u.reason);
            }
            other => panic!("{other:?}"),
        }
        assert_eq!(call_lines(&dir).len(), 1, "no anonymous run after an Unplayable");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn an_age_gate_with_cookies_is_not_retried_but_not_on_this_app_is() {
        let age = "echo ERROR: [youtube] dQw4w9WgXcQ: Sign in to confirm your age 1>&2";
        let (dir, script) = fake_ytdlp(&retry_script(age, TYPE_BATCH));
        let r = StreamResolver::new(script, "deno.exe".into(), dir.join("tmp"));
        r.set_cookies(Some(".youtube.com\tTRUE\t/\tTRUE\t0\tNAME\tfake".into()));
        let e = r.resolve_one(&TrackId::new("dQw4w9WgXcQ")).await.unwrap_err();
        assert!(matches!(e, YtError::Unplayable(ref u) if u.kind == UnplayableKind::Age), "{e:?}");
        assert_eq!(call_lines(&dir).len(), 1);
        std::fs::remove_dir_all(&dir).ok();

        let app = "echo ERROR: [youtube] dQw4w9WgXcQ: Video unavailable. This video is not available on this app 1>&2";
        let (dir, script) = fake_ytdlp(&retry_script(app, TYPE_BATCH));
        let r = StreamResolver::new(script, "deno.exe".into(), dir.join("tmp"));
        r.set_cookies(Some(".youtube.com\tTRUE\t/\tTRUE\t0\tNAME\tfake".into()));
        assert_eq!(r.resolve_one(&TrackId::new("dQw4w9WgXcQ")).await.unwrap().itag, 251);
        assert_eq!(call_lines(&dir).len(), 2, "a one-client refusal still gets the anonymous run");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn refused_sign_in_with_cookies_is_not_retried() {
        let err = "echo ERROR: [youtube] dQw4w9WgXcQ: The provided YouTube account cookies are no longer valid 1>&2";
        let (dir, script) = fake_ytdlp(&retry_script(err, TYPE_BATCH));
        let r = StreamResolver::new(script, "deno.exe".into(), dir.join("tmp"));
        r.set_cookies(Some(".youtube.com	TRUE	/	TRUE	0	NAME	fake".into()));
        let e = r
            .resolve_one(&TrackId::new("dQw4w9WgXcQ"))
            .await
            .unwrap_err();
        assert!(matches!(e, YtError::Auth), "{e:?}");
        assert_eq!(call_lines(&dir).len(), 1);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn an_unplayable_is_retried_only_after_an_anonymous_first_run() {
        let u = YtError::Unplayable(Unplayable { kind: UnplayableKind::Private, reason: "x".into() });
        assert!(!retry_other_run(&u, false), "after cookies it is final");
        assert!(retry_other_run(&u, true), "after an anonymous run the account may help");
        assert!(retry_other_run(&YtError::Tool("x".into()), false));
        assert!(!retry_other_run(&YtError::Auth, true));
        assert!(!retry_other_run(&YtError::RateLimited, true));
    }

    #[test]
    fn only_final_errors_skip_the_anonymous_retry() {
        assert!(retry_anonymously(&YtError::Tool("x".into())));
        assert!(retry_anonymously(&YtError::Unavailable("x".into())));
        assert!(retry_anonymously(&YtError::Parse("x".into())));
        assert!(!retry_anonymously(&YtError::Unplayable(Unplayable {
            kind: UnplayableKind::Copyright,
            reason: "x".into()
        })));
        assert!(!retry_anonymously(&YtError::Auth));
        assert!(!retry_anonymously(&YtError::RateLimited));
        assert!(!retry_anonymously(&YtError::Network("x".into())));
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn after_a_rescue_runs_start_without_cookies() {
        let (dir, script) = fake_ytdlp(&retry_script(RELOAD_ERR, TYPE_BATCH));
        let r = StreamResolver::new(script, "deno.exe".into(), dir.join("tmp"));
        r.set_cookies(Some(".youtube.com	TRUE	/	TRUE	0	NAME	fake".into()));
        r.resolve_one(&TrackId::new("dQw4w9WgXcQ")).await.unwrap();
        assert!(r.anon_until.load(Ordering::Relaxed) > now_unix());
        let res = r.resolve_one(&TrackId::new("aaaaaaaaaaa")).await.unwrap();
        assert_eq!(res.itag, 140);
        let calls = call_lines(&dir);
        assert_eq!(calls.len(), 3, "{calls:?}");
        assert!(!calls[2].contains("--cookies"), "{calls:?}");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn anonymous_first_failure_falls_back_to_cookies() {
        // With cookies it works, anonymously the track needs a sign-in (a private upload).
        let anon = "echo ERROR: [youtube] dQw4w9WgXcQ: Video unavailable 1>&2
exit /b 1";
        let script = format!(
            "echo %* >> \"%~dp0calls.txt\"
             echo %* | findstr /c:\"--cookies\" >nul
             if errorlevel 1 goto anon
             {TYPE_BATCH}
             exit /b 0
             :anon
             {anon}"
        );
        let (dir, script) = fake_ytdlp(&script);
        let r = StreamResolver::new(script, "deno.exe".into(), dir.join("tmp"));
        r.set_cookies(Some(".youtube.com	TRUE	/	TRUE	0	NAME	fake".into()));
        r.anon_until.store(now_unix() + 600, Ordering::Relaxed);
        let res = r.resolve_one(&TrackId::new("dQw4w9WgXcQ")).await.unwrap();
        assert_eq!(res.itag, 251);
        let calls = call_lines(&dir);
        assert_eq!(calls.len(), 2, "{calls:?}");
        assert!(!calls[0].contains("--cookies"), "{calls:?}");
        assert!(calls[1].contains("--cookies"), "{calls:?}");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn failed_rescue_keeps_cookies_first() {
        let anon = "echo ERROR: [youtube] dQw4w9WgXcQ: anonymous boom 1>&2";
        let (dir, script) = fake_ytdlp(&retry_script(RELOAD_ERR, anon));
        let r = StreamResolver::new(script, "deno.exe".into(), dir.join("tmp"));
        r.set_cookies(Some(".youtube.com	TRUE	/	TRUE	0	NAME	fake".into()));
        r.resolve_one(&TrackId::new("dQw4w9WgXcQ"))
            .await
            .unwrap_err();
        assert_eq!(r.anon_until.load(Ordering::Relaxed), 0);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn expired_window_goes_back_to_cookies() {
        let (dir, script) = fake_ytdlp(&retry_script(TYPE_BATCH, TYPE_BATCH));
        let r = StreamResolver::new(script, "deno.exe".into(), dir.join("tmp"));
        r.set_cookies(Some(".youtube.com	TRUE	/	TRUE	0	NAME	fake".into()));
        r.anon_until
            .store(now_unix().saturating_sub(1), Ordering::Relaxed);
        r.resolve_one(&TrackId::new("dQw4w9WgXcQ")).await.ok();
        let calls = call_lines(&dir);
        assert!(calls[0].contains("--cookies"), "{calls:?}");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn tool_error_without_cookies_is_not_retried() {
        let (dir, script) = fake_ytdlp(&format!(
            "echo %* >> \"%~dp0calls.txt\"\r\n{RELOAD_ERR}\r\nexit /b 1"
        ));
        let r = StreamResolver::new(script, "deno.exe".into(), dir.join("tmp"));
        let e = r
            .resolve_one(&TrackId::new("dQw4w9WgXcQ"))
            .await
            .unwrap_err();
        assert!(matches!(e, YtError::Tool(_)), "{e:?}");
        assert_eq!(call_lines(&dir).len(), 1);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn mixed_batch_retries_only_the_failed_id() {
        let with = "findstr /c:\"dQw4w9WgXcQ\" \"%~dp0batch.jsonl\"\r\n\
                    echo ERROR: [youtube] aaaaaaaaaaa: The page needs to be reloaded. 1>&2";
        let (dir, script) = fake_ytdlp(&retry_script(with, TYPE_BATCH));
        let r = StreamResolver::new(script, "deno.exe".into(), dir.join("tmp"));
        r.set_cookies(Some(".youtube.com\tTRUE\t/\tTRUE\t0\tNAME\tfake".into()));
        let res = r.resolve(&ids(&["dQw4w9WgXcQ", "aaaaaaaaaaa"])).await;
        assert_eq!(res[0].1.as_ref().unwrap().itag, 251);
        assert_eq!(res[1].1.as_ref().unwrap().itag, 140);
        let calls = call_lines(&dir);
        assert_eq!(calls.len(), 2, "{calls:?}");
        assert!(!calls[1].contains("--cookies"), "{calls:?}");
        assert!(calls[1].contains("aaaaaaaaaaa"), "{calls:?}");
        assert!(!calls[1].contains("dQw4w9WgXcQ"), "{calls:?}");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn failed_anonymous_retry_keeps_the_original_error() {
        let anon = "echo ERROR: [youtube] dQw4w9WgXcQ: anonymous boom 1>&2";
        let (dir, script) = fake_ytdlp(&retry_script(RELOAD_ERR, anon));
        let r = StreamResolver::new(script, "deno.exe".into(), dir.join("tmp"));
        r.set_cookies(Some(".youtube.com\tTRUE\t/\tTRUE\t0\tNAME\tfake".into()));
        let e = r
            .resolve_one(&TrackId::new("dQw4w9WgXcQ"))
            .await
            .unwrap_err();
        assert!(
            matches!(e, YtError::Tool(ref s) if s.contains("page needs to be reloaded")),
            "{e:?}"
        );
        assert_eq!(call_lines(&dir).len(), 2);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn cache_put_prunes_stale_entries() {
        let r = scratch_resolver();
        let now = now_unix();
        r.cache_put(TrackId::new("aaaaaaaaaaa"), stream(now + 60));
        r.cache_put(TrackId::new("bbbbbbbbbbb"), stream(now + 3600));
        r.cache_put(TrackId::new("ccccccccccc"), stream(now + 7200));
        let cache = lock(&r.cache);
        assert_eq!(cache.len(), 2);
        assert!(!cache.contains_key(&TrackId::new("aaaaaaaaaaa")));
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn timeout_kills_the_process_tree() {
        let (dir, script) = fake_ytdlp("ping -n 30 127.0.0.1 >nul");
        let r = StreamResolver::new(script, "deno.exe".into(), dir.join("tmp"))
            .with_timeout(Duration::from_millis(800));
        r.set_cookies(Some("x".into()));
        let started = Instant::now();
        let err = r
            .resolve_one(&TrackId::new("dQw4w9WgXcQ"))
            .await
            .unwrap_err();
        assert!(
            matches!(err, YtError::Tool(ref s) if s.contains("no answer")),
            "{err:?}"
        );
        assert!(started.elapsed() < Duration::from_secs(10));
        assert_eq!(std::fs::read_dir(dir.join("tmp")).unwrap().count(), 0);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn missing_binary_is_a_tool_error() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let r = StreamResolver::new(
            "Z:/nope/yt-dlp.exe".into(),
            "deno.exe".into(),
            std::env::temp_dir(),
        );
        let err = rt
            .block_on(r.resolve_one(&TrackId::new("dQw4w9WgXcQ")))
            .unwrap_err();
        assert!(matches!(err, YtError::Tool(ref s) if s.contains("couldn't start")));
    }

    // `served_by` tests use `aaaaaaaaaaa`: the fixture URL of `dQw4w9WgXcQ` carries a fixed
    // `expire` that is in the past by now, so it is never "fresh"; this one has none.
    #[cfg(windows)]
    const RELOAD_ERR_A: &str =
        "echo ERROR: [youtube] aaaaaaaaaaa: The page needs to be reloaded. 1>&2";
    #[cfg(windows)]
    const COOKIES: &str = ".youtube.com\tTRUE\t/\tTRUE\t0\tNAME\tfake";

    #[cfg(windows)]
    #[tokio::test]
    async fn served_by_signed_success() {
        let (dir, script) = fake_ytdlp(&retry_script(TYPE_BATCH, TYPE_BATCH));
        let r = StreamResolver::new(script, "deno.exe".into(), dir.join("tmp"));
        r.set_cookies(Some(COOKIES.into()));
        let id = TrackId::new("aaaaaaaaaaa");
        assert_eq!(r.served_by(&id), None, "nothing resolved yet");
        r.resolve_one(&id).await.unwrap();
        assert_eq!(r.served_by(&id), Some(YtdlpRun::Signed));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn served_by_signed_failure_rescued_anonymously() {
        let (dir, script) = fake_ytdlp(&retry_script(RELOAD_ERR_A, TYPE_BATCH));
        let r = StreamResolver::new(script, "deno.exe".into(), dir.join("tmp"));
        r.set_cookies(Some(COOKIES.into()));
        let id = TrackId::new("aaaaaaaaaaa");
        r.resolve_one(&id).await.unwrap();
        assert_eq!(r.served_by(&id), Some(YtdlpRun::Anonymous));
        assert_eq!(call_lines(&dir).len(), 2);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn served_by_anonymous_first_window() {
        let (dir, script) = fake_ytdlp(&retry_script(TYPE_BATCH, TYPE_BATCH));
        let r = StreamResolver::new(script, "deno.exe".into(), dir.join("tmp"));
        r.set_cookies(Some(COOKIES.into()));
        r.anon_until.store(now_unix() + 600, Ordering::Relaxed);
        let id = TrackId::new("aaaaaaaaaaa");
        r.resolve_one(&id).await.unwrap();
        assert_eq!(r.served_by(&id), Some(YtdlpRun::Anonymous));
        assert!(!call_lines(&dir)[0].contains("--cookies"));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn served_by_anonymous_first_rescued_with_cookies_is_signed() {
        let anon = "echo ERROR: [youtube] aaaaaaaaaaa: Video unavailable 1>&2";
        let (dir, script) = fake_ytdlp(&retry_script(TYPE_BATCH, anon));
        let r = StreamResolver::new(script, "deno.exe".into(), dir.join("tmp"));
        r.set_cookies(Some(COOKIES.into()));
        r.anon_until.store(now_unix() + 600, Ordering::Relaxed);
        let id = TrackId::new("aaaaaaaaaaa");
        r.resolve_one(&id).await.unwrap();
        assert_eq!(r.served_by(&id), Some(YtdlpRun::Signed));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn served_by_without_cookies_is_anonymous() {
        let (dir, script) = fake_ytdlp(&retry_script(TYPE_BATCH, TYPE_BATCH));
        let r = StreamResolver::new(script, "deno.exe".into(), dir.join("tmp"));
        let id = TrackId::new("aaaaaaaaaaa");
        r.resolve_one(&id).await.unwrap();
        assert_eq!(r.served_by(&id), Some(YtdlpRun::Anonymous));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn served_by_is_per_id_in_a_mixed_batch() {
        // dQw is served by the signed run; aaa fails there and is rescued anonymously.
        // Checked on `run_batch` itself: the fixture URL of dQw is stale, so `resolve` would
        // not keep its cache entry next to the other one.
        let with = "findstr /c:\"dQw4w9WgXcQ\" \"%~dp0batch.jsonl\"\r\n\
                    echo ERROR: [youtube] aaaaaaaaaaa: The page needs to be reloaded. 1>&2";
        let (dir, script) = fake_ytdlp(&retry_script(with, TYPE_BATCH));
        let r = StreamResolver::new(script, "deno.exe".into(), dir.join("tmp"));
        r.set_cookies(Some(COOKIES.into()));
        let a = TrackId::new("aaaaaaaaaaa");
        let q = TrackId::new("dQw4w9WgXcQ");
        let (res, runs) = r.run_batch(&[q.clone(), a.clone()]).await;
        assert!(res.iter().all(|(_, r)| r.is_ok()));
        assert_eq!(runs[&q], YtdlpRun::Signed);
        assert_eq!(runs[&a], YtdlpRun::Anonymous);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn invalidate_and_clear_cache_forget_the_run() {
        let (dir, script) = fake_ytdlp(&retry_script(TYPE_BATCH, TYPE_BATCH));
        let r = StreamResolver::new(script, "deno.exe".into(), dir.join("tmp"));
        r.set_cookies(Some(COOKIES.into()));
        let id = TrackId::new("aaaaaaaaaaa");
        r.resolve_one(&id).await.unwrap();
        assert!(r.served_by(&id).is_some());
        r.invalidate(&id);
        assert_eq!(r.served_by(&id), None);
        assert!(r.cached(&id).is_none());

        r.resolve_one(&id).await.unwrap();
        assert!(r.served_by(&id).is_some());
        r.clear_cache();
        assert_eq!(r.served_by(&id), None);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn a_failed_id_has_no_run() {
        let err = "echo ERROR: [youtube] aaaaaaaaaaa: Private video. Sign in 1>&2";
        let (dir, script) = fake_ytdlp(&retry_script(err, err));
        let r = StreamResolver::new(script, "deno.exe".into(), dir.join("tmp"));
        r.set_cookies(Some(COOKIES.into()));
        let id = TrackId::new("aaaaaaaaaaa");
        assert!(r.resolve_one(&id).await.is_err());
        assert_eq!(r.served_by(&id), None);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn the_run_goes_with_its_cache_entry() {
        let r = scratch_resolver();
        let id = TrackId::new("aaaaaaaaaaa");
        let signed = Some(YtdlpRun::Signed);
        r.cache_put_run(id.clone(), stream(now_unix() + 3600), signed);
        assert_eq!(r.served_by(&id), signed);
        // A stale entry is dropped when looked up, and its run with it.
        r.cache_put_run(id.clone(), stream(now_unix() + 60), signed);
        assert!(r.cached(&id).is_none());
        assert_eq!(r.served_by(&id), None);
        // Another id's put prunes stale entries, runs included.
        r.cache_put_run(id.clone(), stream(now_unix() + 60), signed);
        r.cache_put(TrackId::new("bbbbbbbbbbb"), stream(now_unix() + 3600));
        assert_eq!(r.served_by(&id), None);
        // A put without a known run replaces the old record.
        r.cache_put_run(id.clone(), stream(now_unix() + 3600), signed);
        r.cache_put(id.clone(), stream(now_unix() + 3600));
        assert_eq!(r.served_by(&id), None);
    }

    /// Live: `MIXTAPE_SIDECARS=<dir with yt-dlp/deno> cargo test -p mixtape-yt -- --ignored live_`.
    /// `MIXTAPE_COOKIES=<cookies.txt>` resolves with cookies. Fetches 1 KiB, never plays.
    #[tokio::test]
    #[ignore]
    async fn live_resolve_public_video() {
        let dir = std::env::var_os("MIXTAPE_SIDECARS")
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                Path::new(env!("CARGO_MANIFEST_DIR")).join("../../src-tauri/binaries")
            });
        let tmp = std::env::temp_dir().join(format!("mixtape-yt-live-{}", fastrand::u64(..)));
        let r = StreamResolver::new(
            dir.join("yt-dlp-x86_64-pc-windows-msvc.exe"),
            dir.join("deno-x86_64-pc-windows-msvc.exe"),
            tmp.clone(),
        );
        if let Some(path) = std::env::var_os("MIXTAPE_COOKIES") {
            r.set_cookies(Some(std::fs::read_to_string(path).unwrap()));
        }
        let s = r.resolve_one(&TrackId::new("dQw4w9WgXcQ")).await.unwrap();
        assert!(s.itag == 251 || s.itag == 140);
        assert!(s.expires_at > now_unix() + 3600);
        assert!(s.duration_ms > 200_000);
        let resp = reqwest::Client::new()
            .get(&s.url)
            .header("Range", "bytes=0-1023")
            .send()
            .await
            .unwrap();
        assert!(resp.status().is_success(), "{}", resp.status());
        assert_eq!(resp.bytes().await.unwrap().len(), 1024);
        if tmp.exists() {
            assert_eq!(std::fs::read_dir(&tmp).unwrap().count(), 0);
        }
        std::fs::remove_dir_all(&tmp).ok();
    }
}
