//! The nickname and the picture a person chose for himself (specs/025). Kept on this device only;
//! where one is missing, the account's is shown.

use crate::{Db, Result, settings};
use serde::{Deserialize, Serialize};
use ts_rs::TS;

const KEY: &str = "own_profile";
/// As long as a room takes (`mixtape-room`, `MAX_NAME_CHARS`).
pub const MAX_NAME_CHARS: usize = 32;
/// A 256 px JPEG is about 30 KB.
pub const MAX_PICTURE_BYTES: usize = 300 * 1024;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct OwnProfile {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub name: Option<String>,
    /// A small picture as a `data:` URL.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub picture: Option<String>,
}

impl OwnProfile {
    /// What may be kept: a name of one line and a fair length, a picture that is one.
    fn cleaned(self) -> Self {
        let name = self.name.map(|n| {
            let line: String = n.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
            line.trim().chars().take(MAX_NAME_CHARS).collect::<String>().trim_end().to_owned()
        });
        Self { name: name.filter(|n| !n.is_empty()), picture: self.picture.filter(|p| is_picture(p)) }
    }
}

fn is_picture(url: &str) -> bool {
    url.len() <= MAX_PICTURE_BYTES
        && ["jpeg", "png", "webp"].iter().any(|kind| {
            url.strip_prefix("data:image/")
                .and_then(|r| r.strip_prefix(kind))
                .and_then(|r| r.strip_prefix(";base64,"))
                .is_some_and(|d| !d.is_empty() && d.bytes().all(|b| b.is_ascii_alphanumeric() || b"+/=".contains(&b)))
        })
}

pub fn get(db: &Db) -> Result<OwnProfile> {
    settings::get_or(db, KEY, OwnProfile::default())
}

/// Keeps `profile` in place of the old one and says what was kept.
pub fn set(db: &Db, profile: OwnProfile) -> Result<OwnProfile> {
    let profile = profile.cleaned();
    settings::set(db, KEY, &profile)?;
    Ok(profile)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn named(name: &str) -> Option<String> {
        OwnProfile { name: Some(name.into()), picture: None }.cleaned().name
    }

    fn pictured(url: &str) -> bool {
        OwnProfile { name: None, picture: Some(url.into()) }.cleaned().picture.is_some()
    }

    #[test]
    fn a_name_is_one_line_of_a_fair_length() {
        assert_eq!(named("  Саша\n"), Some("Саша".into()));
        assert_eq!(named("a\nb"), Some("a b".into()));
        assert_eq!(named(" \t "), None);
        assert_eq!(named(&"😀".repeat(40)).unwrap().chars().count(), MAX_NAME_CHARS);
        assert_eq!(named(&format!("{} b", "a".repeat(31))), Some("a".repeat(31)));
    }

    #[test]
    fn only_a_small_picture_is_kept() {
        for kind in ["jpeg", "png", "webp"] {
            assert!(pictured(&format!("data:image/{kind};base64,AB+/=")), "{kind}");
        }
        for bad in ["", "data:image/png;base64,", "data:image/svg+xml;base64,AAAA", "https://example.org/a.png", "data:image/png;base64,A\"B"] {
            assert!(!pictured(bad), "{bad}");
        }
        let head = "data:image/jpeg;base64,";
        assert!(pictured(&format!("{head}{}", "A".repeat(MAX_PICTURE_BYTES - head.len()))));
        assert!(!pictured(&format!("{head}{}", "A".repeat(MAX_PICTURE_BYTES - head.len() + 1))));
    }

    #[test]
    fn it_is_kept_and_taken_back() {
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open(&dir.path().join("t.db")).unwrap();
        assert_eq!(get(&db).unwrap(), OwnProfile::default());
        let mine = OwnProfile { name: Some("Sasha".into()), picture: Some("data:image/png;base64,AAAA".into()) };
        assert_eq!(set(&db, mine.clone()).unwrap(), mine);
        assert_eq!(get(&db).unwrap(), mine);
        set(&db, OwnProfile::default()).unwrap();
        assert_eq!(get(&db).unwrap(), OwnProfile::default());
    }
}
