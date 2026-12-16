//! YouTube Music's play and view counts as the song rows print them («12 млн прослушиваний»,
//! «1,2 тыс. просмотров», «45K plays»). The word list lives only here (constitution IV): the
//! rest of the app sees a number, or nothing. A text that is not clearly a count is `None`;
//! a wrong number is worse than a missing one.

/// A count as YouTube Music writes it in a song row, in any language the account may use.
///
/// Grammar: a number, an optional multiplier, then a count word that marks the text as plays
/// or views. The number is digits, with `,` or `.` as the decimal mark (only meaningful with a
/// multiplier: «1,2 млн»), or digit groups of exactly three split by one repeated separator
/// (space, NBSP, narrow NBSP, `,` or `.`: «3 456», «1,234,567»). The multiplier is
/// `K`/`тыс.`/`тис.` (10³), `M`/`млн` (10⁶) or `B`/`млрд` (10⁹), attached or after a space.
/// Count words: `play(s)`, `view(s)`, `прослушивани*`, `просмотр*`, `прослуховуван*`,
/// `перегляд*`. Anything else (a year, a track count, a duration, «нет просмотров», an unknown
/// multiplier, overflow) is `None`. Integer arithmetic only: «1,2 млн» is exactly 1 200 000.
pub fn play_count(s: &str) -> Option<u64> {
    let chars: Vec<char> = s.trim().chars().collect();
    let (number, rest) = split_number(&chars)?;
    let rest: String = rest.iter().collect();
    let rest = rest.trim_start().to_lowercase();
    let (multiplier, rest) = split_multiplier(&rest);
    if !is_count_word(rest.trim_start()) {
        return None;
    }
    let mantissa = parse_number(&number, multiplier.is_some())?;
    let mult = multiplier.unwrap_or(1);
    let (int, frac_digits) = mantissa;
    let scale = 10u128.checked_pow(frac_digits)?;
    // Round to nearest: a decimal fraction times a power of ten is exact for every real
    // multiplier, so the half-scale only matters for hand-made input like «1,23 plays».
    let value = int.checked_mul(mult)?.checked_add(scale / 2)? / scale;
    u64::try_from(value).ok()
}

/// The leading number text split into digit runs and the separators between them, plus the
/// rest of the string. A separator belongs to the number only when a digit follows it.
fn split_number(chars: &[char]) -> Option<(Vec<Part>, &[char])> {
    let mut parts = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c.is_ascii_digit() {
            let start = i;
            while i < chars.len() && chars[i].is_ascii_digit() {
                i += 1;
            }
            parts.push(Part::Digits(chars[start..i].iter().collect()));
        } else if matches!(parts.last(), Some(Part::Digits(_)))
            && chars.get(i + 1).is_some_and(char::is_ascii_digit)
            && let Some(sep) = Sep::of(c)
        {
            parts.push(Part::Sep(sep));
            i += 1;
        } else {
            break;
        }
    }
    if parts.is_empty() {
        return None;
    }
    Some((parts, &chars[i..]))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Sep {
    Space,
    Comma,
    Dot,
}

impl Sep {
    fn of(c: char) -> Option<Self> {
        match c {
            ' ' | '\u{a0}' | '\u{202f}' => Some(Self::Space),
            ',' => Some(Self::Comma),
            '.' => Some(Self::Dot),
            _ => None,
        }
    }
}

enum Part {
    Digits(String),
    Sep(Sep),
}

/// `(integer, number of decimal digits)`: the number is `integer / 10^digits`.
fn parse_number(parts: &[Part], has_multiplier: bool) -> Option<(u128, u32)> {
    let groups: Vec<&str> = parts
        .iter()
        .filter_map(|p| {
            if let Part::Digits(d) = p {
                Some(d.as_str())
            } else {
                None
            }
        })
        .collect();
    let seps: Vec<Sep> = parts
        .iter()
        .filter_map(|p| if let Part::Sep(s) = p { Some(*s) } else { None })
        .collect();
    let parse = |digits: &str| digits.parse::<u128>().ok();
    let Some(&first_sep) = seps.first() else {
        return Some((parse(groups[0])?, 0));
    };
    if seps.iter().any(|s| *s != first_sep) {
        return None;
    }
    let grouped = (1..=3).contains(&groups[0].len()) && groups[1..].iter().all(|g| g.len() == 3);
    let is_mark = matches!(first_sep, Sep::Comma | Sep::Dot);
    // One `,`/`.` before three digits is a thousands group («1,234 plays») unless a
    // multiplier follows («1,234 млн»); before 1–2 digits it is a decimal mark.
    if seps.len() == 1 && is_mark && (!grouped || has_multiplier) {
        if !has_multiplier {
            return None;
        }
        let (int, frac) = (groups[0], groups[1]);
        if frac.len() > 6 {
            return None;
        }
        let value = parse(&format!("{int}{frac}"))?;
        return Some((value, frac.len() as u32));
    }
    if !grouped {
        return None;
    }
    let joined: String = groups.concat();
    Some((parse(&joined)?, 0))
}

/// Strips a multiplier from the front of the (lowercase) text. Cyrillic words end at a
/// letter boundary only through the count-word check that follows: «тысяч просмотров» leaves
/// «яч просмотров», which is not a count word, so it is `None` and never a wrong number.
fn split_multiplier(rest: &str) -> (Option<u128>, &str) {
    const MULTIPLIERS: [(&str, u128); 9] = [
        ("тыс.", 1_000),
        ("тыс", 1_000),
        ("тис.", 1_000),
        ("тис", 1_000),
        ("млрд", 1_000_000_000),
        ("млн", 1_000_000),
        ("k", 1_000),
        ("m", 1_000_000),
        ("b", 1_000_000_000),
    ];
    for (word, mult) in MULTIPLIERS {
        if let Some(after) = rest.strip_prefix(word) {
            return (Some(mult), after);
        }
    }
    (None, rest)
}

/// The first word of `rest` is a play/view word in a language we know.
fn is_count_word(rest: &str) -> bool {
    let word: String = rest.chars().take_while(|c| c.is_alphabetic()).collect();
    // The English words are matched whole («playlists» is not a count); the Slavic ones are
    // inflected («прослушивание/-ия/-ий») and matched by their stem.
    matches!(word.as_str(), "play" | "plays" | "view" | "views")
        || ["прослушиван", "просмотр", "прослуховуван", "перегляд"]
            .iter()
            .any(|stem| word.starts_with(stem))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_in_every_form_the_rows_use() {
        let cases: &[(&str, u64)] = &[
            ("12 млн прослушиваний", 12_000_000),
            ("12\u{a0}млн прослушиваний", 12_000_000),
            ("1,2 тыс. прослушиваний", 1_200),
            ("12M plays", 12_000_000),
            ("1.2B plays", 1_200_000_000),
            ("3 456 прослушиваний", 3_456),
            ("3\u{a0}456 прослушиваний", 3_456),
            ("3\u{202f}456 прослушиваний", 3_456),
            ("45K plays", 45_000),
            ("45k plays", 45_000),
            ("1 play", 1),
            ("1 прослушивание", 1),
            ("2 прослушивания", 2),
            ("1,9 тыс. просмотров", 1_900),
            ("1,2 млн прослуховувань", 1_200_000),
            ("45 тис. переглядів", 45_000),
            ("1,234,567 views", 1_234_567),
            ("1.234.567 views", 1_234_567),
            ("1,234 plays", 1_234),
            ("999 views", 999),
            ("1,8 млрд просмотров", 1_800_000_000),
            ("12.5Kplays", 12_500),
            ("  207 млн просмотров  ", 207_000_000),
            ("1 просмотр", 1),
            ("3 просмотра", 3),
            ("0 plays", 0),
            ("1,25 млн просмотров", 1_250_000),
            ("1,234 млн просмотров", 1_234_000),
            ("12 M Views", 12_000_000),
            ("12 млн просмотров • 2 года назад", 12_000_000),
        ];
        for (text, want) in cases {
            assert_eq!(play_count(text), Some(*want), "{text:?}");
        }
    }

    #[test]
    fn texts_that_are_not_a_count_never_parse() {
        for text in [
            "нет просмотров",
            "No views",
            "",
            "   ",
            "2020",
            "23 трека",
            "3:37",
            "12 млн",
            "12 lakh views",
            "1,2 plays",
            "1.2.3M plays",
            "99999999999999999999 plays",
            "99999999999999999999 млрд просмотров",
            "12 playlists",
            "12 viewers",
            "12 тысяч просмотров",
            "12 million views",
            "1 2 plays",
            "12 34 plays",
            "1,23,456 plays",
            "1 234,5 plays",
            "views 12",
            "млн просмотров",
            "1,2345678 млн просмотров",
            "Альбом • 2020",
        ] {
            assert_eq!(play_count(text), None, "{text:?}");
        }
    }

    #[test]
    fn digit_groups_are_exactly_three_wide_and_only_the_first_may_be_short() {
        for text in ["1234,567 plays", "1,2345 plays", "1 2345 plays"] {
            assert_eq!(play_count(text), None, "{text:?}");
        }
        assert_eq!(play_count("12 тыс просмотров"), Some(12_000));
    }

    #[test]
    fn the_largest_count_that_fits_is_exact_and_one_more_is_none() {
        assert_eq!(play_count("18446744073709551615 plays"), Some(u64::MAX));
        assert_eq!(play_count("18446744073709551616 plays"), None);
    }

    #[test]
    fn every_count_string_in_the_saved_responses_parses() {
        fn walk(v: &serde_json::Value, bad: &mut Vec<String>, seen: &mut usize) {
            match v {
                serde_json::Value::String(s) => {
                    let lower = s.to_lowercase();
                    if lower.contains("прослушиван") || lower.contains("просмотр")
                    {
                        *seen += 1;
                        if play_count(s).is_none() {
                            bad.push(s.clone());
                        }
                    }
                }
                serde_json::Value::Array(a) => a.iter().for_each(|c| walk(c, bad, seen)),
                serde_json::Value::Object(o) => o.values().for_each(|c| walk(c, bad, seen)),
                _ => {}
            }
        }
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
        let (mut bad, mut seen) = (Vec::new(), 0);
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.extension().is_some_and(|e| e == "json") {
                let json: serde_json::Value =
                    serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
                walk(&json, &mut bad, &mut seen);
            }
        }
        assert!(
            seen > 100,
            "the sweep found only {seen} count strings: did the fixtures move?"
        );
        assert!(
            bad.is_empty(),
            "{} of {seen} count strings do not parse, first: {:?}",
            bad.len(),
            bad.first()
        );
    }
}
