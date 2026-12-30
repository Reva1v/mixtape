//! The invitation code: base64url of
//! `version (1) ‖ host key (32) ‖ secret (16) ‖ fields ‖ CRC-32 (4)`, where a field is
//! `tag (1) ‖ length (1) ‖ bytes` (1 = relay URL, 2 = host's name; each at most once, in this
//! order). Without fields the code is 71 characters. It never holds an IP address.
//!
//! Version 1 is a room whose members connect directly; version 2, of the same layout, is one
//! that hides their addresses (specs/020). An app that knows only version 1 would show its
//! address there, so it has to refuse: it says «update Mixtape».
//!
//! The last four bytes are the checksum of everything before them **in every format version**,
//! so a newer invitation is told from a damaged one.

use crate::text::{MAX_NAME_CHARS, is_forbidden};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use std::fmt;

/// The newest version read here.
pub const FORMAT_VERSION: u8 = 2;
const DIRECT: u8 = 1;
const HIDDEN: u8 = 2;
/// The longest relay URL, in bytes.
pub const MAX_RELAY_LEN: usize = 200;
/// The shortest code: no relay, no name.
pub const MIN_CODE_LEN: usize = 71;
/// The longest code versions 1 and 2 can produce: every field full, a name of 4-byte characters.
pub const MAX_CODE_LEN: usize = 514;
/// The link to share: a page (`docs/index.html`) that opens Mixtape with [`URI_PREFIX`], or offers
/// it for download. What follows `#` never reaches the page's server.
pub const LINK_PREFIX: &str = "https://reva1v.github.io/mixtape/#room=";
/// What that page opens; understood by the apps, never offered for sharing.
pub const URI_PREFIX: &str = "mixtape://room#";

/// Lower case. The first is the link of apps up to 0.16, to the page on GitHub; the last is what
/// some browsers make of [`URI_PREFIX`].
const MARKERS: [&str; 4] = ["mixtape#room=", "mixtape/#room=", "mixtape://room#", "mixtape://room/#"];
/// A shorter run of base64url characters is not taken for a code at all.
const MIN_PLAUSIBLE_LEN: usize = 20;
/// A text that is one such run and nothing else is taken for a cut or damaged bare code.
const MIN_DAMAGED_LEN: usize = 40;

const TAG_RELAY: u8 = 1;
const TAG_NAME: u8 = 2;

#[derive(Clone, PartialEq, Eq)]
pub struct Invite {
    /// The host's public key, new for each room.
    pub host_key: [u8; 32],
    pub secret: [u8; 16],
    /// The host's relay, an `https` URL with a host name.
    pub relay: Option<String>,
    /// At most [`MAX_NAME_CHARS`] characters; unverified by its nature.
    pub host_name: Option<String>,
    /// The members' addresses are hidden from each other: whoever joins connects through the
    /// relay only.
    pub hidden: bool,
}

impl fmt::Debug for Invite {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Invite")
            .field("relay", &self.relay)
            .field("host_name", &self.host_name)
            .field("hidden", &self.hidden)
            .finish_non_exhaustive()
    }
}

/// Why a text is not a usable invitation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InviteError {
    NotInvitation,
    /// Made by a newer app: «Обновите Mixtape».
    NewerVersion,
    /// Cut or altered: «Приглашение повреждено, скопируйте его целиком».
    Damaged,
}

impl fmt::Display for InviteError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::NotInvitation => "not an invitation",
            Self::NewerVersion => "invitation of a newer version",
            Self::Damaged => "damaged invitation",
        })
    }
}

impl std::error::Error for InviteError {}

/// Why an [`Invite`] cannot be written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EncodeError {
    BadRelay,
    /// Empty, longer than [`MAX_NAME_CHARS`] or with control or direction characters.
    BadHostName,
}

impl fmt::Display for EncodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::BadRelay => "relay is not an acceptable https URL",
            Self::BadHostName => "host name is empty, too long or has forbidden characters",
        })
    }
}

impl std::error::Error for EncodeError {}

impl Invite {
    /// The bare code.
    pub fn encode(&self) -> Result<String, EncodeError> {
        let mut bytes = vec![if self.hidden { HIDDEN } else { DIRECT }];
        bytes.extend_from_slice(&self.host_key);
        bytes.extend_from_slice(&self.secret);
        if let Some(relay) = &self.relay {
            if !is_valid_relay(relay) {
                return Err(EncodeError::BadRelay);
            }
            push_field(&mut bytes, TAG_RELAY, relay).ok_or(EncodeError::BadRelay)?;
        }
        if let Some(name) = &self.host_name {
            if !is_valid_name(name) {
                return Err(EncodeError::BadHostName);
            }
            push_field(&mut bytes, TAG_NAME, name).ok_or(EncodeError::BadHostName)?;
        }
        Ok(seal(bytes))
    }

    /// The `https` link of the message to copy.
    pub fn link(&self) -> Result<String, EncodeError> {
        Ok(format!("{LINK_PREFIX}{}", self.encode()?))
    }

    /// Reads a bare code. For a pasted message use [`find_in_text`].
    pub fn decode(code: &str) -> Result<Self, InviteError> {
        if code.len() < MIN_PLAUSIBLE_LEN
            || code.len() > MAX_CODE_LEN
            || !code.chars().all(is_code_char)
        {
            return Err(InviteError::NotInvitation);
        }
        let bytes = URL_SAFE_NO_PAD
            .decode(code)
            .map_err(|_| InviteError::Damaged)?;
        let (body, sum) = bytes.split_last_chunk::<4>().ok_or(InviteError::Damaged)?;
        if crc32(body) != u32::from_be_bytes(*sum) {
            return Err(InviteError::Damaged);
        }
        let (&version, rest) = body.split_first().ok_or(InviteError::Damaged)?;
        let hidden = match version {
            DIRECT => false,
            HIDDEN => true,
            v if v > FORMAT_VERSION => return Err(InviteError::NewerVersion),
            _ => return Err(InviteError::Damaged),
        };
        Self::read_body(rest, hidden).ok_or(InviteError::Damaged)
    }

    fn read_body(body: &[u8], hidden: bool) -> Option<Self> {
        let (host_key, rest) = body.split_first_chunk::<32>()?;
        let (secret, mut rest) = rest.split_first_chunk::<16>()?;
        let mut invite = Self {
            host_key: *host_key,
            secret: *secret,
            relay: None,
            host_name: None,
            hidden,
        };
        let mut previous = 0u8;
        while let Some((&[tag, len], after)) = rest.split_first_chunk::<2>() {
            let (value, after) = after.split_at_checked(usize::from(len))?;
            let value = std::str::from_utf8(value).ok()?;
            if tag <= previous {
                return None;
            }
            match tag {
                TAG_RELAY if is_valid_relay(value) => invite.relay = Some(value.to_owned()),
                TAG_NAME if is_valid_name(value) => invite.host_name = Some(value.to_owned()),
                _ => return None,
            }
            previous = tag;
            rest = after;
        }
        rest.is_empty().then_some(invite)
    }
}

/// Finds the invitation in a pasted message: after the link's `#room=`, in `mixtape://room#…`,
/// or a bare code.
pub fn find_in_text(text: &str) -> Result<Invite, InviteError> {
    // ASCII lower case keeps every byte position.
    let lower = text.to_ascii_lowercase();
    let mut marked: Option<InviteError> = None;
    for marker in MARKERS {
        for (at, _) in lower.match_indices(marker) {
            let rest = text.get(at + marker.len()..).unwrap_or_default();
            let code = rest.split(|c| !is_code_char(c)).next().unwrap_or_default();
            match Invite::decode(code) {
                Ok(invite) => return Ok(invite),
                // The marker says it was meant to be one.
                Err(InviteError::NotInvitation) => {
                    marked.get_or_insert(InviteError::Damaged);
                }
                Err(e) => {
                    marked.get_or_insert(e);
                }
            }
        }
    }
    if let Some(e) = marked {
        return Err(e);
    }
    for run in text
        .split(|c| !is_code_char(c))
        .filter(|run| run.len() >= MIN_CODE_LEN)
    {
        match Invite::decode(run) {
            Ok(invite) => return Ok(invite),
            // Its checksum holds, so it is an invitation.
            Err(InviteError::NewerVersion) => return Err(InviteError::NewerVersion),
            Err(_) => {}
        }
    }
    let whole = text.trim();
    if whole.len() >= MIN_DAMAGED_LEN && whole.chars().all(is_code_char) {
        return Invite::decode(whole);
    }
    Err(InviteError::NotInvitation)
}

/// An `https` URL of at most [`MAX_RELAY_LEN`] printable ASCII characters, without credentials,
/// whose host is a name and not an IP address.
pub fn is_valid_relay(url: &str) -> bool {
    if url.len() > MAX_RELAY_LEN || !url.bytes().all(|b| b.is_ascii_graphic() && b != b'\\') {
        return false;
    }
    let Some(rest) = url.strip_prefix("https://") else {
        return false;
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    let (host, port) = match authority.split_once(':') {
        Some((host, port)) => (host, Some(port)),
        None => (authority, None),
    };
    if let Some(port) = port
        && (!port.bytes().all(|b| b.is_ascii_digit()) || !port.parse::<u16>().is_ok_and(|p| p > 0))
    {
        return false;
    }
    // One trailing dot is allowed: n0's relays are written with it.
    let host = host.strip_suffix('.').unwrap_or(host);
    let label_ok =
        |l: &str| !l.is_empty() && l.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-');
    // URL parsers read a host whose last label is a number (decimal or 0x…) as IPv4.
    let last = host.rsplit('.').next().unwrap_or_default();
    let numeric = last.bytes().all(|b| b.is_ascii_digit())
        || last.starts_with("0x")
        || last.starts_with("0X");
    host.split('.').all(label_ok) && !numeric
}

fn is_valid_name(name: &str) -> bool {
    !name.is_empty() && name.chars().count() <= MAX_NAME_CHARS && !name.chars().any(is_forbidden)
}

fn is_code_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '-' || c == '_'
}

fn push_field(bytes: &mut Vec<u8>, tag: u8, value: &str) -> Option<()> {
    let len = u8::try_from(value.len()).ok()?;
    bytes.extend_from_slice(&[tag, len]);
    bytes.extend_from_slice(value.as_bytes());
    Some(())
}

/// Appends the checksum and writes the text form.
fn seal(mut bytes: Vec<u8>) -> String {
    let sum = crc32(&bytes);
    bytes.extend_from_slice(&sum.to_be_bytes());
    URL_SAFE_NO_PAD.encode(bytes)
}

/// CRC-32 (IEEE), bit by bit: a few hundred bytes at most.
fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = u32::MAX;
    for &byte in bytes {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            crc = (crc >> 1) ^ (0xEDB8_8320 & (crc & 1).wrapping_neg());
        }
    }
    !crc
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plain() -> Invite {
        Invite {
            host_key: [7; 32],
            secret: [9; 16],
            relay: None,
            host_name: None,
            hidden: false,
        }
    }

    fn full() -> Invite {
        Invite {
            relay: Some("https://euc1-1.relay.n0.iroh.link./".into()),
            host_name: Some("Артём".into()),
            ..plain()
        }
    }

    /// A code with a valid checksum around any body.
    fn sealed(version: u8, tail: &[u8]) -> String {
        let mut bytes = vec![version];
        bytes.extend_from_slice(&[7; 32]);
        bytes.extend_from_slice(&[9; 16]);
        bytes.extend_from_slice(tail);
        seal(bytes)
    }

    #[test]
    fn crc32_matches_the_standard_check_value() {
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
        assert_eq!(crc32(b""), 0);
    }

    #[test]
    fn without_fields_the_code_is_71_characters_and_round_trips() {
        let code = plain().encode().unwrap();
        assert_eq!(code.len(), MIN_CODE_LEN);
        assert_eq!(Invite::decode(&code), Ok(plain()));
    }

    #[test]
    fn relay_and_name_round_trip() {
        for invite in [
            full(),
            Invite {
                relay: None,
                ..full()
            },
            Invite {
                host_name: None,
                ..full()
            },
            Invite {
                hidden: true,
                ..full()
            },
        ] {
            assert_eq!(Invite::decode(&invite.encode().unwrap()), Ok(invite));
        }
    }

    #[test]
    fn the_longest_code_fits_the_limit() {
        let relay = format!("https://{}.example", "a".repeat(MAX_RELAY_LEN - 16));
        assert_eq!(relay.len(), MAX_RELAY_LEN);
        let invite = Invite {
            relay: Some(relay),
            host_name: Some("😀".repeat(MAX_NAME_CHARS)),
            ..plain()
        };
        let code = invite.encode().unwrap();
        assert_eq!(code.len(), MAX_CODE_LEN);
        assert_eq!(Invite::decode(&code), Ok(invite));
        assert_eq!(
            Invite::decode(&format!("{code}A")),
            Err(InviteError::NotInvitation)
        );
    }

    #[test]
    fn limits_of_relay_and_name_are_checked_on_both_sides() {
        let long = format!("https://{}.example", "a".repeat(MAX_RELAY_LEN - 15));
        assert_eq!(long.len(), MAX_RELAY_LEN + 1);
        let invite = Invite {
            relay: Some(long),
            ..plain()
        };
        assert_eq!(invite.encode(), Err(EncodeError::BadRelay));
        for name in [
            String::new(),
            "я".repeat(MAX_NAME_CHARS + 1),
            "a\nb".into(),
            "\u{202E}".into(),
        ] {
            let invite = Invite {
                host_name: Some(name),
                ..plain()
            };
            assert_eq!(invite.encode(), Err(EncodeError::BadHostName));
        }
        let invite = Invite {
            host_name: Some("я".repeat(MAX_NAME_CHARS)),
            ..plain()
        };
        assert!(invite.encode().is_ok());
    }

    #[test]
    fn relays_that_are_accepted() {
        for url in [
            "https://euc1-1.relay.n0.iroh.link./",
            "https://relay.example",
            "https://relay.example:443/path?q=1#f",
            "https://relay.example:65535",
            "https://xn--p1ai.xn--p1ai",
            "https://localhost",
            "https://relay.example/a@b",
        ] {
            assert!(is_valid_relay(url), "{url}");
        }
    }

    #[test]
    fn relays_that_are_refused() {
        for url in [
            "",
            "https://",
            "http://relay.example",
            "wss://relay.example",
            "relay.example",
            "https://user@relay.example",
            "https://user:pass@relay.example",
            "https://192.168.1.1",
            "https://192.168.1.1./",
            "https://8.8.8.8:443/",
            "https://2130706433",
            "https://0x7f000001/",
            "https://1.2.3.0x4",
            "https://[::1]/",
            "https://relay.example:0",
            "https://relay.example:65536",
            "https://relay.example:+80",
            "https://relay.example:",
            "https://.example",
            "https://a..example",
            "https://a b.example",
            "https://рф.example",
            "https://%31.example",
            "https://relay.example\\@evil",
            "https:///path",
        ] {
            assert!(!is_valid_relay(url), "{url}");
        }
    }

    #[test]
    fn a_newer_version_is_told_apart_from_damage() {
        assert_eq!(
            Invite::decode(&sealed(3, &[])),
            Err(InviteError::NewerVersion)
        );
        assert_eq!(
            Invite::decode(&sealed(255, b"anything at all")),
            Err(InviteError::NewerVersion)
        );
        assert_eq!(Invite::decode(&sealed(0, &[])), Err(InviteError::Damaged));
    }

    /// Apps up to 0.16 read version 1 only and answer «update» to anything above it: they must
    /// not get into a hidden room, where they would show their address.
    #[test]
    fn a_hidden_room_has_a_version_older_apps_refuse() {
        let version = |hidden| {
            let code = Invite { hidden, ..full() }.encode().unwrap();
            URL_SAFE_NO_PAD.decode(code).unwrap()[0]
        };
        assert_eq!((version(false), version(true)), (1, 2));
        assert_eq!(Invite::decode(&sealed(1, &[])), Ok(plain()));
        let hidden = Invite {
            hidden: true,
            ..plain()
        };
        assert_eq!(Invite::decode(&sealed(2, &[])), Ok(hidden));
    }

    #[test]
    fn a_changed_character_is_damage() {
        let code = full().encode().unwrap();
        for at in 0..code.len() {
            let mut bytes = code.clone().into_bytes();
            bytes[at] = if bytes[at] == b'A' { b'B' } else { b'A' };
            let changed = String::from_utf8(bytes).unwrap();
            assert_eq!(
                Invite::decode(&changed),
                Err(InviteError::Damaged),
                "at {at}"
            );
        }
    }

    #[test]
    fn a_cut_code_is_damage_and_a_scrap_is_not_an_invitation() {
        let code = full().encode().unwrap();
        for len in MIN_PLAUSIBLE_LEN..code.len() {
            assert_eq!(
                Invite::decode(&code[..len]),
                Err(InviteError::Damaged),
                "{len}"
            );
        }
        assert_eq!(
            Invite::decode(&code[..MIN_PLAUSIBLE_LEN - 1]),
            Err(InviteError::NotInvitation)
        );
        for text in [
            "",
            "abc",
            "hello, world and everybody in it",
            &"A".repeat(10_000),
        ] {
            assert_eq!(Invite::decode(text), Err(InviteError::NotInvitation));
        }
    }

    #[test]
    fn broken_fields_with_a_valid_checksum_are_damage() {
        let relay = b"https://a.example";
        let field = |tag: u8, value: &[u8]| [&[tag, value.len() as u8][..], value].concat();
        for tail in [
            vec![1u8],
            vec![1, 5, b'h'],
            field(3, b"x"),
            field(0, b"x"),
            field(TAG_RELAY, b"http://a.example"),
            field(TAG_RELAY, b"https://10.0.0.1"),
            field(TAG_NAME, b""),
            field(TAG_NAME, b"a\nb"),
            field(TAG_NAME, &[0xff, 0xfe]),
            [field(TAG_NAME, b"a"), field(TAG_NAME, b"b")].concat(),
            [field(TAG_NAME, b"a"), field(TAG_RELAY, relay)].concat(),
            [field(TAG_RELAY, relay), vec![0]].concat(),
        ] {
            assert_eq!(
                Invite::decode(&sealed(1, &tail)),
                Err(InviteError::Damaged),
                "{tail:?}"
            );
        }
        // Too short to hold a key and a secret.
        assert_eq!(
            Invite::decode(&seal(vec![1; 40])),
            Err(InviteError::Damaged)
        );
    }

    #[test]
    fn found_in_a_pasted_message() {
        let invite = full();
        let link = invite.link().unwrap();
        let code = invite.encode().unwrap();
        assert!(link.starts_with(LINK_PREFIX));
        for text in [
            format!("Послушаем вместе в Mixtape?\n{link}\nСкопируй это сообщение."),
            format!("«{link}»."),
            link.clone(),
            format!("{URI_PREFIX}{code}"),
            format!("mixtape://room/#{code}"),
            format!("https://github.com/Reva1v/mixtape#room={code}"),
            format!("HTTPS://GITHUB.COM/REVA1V/MIXTAPE#ROOM={code}"),
            format!("https://github.com/Reva1v/mixtape/#room={code} "),
            code.clone(),
            format!("  {code}\r\n"),
            format!("вот код: {code} — заходи"),
            // A damaged link does not hide a whole one.
            format!("{LINK_PREFIX}abc {link}"),
        ] {
            assert_eq!(find_in_text(&text), Ok(invite.clone()), "{text}");
        }
    }

    #[test]
    fn errors_from_a_pasted_message() {
        let code = full().encode().unwrap();
        let cut = &code[..50];
        for text in [
            format!("{LINK_PREFIX}{cut}"),
            LINK_PREFIX.to_owned(),
            format!("{URI_PREFIX}abc"),
            cut.to_owned(),
        ] {
            assert_eq!(find_in_text(&text), Err(InviteError::Damaged), "{text}");
        }
        let newer = sealed(3, &[]);
        for text in [
            format!("{LINK_PREFIX}{newer}"),
            format!("see {newer} here"),
            newer.clone(),
        ] {
            assert_eq!(
                find_in_text(&text),
                Err(InviteError::NewerVersion),
                "{text}"
            );
        }
        for text in [
            "",
            "   ",
            "just some words",
            "https://music.youtube.com/watch?v=dQw4w9WgXcQ",
            "https://example.org/#room=abcdefghij",
            &format!("a long token in a sentence: {}", "x".repeat(90)),
            &"x".repeat(MIN_DAMAGED_LEN - 1),
        ] {
            assert_eq!(
                find_in_text(text),
                Err(InviteError::NotInvitation),
                "{text}"
            );
        }
        let long_enough = "x".repeat(MIN_DAMAGED_LEN);
        assert_eq!(find_in_text(&long_enough), Err(InviteError::Damaged));
    }

    #[test]
    fn debug_does_not_show_the_secret() {
        let invite = Invite {
            secret: [213; 16],
            ..full()
        };
        let shown = format!("{invite:?} {invite:#?}");
        assert!(
            !shown.contains("213") && !shown.contains("secret"),
            "{shown}"
        );
        assert!(shown.contains("relay.n0"));
    }
}
