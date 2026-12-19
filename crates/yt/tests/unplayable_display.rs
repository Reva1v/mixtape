//! `YtError::Unplayable` reads as the kind's label in the interface language. The language is
//! process-wide, so this is its own test binary and one test.

use mixtape_core::{ErrorKind, Lang, Unplayable, UnplayableKind, l10n::set_lang};
use mixtape_yt::YtError;

fn gone(kind: UnplayableKind) -> YtError {
    YtError::Unplayable(Unplayable { kind, reason: "YouTube's own words".into() })
}

#[test]
fn display_is_the_label_in_each_language_and_unplayable_is_some_only_for_it() {
    for lang in [Lang::En, Lang::Uk, Lang::Ru] {
        set_lang(lang);
        for kind in UnplayableKind::ALL {
            let e = gone(kind);
            assert_eq!(e.to_string(), kind.label(), "{lang:?} {kind:?}");
            assert!(!e.to_string().contains("YouTube's own words"), "the raw text stays out of the message");
        }
    }
    set_lang(Lang::En);
    assert_eq!(gone(UnplayableKind::Copyright).to_string(), "Removed by the copyright holder");

    let u = gone(UnplayableKind::Age);
    assert_eq!(u.unplayable().map(|u| u.kind), Some(UnplayableKind::Age));
    assert_eq!(u.unplayable().unwrap().reason, "YouTube's own words");
    for e in [
        YtError::Auth,
        YtError::RateLimited,
        YtError::Network("n".into()),
        YtError::Unavailable("u".into()),
        YtError::Parse("p".into()),
        YtError::Tool("t".into()),
    ] {
        assert!(e.unplayable().is_none(), "{e:?}");
    }
    let app: mixtape_core::AppError = gone(UnplayableKind::Private).into();
    assert_eq!(app.kind, ErrorKind::YouTube);
    assert_eq!(app.message, "Private video");
}
