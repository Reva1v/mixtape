//! Which YouTube Music result is the song Shazam named (specs 006): the same title by the same
//! artist, never a cover, karaoke or remix the answer did not ask for.

use crate::RecognizedSong;
use crate::rules::{marked, words};

/// A search result as far as the choice goes.
#[derive(Debug, Clone, Copy)]
pub struct Candidate<'a> {
    pub title: &'a str,
    pub artists: &'a [&'a str],
}

/// How many of the first results are looked at.
const LOOKED_AT: usize = 5;

/// Marks of a version other than the recording itself.
const VERSION: [&str; 16] = [
    "cover",
    "karaoke",
    "instrumental",
    "remix",
    "sped up",
    "speed up",
    "slowed",
    "nightcore",
    "8d",
    "live",
    "acoustic",
    "tribute",
    "made famous by",
    "in the style of",
    "reverb",
    "boosted",
];

/// The title without bracketed parts, «feat.» parts and punctuation, as padded words.
pub(crate) fn core_title(title: &str) -> String {
    let mut plain = String::with_capacity(title.len());
    let mut depth = 0u32;
    for c in title.chars() {
        match c {
            '(' | '[' => depth += 1,
            ')' | ']' => depth = depth.saturating_sub(1),
            _ if depth == 0 => plain.push(c),
            _ => {}
        }
    }
    let w = words(&plain);
    let cut = [" feat ", " ft ", " featuring "]
        .iter()
        .filter_map(|m| w.find(m))
        .min()
        .unwrap_or(w.len());
    let mut out = w[..cut].to_string();
    if !out.ends_with(' ') {
        out.push(' ');
    }
    out
}

fn title_fits(want: &str, have: &str) -> bool {
    let (want, have) = (core_title(want), core_title(have));
    if want.trim().is_empty() || have.trim().is_empty() {
        return false;
    }
    want == have || want.contains(&have) || have.contains(&want)
}

/// The names in Shazam's artist line: «Daft Punk, Pharrell Williams & Nile Rodgers».
fn names(artist: &str) -> Vec<String> {
    let mut line = format!(
        " {} ",
        artist.to_lowercase().replace([',', '&', '/', ';'], " | ")
    );
    for sep in [
        " feat. ",
        " feat ",
        " ft. ",
        " ft ",
        " featuring ",
        " and ",
        " x ",
        " with ",
    ] {
        line = line.replace(sep, " | ");
    }
    line.split('|')
        .map(words)
        .filter(|n| n.trim().chars().count() > 1)
        .collect()
}

fn artist_fits(song: &RecognizedSong, artists: &[&str]) -> bool {
    let want = names(&song.artist);
    artists.iter().any(|a| {
        let have = words(a);
        have.trim().len() > 1
            && want
                .iter()
                .any(|n| have.contains(n.as_str()) || n.contains(have.as_str()))
    })
}

/// A version the answer did not name: a cover when Shazam named the original.
fn other_version(song: &RecognizedSong, c: &Candidate) -> bool {
    let asked = |m: &&str| {
        let m = format!(" {m} ");
        words(&song.title).contains(&m) || words(&song.artist).contains(&m)
    };
    let marks: Vec<&str> = VERSION.iter().filter(|m| !asked(m)).copied().collect();
    marked(c.title, &marks)
        || c.artists.iter().any(|a| {
            let a = words(a);
            marks.iter().any(|m| a.contains(&format!(" {m} ")))
        })
}

/// The index of the result to play, among the first few; `None` when none is this song.
/// The title has to fit, and among those the artist decides; without any fitting title, a result by
/// the same artist (Shazam may spell the title in another script or language).
pub fn pick_track(song: &RecognizedSong, candidates: &[Candidate]) -> Option<usize> {
    let usable: Vec<(usize, &Candidate)> = candidates
        .iter()
        .take(LOOKED_AT)
        .enumerate()
        .filter(|(_, c)| !other_version(song, c))
        .collect();
    let by_title = usable
        .iter()
        .filter(|(_, c)| title_fits(&song.title, c.title))
        .max_by_key(|(i, c)| (artist_fits(song, c.artists), std::cmp::Reverse(*i)))
        .map(|(i, _)| *i);
    by_title.or_else(|| {
        usable
            .iter()
            .find(|(_, c)| artist_fits(song, c.artists))
            .map(|(i, _)| *i)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn song(title: &str, artist: &str) -> RecognizedSong {
        RecognizedSong {
            title: title.into(),
            artist: artist.into(),
            album: None,
            cover_url: None,
            matches: 10,
            skew: 0.0,
            key: None,
        }
    }

    fn pick(s: &RecognizedSong, list: &[(&str, &[&str])]) -> Option<usize> {
        let c: Vec<Candidate> = list
            .iter()
            .map(|(title, artists)| Candidate { title, artists })
            .collect();
        pick_track(s, &c)
    }

    #[test]
    fn the_original_beats_a_cover_ranked_first() {
        let s = song("Rolling in the Deep", "Adele");
        let list: &[(&str, &[&str])] = &[
            ("Rolling in the Deep (Cover)", &["Some Singer"]),
            ("Rolling in the Deep", &["Karaoke Hits"]),
            ("Rolling in the Deep", &["Adele"]),
        ];
        assert_eq!(pick(&s, list), Some(2));
    }

    #[test]
    fn same_title_by_another_artist_loses_to_the_artist() {
        let s = song("Believer", "Imagine Dragons");
        let list: &[(&str, &[&str])] = &[
            ("Believer", &["Major Lazer"]),
            ("Believer", &["Imagine Dragons"]),
        ];
        assert_eq!(pick(&s, list), Some(1));
    }

    #[test]
    fn longer_shazam_titles_still_fit() {
        let s = song("Lose Yourself (Soundtrack Version)", "Eminem");
        assert_eq!(pick(&s, &[("Lose Yourself", &["Eminem"])]), Some(0));
        let s = song(
            "Get Lucky (feat. Pharrell Williams & Nile Rodgers)",
            "Daft Punk, Pharrell Williams & Nile Rodgers",
        );
        assert_eq!(pick(&s, &[("Get Lucky", &["Daft Punk"])]), Some(0));
        let s = song("Get Lucky", "Daft Punk");
        assert_eq!(
            pick(
                &s,
                &[(
                    "Get Lucky (feat. Pharrell Williams and Nile Rodgers)",
                    &["Daft Punk"]
                )]
            ),
            Some(0)
        );
    }

    #[test]
    fn a_transliterated_artist_is_carried_by_the_title() {
        let s = song("Группа крови", "Kino");
        assert_eq!(pick(&s, &[("Группа крови", &["КИНО"])]), Some(0));
    }

    #[test]
    fn a_translated_title_is_carried_by_the_artist() {
        let s = song("Gruppa Krovi", "Кино");
        assert_eq!(
            pick(
                &s,
                &[("Something Else", &["Другой"]), ("Группа крови", &["Кино"])]
            ),
            Some(1)
        );
    }

    #[test]
    fn nothing_fitting_is_none() {
        let s = song("Bohemian Rhapsody", "Queen");
        assert_eq!(
            pick(
                &s,
                &[
                    ("Another One", &["Someone"]),
                    ("Bohemian Rhapsody (Karaoke)", &["Queen"])
                ]
            ),
            None
        );
        assert_eq!(pick(&s, &[]), None);
    }

    #[test]
    fn only_the_first_five_count() {
        let s = song("Bad Guy", "Billie Eilish");
        let other: &[&str] = &["X"];
        let list: Vec<(&str, &[&str])> = vec![
            ("A", other),
            ("B", other),
            ("C", other),
            ("D", other),
            ("E", other),
            ("Bad Guy", &["Billie Eilish"]),
        ];
        assert_eq!(pick(&s, &list), None);
    }

    #[test]
    fn a_version_shazam_asked_for_is_fine() {
        let s = song("Believer (Live)", "Imagine Dragons");
        assert_eq!(
            pick(&s, &[("Believer (Live)", &["Imagine Dragons"])]),
            Some(0)
        );
        let s = song("Get Lucky (Remix)", "Daft Punk");
        assert_eq!(pick(&s, &[("Get Lucky (Remix)", &["Daft Punk"])]), Some(0));
    }

    #[test]
    fn a_live_version_is_skipped_for_the_studio_one() {
        let s = song("Bohemian Rhapsody", "Queen");
        let list: &[(&str, &[&str])] = &[
            ("Bohemian Rhapsody (Live at Wembley)", &["Queen"]),
            ("Bohemian Rhapsody", &["Queen"]),
        ];
        assert_eq!(pick(&s, list), Some(1));
    }

    #[test]
    fn titles_inside_other_words_do_not_fit() {
        assert!(!title_fits("Hello", "Othello"));
        assert!(title_fits("Hello", "Hello (Remastered 2011)"));
        assert!(!title_fits("", "Anything"));
    }

    #[test]
    fn artist_lines_split_into_names() {
        assert_eq!(
            names("Daft Punk, Pharrell Williams & Nile Rodgers"),
            [" daft punk ", " pharrell williams ", " nile rodgers "]
        );
        assert_eq!(names("Eminem feat. Rihanna"), [" eminem ", " rihanna "]);
    }
}
