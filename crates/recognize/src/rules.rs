//! How a run listens (specs 006), the same on the PC and the phone: when Shazam is asked, which
//! windows are not worth a request, and which answer is shown.

use crate::pick::core_title;
use crate::{RecognizedSong, SIGNATURE_SAMPLES};

/// When Shazam is asked, s after the recording started; the first answer worth showing ends it.
/// Close together at first, when most songs are named (3 s of noisy sound rarely do, 5 s mostly
/// do); then every 6 s, so 12 s windows overlap less and Shazam's limit is spared.
pub const ATTEMPTS: [u64; 7] = [3, 5, 8, 12, 18, 24, 30];
/// How long a run listens at most, s (owner, 2026-12-03: longer, above all on the phone);
/// the recording keeps this much.
pub const LISTEN_SECONDS: u32 = 30;
/// Below this RMS (−70 dBFS of 16 bits, about 10) a window is silence and no request goes out.
/// A phone microphone reads quiet background music near −60 dBFS, so the line sits below it.
const SILENCE_RMS: f64 = 32768.0 / 3162.3;
/// Above this skew a match is often wrong (ShazamIO #223: 23 of 28 wrong answers, 15 of 611 right).
const SKEW_LIMIT: f32 = 0.001;

/// The part of the recording a signature is made of: the newest 12 s.
pub fn window(pcm: &[i16]) -> &[i16] {
    &pcm[pcm.len().saturating_sub(SIGNATURE_SAMPLES)..]
}

/// No sound to speak of: asking Shazam would only use up the requests it allows.
pub fn is_silent(pcm: &[i16]) -> bool {
    if pcm.is_empty() {
        return true;
    }
    // Around its mean: a microphone's DC offset is not sound.
    let n = pcm.len() as f64;
    let mean = pcm.iter().map(|&s| f64::from(s)).sum::<f64>() / n;
    let sum: f64 = pcm.iter().map(|&s| (f64::from(s) - mean).powi(2)).sum();
    (sum / n).sqrt() < SILENCE_RMS
}

/// Whole-word marks of a version made of the same recording (re-uploads Shazam may name instead
/// of the original when the sound is noisy) or of somebody else's take on it.
const DERIVATIVE: [&str; 14] = [
    "sped up",
    "speed up",
    "slowed",
    "boosted",
    "nightcore",
    "8d",
    "karaoke",
    "instrumental",
    "cover",
    "tribute",
    "made famous by",
    "in the style of",
    "originally performed by",
    "reverb",
];

/// Lowercase words of `text`, punctuation turned into spaces, padded with spaces at both ends,
/// so a mark can be looked up as ` mark `.
pub(crate) fn words(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push(' ');
    let mut space = true;
    for c in text.chars().flat_map(char::to_lowercase) {
        if c.is_alphanumeric() {
            out.push(c);
            space = false;
        } else if !space {
            out.push(' ');
            space = true;
        }
    }
    if !space {
        out.push(' ');
    }
    out
}

/// A mark sits in brackets or after a dash (« (Sped Up)», « - Karaoke Version»), or is the
/// artist itself («Karaoke Hits Band»): a song title such as «Cover Me Up» is not a cover.
pub(crate) fn marked(text: &str, marks: &[&str]) -> bool {
    let tail = text
        .find(['(', '[', '-', '–', '—', '|'])
        .map_or("", |i| &text[i..]);
    let tail = words(tail);
    marks.iter().any(|m| tail.contains(&format!(" {m} ")))
}

/// Shazam named a derivative version (sped up, karaoke, a cover…) rather than the recording itself.
pub fn is_derivative(song: &RecognizedSong) -> bool {
    let artist = words(&song.artist);
    marked(&song.title, &DERIVATIVE)
        || DERIVATIVE
            .iter()
            .any(|m| artist.contains(&format!(" {m} ")))
}

/// A weak answer: a derivative version, a single catalogue hit (a stray match on noise, such as a
/// compilation that samples the song), or a stretched match.
pub fn is_weak(song: &RecognizedSong) -> bool {
    song.matches == 1 || song.skew > SKEW_LIMIT || is_derivative(song)
}

/// The same song: one Shazam track, or the same title by the same artist (another release of it
/// has another key).
fn same(a: &RecognizedSong, b: &RecognizedSong) -> bool {
    (a.key.is_some() && a.key == b.key)
        || (words(&a.title) == words(&b.title) && words(&a.artist) == words(&b.artist))
}

/// What a run has heard so far. A weak answer does not end the run: a later attempt may name
/// the original. The same single-hit answer twice is confirmed: two windows of sound agree.
#[derive(Debug, Default)]
pub struct Answers {
    weak: Vec<RecognizedSong>,
}

impl Answers {
    /// Takes Shazam's answer; `Some` is the song to show now.
    pub fn hear(&mut self, song: RecognizedSong) -> Option<RecognizedSong> {
        // A strong answer naming a song heard before by another artist (a cover beating the
        // original's weak hit) waits too: the next attempt settles it.
        let disputed = self.weak.iter().any(|w| {
            !is_derivative(w) && !same(w, &song) && core_title(&w.title) == core_title(&song.title)
        });
        if !is_weak(&song) && !disputed {
            return Some(song);
        }
        if !is_derivative(&song) && self.weak.iter().any(|w| same(w, &song)) {
            return Some(song);
        }
        self.weak.push(song);
        None
    }

    /// When listening ends, if only weak answers came: the first that is not a derivative
    /// version, else the first.
    pub fn last(self) -> Option<RecognizedSong> {
        let original = self.weak.iter().position(|s| !is_derivative(s));
        self.weak.into_iter().nth(original.unwrap_or(0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::RATE;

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

    #[test]
    fn the_window_is_the_newest_12_s() {
        let pcm: Vec<i16> = (0..20 * RATE as usize)
            .map(|i| (i / RATE as usize) as i16)
            .collect();
        let w = window(&pcm);
        assert_eq!(w.len(), SIGNATURE_SAMPLES);
        assert_eq!(w[0], 8, "starts at second 8 of 20");
        assert_eq!(*w.last().unwrap(), 19);
        let short = vec![1i16; 3 * RATE as usize];
        assert_eq!(
            window(&short).len(),
            short.len(),
            "shorter than 12 s: all of it"
        );
        assert!(window(&[]).is_empty());
    }

    #[test]
    fn schedule_asks_within_the_listening_time() {
        assert_eq!(ATTEMPTS[0], 3, "the first try as soon as 3 s are there");
        assert!(ATTEMPTS.windows(2).all(|w| (2..=6).contains(&(w[1] - w[0]))));
        assert_eq!(*ATTEMPTS.last().unwrap(), u64::from(LISTEN_SECONDS));
        assert!(ATTEMPTS.len() <= 7, "a run stays well under Shazam's ~20-request limit");
    }

    #[test]
    fn silence_is_told_from_quiet_music() {
        assert!(is_silent(&[]));
        assert!(is_silent(&[0; 16_000]));
        // A noise floor of ±8 (about −72 dBFS) is silence, and so is a DC offset alone.
        let floor: Vec<i16> = (0..16_000).map(|i| if i % 2 == 0 { 8 } else { -8 }).collect();
        assert!(is_silent(&floor));
        assert!(is_silent(&[2_000; 16_000]), "DC is not sound");
        // Quiet background music at −60 dBFS (RMS ≈ 33) is sound, even on a DC offset.
        let quiet: Vec<i16> = (0..16_000).map(|i| 500 + ((i as f32 * 0.07).sin() * 46.0) as i16).collect();
        assert!(!is_silent(&quiet));
        // Right at the edge: RMS 11 is sound, 10 is not.
        let edge = |a: i16| (0..1000).map(|i| if i % 2 == 0 { a } else { -a }).collect::<Vec<_>>();
        assert!(!is_silent(&edge(11)));
        assert!(is_silent(&edge(10)));
    }

    #[test]
    fn derivative_versions_are_recognized() {
        for (title, artist) in [
            ("Get Lucky (Boosted)", "OTC"),
            ("Blinding Lights (Sped Up)", "The Weeknd"),
            ("Believer - Slowed + Reverb", "Imagine Dragons"),
            ("bad guy [Nightcore]", "Nightcore Hits"),
            ("Rolling in the Deep (Karaoke Version)", "Sing Karaoke"),
            ("Lose Yourself (Made Famous by Eminem)", "Hip Hop Stars"),
            ("Bohemian Rhapsody", "Queen Tribute Band"),
            ("Группа крови (8D Audio)", "Kino"),
            ("Get Lucky", "Cover Nation"),
            ("Bad Guy (Instrumental)", "Metrixx"),
        ] {
            assert!(is_derivative(&song(title, artist)), "{title} / {artist}");
        }
    }

    #[test]
    fn originals_that_look_alike_are_not_derivative() {
        for (title, artist) in [
            (
                "Get Lucky (feat. Pharrell Williams & Nile Rodgers)",
                "Daft Punk",
            ),
            ("Cover Me Up", "Jason Isbell"),
            ("Slow Dancing in a Burning Room", "John Mayer"),
            ("Lose Yourself (Soundtrack Version)", "Eminem"),
            ("Boost", "Somebody"),
            ("Группа крови", "Кино"),
            ("Tribute", "Tenacious D"),
            ("Slowed Down", "Artist"),
        ] {
            assert!(!is_derivative(&song(title, artist)), "{title} / {artist}");
        }
    }

    #[test]
    fn a_single_catalogue_hit_waits_for_a_better_one() {
        let stray = RecognizedSong { matches: 1, ..song("Interlude: Lose Yourself in Miami", "Ali's Archive") };
        let true_hit = RecognizedSong { matches: 15, ..song("Lose Yourself", "Eminem") };
        assert!(is_weak(&stray));
        assert!(!is_weak(&true_hit));
        let mut a = Answers::default();
        assert_eq!(a.hear(stray.clone()), None);
        assert_eq!(a.hear(true_hit).unwrap().artist, "Eminem");
        // Alone it is still shown at the end.
        let mut b = Answers::default();
        assert_eq!(b.hear(stray), None);
        assert_eq!(b.last().unwrap().artist, "Ali's Archive");
    }

    #[test]
    fn a_stretched_match_is_weak() {
        let stretched = RecognizedSong { skew: 0.02, ..song("Believer", "Imagine Dragons") };
        assert!(is_weak(&stretched));
        assert!(!is_weak(&RecognizedSong { skew: 0.0009, ..song("Believer", "Imagine Dragons") }));
    }

    #[test]
    fn answers_are_the_same_by_shazam_key() {
        let a = RecognizedSong { matches: 1, key: Some("1".into()), ..song("Gruppa krovi", "Kino") };
        let b = RecognizedSong { matches: 1, key: Some("1".into()), ..song("Группа крови", "Кино") };
        let c = RecognizedSong { matches: 1, key: Some("2".into()), ..song("Gruppa krovi", "Kino") };
        let other = RecognizedSong { matches: 1, key: Some("3".into()), ..song("Kukushka", "Kino") };
        let mut x = Answers::default();
        assert_eq!(x.hear(a.clone()), None);
        assert!(x.hear(b).is_some(), "one key, two spellings");
        let mut y = Answers::default();
        assert_eq!(y.hear(a), None);
        assert!(y.hear(c).is_some(), "another release of the same song");
        let mut z = Answers::default();
        assert_eq!(z.hear(other), None);
        assert_eq!(z.hear(RecognizedSong { matches: 1, key: Some("1".into()), ..song("Gruppa krovi", "Kino") }), None, "other song, other key");
    }

    #[test]
    fn a_cover_after_the_originals_weak_hit_waits() {
        let adele = RecognizedSong { matches: 1, ..song("Rolling in the Deep", "Adele") };
        let cover = song("Rolling in the Deep", "T-Gunn");
        let mut a = Answers::default();
        assert_eq!(a.hear(adele.clone()), None);
        assert_eq!(a.hear(cover.clone()), None, "disputed: wait");
        assert_eq!(a.hear(adele.clone()).unwrap().artist, "Adele", "the original twice");
        // If nothing settles it, the original's hit, heard first, is shown.
        let mut b = Answers::default();
        assert_eq!(b.hear(adele), None);
        assert_eq!(b.hear(cover), None);
        assert_eq!(b.last().unwrap().artist, "Adele");
        // A derivative heard first does not dispute the original.
        let mut c = Answers::default();
        assert_eq!(c.hear(song("Get Lucky (Boosted)", "OTC")), None);
        assert_eq!(c.hear(song("Get Lucky", "Daft Punk")).unwrap().artist, "Daft Punk");
    }

    #[test]
    fn the_same_single_hit_twice_is_confirmed() {
        let kino = RecognizedSong { matches: 1, ..song("Группа крови", "Kino") };
        let mut a = Answers::default();
        assert_eq!(a.hear(kino.clone()), None);
        assert_eq!(a.hear(kino).unwrap().artist, "Kino");
        // Two different single hits are not.
        let mut b = Answers::default();
        assert_eq!(b.hear(RecognizedSong { matches: 1, ..song("A", "X") }), None);
        assert_eq!(b.hear(RecognizedSong { matches: 1, ..song("B", "Y") }), None);
        // A derivative version twice still waits for the original.
        let mut c = Answers::default();
        let boosted = song("Get Lucky (Boosted)", "OTC");
        assert_eq!(c.hear(boosted.clone()), None);
        assert_eq!(c.hear(boosted), None);
    }

    #[test]
    fn at_the_end_an_original_beats_an_instrumental() {
        let mut a = Answers::default();
        assert_eq!(a.hear(RecognizedSong { matches: 1, ..song("bad guy", "Billie Eilish") }), None);
        assert_eq!(a.hear(song("Bad Guy (Instrumental)", "Metrixx")), None);
        assert_eq!(a.last().unwrap().artist, "Billie Eilish");
        // Only derivatives: the first of them.
        let mut b = Answers::default();
        assert_eq!(b.hear(song("X (Instrumental)", "M")), None);
        assert_eq!(b.hear(song("X (Sped Up)", "N")), None);
        assert_eq!(b.last().unwrap().artist, "M");
    }

    #[test]
    fn an_original_after_a_reupload_wins() {
        let mut a = Answers::default();
        assert_eq!(a.hear(song("Get Lucky (Boosted)", "OTC")), None);
        let shown = a.hear(song("Get Lucky", "Daft Punk")).unwrap();
        assert_eq!(shown.artist, "Daft Punk");
    }

    #[test]
    fn only_reuploads_still_show_the_first() {
        let mut a = Answers::default();
        assert_eq!(a.hear(song("X (Sped Up)", "A")), None);
        assert_eq!(a.hear(song("X (Slowed)", "B")), None);
        assert_eq!(a.last().unwrap().artist, "A");
    }

    #[test]
    fn an_original_shows_at_once_and_nothing_heard_is_nothing() {
        let mut a = Answers::default();
        assert_eq!(
            a.hear(song("Believer", "Imagine Dragons")).unwrap().title,
            "Believer"
        );
        assert_eq!(Answers::default().last(), None);
    }
}
