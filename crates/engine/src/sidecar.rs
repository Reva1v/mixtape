//! The engine's tools, `yt-dlp` and `deno` beside it: they end with the engine, and a newer
//! `yt-dlp` that the Mixtape app downloaded and verified runs instead of the packaged one.

use mixtape_session::Session;
use mixtape_yt::resolver::set_spawn_hook;
use mixtape_yt::{ytdlp_release, ytdlp_update};
use std::os::windows::io::RawHandle;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
    SetInformationJobObject,
};

/// A job whose processes, and their children, end when it closes. The engine's own one is
/// never closed by hand: Windows closes it when the engine ends, however it ends.
///
/// The engine itself stays outside, so a browser or Explorer it opens survives it.
pub struct Job(HANDLE);

// SAFETY: a job handle may be used from any thread.
unsafe impl Send for Job {}
// SAFETY: as above; the calls on it are thread safe.
unsafe impl Sync for Job {}

impl Job {
    pub fn new() -> windows::core::Result<Self> {
        // SAFETY: no name, default security; the handle is closed by `Drop`.
        let job = Self(unsafe { CreateJobObjectW(None, None) }?);
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        // SAFETY: the structure matches the class and its size is given.
        unsafe {
            SetInformationJobObject(
                job.0,
                JobObjectExtendedLimitInformation,
                std::ptr::from_ref(&limits).cast(),
                size_of_val(&limits) as u32,
            )?;
        }
        Ok(job)
    }

    /// `process`: a live process handle. Children it starts from now on are in the job too.
    pub fn adopt(&self, process: RawHandle) -> windows::core::Result<()> {
        // SAFETY: the caller keeps the process handle open for the call.
        unsafe { AssignProcessToJobObject(self.0, HANDLE(process)) }
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        // SAFETY: our handle, closed once.
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

static TOOLS: OnceLock<Job> = OnceLock::new();

fn adopt_tool(process: RawHandle) {
    if let Some(job) = TOOLS.get()
        && let Err(e) = job.adopt(process)
    {
        tracing::warn!(error = %e, "engine: a tool stays outside the job");
    }
}

/// Every yt-dlp the session starts from now on (deno is its child) dies with the engine.
pub fn keep_tools_with_engine() {
    match Job::new() {
        Ok(job) => {
            let _ = TOOLS.set(job);
            set_spawn_hook(adopt_tool);
        }
        Err(e) => tracing::warn!(error = %e, "engine: no job for the tools"),
    }
}

/// The copy in `tools_dir` that should run instead of `bundled`: only a verified one that is
/// newer than `bundled_version` (`mixtape_yt::ytdlp_update`).
fn newer(tools_dir: &Path, bundled: &Path, bundled_version: &str, key: &str) -> Option<PathBuf> {
    let chosen = ytdlp_update::exe_to_run_with_key(tools_dir, bundled, bundled_version, key);
    (chosen != bundled).then_some(chosen)
}

/// Points the session at a newer `yt-dlp` of the user's Mixtape tools folder, if there is one.
pub async fn prefer_newer_ytdlp(session: Arc<Session>) {
    let tools = session.paths.root.join("tools");
    // Without a copy there is nothing to compare, and `--version` costs a second.
    if !tools.join(ytdlp_update::EXE_ASSET).is_file() {
        return;
    }
    let bundled = session.resolver.bundled_ytdlp().to_path_buf();
    let version = match ytdlp_release::installed_version(&bundled).await {
        Ok(version) => version,
        Err(e) => {
            tracing::warn!(error = %e, "engine: the packaged yt-dlp tells no version");
            return;
        }
    };
    if let Some(exe) = newer(&tools, &bundled, &version, ytdlp_update::PUBLIC_KEY) {
        session.resolver.set_ytdlp_override(Some(exe));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mixtape_yt::ytdlp_update::{Staged, install};
    use std::os::windows::io::AsRawHandle;
    use std::os::windows::process::CommandExt;
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};

    const KEY: &str = include_str!("../../yt/testdata/key-a.pub.asc");

    /// A verified copy of `version` in a new tools folder, as the Mixtape app leaves it.
    fn tools_with(version: &str) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let stage = dir.path().join("stage");
        std::fs::create_dir_all(&stage).unwrap();
        let staged = Staged::in_dir(&stage);
        std::fs::write(&staged.exe, b"fake exe").unwrap();
        std::fs::write(
            &staged.sums,
            include_bytes!("../../yt/testdata/SHA2-256SUMS.exe-fake"),
        )
        .unwrap();
        std::fs::write(
            &staged.sig,
            include_bytes!("../../yt/testdata/SHA2-256SUMS.exe-fake.sig"),
        )
        .unwrap();
        // The SHA-256 of "fake exe".
        let sha = include_str!("../../yt/testdata/SHA2-256SUMS.exe-fake")
            .split_whitespace()
            .next()
            .unwrap();
        install(
            &dir.path().join("tools"),
            &staged,
            version,
            sha,
            1,
            false,
            KEY,
        )
        .unwrap();
        dir
    }

    #[test]
    fn only_a_newer_verified_copy_beats_the_packaged_yt_dlp() {
        let dir = tools_with("2026.12.20");
        let tools = dir.path().join("tools");
        let bundled = Path::new("packaged.exe");
        assert_eq!(
            newer(&tools, bundled, "2026.12.12", KEY),
            Some(tools.join("yt-dlp.exe"))
        );
        assert_eq!(newer(&tools, bundled, "2026.12.20", KEY), None);
        assert_eq!(newer(&tools, bundled, "2027.01.01", KEY), None);
        // Not yt-dlp's signature, a changed file, no folder.
        assert_eq!(
            newer(&tools, bundled, "2026.12.12", ytdlp_update::PUBLIC_KEY),
            None
        );
        std::fs::write(tools.join("yt-dlp.exe"), b"other exe").unwrap();
        assert_eq!(newer(&tools, bundled, "2026.12.12", KEY), None);
        assert_eq!(
            newer(&dir.path().join("none"), bundled, "2026.12.12", KEY),
            None
        );
    }

    #[test]
    fn a_tool_and_its_child_end_with_the_job() {
        let job = Job::new().unwrap();
        // cmd starts ping after it is in the job; ping holds the output open.
        let system = std::env::var_os("SystemRoot").unwrap();
        let cmd = Path::new(&system).join("System32").join("cmd.exe");
        let mut tool = Command::new(cmd)
            .args(["/c", "ping -n 2 127.0.0.1 >nul & ping -n 30 127.0.0.1"])
            .creation_flags(0x0800_0000) // no window
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        job.adopt(tool.as_raw_handle()).unwrap();
        let mut out = tool.stdout.take().unwrap();
        let mut first = [0u8; 1];
        std::io::Read::read_exact(&mut out, &mut first).unwrap();
        let since = Instant::now();
        drop(job);
        // Ends only when nobody holds the pipe: cmd and ping are both gone.
        let mut rest = Vec::new();
        std::io::Read::read_to_end(&mut out, &mut rest).unwrap();
        tool.wait().unwrap();
        assert!(since.elapsed() < Duration::from_secs(10), "{since:?}");
    }
}
