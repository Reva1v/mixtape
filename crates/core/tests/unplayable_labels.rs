//! The labels switch the process-wide interface language, so they live in a test binary of
//! their own (a lib test that sets the language would race with the others).

use mixtape_core::{Lang, UnplayableKind, l10n::set_lang};
use std::collections::HashSet;

#[test]
fn labels_exist_and_differ_in_every_language() {
    let mut per_lang: Vec<Vec<&'static str>> = Vec::new();
    for lang in [Lang::En, Lang::Uk, Lang::Ru] {
        set_lang(lang);
        let labels: Vec<&'static str> = UnplayableKind::ALL.iter().map(|k| k.label()).collect();
        assert!(labels.iter().all(|l| !l.trim().is_empty()), "{lang:?}: {labels:?}");
        let distinct: HashSet<_> = labels.iter().collect();
        assert_eq!(distinct.len(), labels.len(), "{lang:?}: one label per kind");
        per_lang.push(labels);
    }
    set_lang(Lang::En);
    for i in 0..UnplayableKind::ALL.len() {
        let (en, uk, ru) = (per_lang[0][i], per_lang[1][i], per_lang[2][i]);
        assert!(en != uk && en != ru && uk != ru, "{:?}: {en} / {uk} / {ru}", UnplayableKind::ALL[i]);
    }
    // The owner's wording for the takedown.
    assert_eq!(per_lang[2][0], "Удалено правообладателем");
}
