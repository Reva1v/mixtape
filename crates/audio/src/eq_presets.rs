//! The built-in presets (spec 018): the same five bands, different gains. Names are the
//! interface's, by `id`.

use crate::eq::{BandKind, EqBand};

pub struct BuiltinPreset {
    pub id: &'static str,
    pub bands: [EqBand; 5],
}

/// Low shelf 80 Hz, peaks 250 Hz, 1 kHz and 4 kHz, high shelf 10 kHz with these gains.
const fn preset(id: &'static str, gains: [f32; 5]) -> BuiltinPreset {
    const fn band(kind: BandKind, hz: f32, gain_db: f32, q: f32) -> EqBand {
        EqBand { kind, hz, gain_db, q, on: true }
    }
    BuiltinPreset {
        id,
        bands: [
            band(BandKind::LowShelf, 80.0, gains[0], 0.71),
            band(BandKind::Peak, 250.0, gains[1], 1.0),
            band(BandKind::Peak, 1_000.0, gains[2], 1.0),
            band(BandKind::Peak, 4_000.0, gains[3], 1.0),
            band(BandKind::HighShelf, 10_000.0, gains[4], 0.71),
        ],
    }
}

/// In the order the panel lists them; `flat` first.
pub const PRESETS: [BuiltinPreset; 8] = [
    preset("flat", [0.0, 0.0, 0.0, 0.0, 0.0]),
    preset("bassUp", [4.5, 0.0, 0.0, 0.0, 0.0]),
    preset("bassDown", [-4.0, 0.0, 0.0, 0.0, 0.0]),
    preset("trebleUp", [0.0, 0.0, 0.0, 0.5, 4.0]),
    preset("trebleDown", [0.0, 0.0, 0.0, -0.5, -4.0]),
    preset("vocal", [-2.0, -1.0, 2.0, 2.5, 0.0]),
    preset("warm", [2.5, 1.0, 0.0, -1.0, -2.5]),
    preset("quiet", [5.0, 1.0, 0.0, 0.5, 3.0]),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_are_the_eight_of_the_plan_and_unique() {
        let ids: Vec<&str> = PRESETS.iter().map(|p| p.id).collect();
        assert_eq!(
            ids,
            ["flat", "bassUp", "bassDown", "trebleUp", "trebleDown", "vocal", "warm", "quiet"]
        );
        let unique: std::collections::HashSet<&str> = ids.iter().copied().collect();
        assert_eq!(unique.len(), ids.len());
    }

    #[test]
    fn every_band_is_on_and_inside_the_limits() {
        for p in &PRESETS {
            assert_eq!(p.bands.len(), 5);
            for b in p.bands {
                assert!(b.on, "{}", p.id);
                assert_eq!(b.sane(), Some(b), "{}", p.id);
            }
        }
    }

    #[test]
    fn flat_is_all_zero_and_every_other_preset_does_something() {
        for p in &PRESETS {
            assert_eq!(p.bands.iter().all(|b| b.gain_db == 0.0), p.id == "flat", "{}", p.id);
        }
    }

    /// The golden file (made by its own script) measures the same presets.
    #[test]
    fn the_golden_file_has_the_boosting_presets_as_they_are_here() {
        #[derive(serde::Deserialize)]
        struct Golden {
            sets: Vec<Set>,
        }
        #[derive(serde::Deserialize)]
        struct Set {
            name: String,
            bands: Vec<EqBand>,
        }
        let golden: Golden =
            serde_json::from_str(include_str!("../tests/fixtures/eq_golden.json")).unwrap();
        assert_eq!(golden.sets.len(), 12);
        let mut boosting = 0;
        for p in PRESETS.iter().filter(|p| p.bands.iter().any(|b| b.gain_db > 0.0)) {
            let name = format!("preset {}", p.id);
            let set = golden.sets.iter().find(|s| s.name == name);
            assert_eq!(set.expect(&name).bands, p.bands, "{name}");
            boosting += 1;
        }
        assert_eq!(boosting, 5);
    }
}
