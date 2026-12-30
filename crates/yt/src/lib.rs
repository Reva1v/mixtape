//! Everything that talks to YouTube Music, behind one boundary (constitution IV):
//! cookies and request signing, the InnerTube client and its parsers, stream URLs via
//! the yt-dlp sidecar, cover URLs and request pacing.

pub mod api;
pub mod auth;
pub mod chain;
pub mod direct;
pub mod google;
pub mod home;
pub mod innertube;
pub mod library_edit;
pub mod limits;
pub mod loudness;
pub mod meta;
pub mod parse;
pub mod playability;
pub mod playlist_edit;
pub mod plays;
pub mod queue;
pub mod radio;
pub mod related;
pub mod resolver;
pub mod search;
pub mod thumbs;
pub mod tv;
pub mod visitor;
pub mod ytdlp_release;
pub mod ytdlp_update;

#[cfg(test)]
pub(crate) mod test_server;

use mixtape_core::{AppError, ErrorKind, Unplayable, tr};

#[derive(Debug, thiserror::Error)]
pub enum YtError {
    #[error("{}: {}", tr("No connection to YouTube", "Немає з'єднання з YouTube", "нет соединения с YouTube"), .0)]
    Network(String),
    /// Cookies are missing, expired or rejected — the UI asks to reconnect.
    #[error("{}", tr(
        "YouTube Music sign-in expired, connect the account again",
        "Вхід у YouTube Music закінчився, підключіть акаунт знову",
        "вход в YouTube Music истёк, подключите аккаунт заново",
    ))]
    Auth,
    /// YouTube throttles us (HTTP 429 or "confirm you're not a bot").
    #[error("{}", tr(
        "YouTube is limiting requests for now, we'll try again later",
        "YouTube тимчасово обмежив запити, спробуємо пізніше",
        "YouTube временно ограничил запросы, попробуем позже",
    ))]
    RateLimited,
    /// This item cannot be played or downloaded; the text says why, in the app language.
    #[error("{0}")]
    Unavailable(String),
    /// YouTube refuses this track for good (copyright, removed, private, region, age, members
    /// or Premium only), and no other client or sign-in will change that. Only the resolvers
    /// (direct, yt-dlp, chain) produce it; the text is the kind's short label, YouTube's own
    /// words are in [`Unplayable::reason`].
    #[error("{}", .0.kind.label())]
    Unplayable(Unplayable),
    #[error("{}: {}", tr("Couldn't read the YouTube response", "Не вдалося розібрати відповідь YouTube", "не удалось разобрать ответ YouTube"), .0)]
    Parse(String),
    #[error("yt-dlp: {0}")]
    Tool(String),
}

pub type Result<T> = std::result::Result<T, YtError>;

impl YtError {
    /// The mark for a track YouTube refuses for good; `None` for every transient failure.
    pub fn unplayable(&self) -> Option<&Unplayable> {
        match self {
            Self::Unplayable(u) => Some(u),
            _ => None,
        }
    }
}

impl From<reqwest::Error> for YtError {
    fn from(e: reqwest::Error) -> Self {
        Self::Network(e.to_string())
    }
}

impl From<YtError> for AppError {
    fn from(e: YtError) -> Self {
        let kind = match e {
            YtError::Network(_) => ErrorKind::Network,
            YtError::Auth => ErrorKind::Auth,
            YtError::RateLimited
            | YtError::Unavailable(_)
            | YtError::Unplayable(_)
            | YtError::Parse(_)
            | YtError::Tool(_) => {
                ErrorKind::YouTube
            }
        };
        AppError::new(kind, e.to_string())
    }
}
