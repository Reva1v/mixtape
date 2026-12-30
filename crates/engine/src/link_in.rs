//! Mixtape links the island hands over (`api linkKind`, `linkOpen`, `linkReady`): the island
//! chooses where a link goes, the engine reads its kind and plays or opens it.

use crate::core::Core;
use mixtape_sync::mixtape_link::{self, MixtapeLink};
use mixtape_sync::url_import::{self, Link};
use serde_json::Value;
use std::sync::Arc;

/// A link in a log line is cut at this many characters.
const LOG_CHARS: usize = 200;

/// A track goes at once, anything else waits for the page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Track,
    /// A page, and a link Mixtape cannot read (its toast is the page's).
    Page,
}

impl Kind {
    pub fn name(self) -> &'static str {
        match self {
            Kind::Track => "track",
            Kind::Page => "page",
        }
    }
}

/// The kind, read the way the session's own inbox reads a link: `mixtape://`, then a plain
/// YouTube Music link.
pub fn kind_of(url: &str) -> Kind {
    let link = match mixtape_link::parse(url) {
        Some(MixtapeLink::Play { ids, .. }) => ids.into_iter().next().map(Link::Track),
        Some(MixtapeLink::Open(link)) => Some(link),
        None => url_import::find_link(url),
    };
    match link {
        Some(Link::Track(_)) => Kind::Track,
        _ => Kind::Page,
    }
}

/// A link for a log: at most [`LOG_CHARS`] characters.
fn short(url: &str) -> String {
    url.chars().take(LOG_CHARS).collect()
}

/// Plays or opens `url`. A track is the user's action: the engine starts, SMTC and the
/// services follow. An `Err` sends the island to the standalone Mixtape. Blocks.
pub fn open(core: &Arc<Core>, url: String) -> Result<(), Value> {
    let kind = kind_of(&url);
    tracing::info!(?kind, link = %short(&url), "mixtape link received");
    if !core.owner().is_island() {
        return Err(core.refusal());
    }
    if kind == Kind::Track {
        core.engine_player()?;
    }
    let session = core.session().ok_or_else(|| core.refusal())?;
    core.open_inbox(&session);
    mixtape_session::commands::link::hand_over(&session, url);
    Ok(())
}

/// The page listens for links: the session's inbox hands them on. Once per process.
pub fn ready(core: &Core) -> Result<(), Value> {
    let session = core.session().ok_or_else(|| core.refusal())?;
    core.open_inbox(&session);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const TRACK: &str = "dQw4w9WgXcQ";
    const ALBUM: &str = "MPREb_4pL8gzRtw1p";
    const PL: &str = "PLFgquLnL59alCl_2TQvOiD5Vgm1hCaGSI";
    const UC: &str = "UCuAXFkgsw1L7xaCfnd5JJOw";

    fn open_link(target: &str) -> String {
        let escaped = target
            .replace(':', "%3A")
            .replace('/', "%2F")
            .replace('?', "%3F")
            .replace('=', "%3D");
        format!("mixtape://open?url={escaped}")
    }

    #[test]
    fn a_play_link_and_a_track_page_are_tracks() {
        for url in [
            format!("mixtape://play?ids={TRACK}"),
            format!("MIXTAPE://PLAY?ids={TRACK}"),
            open_link(&format!("https://music.youtube.com/watch?v={TRACK}")),
            format!("https://music.youtube.com/watch?v={TRACK}"),
        ] {
            assert_eq!(kind_of(&url), Kind::Track, "{url}");
        }
    }

    #[test]
    fn other_pages_and_garbage_are_pages() {
        let pages = [
            open_link(&format!("https://music.youtube.com/browse/{ALBUM}")),
            open_link(&format!("https://music.youtube.com/playlist?list={PL}")),
            open_link(&format!("https://music.youtube.com/channel/{UC}")),
            format!("https://music.youtube.com/browse/{ALBUM}"),
        ];
        let garbage = [
            "mixtape://garbage",
            "mixtape://",
            "mixtape:",
            "",
            "mixtape://play?ids=short",
            "mixtape://open?url=https%3A%2F%2Fexample.com%2F",
        ];
        for url in pages.iter().map(String::as_str).chain(garbage) {
            assert_eq!(kind_of(url), Kind::Page, "{url}");
        }
    }

    #[test]
    fn a_logged_link_is_at_most_200_characters() {
        let long = format!("mixtape://{}", "ж".repeat(500));
        assert_eq!(short(&long).chars().count(), 200);
        assert_eq!(short("mixtape://a"), "mixtape://a");
    }
}
