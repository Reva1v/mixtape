//! A track's audio file from the PC (revision 4, specs/017-unplayable-tracks, plan D8/D9).
//!
//! The phone asks with `Fetch { track }` on its own connection (the first frame, like `Watch`),
//! after the usual handshake with the paired key, so an unpaired device is refused in the clear
//! before any request is read. The PC never takes a path from the phone: it looks the id up in
//! `media_files` and serves the row's file only when [`servable_file`] agrees. The answer is
//! `FileHead`, `FileChunk`s of at most [`FETCH_CHUNK`] bytes and `FileEnd` with the SHA-256, or
//! `NoFile`. The receiver ([`fetch_into_library`]) writes a part file, checks size and
//! checksum and only then renames it and records it as its own download; any failure leaves
//! neither file nor row.
//!
//! The functions here have no timeouts and no limit on parallel transfers: the PC app owns both
//! (`commands/peer.rs`: 5 minutes, two at a time).

use super::PeerError;
use super::exchange::{blocking, db_write, note_peer_rev};
use super::wire::{Msg, NoFile, REV, Session, Stream};
use crate::downloader::{library_name, store_download};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use mixtape_core::{AppError, ErrorKind, TrackId, tr};
use mixtape_library::peer_store;
use mixtape_library::repo::{self, FileLocation, MediaFile};
use mixtape_library::{Db, audio_source, settings};
use rusqlite::{Connection, OptionalExtension};
use sha2::{Digest, Sha256};
use std::path::{Component, Path, PathBuf};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// The largest file the PC serves and the phone accepts.
pub const MAX_FETCH_BYTES: u64 = 512 << 20;
/// Raw bytes in one `FileChunk` (about 1.4 MiB once base64 and JSON have had it, far below
/// [`super::wire::MAX_FRAME`]).
pub const FETCH_CHUNK: usize = 1 << 20;

/// `path, container, lufs, true_peak, source_id, state` of a media row.
type Row = (String, String, Option<f64>, Option<f64>, Option<String>, String);

/// A file the PC may send: everything [`servable_file`] checked.
#[derive(Debug, Clone, PartialEq)]
pub struct ServedFile {
    /// Where it is, canonical (symlinks resolved), under the data directory's `library/` or
    /// `cache/`.
    pub file: PathBuf,
    pub size: u64,
    /// `webm` or `m4a`.
    pub container: String,
    pub lufs: Option<f64>,
    pub true_peak: Option<f64>,
    /// The video the file was taken from, when it is not the track itself.
    pub source_id: Option<TrackId>,
}

/// Why [`servable_file`] refuses (logged, never sent: the phone only learns «not here»).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Refused {
    UnsafeId,
    NoMediaRow,
    /// The track is not `downloaded` or `cached` (`remote`, `broken`, …).
    State,
    Container,
    UnsafeSource,
    /// The stored path is absolute, has `..`, or does not start with `library/` or `cache/`.
    Path,
    /// The data directory or the file cannot be resolved (it is missing).
    Missing,
    /// It resolves outside the data directory's `library/` / `cache/` (a symlink, a junction).
    Outside,
    NotAFile,
    Empty,
    TooBig,
}

impl Refused {
    fn why(self) -> &'static str {
        match self {
            Self::UnsafeId => "track id is not a plain id",
            Self::NoMediaRow => "no media file recorded",
            Self::State => "track is not downloaded or cached",
            Self::Container => "unknown container",
            Self::UnsafeSource => "source id is not a plain id",
            Self::Path => "stored path is not a relative path under library/ or cache/",
            Self::Missing => "file is missing",
            Self::Outside => "file resolves outside library/ and cache/",
            Self::NotAFile => "not a regular file",
            Self::Empty => "file is empty",
            Self::TooBig => "file is over the size limit",
        }
    }
}

/// The file the PC may send for `id`, or `None` (and a log line saying why). `root` is the
/// data directory. Pure apart from the file system.
pub fn servable_file(
    c: &Connection,
    root: &Path,
    id: &TrackId,
) -> mixtape_library::Result<Option<ServedFile>> {
    Ok(match judge(c, root, id, MAX_FETCH_BYTES)? {
        Ok(file) => Some(file),
        Err(why) => {
            tracing::info!(track = %id, why = why.why(), "file request refused");
            None
        }
    })
}

/// [`servable_file`] with the size limit as a parameter and the reason as the error.
pub(crate) fn judge(
    c: &Connection,
    root: &Path,
    id: &TrackId,
    max: u64,
) -> mixtape_library::Result<Result<ServedFile, Refused>> {
    if !id.is_safe() {
        return Ok(Err(Refused::UnsafeId));
    }
    let row: Option<Row> = c
        .query_row(
            "SELECT m.path, m.container, m.lufs, m.true_peak, m.source_id, t.state
             FROM media_files m JOIN tracks t ON t.id = m.track_id WHERE m.track_id = ?1",
            [id.as_str()],
            |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                ))
            },
        )
        .optional()?;
    let Some((path, container, lufs, true_peak, source, state)) = row else {
        return Ok(Err(Refused::NoMediaRow));
    };
    Ok(check_row(
        root, &path, &container, lufs, true_peak, source, &state, max,
    ))
}

#[allow(clippy::too_many_arguments)]
fn check_row(
    root: &Path,
    path: &str,
    container: &str,
    lufs: Option<f64>,
    true_peak: Option<f64>,
    source: Option<String>,
    state: &str,
    max: u64,
) -> Result<ServedFile, Refused> {
    if !matches!(state, "downloaded" | "cached") {
        return Err(Refused::State);
    }
    if !matches!(container, "webm" | "m4a") {
        return Err(Refused::Container);
    }
    let source_id = match source {
        Some(s) => Some(TrackId::parse(&s).ok_or(Refused::UnsafeSource)?),
        None => None,
    };
    let top = top_dir(Path::new(path)).ok_or(Refused::Path)?;
    let canon_root = std::fs::canonicalize(root).map_err(|_| Refused::Missing)?;
    let file = std::fs::canonicalize(root.join(path)).map_err(|_| Refused::Missing)?;
    // `canon_root/library` is itself canonical unless `library` is a link to somewhere else, in
    // which case no resolved file starts with it.
    if !file.starts_with(canon_root.join(top)) {
        return Err(Refused::Outside);
    }
    let meta = std::fs::metadata(&file).map_err(|_| Refused::Missing)?;
    if !meta.is_file() {
        return Err(Refused::NotAFile);
    }
    let size = meta.len();
    if size == 0 {
        return Err(Refused::Empty);
    }
    if size > max {
        return Err(Refused::TooBig);
    }
    Ok(ServedFile {
        file,
        size,
        container: container.to_owned(),
        lufs,
        true_peak,
        source_id,
    })
}

/// `library` or `cache` when `path` is relative, made of plain names only (no `..`, no `.`, no
/// root or drive) and has a file name below that first folder.
fn top_dir(path: &Path) -> Option<&'static str> {
    let mut parts = path.components();
    let Some(Component::Normal(first)) = parts.next() else {
        return None;
    };
    let top = match first.to_str()? {
        "library" => "library",
        "cache" => "cache",
        _ => return None,
    };
    let mut rest = 0;
    for part in parts {
        if !matches!(part, Component::Normal(_)) {
            return None;
        }
        rest += 1;
    }
    (rest > 0).then_some(top)
}

/// Whether `path` is a relative path of plain names, for the files the receiver deletes.
fn is_plain_relative(path: &str) -> bool {
    let p = Path::new(path);
    p.components().count() > 0 && p.components().all(|c| matches!(c, Component::Normal(_)))
}

/// What a server-side `Fetch` leaves the host to do: the session is open, nothing is sent yet.
pub struct FetchRequest<S> {
    pub session: Session<S>,
    pub track: TrackId,
    /// The paired phone's name, for the log.
    pub peer_name: String,
}

impl<S> std::fmt::Debug for FetchRequest<S> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FetchRequest")
            .field("track", &self.track)
            .field("peer", &self.peer_name)
            .finish_non_exhaustive()
    }
}

impl<S: Stream> FetchRequest<S> {
    /// Answers `NoFile { why }` (for «busy»: the host decides that before any file is looked at).
    pub async fn refuse(&mut self, why: NoFile) -> Result<(), PeerError> {
        self.session.send(&Msg::NoFile { why }).await
    }

    /// Looks the file up under `root` ([`servable_file`]) and sends it, or `NoFile { NotHere }`.
    /// Returns the bytes sent (0 when there was no file).
    pub async fn serve(&mut self, db: &Db, root: &Path) -> Result<u64, PeerError> {
        let (id, root) = (self.track.clone(), root.to_owned());
        let file = blocking(db, move |c| servable_file(c, &root, &id)).await?;
        send_file(&mut self.session, file).await
    }
}

/// Sends `file`: `FileHead`, the chunks, `FileEnd` with the SHA-256 of what was read. `None`
/// sends `NoFile { NotHere }` and returns 0. A file that is not what [`servable_file`] saw any
/// more (changed size, shorter than announced) ends the transfer with an error and no `FileEnd`,
/// so the receiver keeps nothing.
pub async fn send_file<S: Stream>(
    s: &mut Session<S>,
    file: Option<ServedFile>,
) -> Result<u64, PeerError> {
    let Some(file) = file else {
        s.send(&Msg::NoFile {
            why: NoFile::NotHere,
        })
        .await?;
        return Ok(0);
    };
    let mut f = tokio::fs::File::open(&file.file).await?;
    let meta = f.metadata().await?;
    // Checked on the open handle, so a file swapped after `servable_file` is caught too.
    if !meta.is_file() || meta.len() == 0 || meta.len() > MAX_FETCH_BYTES {
        s.send(&Msg::NoFile {
            why: NoFile::NotHere,
        })
        .await?;
        return Ok(0);
    }
    let size = meta.len();
    s.send(&Msg::FileHead {
        container: file.container,
        size,
        lufs: file.lufs,
        true_peak: file.true_peak,
        source_id: file.source_id.map(|t| t.as_str().to_owned()),
    })
    .await?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; FETCH_CHUNK];
    let mut sent = 0u64;
    while sent < size {
        let want = FETCH_CHUNK.min((size - sent) as usize);
        let n = read_full(&mut f, &mut buf[..want]).await?;
        if n == 0 {
            return Err(PeerError::Protocol(
                "the file got shorter while it was sent".into(),
            ));
        }
        hasher.update(&buf[..n]);
        s.send(&Msg::FileChunk {
            data: URL_SAFE_NO_PAD.encode(&buf[..n]),
        })
        .await?;
        sent += n as u64;
    }
    s.send(&Msg::FileEnd {
        sha256: hex(&hasher.finalize()),
    })
    .await?;
    Ok(sent)
}

/// Reads until `buf` is full or the file ends.
async fn read_full(f: &mut tokio::fs::File, buf: &mut [u8]) -> std::io::Result<usize> {
    let mut n = 0;
    while n < buf.len() {
        match f.read(&mut buf[n..]).await? {
            0 => break,
            k => n += k,
        }
    }
    Ok(n)
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    bytes
        .iter()
        .fold(String::with_capacity(bytes.len() * 2), |mut s, b| {
            let _ = write!(s, "{b:02x}");
            s
        })
}

/// What a finished fetch stored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fetched {
    /// The new file, relative to the data directory (`library/<id>.<ext>`).
    pub path: String,
    pub size: u64,
    pub sha256: String,
}

/// Why a fetch gave nothing.
#[derive(Debug, thiserror::Error)]
pub enum FetchFailure {
    /// The PC has no file for the track (or refused it).
    #[error(
        "{}",
        tr(
            "the file is not on the computer",
            "файлу немає на комп'ютері",
            "файла нет на компьютере"
        )
    )]
    NotHere,
    /// The PC is sending other files; try again in a moment.
    #[error(
        "{}",
        tr(
            "the computer is busy sending other files, try again in a moment",
            "комп'ютер надсилає інші файли, спробуйте за хвилину",
            "компьютер отправляет другие файлы, попробуйте через минуту"
        )
    )]
    Busy,
    /// The PC runs a Mixtape without revision 4.
    #[error(
        "{}",
        tr(
            "the computer needs an update",
            "комп'ютер потребує оновлення",
            "компьютеру нужно обновление"
        )
    )]
    Outdated,
    #[error("{0}")]
    Peer(PeerError),
    /// The file could not be stored here.
    #[error("{}: {}", tr("couldn't save the file", "не вдалося зберегти файл", "не удалось сохранить файл"), .0)]
    Io(std::io::Error),
}

impl From<PeerError> for FetchFailure {
    fn from(e: PeerError) -> Self {
        match e {
            PeerError::Outdated => Self::Outdated,
            e => Self::Peer(e),
        }
    }
}

impl From<std::io::Error> for FetchFailure {
    fn from(e: std::io::Error) -> Self {
        Self::Io(e)
    }
}

impl From<mixtape_library::Error> for FetchFailure {
    fn from(e: mixtape_library::Error) -> Self {
        Self::Peer(e.into())
    }
}

impl From<FetchFailure> for AppError {
    fn from(e: FetchFailure) -> Self {
        let kind = match &e {
            FetchFailure::NotHere => ErrorKind::NotFound,
            FetchFailure::Busy | FetchFailure::Outdated => ErrorKind::Invalid,
            FetchFailure::Io(_) => ErrorKind::Storage,
            FetchFailure::Peer(_) => return match e {
                FetchFailure::Peer(p) => p.into(),
                _ => unreachable!("matched above"),
            },
        };
        AppError::new(kind, e.to_string())
    }
}

/// Deletes the part file unless disarmed, so a failed or abandoned (future dropped) fetch
/// leaves nothing behind.
struct PartGuard(Option<PathBuf>);

impl PartGuard {
    fn disarm(&mut self) {
        self.0 = None;
    }
}

impl Drop for PartGuard {
    fn drop(&mut self) {
        if let Some(p) = self.0.take() {
            let _ = std::fs::remove_file(p);
        }
    }
}

/// Asks the paired PC for `id`'s audio file over `stream` (connected to the PC) and stores it as
/// this device's own download: `library/<id>.<ext>` under `root`, state `downloaded`, with the
/// PC's loudness and source video, and the unplayable mark cleared. A cached copy it replaces is
/// deleted. Checks that the PC announces revision 4 before sending anything
/// ([`FetchFailure::Outdated`]). Size and SHA-256 are verified before the file is moved into
/// place; on any failure (also when this future is dropped) no file, no part file and no row
/// remain. There is no timeout here: the app wraps the call.
pub async fn fetch_into_library<S: Stream>(
    stream: S,
    db: &Db,
    root: &Path,
    id: &TrackId,
) -> Result<Fetched, FetchFailure> {
    fetch_rev(stream, db, root, id, REV).await
}

/// [`fetch_into_library`] announcing revision `rev` (tests play older builds).
pub(super) async fn fetch_rev<S: Stream>(
    stream: S,
    db: &Db,
    root: &Path,
    id: &TrackId,
    rev: u32,
) -> Result<Fetched, FetchFailure> {
    if !id.is_safe() {
        return Err(PeerError::Protocol("invalid track id".into()).into());
    }
    let (me, pairing) = blocking(db, |c| {
        Ok((settings::device_id(c)?, peer_store::pairing(c)?))
    })
    .await?;
    let pairing = pairing.ok_or(PeerError::NotPaired)?;
    let mut s = Session::client_rev(stream, &me, &pairing.key, false, rev).await?;
    if s.peer_device != pairing.peer_device {
        return Err(PeerError::Protocol("another PC answered".into()).into());
    }
    note_peer_rev(db, s.peer_rev()).await?;
    if s.rev() < 4 {
        return Err(FetchFailure::Outdated);
    }
    s.send(&Msg::Fetch { track: id.clone() }).await?;
    let head = match first_answer(&mut s).await? {
        Msg::FileHead {
            container,
            size,
            lufs,
            true_peak,
            source_id,
        } => Head {
            container,
            size,
            lufs,
            true_peak,
            source_id,
        },
        Msg::NoFile {
            why: NoFile::NotHere,
        } => return Err(FetchFailure::NotHere),
        Msg::NoFile { why: NoFile::Busy } => return Err(FetchFailure::Busy),
        _ => return Err(PeerError::Protocol("expected FileHead".into()).into()),
    };
    let head = head.checked(id)?;
    if crate::disk::free_bytes(root).is_ok_and(|free| free < head.size) {
        return Err(std::io::Error::other(tr(
            "not enough free space",
            "недостатньо місця на диску",
            "недостаточно места на диске",
        ))
        .into());
    }

    let rel = library_name(id, &head.source, &head.container);
    let path = root.join(&rel);
    let part = part_path(&path);
    if let Some(dir) = path.parent() {
        tokio::fs::create_dir_all(dir).await?;
    }
    let mut guard = PartGuard(Some(part.clone()));
    let sha256 = receive(&mut s, &part, head.size).await?;

    // Into place, then into the library; the row is the last thing written.
    std::fs::rename(&part, &path)?;
    guard.disarm();
    let (id2, rel2, container, size) = (id.clone(), rel.clone(), head.container.clone(), head.size);
    let (source, lufs, true_peak) = (head.source.clone(), head.lufs, head.true_peak);
    let stored = db_write(db, move |t| {
        if repo::track(t, &id2)?.is_none() {
            return Err(mixtape_library::Error::Other(
                "the track is not in the library".into(),
            ));
        }
        let media = MediaFile {
            track_id: id2.clone(),
            path: rel2,
            container,
            itag: None,
            size_bytes: size,
            sample_rate: None,
            location: FileLocation::Library,
        };
        let replaced = store_download(t, &media)?;
        audio_source::set_file_source(t, &id2, &source)?;
        if let (Some(lufs), Some(peak)) = (lufs, true_peak) {
            repo::set_loudness(t, &id2, lufs, peak)?;
        }
        Ok(replaced)
    })
    .await;
    match stored {
        Ok(replaced) => {
            if let Some(old) = replaced.filter(|p| is_plain_relative(p))
                && let Err(e) = std::fs::remove_file(root.join(&old))
                && e.kind() != std::io::ErrorKind::NotFound
            {
                tracing::warn!(%id, error = %e, "replaced audio file left behind");
            }
            Ok(Fetched {
                path: rel,
                size,
                sha256,
            })
        }
        Err(e) => {
            let _ = std::fs::remove_file(&path);
            Err(e.into())
        }
    }
}

/// `FileHead` as received.
struct Head {
    container: String,
    size: u64,
    lufs: Option<f64>,
    true_peak: Option<f64>,
    source_id: Option<String>,
}

/// A `FileHead` that passed the receiver's checks.
struct CheckedHead {
    container: String,
    size: u64,
    lufs: Option<f64>,
    true_peak: Option<f64>,
    /// The video the file comes from (the track itself when the PC named none).
    source: TrackId,
}

impl Head {
    fn checked(self, id: &TrackId) -> Result<CheckedHead, PeerError> {
        if !matches!(self.container.as_str(), "webm" | "m4a") {
            return Err(PeerError::Protocol("unknown container".into()));
        }
        if self.size == 0 || self.size > MAX_FETCH_BYTES {
            return Err(PeerError::Protocol("file size out of range".into()));
        }
        let source = match self.source_id {
            Some(s) => {
                TrackId::parse(&s).ok_or_else(|| PeerError::Protocol("invalid source id".into()))?
            }
            None => id.clone(),
        };
        let sane = |v: Option<f64>| v.filter(|v| v.is_finite());
        Ok(CheckedHead {
            container: self.container,
            size: self.size,
            lufs: sane(self.lufs),
            true_peak: sane(self.true_peak),
            source,
        })
    }
}

/// `<final>.fetch.part`: not the downloader's `.part` (it resumes those by their own marker).
fn part_path(final_path: &Path) -> PathBuf {
    let mut s = final_path.as_os_str().to_owned();
    s.push(".fetch.part");
    PathBuf::from(s)
}

/// Writes the chunks into `part` until `FileEnd`; checks the length and the checksum. Returns the
/// hex SHA-256.
async fn receive<S: Stream>(
    s: &mut Session<S>,
    part: &Path,
    size: u64,
) -> Result<String, FetchFailure> {
    let mut out = tokio::fs::File::create(part).await?;
    let mut hasher = Sha256::new();
    let mut got = 0u64;
    loop {
        match s.recv().await? {
            Msg::FileChunk { data } => {
                let raw = URL_SAFE_NO_PAD
                    .decode(data.as_bytes())
                    .map_err(|_| PeerError::Protocol("bad file chunk".into()))?;
                if raw.len() > FETCH_CHUNK || got + raw.len() as u64 > size {
                    return Err(PeerError::Protocol("more file data than announced".into()).into());
                }
                hasher.update(&raw);
                out.write_all(&raw).await?;
                got += raw.len() as u64;
            }
            Msg::FileEnd { sha256 } => {
                if got != size {
                    return Err(PeerError::Protocol("the file ended short".into()).into());
                }
                let sum = hex(&hasher.finalize());
                if !sum.eq_ignore_ascii_case(&sha256) {
                    return Err(
                        PeerError::Protocol("the file's checksum does not match".into()).into(),
                    );
                }
                out.flush().await?;
                return Ok(sum);
            }
            _ => return Err(PeerError::Protocol("expected FileChunk or FileEnd".into()).into()),
        }
    }
}

/// The server's first encrypted frame; a hang-up without one is a key mismatch.
async fn first_answer<S: Stream>(s: &mut Session<S>) -> Result<Msg, PeerError> {
    match s.recv().await {
        Err(PeerError::Closed) => Err(PeerError::BadKey),
        r => r,
    }
}

#[cfg(test)]
#[path = "fetch_tests.rs"]
mod tests;
