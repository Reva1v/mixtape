//! QR codes as inline SVG: the pairing code of the phone sync and a room's invitation. Black on
//! white with the quiet zone of 4 modules, one unit a module.

use mixtape_core::{AppError, AppResult, ErrorKind, trf};
use qrcode::render::svg::Color;
use qrcode::{EcLevel, QrCode};

/// The code of `text`, error correction M, or L when it does not fit.
pub fn svg(text: &str) -> AppResult<String> {
    let code = QrCode::with_error_correction_level(text, EcLevel::M)
        .or_else(|_| QrCode::with_error_correction_level(text, EcLevel::L))
        .map_err(|e| {
            AppError::new(ErrorKind::Internal, trf!("QR code failed: {e}", "QR-код не вдався: {e}", "QR-код не получился: {e}"))
        })?;
    let svg = code
        .render::<Color<'_>>()
        .module_dimensions(1, 1)
        .quiet_zone(true)
        .dark_color(Color("#000000"))
        .light_color(Color("#ffffff"))
        .build();
    // Inline in the page: no XML declaration.
    Ok(match svg.find("<svg") {
        Some(i) => svg[i..].to_owned(),
        None => svg,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::qr_read::{modules, read};

    #[test]
    fn black_on_white_with_a_quiet_zone_of_four() {
        let svg = svg("https://github.com/Reva1v/mixtape#room=abc").unwrap();
        assert!(svg.starts_with("<svg"));
        let colours: std::collections::BTreeSet<&str> = svg.split("fill=\"").skip(1).map(|p| p.split('"').next().unwrap()).collect();
        assert_eq!(colours.into_iter().collect::<Vec<_>>(), ["#000000", "#ffffff"]);
        let (side, dark) = modules(&svg);
        let min = dark.iter().map(|(x, y)| *x.min(y)).min().unwrap();
        let max = dark.iter().map(|(x, y)| *x.max(y)).max().unwrap();
        assert_eq!((min, side - 1 - max), (4, 4));
    }

    #[test]
    fn the_pairing_code_is_what_it_was() {
        let uri = "mixtape://pair?v=1&id=0f9b2c4e&key=AbCdEfGhIjKlMnOpQrStUvWxYz012345&name=PC&a=192.168.1.10%3A53127&a=100.64.0.7%3A53127";
        // As the session's own code wrote it before it moved here: level M only.
        let old = QrCode::with_error_correction_level(uri, EcLevel::M)
            .unwrap()
            .render::<Color<'_>>()
            .module_dimensions(1, 1)
            .quiet_zone(true)
            .dark_color(Color("#000000"))
            .light_color(Color("#ffffff"))
            .build();
        assert_eq!(svg(uri).unwrap(), old[old.find("<svg").unwrap()..]);
    }

    #[test]
    fn the_longest_invitation_and_an_empty_text_can_be_read_back() {
        let longest = format!("https://github.com/Reva1v/mixtape#room={}", "Ab3_-".repeat(103)).chars().take(553).collect::<String>();
        assert_eq!(longest.len(), 553);
        for text in [longest.as_str(), "", "Привіт"] {
            assert_eq!(read(&svg(text).unwrap()), text);
        }
    }

    #[test]
    fn a_text_too_long_for_level_m_falls_back_to_l_and_then_fails() {
        // Version 40 takes 2331 bytes at level M and 2953 at L.
        let long = "x".repeat(2_600);
        assert!(QrCode::with_error_correction_level(&long, EcLevel::M).is_err());
        assert_eq!(read(&svg(&long).unwrap()), long);
        assert_eq!(svg(&"x".repeat(3_000)).unwrap_err().kind, ErrorKind::Internal);
    }
}
