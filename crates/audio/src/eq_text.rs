//! The plain-text parametric format of AutoEq / squig.link (spec 018, P3):
//! `Filter 1: ON PK Fc 105 Hz Gain -2.8 dB Q 0.70`.
//!
//! The text is pasted by the user, so it is untrusted: its size and the number of bands are
//! capped and every number goes through [`EqBand::sane`].

use std::fmt::Write as _;

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::eq::{BandKind, EqBand, MAX_CORRECTION_BANDS};

/// Longer texts are not read at all.
const MAX_TEXT: usize = 64 * 1024;
/// The Q of a shelf written without one.
const SHELF_Q: f32 = 0.71;

/// What [`parse`] understood.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct Parsed {
    pub bands: Vec<EqBand>,
    /// Numbers of the lines that were not taken, from 1: not understood, or past the limit.
    pub skipped: Vec<u32>,
}

/// The filters of `text`, at most [`MAX_CORRECTION_BANDS`]; nothing for a text over 64 KiB.
/// Blank lines, `#` comments and the preamp are not reported: the headroom is computed here.
pub fn parse(text: &str) -> Parsed {
    let mut out = Parsed::default();
    if text.len() > MAX_TEXT {
        return out;
    }
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    for (number, line) in (1u32..).zip(text.lines()) {
        let line = line.trim().to_ascii_lowercase();
        if line.is_empty() || line.starts_with('#') || line.starts_with("preamp") {
            continue;
        }
        match filter(&line) {
            Some(band) if out.bands.len() < MAX_CORRECTION_BANDS => out.bands.push(band),
            _ => out.skipped.push(number),
        }
    }
    out
}

/// One `filter` line, already lower-case.
fn filter(line: &str) -> Option<EqBand> {
    let (number, rest) = line.strip_prefix("filter")?.split_once(':')?;
    if !number.trim().chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let mut words = rest.split_whitespace().peekable();
    let on = match words.next()? {
        "on" => true,
        "off" => false,
        _ => return None,
    };
    let kind = match words.next()? {
        "pk" | "peq" | "modal" => BandKind::Peak,
        "ls" | "lsc" => BandKind::LowShelf,
        "hs" | "hsc" => BandKind::HighShelf,
        _ => return None,
    };
    let (mut hz, mut gain_db, mut q) = (None, None, None);
    while let Some(word) = words.next() {
        let (slot, unit) = match word {
            "fc" => (&mut hz, Some("hz")),
            "gain" => (&mut gain_db, Some("db")),
            "q" => (&mut q, None),
            _ => return None,
        };
        // A decimal comma is as good as a point.
        let value: f32 = words.next()?.replace(',', ".").parse().ok()?;
        if slot.replace(value).is_some() {
            return None;
        }
        if let Some(unit) = unit {
            words.next_if_eq(&unit);
        }
    }
    let q = match q {
        Some(q) => q,
        None if kind != BandKind::Peak => SHELF_Q,
        None => return None,
    };
    EqBand {
        kind,
        hz: hz?,
        gain_db: gain_db?,
        q,
        on,
    }
    .sane()
}

/// `bands` as text that [`parse`] and other equalizers read, with `headroom_db` as the preamp.
/// Bands with a number that is not finite are left out.
pub fn format(bands: &[EqBand], headroom_db: f64) -> String {
    // Adding zero turns the «-0.00» a tiny negative would round to into «0.00».
    let preamp = if headroom_db.is_finite() {
        (headroom_db * 100.0).round() / 100.0 + 0.0
    } else {
        0.0
    };
    let mut out = format!("Preamp: {preamp:.2} dB\n");
    for (i, b) in bands.iter().filter_map(|b| b.sane()).enumerate() {
        let on = if b.on { "ON" } else { "OFF" };
        let kind = match b.kind {
            BandKind::Peak => "PK",
            BandKind::LowShelf => "LSC",
            BandKind::HighShelf => "HSC",
        };
        // `f32`'s own text is the shortest that reads back as the same number.
        let _ = writeln!(
            out,
            "Filter {}: {on} {kind} Fc {} Hz Gain {} dB Q {}",
            i + 1,
            b.hz,
            b.gain_db,
            b.q
        );
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn band(kind: BandKind, hz: f32, gain_db: f32, q: f32) -> EqBand {
        EqBand {
            kind,
            hz,
            gain_db,
            q,
            on: true,
        }
    }

    fn peak(hz: f32, gain_db: f32, q: f32) -> EqBand {
        band(BandKind::Peak, hz, gain_db, q)
    }

    #[test]
    fn reads_an_autoeq_file() {
        let text = "Preamp: -6.2 dB\n\
                    Filter 1: ON LSC Fc 105 Hz Gain 6.0 dB Q 0.70\n\
                    Filter 2: ON PK Fc 2241 Hz Gain -3.4 dB Q 1.86\n\
                    Filter 3: ON HSC Fc 10000 Hz Gain -1.5 dB Q 0.70\n";
        let p = parse(text);
        assert_eq!(
            p.bands,
            [
                band(BandKind::LowShelf, 105.0, 6.0, 0.7),
                peak(2241.0, -3.4, 1.86),
                band(BandKind::HighShelf, 10_000.0, -1.5, 0.7),
            ]
        );
        assert!(p.skipped.is_empty(), "{:?}", p.skipped);
    }

    #[test]
    fn reads_every_spelling_in_any_case() {
        for (line, want) in [
            (
                "filter 1: on peq fc 100 hz gain 1 db q 2",
                peak(100.0, 1.0, 2.0),
            ),
            (
                "FILTER: ON MODAL FC 100 HZ GAIN 1 DB Q 2",
                peak(100.0, 1.0, 2.0),
            ),
            ("Filter12: ON PK Fc 100Hz Gain 1 Q 2", peak(100.0, 1.0, 2.0)),
            (
                "  Filter  3 :  ON PK Q 2 Gain 1 dB Fc 100 Hz  ",
                peak(100.0, 1.0, 2.0),
            ),
            (
                "Filter: ON PK Fc 100,5 Hz Gain -1,5 dB Q 0,7",
                peak(100.5, -1.5, 0.7),
            ),
        ] {
            let p = parse(line);
            // «100Hz» glued together is not a number.
            if line.contains("100Hz") {
                assert_eq!((p.bands.len(), p.skipped), (0, vec![1]), "{line}");
            } else {
                assert_eq!((p.bands, p.skipped), (vec![want], vec![]), "{line}");
            }
        }
    }

    #[test]
    fn an_off_filter_is_kept_switched_off() {
        let p = parse("Filter 1: OFF PK Fc 100 Hz Gain 1 dB Q 2");
        assert_eq!(
            p.bands,
            [EqBand {
                on: false,
                ..peak(100.0, 1.0, 2.0)
            }]
        );
    }

    #[test]
    fn a_shelf_without_q_gets_071_and_a_peak_without_q_is_skipped() {
        for (word, kind) in [
            ("LS", BandKind::LowShelf),
            ("LSC", BandKind::LowShelf),
            ("HS", BandKind::HighShelf),
            ("HSC", BandKind::HighShelf),
        ] {
            let p = parse(&format!("Filter 1: ON {word} Fc 100 Hz Gain 2 dB"));
            assert_eq!(p.bands, [band(kind, 100.0, 2.0, 0.71)], "{word}");
        }
        assert_eq!(parse("Filter 1: ON PK Fc 100 Hz Gain 2 dB").skipped, [1]);
    }

    #[test]
    fn what_is_not_understood_is_reported_by_line() {
        for line in [
            "Filter 1: ON LS 12dB Fc 100 Hz Gain 2 dB",
            "Filter 1: ON LS 6 dB Fc 100 Hz Gain 2 dB",
            "Filter 1: ON LP Fc 100 Hz",
            "Filter 1: ON None",
            "Filter 1: ON PK Gain 2 dB Q 1",
            "Filter 1: ON PK Fc 100 Hz Q 1",
            "Filter 1: ON PK Fc Hz Gain 2 dB Q 1",
            "Filter 1: ON PK Fc 100 Hz Gain 2 dB Q",
            "Filter 1: ON PK Fc 100 Hz Fc 200 Hz Gain 2 dB Q 1",
            "Filter 1: ON PK Fc 100 Hz Gain 2 dB BW Oct 1",
            "Filter 1: ON PK Fc NaN Hz Gain 2 dB Q 1",
            "Filter 1: ON PK Fc 100 Hz Gain inf dB Q 1",
            "Filter 1: ON PK Fc 1.000,5 Hz Gain 2 dB Q 1",
            "Filter 1: MAYBE PK Fc 100 Hz Gain 2 dB Q 1",
            "Filter one: ON PK Fc 100 Hz Gain 2 dB Q 1",
            "Filter 1 ON PK Fc 100 Hz Gain 2 dB Q 1",
            "GraphicEQ: 20 -1; 30 2",
            "Фильтр 1: ВКЛ",
            "<html>",
            "Filter",
            ":",
        ] {
            let p = parse(line);
            assert_eq!((p.bands, p.skipped), (vec![], vec![1]), "{line}");
        }
    }

    #[test]
    fn preamp_blank_and_comment_lines_are_not_reported_and_numbering_counts_them() {
        let text = "\u{feff}PREAMP: -3 dB\r\n\r\n# comment\r\n   \r\njunk\r\n\
                    Filter 1: ON PK Fc 100 Hz Gain 1 dB Q 2\r\nmore junk\r\n";
        let p = parse(text);
        assert_eq!(p.bands, [peak(100.0, 1.0, 2.0)]);
        assert_eq!(p.skipped, [5, 7]);
        // The preamp in a text with a byte order mark is still a preamp.
        assert_eq!(parse("\u{feff}Preamp: -3 dB"), Parsed::default());
        assert_eq!(parse(""), Parsed::default());
    }

    #[test]
    fn numbers_out_of_range_are_brought_in() {
        let p = parse("Filter 1: ON PK Fc 90000 Hz Gain -99 dB Q 0");
        assert_eq!(p.bands, [peak(22_000.0, -24.0, 0.1)]);
    }

    #[test]
    fn a_text_over_64_kib_is_not_read() {
        let line = "Filter 1: ON PK Fc 100 Hz Gain 1 dB Q 2\n";
        let mut text = line.to_owned();
        text.push_str(&"#".repeat(MAX_TEXT - line.len()));
        assert_eq!(text.len(), 64 * 1024);
        assert_eq!(parse(&text).bands.len(), 1);
        text.push('#');
        assert_eq!(parse(&text), Parsed::default());
        assert_eq!(parse(&line.repeat(30_000)), Parsed::default());
    }

    #[test]
    fn two_hundred_filters_are_cut_to_twenty() {
        let text: String = (1..=200)
            .map(|i| format!("Filter {i}: ON PK Fc {i}00 Hz Gain 1 dB Q 2\n"))
            .collect();
        let p = parse(&text);
        assert_eq!(p.bands.len(), 20);
        assert_eq!(p.bands[19].hz, 2000.0);
        assert_eq!(p.skipped, (21..=200).collect::<Vec<u32>>(), "the rest is reported");
    }

    #[test]
    fn formats_the_preamp_and_one_line_a_band() {
        let bands = [
            band(BandKind::LowShelf, 105.0, -2.8, 0.7),
            EqBand {
                on: false,
                ..peak(1_000.5, 3.0, 1.0)
            },
            band(BandKind::HighShelf, 10_000.0, 2.0, 0.71),
            peak(f32::NAN, 1.0, 1.0),
        ];
        assert_eq!(
            format(&bands, -4.456),
            "Preamp: -4.46 dB\n\
             Filter 1: ON LSC Fc 105 Hz Gain -2.8 dB Q 0.7\n\
             Filter 2: OFF PK Fc 1000.5 Hz Gain 3 dB Q 1\n\
             Filter 3: ON HSC Fc 10000 Hz Gain 2 dB Q 0.71\n"
        );
        assert_eq!(format(&[], -0.001), "Preamp: 0.00 dB\n");
        assert_eq!(format(&[], f64::NAN), "Preamp: 0.00 dB\n");
    }

    #[test]
    fn what_is_formatted_parses_back_the_same() {
        let bands = vec![
            band(BandKind::LowShelf, 5.0, -24.0, 0.1),
            peak(8.5, 0.1, 1.4141),
            EqBand {
                on: false,
                ..peak(1234.567, -0.333, 20.0)
            },
            band(BandKind::HighShelf, 22_000.0, 24.0, 0.71),
            peak(100.0, 0.0, 1.0),
        ];
        let p = parse(&format(&bands, -6.5));
        assert_eq!(p.bands, bands);
        assert!(p.skipped.is_empty(), "{:?}", p.skipped);
    }

    #[test]
    fn parsed_has_the_json_the_interface_reads() {
        let p = Parsed {
            bands: vec![peak(1_000.0, 3.0, 1.0)],
            skipped: vec![3],
        };
        let json = r#"{"bands":[{"kind":"peak","hz":1000.0,"gainDb":3.0,"q":1.0,"on":true}],"skipped":[3]}"#;
        assert_eq!(serde_json::to_string(&p).unwrap(), json);
        assert_eq!(serde_json::from_str::<Parsed>(json).unwrap(), p);
    }
}
