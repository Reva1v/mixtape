//! Texts that came from another person.

/// The longest text kept from a message (titles, artists, albums, versions), in characters.
pub const MAX_TEXT_CHARS: usize = 300;
/// The longest display name (FR-008), in characters.
pub const MAX_NAME_CHARS: usize = 32;

/// Control characters, line separators and everything that changes the direction of text.
pub(crate) fn is_forbidden(c: char) -> bool {
    c.is_control()
        || matches!(
            c,
            '\u{061C}'
                | '\u{200E}'
                | '\u{200F}'
                | '\u{2028}'..='\u{202E}'
                | '\u{2066}'..='\u{2069}'
        )
}

/// Removes the forbidden characters, then cuts to `max_chars`.
pub(crate) fn clean(text: &mut String, max_chars: usize) {
    text.retain(|c| !is_forbidden(c));
    if let Some((end, _)) = text.char_indices().nth(max_chars) {
        text.truncate(end);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cleaned(s: &str, max: usize) -> String {
        let mut s = s.to_owned();
        clean(&mut s, max);
        s
    }

    #[test]
    fn control_and_direction_characters_are_removed() {
        let dirty = "a\0b\nc\td\u{7f}e\u{85}f\u{061C}g\u{200E}h\u{200F}i\u{2028}j\u{202E}k\u{2066}l\u{2069}m";
        assert_eq!(cleaned(dirty, 300), "abcdefghijklm");
    }

    #[test]
    fn neighbours_of_the_removed_ranges_stay() {
        let kept = "\u{061B}\u{200D}\u{2010}\u{2027}\u{202F}\u{2065}\u{206A}";
        assert_eq!(cleaned(kept, 300), kept);
    }

    #[test]
    fn cut_counts_characters_not_bytes() {
        let long = "я".repeat(301);
        assert_eq!(cleaned(&long, 300).chars().count(), 300);
        let exact = "я".repeat(300);
        assert_eq!(cleaned(&exact, 300), exact);
        assert_eq!(cleaned("", 300), "");
        assert_eq!(cleaned("abc", 0), "");
    }

    #[test]
    fn removed_characters_do_not_count_towards_the_cut() {
        assert_eq!(cleaned("\n\nab\ncd", 3), "abc");
    }
}
