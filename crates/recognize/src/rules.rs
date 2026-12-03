//! How a run listens (specs 006), the same on the PC and the phone: when Shazam is asked, which
//! windows are not worth a request, and which answer is shown.

use crate::{RecognizedSong, SIGNATURE_SAMPLES};

/// When Shazam is asked, s after the recording started; the first answer worth showing ends it.
/// Every 4 s at first, when most songs are named; then every 5 s, to spare Shazam's limit.
pub const ATTEMPTS: [u64; 7] = [4, 8, 12, 16, 20, 25, 30];
/// How long a run listens at most, s (owner, 2026-12-03: longer, above all on the phone);
/// the recording keeps this much.
pub const LISTEN_SECONDS: u32 = 30;
/// Below this RMS (−60 dBFS of 16 bits) a window is silence and no request goes out.
const SILENCE_RMS: f64 = 32768.0 / 1000.0;

/// The part of the recording a signature is made of: the newest 12 s.
pub fn window(pcm: &[i16]) -> &[i16] {
    &pcm[pcm.len().saturating_sub(SIGNATURE_SAMPLES)..]
}

/// No sound to speak of: asking Shazam would only use up the requests it allows.
pub fn is_silent(pcm: &[i16]) -> bool {
    if pcm.is_empty() {
        return true;
    }
    let sum: f64 = pcm.iter().map(|&s| f64::from(s) * f64::from(s)).sum();
    (sum / pcm.len() as f64).sqrt() < SILENCE_RMS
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

/// A weak answer: a derivative version, or a single catalogue hit (a stray match on noise, such
/// as a compilation that samples the song).
pub fn is_weak(song: &RecognizedSong) -> bool {
    song.matches == 1 || is_derivative(song)
}

/// The same song by the same artist, as Shazam spells it.
fn same(a: &RecognizedSong, b: &RecognizedSong) -> bool {
    words(&a.title) == words(&b.title) && words(&a.artist) == words(&b.artist)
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
        if !is_weak(&song) {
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
        assert_eq!(ATTEMPTS[0], 4, "the first try as soon as 4 s are there");
        assert!(ATTEMPTS.windows(2).all(|w| (4..=5).contains(&(w[1] - w[0]))));
        assert_eq!(*ATTEMPTS.last().unwrap(), u64::from(LISTEN_SECONDS));
        assert!(ATTEMPTS.len() <= 7, "a run stays well under Shazam's ~20-request limit");
    }

    #[test]
    fn silence_is_told_from_quiet_music() {
        assert!(is_silent(&[]));
        assert!(is_silent(&[0; 16_000]));
        // A noise floor of ±20 (about −64 dBFS) is silence.
        let floor: Vec<i16> = (0..16_000)
            .map(|i| if i % 2 == 0 { 20 } else { -20 })
            .collect();
        assert!(is_silent(&floor));
        // Music at −45 dBFS (RMS ≈ 184), which Shazam still names, is not.
        let quiet: Vec<i16> = (0..16_000)
            .map(|i| ((i as f32 * 0.07).sin() * 260.0) as i16)
            .collect();
        assert!(!is_silent(&quiet));
        // Right at the edge: RMS 33 is sound, 32 is not.
        assert!(!is_silent(&[33; 100]));
        assert!(is_silent(&[32; 100]));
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
