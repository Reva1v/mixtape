//! The «same song» rule: pure text logic, no database and no network.
//!
//! `repo::TWIN_OF_T` (SQL) is the strict form used for likes: the same title (any case), the
//! same first artist, lengths within 2 s. This module is that rule written over plain strings
//! and extended for matching a music video with its audio version (spec 008, FR-004): video
//! marks («Official Video», «Lyric Video», «4K»…) are dropped from titles, the version marks
//! (live, remix, sped up…) must agree on both sides, artist names ignore «VEVO» and
//! « - Topic», and the length tolerance is the caller's (YouTube's own pairing is trusted
//! more than a search hit). With no marks and a 2 s tolerance the two rules agree; a test
//! keeps them that way.

use crate::normalize::normalize;
use std::collections::BTreeSet;

/// A clip and the audio version YouTube Music itself pairs it with may differ this much.
pub const PAIR_TOLERANCE_MS: u64 = 30_000;
/// A search hit must be this close in length to be taken for the same song.
pub const SEARCH_TOLERANCE_MS: u64 = 10_000;

/// What the rule looks at in a song.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SongKey {
    pub title: String,
    pub first_artist: String,
    pub duration_ms: u64,
}

/// Words that only say what kind of upload a video is. A bracketed group made of nothing
/// else (and a trailing « - …» segment) is dropped from the title.
const VIDEO_WORDS: &[&str] = &[
    "official",
    "music",
    "video",
    "videoclip",
    "clip",
    "lyric",
    "lyrics",
    "lyrical",
    "visualizer",
    "visualiser",
    "audio",
    "hd",
    "hq",
    "uhd",
    "4k",
    "8k",
    "1080p",
    "720p",
    "60fps",
    "remaster",
    "remastered",
    "mv",
    "m",
    "v",
    "explicit",
    "full",
    "song",
    "bonus",
    "track",
    "клип",
    "кліп",
    "видео",
    "відео",
    "официальный",
    "официальное",
    "официальная",
    "офіційний",
    "офіційне",
    "офіційна",
    "аудио",
    "аудіо",
    "текст",
];

const FEAT_WORDS: &[&str] = &["feat", "ft", "featuring"];
const OPEN: &[char] = &['(', '[', '{', '（', '［', '【', '「', '『'];
const CLOSE: &[char] = &[')', ']', '}', '）', '］', '】', '」', '』'];
const SEPARATORS: &[&str] = &[" - ", " – ", " — ", " | ", " // ", " ~ "];

/// Lowercased words of `s`: letters and digits only, apostrophes dropped (`Don't` → `dont`),
/// `&` read as `and`.
fn words(s: &str) -> Vec<String> {
    let mut out = String::with_capacity(s.len());
    for c in normalize(s).chars() {
        match c {
            '\'' | '’' | '‘' | '`' | '´' | 'ʼ' => {}
            '&' => out.push_str(" and "),
            c if c.is_alphanumeric() => out.push(c),
            _ => out.push(' '),
        }
    }
    out.split_whitespace().map(str::to_owned).collect()
}

fn is_year(w: &str) -> bool {
    w.len() == 4 && w.parse::<u32>().is_ok_and(|y| (1900..=2100).contains(&y))
}

/// A group (bracket content or trailing segment) that carries no part of the song's name:
/// only video words (a year may go with them, as in «2022 Remaster»), or a «feat.» credit.
fn droppable(inner: &str) -> bool {
    let w = words(inner);
    let Some(first) = w.first() else { return true };
    if FEAT_WORDS.contains(&first.as_str()) {
        return true;
    }
    let mut seen_video_word = false;
    for x in &w {
        if is_year(x) {
            continue;
        }
        if VIDEO_WORDS.contains(&x.as_str()) {
            seen_video_word = true;
        } else {
            return false;
        }
    }
    seen_video_word
}

/// Removes bracketed groups that are only video marks or credits; keeps the words of the
/// others (`Song (Live)` → `Song  Live `).
fn strip_brackets(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    loop {
        let Some(i) = rest.find(|c| OPEN.contains(&c)) else {
            out.push_str(rest);
            return out;
        };
        out.push_str(&rest[..i]);
        let after = &rest[i..];
        let open_len = after.chars().next().map_or(1, char::len_utf8);
        let body = &after[open_len..];
        let Some(j) = body.find(|c| CLOSE.contains(&c)) else {
            out.push_str(body);
            return out;
        };
        out.push(' ');
        if !droppable(&body[..j]) {
            out.push_str(&body[..j]);
            out.push(' ');
        }
        let close_len = body[j..].chars().next().map_or(1, char::len_utf8);
        rest = &body[j + close_len..];
    }
}

/// Cuts trailing « - Official Video» style segments (never the whole title).
fn strip_suffixes(mut s: String) -> String {
    loop {
        let cut = SEPARATORS
            .iter()
            .filter_map(|sep| s.rfind(sep).map(|p| (p, sep.len())))
            .max_by_key(|(p, _)| *p);
        match cut {
            Some((p, len))
                if !s[..p].trim().is_empty()
                    && !words(&s[p + len..]).is_empty()
                    && droppable(&s[p + len..]) =>
            {
                s.truncate(p);
            }
            _ => return s,
        }
    }
}

/// The title as a comparison key: lowercase words with video marks, «feat.» credits and
/// punctuation dropped. `Song (Official Video)` and `song - Lyric Video` both give `song`;
/// `Song (Live)` keeps `live` (the version marks are compared on their own).
pub fn clean_title(title: &str) -> String {
    let normalized = normalize(title);
    let stripped = strip_suffixes(strip_brackets(&normalized));
    let mut w = words(&stripped);
    if let Some(i) = w.iter().position(|x| FEAT_WORDS.contains(&x.as_str()))
        && i > 0
    {
        w.truncate(i);
    }
    if w.is_empty() {
        w = words(&normalized);
    }
    w.join(" ")
}

/// Version marks in a title: two uploads with different marks are different recordings.
pub fn version_marks(title: &str) -> BTreeSet<&'static str> {
    let w = words(title);
    let joined = format!(" {} ", w.join(" "));
    let word = |x: &str| w.iter().any(|y| y == x);
    let stem = |x: &str| w.iter().any(|y| y.starts_with(x));
    let phrase = |x: &str| joined.contains(&format!(" {x} "));
    let mut marks = BTreeSet::new();
    let mut mark = |on: bool, name: &'static str| {
        if on {
            marks.insert(name);
        }
    };
    mark(word("live") || word("лайв"), "live");
    mark(
        [
            "remix", "remixed", "rmx", "bootleg", "mashup", "rework", "refix",
        ]
        .iter()
        .any(|x| word(x))
            || stem("ремикс")
            || stem("ремікс"),
        "remix",
    );
    mark(
        stem("acoustic") || stem("акустич") || stem("акустик") || word("unplugged"),
        "acoustic",
    );
    mark(word("cover") || stem("кавер"), "cover");
    mark(
        phrase("sped up")
            || phrase("speed up")
            || word("speedup")
            || word("spedup")
            || word("sped")
            || stem("ускорен")
            || stem("прискорен"),
        "sped up",
    );
    mark(
        word("slowed") || stem("замедлен") || stem("сповільнен"),
        "slowed",
    );
    mark(word("nightcore"), "nightcore");
    mark(
        stem("instrumental") || stem("інструментал") || stem("инструментал"),
        "instrumental",
    );
    mark(stem("karaoke") || stem("караоке"), "karaoke");
    mark(word("demo"), "demo");
    mark(word("edit"), "edit");
    mark(word("extended"), "extended");
    mark(word("reverb"), "reverb");
    mark(word("8d"), "8d");
    mark(phrase("bass boosted"), "bass boosted");
    marks
}

/// An artist name as a comparison key: case, spaces and punctuation ignored, « - Topic»
/// and a trailing «VEVO» / «Official» dropped. Empty when nothing is left to compare.
/// Public so that maps keyed by artist (`discover`) agree with [`same_artist`] by construction.
pub fn artist_key(name: &str) -> String {
    let normalized = normalize(name);
    let base = ["- topic", "– topic", "— topic"]
        .iter()
        .find_map(|t| normalized.strip_suffix(t))
        .unwrap_or(&normalized);
    let key = words(base).concat();
    for suffix in ["vevo", "official"] {
        if let Some(rest) = key.strip_suffix(suffix)
            && rest.chars().count() >= 2
        {
            return rest.to_owned();
        }
    }
    key
}

/// The same first artist. A missing name never matches (the length rule needs a known
/// artist as the SQL twin rule does: `NULL = NULL` is not true there either).
pub fn same_artist(a: &str, b: &str) -> bool {
    let (a, b) = (artist_key(a), artist_key(b));
    !a.is_empty() && a == b
}

/// Drops a leading «Artist - » (or a longer credit line holding the artist) that uploads
/// without an art track put into the title.
fn without_artist_prefix(title: &str, artist: &str) -> String {
    let t = normalize(title);
    let a = normalize(artist);
    if !a.is_empty() {
        for sep in [" - ", " – ", " — ", " | ", ": "] {
            let prefix = format!("{a}{sep}");
            if let Some(rest) = t.strip_prefix(&prefix)
                && !rest.trim().is_empty()
            {
                return rest.to_owned();
            }
        }
        // «Lil Peep & XXXTENTACION - Falling Down» by «Lil Peep»: a credit line that holds the
        // first artist's words, before the first dash.
        let artist_words = words(&a);
        if let Some((i, len)) = [" - ", " – ", " — "]
            .iter()
            .filter_map(|sep| t.find(sep).map(|i| (i, sep.len())))
            .min_by_key(|(i, _)| *i)
        {
            let (prefix, rest) = (&t[..i], &t[i + len..]);
            if !rest.trim().is_empty()
                && !artist_words.is_empty()
                && words(prefix)
                    .windows(artist_words.len())
                    .any(|w| w == artist_words.as_slice())
            {
                return rest.to_owned();
            }
        }
    }
    t
}

/// `cand` is the same song as `clip`: same cleaned title, same version marks, same first
/// artist and a length within `tolerance_ms`. A length of 0 (unknown) never matches.
pub fn same_song(clip: &SongKey, cand: &SongKey, tolerance_ms: u64) -> bool {
    if clip.duration_ms == 0 || cand.duration_ms == 0 {
        return false;
    }
    if clip.duration_ms.abs_diff(cand.duration_ms) > tolerance_ms {
        return false;
    }
    if !same_artist(&clip.first_artist, &cand.first_artist) {
        return false;
    }
    let a = without_artist_prefix(&clip.title, &clip.first_artist);
    let b = without_artist_prefix(&cand.title, &cand.first_artist);
    if version_marks(&a) != version_marks(&b) {
        return false;
    }
    let (a, b) = (clean_title(&a), clean_title(&b));
    !a.is_empty() && a == b
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::repo::tests::{db, meta};
    use crate::repo::{liked_twins, set_liked, upsert_track};
    use mixtape_core::TrackId;

    fn key(title: &str, artist: &str, secs: u64) -> SongKey {
        SongKey {
            title: title.into(),
            first_artist: artist.into(),
            duration_ms: secs * 1000,
        }
    }

    fn pair(a: (&str, &str, u64), b: (&str, &str, u64), tol: u64) -> bool {
        same_song(&key(a.0, a.1, a.2), &key(b.0, b.1, b.2), tol)
    }

    #[test]
    fn video_marks_are_dropped_from_titles() {
        for t in [
            "Never Gonna Give You Up (Official Video)",
            "Never Gonna Give You Up [Official Music Video]",
            "Never Gonna Give You Up (Official Lyric Video)",
            "Never Gonna Give You Up - Official Visualizer",
            "Never Gonna Give You Up (4K Remaster)",
            "Never Gonna Give You Up (Official Video) [HD]",
            "never gonna give you up | Official Audio",
            "Never Gonna Give You Up (feat. Somebody)",
            "Never Gonna Give You Up (2022 Remaster)",
            "Never Gonna Give You Up",
        ] {
            assert_eq!(clean_title(t), "never gonna give you up", "{t}");
        }
    }

    #[test]
    fn cleaning_keeps_real_title_words() {
        // «video» and «live» inside a title are title words.
        assert_eq!(clean_title("Video Games"), "video games");
        assert_eq!(clean_title("Live Forever"), "live forever");
        // Other brackets stay readable: with and without them the key is the same.
        assert_eq!(clean_title("Song (Live)"), "song live");
        assert_eq!(clean_title("Song - Live"), "song live");
        assert_eq!(clean_title("Don't Stop"), clean_title("Dont Stop"));
        assert_eq!(clean_title("Rock & Roll"), clean_title("rock and roll"));
        assert_eq!(clean_title("Beyoncé"), clean_title("Beyonce"));
        // A title that is only marks does not become empty.
        assert_eq!(clean_title("(Official Video)"), "official video");
        assert_eq!(clean_title(""), "");
    }

    #[test]
    fn cyrillic_titles() {
        assert_eq!(
            clean_title("Кукушка (Официальный клип)"),
            clean_title("кукушка")
        );
        assert_eq!(
            clean_title("Мільйон голосів [Офіційне відео]"),
            "мільйон голосів"
        );
        assert!(pair(
            ("Кукушка (Official Video)", "Кино", 380),
            ("Кукушка", "кино", 381),
            PAIR_TOLERANCE_MS
        ));
        assert!(!pair(
            ("Кукушка (Remix)", "Кино", 380),
            ("Кукушка", "Кино", 380),
            PAIR_TOLERANCE_MS
        ));
        assert!(version_marks("Звезда по имени Солнце (Ремикс)").contains("remix"));
        assert!(version_marks("Песня (Акустическая версия)").contains("acoustic"));
    }

    #[test]
    fn version_marks_are_found() {
        assert!(version_marks("Song").is_empty());
        assert_eq!(
            version_marks("Song (Live at Wembley)")
                .into_iter()
                .collect::<Vec<_>>(),
            ["live"]
        );
        assert!(version_marks("Song (Remix)").contains("remix"));
        assert!(version_marks("Song - DJ Foo Remix").contains("remix"));
        assert!(version_marks("Song (Acoustic)").contains("acoustic"));
        assert!(version_marks("Song (Sped Up)").contains("sped up"));
        assert!(version_marks("Song - sped up version").contains("sped up"));
        assert!(version_marks("Song (Slowed + Reverb)").is_superset(&["slowed", "reverb"].into()));
        assert!(version_marks("Song (Radio Edit)").contains("edit"));
        assert!(version_marks("Song (Instrumental)").contains("instrumental"));
        assert!(version_marks("Song (Karaoke Version)").contains("karaoke"));
        assert!(version_marks("Song (Nightcore)").contains("nightcore"));
        assert!(version_marks("Song (Demo)").contains("demo"));
        assert!(version_marks("Song (Cover)").contains("cover"));
        assert!(version_marks("Song (Extended Mix)").contains("extended"));
        // Whole words only.
        assert!(version_marks("Alive").is_empty());
        assert!(version_marks("Delivery").is_empty());
        assert!(version_marks("Credit Editor").is_empty());
    }

    #[test]
    fn official_video_and_audio_are_the_same_song() {
        let t = PAIR_TOLERANCE_MS;
        assert!(pair(
            (
                "Never Gonna Give You Up (Official Video)",
                "Rick Astley",
                214
            ),
            ("Never Gonna Give You Up", "Rick Astley", 214),
            t
        ));
        assert!(pair(
            (
                "Never Gonna Give You Up (Official Music Video) [4K]",
                "Rick Astley",
                212
            ),
            ("Never Gonna Give You Up", "Rick Astley", 214),
            SEARCH_TOLERANCE_MS
        ));
        // «Artist - Title» typed into the clip's title.
        assert!(pair(
            (
                "Rick Astley - Never Gonna Give You Up (Official Video)",
                "Rick Astley",
                214
            ),
            ("Never Gonna Give You Up", "Rick Astley", 214),
            t
        ));
        // The real pair from the radio fixture: 2022 remaster mark, 2 s apart.
        assert!(pair(
            ("Together Forever", "Rick Astley", 206),
            ("Together Forever (2022 Remaster)", "Rick Astley", 204),
            t
        ));
    }

    #[test]
    fn live_remix_and_other_versions_are_rejected() {
        let t = PAIR_TOLERANCE_MS;
        let studio = ("Song", "Band", 200);
        assert!(!pair(("Song (Live)", "Band", 200), studio, t));
        assert!(!pair(studio, ("Song - Live at Wembley", "Band", 200), t));
        assert!(!pair(("Song (Remix)", "Band", 200), studio, t));
        assert!(!pair(
            ("Song (Official Video)", "Band", 200),
            ("Song (Sped Up)", "Band", 200),
            t
        ));
        assert!(!pair(
            ("Song (Official Video)", "Band", 200),
            ("Song (Slowed + Reverb)", "Band", 200),
            t
        ));
        assert!(!pair(("Song (Acoustic)", "Band", 200), studio, t));
        assert!(!pair(
            ("Song (Official Video)", "Band", 200),
            ("Song (Cover)", "Band", 200),
            t
        ));
        assert!(!pair(("Song (Radio Edit)", "Band", 200), studio, t));
        // Both sides live: the same live recording.
        assert!(pair(
            ("Song (Live)", "Band", 200),
            ("Song - Live", "Band", 201),
            t
        ));
        // Another song.
        assert!(!pair(studio, ("Other Song", "Band", 200), t));
        assert!(!pair(("Song Two", "Band", 200), studio, t));
    }

    #[test]
    fn credit_line_prefix_and_bonus_track_do_not_block() {
        let t = SEARCH_TOLERANCE_MS;
        let clip = ("Lil Peep & XXXTENTACION - Falling Down", "LiL PEEP", 198);
        // The real pair from the live probe 2026-12-09.
        assert!(pair(clip, ("Falling Down (Bonus Track)", "Lil Peep", 197), t));
        assert!(pair(
            clip,
            ("Lil Peep - Falling Down (Bonus Track)", "Lil Peep", 197),
            t
        ));
        assert!(pair(
            ("Artist feat. Guest - Song (Official Video)", "Artist", 200),
            ("Song", "Artist", 200),
            t
        ));
        assert_eq!(clean_title("Falling Down (Bonus Track)"), "falling down");
        // A song named «Track» keeps its name.
        assert_eq!(clean_title("Track"), "track");
        // Still different: another artist, another song, no artist in the prefix.
        assert!(!pair(clip, ("Falling Down", "Lil Tracy", 198), t));
        assert!(!pair(clip, ("Falling Up (Bonus Track)", "Lil Peep", 198), t));
        assert!(!pair(
            ("Some Other Crew - Falling Down", "LiL PEEP", 198),
            ("Falling Down", "Lil Peep", 198),
            t
        ));
        // Version marks still block, with or without the credit line and the bonus mark.
        for mark in ["Remix", "Live", "Sped Up", "Slowed", "Instrumental"] {
            for cand in [
                format!("Falling Down ({mark})"),
                format!("Lil Peep - Falling Down ({mark}) (Bonus Track)"),
                format!("Falling Down - {mark}"),
            ] {
                assert!(!pair(clip, (&cand, "Lil Peep", 198), t), "{cand}");
            }
            let marked = format!("Lil Peep & XXXTENTACION - Falling Down ({mark})");
            assert!(
                !pair(
                    (&marked, "LiL PEEP", 198),
                    ("Falling Down (Bonus Track)", "Lil Peep", 198),
                    t
                ),
                "{marked}"
            );
        }
    }

    #[test]
    fn vevo_and_topic_names_are_the_artist() {
        for (a, b) in [
            ("Rick Astley", "RickAstleyVEVO"),
            ("Rick Astley", "Rick Astley VEVO"),
            ("Rick Astley", "Rick Astley - Topic"),
            ("RICK ASTLEY", "rick astley"),
            ("Rick Astley Official", "Rick Astley"),
            ("A-ha", "a ha"),
            ("Simon & Garfunkel", "Simon and Garfunkel"),
            ("Кино", "КИНО - Topic"),
        ] {
            assert!(same_artist(a, b), "{a} / {b}");
            assert!(same_artist(b, a), "{b} / {a}");
        }
        assert!(!same_artist("Rick Astley", "Rick Ross"));
        assert!(!same_artist("Rick Astley", "Astley"));
        // A bare «Vevo» is a name, not a suffix.
        assert!(same_artist("Vevo", "VEVO"));
        assert!(!same_artist("Vevo", "Rick"));
    }

    #[test]
    fn another_artist_with_the_same_title_is_rejected() {
        let t = PAIR_TOLERANCE_MS;
        assert!(!pair(
            ("Loser", "Beck", 235),
            ("Loser", "Tame Impala", 235),
            t
        ));
        assert!(pair(
            ("Loser (Official Video)", "Beck", 235),
            ("Loser", "BeckVEVO", 235),
            t
        ));
        assert!(pair(
            ("Loser", "Beck", 235),
            ("Loser", "Beck - Topic", 235),
            t
        ));
    }

    #[test]
    fn empty_artist_never_matches() {
        let t = PAIR_TOLERANCE_MS;
        assert!(!same_artist("", ""));
        assert!(!same_artist("", "Beck"));
        assert!(!same_artist("  ", "Beck"));
        assert!(!pair(("Loser", "", 235), ("Loser", "", 235), t));
        assert!(!pair(("Loser", "", 235), ("Loser", "Beck", 235), t));
    }

    #[test]
    fn length_tolerance_boundaries() {
        // Exactly at the tolerance matches, one millisecond past does not.
        for tol in [PAIR_TOLERANCE_MS, SEARCH_TOLERANCE_MS] {
            let clip = SongKey {
                title: "Song".into(),
                first_artist: "Band".into(),
                duration_ms: 200_000,
            };
            let at = |d: u64| SongKey {
                duration_ms: d,
                ..clip.clone()
            };
            assert!(same_song(&clip, &at(200_000 + tol), tol), "{tol} above");
            assert!(same_song(&clip, &at(200_000 - tol), tol), "{tol} below");
            assert!(
                !same_song(&clip, &at(200_000 + tol + 1), tol),
                "{tol} above +1"
            );
            assert!(
                !same_song(&clip, &at(200_000 - tol - 1), tol),
                "{tol} below -1"
            );
        }
        // 30 s pairs, but not as a search hit; 10 s is fine for both.
        assert!(pair(
            ("Song", "Band", 200),
            ("Song", "Band", 225),
            PAIR_TOLERANCE_MS
        ));
        assert!(!pair(
            ("Song", "Band", 200),
            ("Song", "Band", 225),
            SEARCH_TOLERANCE_MS
        ));
        assert!(pair(
            ("Song", "Band", 200),
            ("Song", "Band", 208),
            SEARCH_TOLERANCE_MS
        ));
        assert_eq!((PAIR_TOLERANCE_MS, SEARCH_TOLERANCE_MS), (30_000, 10_000));
    }

    #[test]
    fn unknown_length_never_matches() {
        let zero = SongKey {
            title: "Song".into(),
            first_artist: "Band".into(),
            duration_ms: 0,
        };
        let known = SongKey {
            duration_ms: 200_000,
            ..zero.clone()
        };
        assert!(!same_song(&zero, &known, PAIR_TOLERANCE_MS));
        assert!(!same_song(&known, &zero, PAIR_TOLERANCE_MS));
        assert!(!same_song(&zero, &zero, PAIR_TOLERANCE_MS));
    }

    /// The library's SQL twin rule and this one say the same for plain titles at 2 s.
    #[test]
    fn agrees_with_the_sql_twin_rule() {
        let (_d, db) = db();
        // (id, title, artist id, artist name, length ms)
        let rows = [
            ("singleAAAAA", "Loser", "UCti", "Tame Impala", 180_000u64),
            ("albumBBBBBB", "loser", "UCti", "tame impala", 181_999),
            ("longerCCCCC", "Loser", "UCti", "Tame Impala", 182_001),
            ("otherDDDDDD", "Loser", "UCbk", "Beck", 180_000),
            ("titleEEEEEE", "Losers", "UCti", "Tame Impala", 180_000),
        ];
        db.write(move |t| {
            for (id, title, aid, artist, ms) in rows {
                let mut m = meta(id, title, (aid, artist), None);
                m.duration_ms = ms;
                upsert_track(t, &m)?;
            }
            set_liked(t, &TrackId::from("singleAAAAA"), true)?;
            Ok(())
        })
        .unwrap();
        let sql: Vec<String> = db
            .read(|c| liked_twins(c, &TrackId::from("albumBBBBBB")))
            .unwrap()
            .into_iter()
            .map(|t| t.0)
            .collect();
        assert_eq!(sql, ["singleAAAAA"]);
        let k = |i: usize| key(rows[i].1, rows[i].3, 0);
        let k = |i: usize| SongKey {
            duration_ms: rows[i].4,
            ..k(i)
        };
        // Same verdicts as the SQL for each candidate against the liked single.
        for (i, in_sql) in [(1usize, true), (2, false), (3, false), (4, false)] {
            assert_eq!(same_song(&k(0), &k(i), 2000), in_sql, "{}", rows[i].0);
            let twins_of_liked = db
                .read(|c| liked_twins(c, &TrackId::from(rows[i].0)))
                .unwrap()
                .iter()
                .any(|t| t.as_str() == "singleAAAAA");
            assert_eq!(twins_of_liked, in_sql, "sql {}", rows[i].0);
        }
    }
}
