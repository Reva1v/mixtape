//! Audio engine: decoding (symphonia + libopus), resampling, gapless or crossfaded playback
//! through cpal (WASAPI shared), EBU R128 loudness and normalisation gain.
//!
//! The engine thread owns every decoder and pushes interleaved stereo f32 at the device rate
//! into a lock-free ring; the device callback only pops from it. See [`Engine`].

pub mod analysis;
pub mod capture;
mod crossfade;
mod decoder;
mod engine;
mod eq;
mod eq_presets;
mod eq_stage;
pub mod eq_text;
mod fft;
mod gain;
mod live;
mod loudness;
mod nudge;
mod output;
mod pipeline;
mod resample;
mod smart;
mod sparse;
mod spectrum;
mod timeline;

use std::fmt;
use std::path::PathBuf;
use std::sync::Arc;

pub use analysis::{ANALYSIS_VERSION, Key, TrackAnalysis, analyze_file};
pub use decoder::{ProbeInfo, drop_segment_indexes, probe};
#[cfg(feature = "bench")]
#[doc(hidden)]
pub use engine::bench;
pub use engine::{Engine, EngineEvent, default_output};
pub use eq::{
    BandKind, Correction, EQ_FADE_MS, EqBand, EqConfig, MAX_CORRECTION_BANDS, MAX_CURVE_BANDS,
    TOP_OF_RATE, device_key, headroom_db, response_db,
};
pub use eq_presets::{BuiltinPreset, PRESETS};
pub use gain::gain_for;
pub use live::{
    LIVE_MAX_BUFFER, LIVE_READ_AHEAD, LIVE_START_SEGMENTS, LiveBuffer, LiveFailed, LiveReader,
    LiveState,
};
pub use loudness::{Loudness, measure_loudness};
pub use sparse::{READ_TIMEOUT, SparseCacheFile, SparseReader};
pub use spectrum::{
    SPECTRUM_BANDS, SPECTRUM_EVERY, SPECTRUM_FPS, SpectrumFrames, SpectrumSink,
};
pub use symphonia::core::io::MediaSource;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
    #[error("decode: {0}")]
    Decode(#[from] symphonia::core::errors::Error),
    #[error("no playable audio track")]
    NoTrack,
    #[error("resample: {0}")]
    Resample(String),
    #[error("output device: {0}")]
    Output(String),
    #[error("loudness: {0}")]
    Loudness(#[from] ebur128::Error),
    /// A streamed source's bytes are not downloaded yet; the engine retries later.
    #[error("waiting for the download")]
    Buffering,
    /// A live broadcast failed; the text is the reason alone, it is shown to the user as is.
    #[error("{0}")]
    Live(String),
}

pub type Result<T> = std::result::Result<T, Error>;

/// Something the engine can play.
#[derive(Clone)]
pub struct Source {
    /// Opaque id echoed back in [`EngineEvent`]s.
    pub id: String,
    pub open: SourceOpener,
    /// Normalisation gain from [`gain_for`].
    pub gain_db: f32,
    /// File extension (`"webm"`, `"m4a"`) to speed up probing.
    pub hint_ext: Option<String>,
    /// Whether the transition into this source may crossfade (see
    /// [`Engine::set_crossfade`]); `false` keeps it gapless, e.g. within an album.
    pub crossfade: bool,
    /// Tempo, key and structure for smart transitions, once the track was analysed.
    pub analysis: Option<Arc<TrackAnalysis>>,
}

/// Opens the byte stream on the engine thread, so a slow source never blocks the caller. It may
/// be called again: symphonia readers cannot seek back once they hit the end, so a seek after
/// that reopens the source.
#[derive(Clone)]
pub enum SourceOpener {
    File(PathBuf),
    /// Any seekable stream. Its reads run on the engine thread, so they should not block.
    Custom(Arc<dyn Fn() -> std::io::Result<Box<dyn MediaSource>> + Send + Sync>),
    /// A file still being downloaded. The engine never waits inside its reads: while the bytes
    /// it needs are missing it skips decoding and reports [`EngineEvent::Buffering`].
    Sparse(Arc<SparseCacheFile>),
    /// A live broadcast: ADTS frames pushed segment by segment into a [`LiveBuffer`]. Reads
    /// never block; the stream has no length and cannot be sought.
    Live(Arc<LiveBuffer>),
}

impl Source {
    pub fn file(id: impl Into<String>, path: impl Into<PathBuf>, gain_db: f32) -> Self {
        let path = path.into();
        let hint_ext = path
            .extension()
            .and_then(|e| e.to_str())
            .map(str::to_ascii_lowercase);
        Self {
            id: id.into(),
            open: SourceOpener::File(path),
            gain_db,
            hint_ext,
            crossfade: true,
            analysis: None,
        }
    }

    /// A track streamed into `file`; `ext` is its container (`"webm"`, `"m4a"`).
    pub fn stream(
        id: impl Into<String>,
        file: Arc<SparseCacheFile>,
        ext: &str,
        gain_db: f32,
    ) -> Self {
        Self {
            id: id.into(),
            open: SourceOpener::Sparse(file),
            gain_db,
            hint_ext: Some(ext.to_ascii_lowercase()),
            crossfade: true,
            analysis: None,
        }
    }
}

/// Decodes everything a [`LiveBuffer`] still holds, from its oldest byte on, headless: the number
/// of stereo frames, once the broadcast has ended. For tests of the crates that fill the buffer
/// (an early [`LiveReader`] keeps the whole run in it).
#[cfg(feature = "no-device")]
#[doc(hidden)]
pub fn decode_live_to_end(buffer: &Arc<LiveBuffer>) -> Result<u64> {
    let opener = SourceOpener::Live(buffer.clone());
    let mut dec = decoder::Decoder::try_open(opener, Some("aac"), live::Join::Oldest)?;
    let (mut frames, mut out) = (0u64, Vec::new());
    loop {
        out.clear();
        match dec.next_chunk(&mut out) {
            Ok(true) => frames += out.len() as u64 / 2,
            Ok(false) => return Ok(frames),
            Err(e) => return Err(e),
        }
    }
}

impl Source {
    /// A live broadcast read from `buffer` (ADTS, so `aac` is the probe hint). Never
    /// crossfaded: it has no duration, so the engine neither lines up a successor nor fades.
    pub fn live(id: impl Into<String>, buffer: Arc<LiveBuffer>, gain_db: f32) -> Self {
        Self {
            id: id.into(),
            open: SourceOpener::Live(buffer),
            gain_db,
            hint_ext: Some("aac".into()),
            crossfade: false,
            analysis: None,
        }
    }

    /// Whether this is a live broadcast.
    pub fn is_live(&self) -> bool {
        matches!(self.open, SourceOpener::Live(_))
    }
}

impl SourceOpener {
    fn open(self) -> std::io::Result<Box<dyn MediaSource>> {
        match self {
            Self::File(path) => Ok(Box::new(std::fs::File::open(path)?)),
            Self::Custom(open) => open(),
            Self::Sparse(file) => {
                let mut r = file.reader();
                r.set_nonblocking(true);
                Ok(Box::new(r))
            }
            Self::Live(buffer) => Ok(Box::new(buffer.reader())),
        }
    }

    /// Whether opening can start without waiting for a download.
    fn ready(&self) -> bool {
        match self {
            Self::Sparse(file) => decoder::can_open(file),
            Self::Live(buffer) => buffer.can_open(),
            _ => true,
        }
    }
}

impl fmt::Debug for Source {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Source")
            .field("id", &self.id)
            .field("open", &self.open)
            .field("gain_db", &self.gain_db)
            .field("crossfade", &self.crossfade)
            .field("analysis", &self.analysis.is_some())
            .finish()
    }
}

impl fmt::Debug for SourceOpener {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::File(p) => f.debug_tuple("File").field(p).finish(),
            Self::Custom(_) => f.write_str("Custom"),
            Self::Sparse(file) => f.debug_tuple("Sparse").field(&file.path()).finish(),
            Self::Live(buffer) => f.debug_tuple("Live").field(&buffer.state()).finish(),
        }
    }
}
