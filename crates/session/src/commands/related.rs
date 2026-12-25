//! «О треке» (specs/016): the page of what YouTube Music shows under «Похожие», and the links on
//! it. The page's types, its mapping and its cache are in `mixtape_sync::related`, shared with
//! the phone. The page is read signed out, so nothing here needs the account.

use super::catalog::{cover_sink, yt_error};
use super::{CmdResult, blocking};
use crate::state::Session;
use mixtape_core::l10n::{Lang, lang};
use mixtape_core::{AppError, ErrorKind, TrackId, tr};
use mixtape_sync::related::{Entry, Look, RelatedCache, RelatedPage, to_page, web_url};
use mixtape_sync::search::{CoverJob, SearchGate, spawn_covers};
use mixtape_yt::related::TrackRelated;
use std::future::Future;
use std::sync::Arc;
use tauri::State;

/// The pages of this run of the app; the interface keeps none of its own.
static CACHE: RelatedCache = RelatedCache::new();

/// The page of `id`, from `cache` or through `read` (and then kept). `covers` gets the page's
/// covers either way: the cache cleanup may have removed them since the page was read.
async fn page_of<R, F>(
    cache: &RelatedCache,
    id: &TrackId,
    lang: impl FnOnce() -> Lang,
    read: R,
    covers: impl FnOnce(&[CoverJob]),
) -> CmdResult<RelatedPage>
where
    R: FnOnce() -> F,
    F: Future<Output = CmdResult<TrackRelated>>,
{
    // Once, before the read: a page that arrives after the language changed is kept under the
    // one it was asked in, not under the new one.
    let lang = lang();
    let entry = match cache.look(id, lang) {
        Look::NotYoutube => return Ok(RelatedPage::default()),
        Look::Cached(entry) => entry,
        Look::Ask => {
            let (page, covers) = to_page(read().await?, id);
            let entry = Entry { page, covers };
            cache.keep(id, lang, entry.clone());
            entry
        }
    };
    covers(&entry.covers);
    Ok(entry.page)
}

/// The «О треке» page of `id`; empty for a file YouTube knows nothing of. The covers follow the
/// answer (`covers:ready`).
#[tauri::command]
pub async fn track_related(state: State<'_, Arc<Session>>, id: TrackId) -> CmdResult<RelatedPage> {
    let st = state.inner().clone();
    page_of(
        &CACHE,
        &id,
        lang,
        || async { st.yt.related(&id).await.map_err(|e| yt_error(&st, e)) },
        |jobs| {
            // A gate of its own: a newer search must not abort these downloads.
            spawn_covers(&SearchGate::default().begin(), &cover_sink(&st), jobs);
        },
    )
    .await
}

/// Hands a web link to `shell`; nothing else ever reaches it.
fn open_with(url: &str, shell: impl FnOnce(&str) -> bool) -> CmdResult<()> {
    let url = web_url(url).ok_or_else(|| AppError::new(ErrorKind::Invalid, "url"))?;
    if !shell(url) {
        return Err(AppError::new(
            ErrorKind::Internal,
            tr(
                "Couldn't open the link",
                "Не вдалося відкрити посилання",
                "Не удалось открыть ссылку",
            ),
        ));
    }
    Ok(())
}

/// A link of the artist's description, in the default browser.
#[tauri::command]
pub async fn open_url(url: String) -> CmdResult<()> {
    blocking(move || open_with(&url, mixtape_win::open_url)).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use mixtape_yt::related::AboutArtist;
    use std::cell::{Cell, RefCell};
    use tauri::async_runtime::block_on;

    const TRACK: &str = "dQw4w9WgXcQ";

    /// What YouTube «answers»: a page with a description and one cover.
    fn answer() -> TrackRelated {
        TrackRelated {
            details: Some(mixtape_yt::related::SongDetails {
                album: None,
                thumbnail: Some("https://x/cover".into()),
                line: String::new(),
                plays: None,
                year: None,
                likes: None,
                subtitle: String::new(),
                footer: String::new(),
            }),
            about: Some(AboutArtist {
                text: "about".into(),
                source: vec![],
            }),
            ..Default::default()
        }
    }

    /// The flow with a fake YouTube: counts the reads and records the covers asked for.
    #[derive(Default)]
    struct Fake {
        cache: RelatedCache,
        reads: Cell<u32>,
        covers: RefCell<Vec<Vec<CoverJob>>>,
    }

    impl Fake {
        fn page(&self, id: &str, read: CmdResult<TrackRelated>) -> CmdResult<RelatedPage> {
            block_on(page_of(
                &self.cache,
                &TrackId::new(id),
                || Lang::En,
                || async {
                    self.reads.set(self.reads.get() + 1);
                    read
                },
                |jobs| self.covers.borrow_mut().push(jobs.to_vec()),
            ))
        }
    }

    #[test]
    fn a_file_youtube_does_not_know_gets_the_empty_page_without_a_read() {
        let fake = Fake::default();
        for id in [
            "local0123456789a",
            "sc0123456789abcdef",
            "bc0123456789abcdef",
        ] {
            assert_eq!(fake.page(id, Ok(answer())).unwrap(), RelatedPage::default());
        }
        assert_eq!(fake.reads.get(), 0);
        assert!(fake.covers.borrow().is_empty());
    }

    #[test]
    fn a_page_is_read_once_and_its_covers_are_asked_for_every_time() {
        let fake = Fake::default();
        let first = fake.page(TRACK, Ok(answer())).unwrap();
        assert_eq!(first.about.as_ref().unwrap().text, "about");
        let second = fake.page(TRACK, Ok(TrackRelated::default())).unwrap();
        assert_eq!(second, first);
        assert_eq!(fake.reads.get(), 1);
        let job = CoverJob {
            key: TRACK.into(),
            url: "https://x/cover".into(),
        };
        assert_eq!(*fake.covers.borrow(), [vec![job.clone()], vec![job]]);
    }

    #[test]
    fn an_empty_answer_is_a_page_too() {
        let fake = Fake::default();
        for _ in 0..2 {
            assert_eq!(
                fake.page(TRACK, Ok(TrackRelated::default())).unwrap(),
                RelatedPage::default()
            );
        }
        assert_eq!(fake.reads.get(), 1);
    }

    #[test]
    fn an_error_is_returned_and_the_next_call_reads_again() {
        let fake = Fake::default();
        let offline = Err(AppError::new(ErrorKind::Network, "down"));
        assert_eq!(
            fake.page(TRACK, offline).unwrap_err().kind,
            ErrorKind::Network
        );
        assert!(fake.covers.borrow().is_empty());
        assert!(fake.page(TRACK, Ok(answer())).unwrap().about.is_some());
        assert_eq!(fake.reads.get(), 2);
    }

    #[test]
    fn a_page_is_kept_under_the_language_it_was_asked_in() {
        let cache = RelatedCache::new();
        let id = TrackId::new(TRACK);
        // The app's language, changed while YouTube is still answering.
        let current = Cell::new(Lang::Ru);
        block_on(page_of(
            &cache,
            &id,
            || current.get(),
            || async {
                current.set(Lang::Uk);
                Ok(answer())
            },
            |_| {},
        ))
        .unwrap();
        assert!(matches!(cache.look(&id, Lang::Ru), Look::Cached(_)));
        assert_eq!(cache.look(&id, Lang::Uk), Look::Ask);
    }

    // The shell is a fake everywhere here: the real one would start a browser.

    #[test]
    fn a_bad_link_is_invalid_and_never_reaches_the_shell() {
        for url in [
            "javascript:alert(1)",
            "file:///C:/x.exe",
            "calc.exe",
            "https://",
            "",
        ] {
            let refused = open_with(url, |_| panic!("the shell got {url}"));
            assert_eq!(refused.unwrap_err().kind, ErrorKind::Invalid, "{url}");
        }
        // The command itself; Windows' own check would refuse this one as well.
        let refused = block_on(open_url("file:///C:/x.exe".into()));
        assert_eq!(refused.unwrap_err().kind, ErrorKind::Invalid);
    }

    #[test]
    fn a_web_link_reaches_the_shell_and_a_refusal_is_internal() {
        let given = RefCell::new(String::new());
        let url = "HTTP://creativecommons.org/licenses/by-sa/3.0/";
        open_with(url, |u| {
            given.replace(u.to_owned());
            true
        })
        .unwrap();
        assert_eq!(*given.borrow(), url);
        assert_eq!(
            open_with(url, |_| false).unwrap_err().kind,
            ErrorKind::Internal
        );
    }

    #[test]
    fn the_command_list_the_handler_and_the_capabilities_agree() {
        let handler = include_str!("../lib.rs");
        let list = include_str!("../../build.rs");
        let capabilities: serde_json::Value = serde_json::from_str(include_str!(
            "../../../../src-tauri/capabilities/default.json"
        ))
        .unwrap();
        let granted: Vec<&str> = capabilities["permissions"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|p| p.as_str())
            .collect();
        let new = ["track_related", "open_url"];
        for name in new {
            assert!(handler.contains(&format!("commands::related::{name},")), "handler: {name}");
            assert!(list.contains(&format!("\"{name}\",")), "build.rs: {name}");
            let permission = format!("mixtape:allow-{}", name.replace('_', "-"));
            assert!(granted.contains(&permission.as_str()), "capabilities: {permission}");
        }
        // Nothing of this module is registered or declared without being in the list above.
        assert_eq!(handler.matches("commands::related::").count(), new.len());
        let declared = include_str!("related.rs").matches("\n#[tauri::command]").count();
        assert_eq!(declared, new.len());
    }
}
