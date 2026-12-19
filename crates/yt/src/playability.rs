//! What YouTube's `playabilityStatus` means for a track: refused for good (and why), a bot
//! check, or anything that may pass. Pure text work, no I/O (constitution IV: every YouTube
//! word and status lives in `crates/yt`).
//!
//! Permanence is decided by status first, text second:
//! - `ERROR` is always permanent. The 2026-12-19 capture shows a takedown and a missing id
//!   answer `ERROR` for every client in every `hl`.
//! - `UNPLAYABLE`, `LOGIN_REQUIRED` and the age statuses are permanent only with a known
//!   reason word; anything else may be one client's refusal that another client does not share.
//! - A bot check is never permanent: it says something about the client, not the track.
//!
//! Words are in English, Ukrainian and Russian, because those are the `hl` values the app
//! sends. The word tables are `const` slices, so a new capture only extends them.

use mixtape_core::UnplayableKind;

/// How a `playabilityStatus` that is not `OK` reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// The track is refused for good, for this reason.
    Unplayable(UnplayableKind),
    /// «Confirm you're not a bot»: a rate limit, not a verdict on the track.
    BotCheck,
    /// Anything else: today's transient «unavailable».
    Transient,
}

/// `reason` words (lowercase, substring) that mean a copyright takedown.
pub const COPYRIGHT_WORDS: &[&str] =
    &["copyright", "авторск", "авторськ", "правообладател", "правовласник"];
/// «In your country»: `country` / `стран` (ru) / `країн` (uk).
pub const COUNTRY_WORDS: &[&str] = &["country", "стран", "країн"];
/// Channel members only (`спонсор` is the same word in ru and uk).
pub const MEMBERS_WORDS: &[&str] = &["members", "спонсор"];
pub const PREMIUM_WORDS: &[&str] = &["premium"];
/// «Was removed» / `удал…` (ru) / `видал…` (uk).
pub const REMOVED_WORDS: &[&str] = &["removed", "удал", "видал", "вилуч"];
pub const PRIVATE_WORDS: &[&str] = &["private", "приватн"];
/// Whole-token matches (so «page» is not «age»).
pub const AGE_TOKENS: &[&str] = &["age"];
/// Token prefixes: `возраст…` (ru), `вік…` (uk: віку, віком, вікове).
pub const AGE_PREFIXES: &[&str] = &["возраст", "вік"];
/// Phrases the age gate's own page uses (captured 2026-12-19 on the Reel client, where the
/// reason says «may be inappropriate for some users» and no age word).
pub const AGE_PHRASES: &[&str] =
    &["inappropriate for some", "неприемлем", "неприйнятн"];
/// Words that start `вік` but are not about age.
const NOT_AGE_PREFIXES: &[&str] = &["вікн", "вікт"];
pub const BOT_WORDS: &[&str] = &["not a bot", "не робот", "не бот", "not a robot"];

/// Statuses that mean «age gate» whatever the reason says.
const AGE_STATUSES: &[&str] = &["AGE_CHECK_REQUIRED", "AGE_VERIFICATION_REQUIRED"];

fn has(text: &str, words: &[&str]) -> bool {
    words.iter().any(|w| text.contains(w))
}

fn has_age_word(text: &str) -> bool {
    has(text, AGE_PHRASES)
        || text.split(|c: char| !c.is_alphanumeric()).filter(|t| !t.is_empty()).any(|t| {
        AGE_TOKENS.contains(&t)
            || (AGE_PREFIXES.iter().any(|p| t.starts_with(p))
                && !NOT_AGE_PREFIXES.iter().any(|p| t.starts_with(p)))
    })
}

/// «Sign in to confirm you're not a bot» in any language. «Sign in to confirm your age» also
/// starts with «confirm you», and is not one.
pub fn is_bot_check(reason: &str) -> bool {
    let r = reason.to_lowercase();
    has(&r, BOT_WORDS) || (r.contains("confirm you") && !r.contains("confirm your age"))
}

/// The verdict for `status` and `reason` (YouTube's text in the request's language; may be
/// empty).
pub fn classify_status(status: &str, reason: &str) -> Verdict {
    let status = status.trim().to_ascii_uppercase();
    let r = reason.to_lowercase();
    if status == "ERROR" {
        return Verdict::Unplayable(if has(&r, COPYRIGHT_WORDS) {
            UnplayableKind::Copyright
        } else {
            UnplayableKind::Removed
        });
    }
    if is_bot_check(&r) {
        return Verdict::BotCheck;
    }
    if AGE_STATUSES.contains(&status.as_str()) {
        return Verdict::Unplayable(UnplayableKind::Age);
    }
    let kind = match status.as_str() {
        "UNPLAYABLE" => {
            if has(&r, COPYRIGHT_WORDS) {
                Some(UnplayableKind::Copyright)
            } else if has(&r, COUNTRY_WORDS) {
                Some(UnplayableKind::Region)
            // Premium before members: «available to Music Premium members» has both.
            } else if has(&r, PREMIUM_WORDS) {
                Some(UnplayableKind::Premium)
            } else if has(&r, MEMBERS_WORDS) {
                Some(UnplayableKind::MembersOnly)
            } else if has(&r, REMOVED_WORDS) {
                Some(UnplayableKind::Removed)
            } else {
                None
            }
        }
        "LOGIN_REQUIRED" => {
            if has(&r, PRIVATE_WORDS) {
                Some(UnplayableKind::Private)
            } else if has_age_word(&r) {
                Some(UnplayableKind::Age)
            } else {
                None
            }
        }
        _ => None,
    };
    kind.map_or(Verdict::Transient, Verdict::Unplayable)
}

#[cfg(test)]
mod tests {
    use super::*;
    use UnplayableKind::*;
    use Verdict::{BotCheck, Transient, Unplayable as U};

    /// Captured live on 2026-12-19 (`tests/fixtures/playability_*`), the texts the clients give.
    const TAKEDOWN_RU: &str = "Оно было удалено в связи с нарушением авторских прав по запросу, отправленному пользователем Believe Distribution Service.";
    const TAKEDOWN_EN: &str = "It was removed following a copyright removal request by Believe Distribution Service";

    #[test]
    fn error_is_always_permanent() {
        assert_eq!(classify_status("ERROR", TAKEDOWN_RU), U(Copyright));
        assert_eq!(classify_status("ERROR", TAKEDOWN_EN), U(Copyright));
        assert_eq!(classify_status("ERROR", "Видео недоступно"), U(Removed));
        assert_eq!(classify_status("ERROR", "This video is unavailable"), U(Removed));
        assert_eq!(classify_status("ERROR", "Відео недоступне"), U(Removed));
        // Whatever the text, even none, or a bot-check wording (a bot check is never ERROR).
        for reason in ["", "something new", "Sign in to confirm you’re not a bot"] {
            assert_eq!(classify_status("ERROR", reason), U(Removed), "{reason:?}");
        }
        assert_eq!(classify_status(" error ", "x"), U(Removed), "status is trimmed and case-folded");
    }

    #[test]
    fn unplayable_rows_in_three_languages() {
        let rows: &[(&str, UnplayableKind)] = &[
            ("This video contains content from X, who has blocked it on copyright grounds", Copyright),
            ("Це відео заблоковано через авторські права", Copyright),
            ("Видео заблокировано по требованию правообладателя", Copyright),
            ("Відео заблоковано правовласником", Copyright),
            ("This video is not available in your country", Region),
            ("Це відео недоступне у вашій країні", Region),
            ("Это видео недоступно в вашей стране", Region),
            ("Join this channel to get access to members-only content", MembersOnly),
            ("Це відео доступне лише спонсорам каналу", MembersOnly),
            ("Это видео доступно только спонсорам канала", MembersOnly),
            ("This video is only available to Music Premium members", Premium),
            ("Watch this with YouTube Premium", Premium),
            ("This video has been removed by the uploader", Removed),
            ("Це відео видалено автором", Removed),
            ("Это видео удалено автором", Removed),
        ];
        for (reason, kind) in rows {
            assert_eq!(classify_status("UNPLAYABLE", reason), U(*kind), "{reason}");
            assert_eq!(classify_status("unplayable", &reason.to_uppercase()), U(*kind), "case: {reason}");
        }
    }

    #[test]
    fn premium_beats_members_when_both_words_are_there() {
        assert_eq!(
            classify_status("UNPLAYABLE", "Available to Music Premium members"),
            U(Premium)
        );
    }

    #[test]
    fn copyright_beats_country_and_removed() {
        let r = "This video was removed: blocked in your country on copyright grounds";
        assert_eq!(classify_status("UNPLAYABLE", r), U(Copyright));
    }

    #[test]
    fn login_required_rows_in_three_languages() {
        let rows: &[(&str, UnplayableKind)] = &[
            ("This video is private", Private),
            ("Це відео приватне", Private),
            ("Это видео приватное", Private),
            ("Sign in to confirm your age. This video may be inappropriate for some users.", Age),
            ("This video is age-restricted", Age),
            ("Увійдіть, щоб підтвердити свій вік", Age),
            ("Войдите, чтобы подтвердить свой возраст", Age),
            ("Відео має вікове обмеження", Age),
            // Captured on the Reel client 2026-12-19 (an age-gated video, no age word).
            ("This video may be inappropriate for some users.", Age),
            ("Це відео може бути неприйнятним для деяких користувачів.", Age),
            ("Это видео может оказаться неприемлемым для некоторых пользователей.", Age),
        ];
        for (reason, kind) in rows {
            assert_eq!(classify_status("LOGIN_REQUIRED", reason), U(*kind), "{reason}");
        }
    }

    #[test]
    fn age_is_a_word_not_a_substring() {
        for reason in ["Sign in to see this page", "Use a message at your own pace", "Увійдіть, щоб відкрити вікно", "Вікторина"] {
            assert_eq!(classify_status("LOGIN_REQUIRED", reason), Transient, "{reason}");
        }
        assert_eq!(classify_status("LOGIN_REQUIRED", "You must be this age"), U(Age));
    }

    #[test]
    fn age_statuses_are_age_whatever_the_text() {
        for status in ["AGE_CHECK_REQUIRED", "AGE_VERIFICATION_REQUIRED"] {
            assert_eq!(classify_status(status, ""), U(Age));
            assert_eq!(classify_status(status, "anything at all"), U(Age));
        }
    }

    #[test]
    fn bot_checks_in_three_languages_are_never_a_verdict() {
        let reasons = [
            "Sign in to confirm you’re not a bot",
            "Sign in to confirm you're not a bot",
            "Увійдіть, щоб підтвердити, що ви не робот",
            "Войдите, чтобы подтвердить, что вы не робот",
            "Підтвердьте, що ви не бот",
        ];
        for r in reasons {
            assert_eq!(classify_status("LOGIN_REQUIRED", r), BotCheck, "{r}");
            // The same wording under another status is still a bot check, as it was before.
            assert_eq!(classify_status("UNPLAYABLE", r), BotCheck, "{r}");
            assert_eq!(classify_status("", r), BotCheck, "{r}");
        }
        assert!(is_bot_check("Please confirm you are human"));
        assert!(!is_bot_check("Sign in to confirm your age"));
    }

    #[test]
    fn everything_else_stays_transient() {
        let cases = [
            ("UNPLAYABLE", "This video is not available on this app"),
            ("UNPLAYABLE", "Це відео недоступне в цьому додатку"),
            ("UNPLAYABLE", ""),
            ("UNPLAYABLE", "Something we have never seen"),
            ("LOGIN_REQUIRED", ""),
            ("LOGIN_REQUIRED", "Sign in"),
            ("LIVE_STREAM_OFFLINE", "This live event will begin in a few moments"),
            ("LIVE_STREAM_OFFLINE", "This video was removed"),
            ("CONTENT_CHECK_REQUIRED", "This video may be inappropriate for some users"),
            ("CONTENT_CHECK_REQUIRED", "copyright"),
            ("", ""),
            ("", "This video is private"),
            ("OK", "removed"),
            ("SOMETHING_NEW", "removed copyright private"),
        ];
        for (status, reason) in cases {
            assert_eq!(classify_status(status, reason), Transient, "{status}: {reason}");
        }
    }

    #[test]
    fn unplayable_status_does_not_know_private_or_age_words() {
        // Only the rows of the table apply to each status.
        assert_eq!(classify_status("UNPLAYABLE", "This video is private"), Transient);
        assert_eq!(classify_status("UNPLAYABLE", "age-restricted"), Transient);
        assert_eq!(classify_status("LOGIN_REQUIRED", "This video was removed"), Transient);
        assert_eq!(classify_status("LOGIN_REQUIRED", "copyright"), Transient);
    }

    #[test]
    fn every_captured_answer_reads_as_recorded() {
        // (case, what no client may say, what every client with a status must say or be Transient)
        let dir = format!("{}/tests/fixtures", env!("CARGO_MANIFEST_DIR"));
        for case in ["takedown", "missing", "age", "botcheck"] {
            for hl in ["ru", "uk", "en"] {
                let text = std::fs::read_to_string(format!("{dir}/playability_{case}_{hl}.json")).unwrap();
                let v: serde_json::Value = serde_json::from_str(&text).unwrap();
                for c in v["clients"].as_array().unwrap() {
                    let ps = &c["playabilityStatus"];
                    let (Some(status), reason) = (ps["status"].as_str(), ps["reason"].as_str().unwrap_or("")) else {
                        continue;
                    };
                    let got = classify_status(status, reason);
                    let ok = match case {
                        "takedown" => got == U(Copyright),
                        "missing" => got == U(Removed),
                        "age" => matches!(got, U(Age) | Transient),
                        _ => matches!(got, BotCheck) || status == "OK",
                    };
                    assert!(ok, "{case} {hl} {}: {status} {reason:?} -> {got:?}", c["client"]);
                }
            }
        }
    }
}
