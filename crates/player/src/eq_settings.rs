//! The equalizer's settings (spec 018): what is stored under the key `eq`, its limits, what of it
//! the engine gets, the built-in presets and the text format. Shared by the PC app and the phone.

use mixtape_audio::eq_text::{self, Parsed};
use mixtape_audio::{
    Correction, EqBand, EqConfig, MAX_CORRECTION_BANDS, MAX_CURVE_BANDS, PRESETS, device_key,
    headroom_db,
};
use mixtape_core::{AppError, ErrorKind, tr};
use mixtape_library::{Db, settings};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use ts_rs::TS;

const KEY: &str = "eq";
const VERSION: u32 = 1;
const MAX_OWN_PRESETS: usize = 50;
const MAX_OUTPUTS: usize = 32;
const MAX_NAME_CHARS: usize = 40;
/// The text format is not read above this ([`eq_text::parse`] returns nothing then).
const MAX_TEXT: usize = 64 * 1024;
/// The rate a preamp is worked out at when no output is known.
const TEXT_RATE: u32 = 48_000;

/// Everything the owner set, stored under the key `eq`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct EqSettings {
    /// 1.
    pub version: u32,
    pub on: bool,
    /// `None`: the curve is custom.
    pub preset: Option<String>,
    pub curve: Vec<EqBand>,
    pub own_presets: Vec<EqPreset>,
    pub outputs: Vec<OutputCorrection>,
    pub expert: bool,
    /// `None`: the default (on, except with reduced motion).
    pub spectrum: Option<bool>,
}

/// Off, «Flat».
impl Default for EqSettings {
    fn default() -> Self {
        Self {
            version: 1,
            on: false,
            preset: Some(PRESETS[0].id.to_owned()),
            curve: PRESETS[0].bands.to_vec(),
            own_presets: Vec::new(),
            outputs: Vec::new(),
            expert: false,
            spectrum: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct EqPreset {
    /// A built-in id, or `own:<n>`.
    pub id: String,
    pub name: String,
    pub bands: Vec<EqBand>,
}

/// At most `max` bands that pass [`EqBand::sane`].
fn sane_bands(bands: Vec<EqBand>, max: usize) -> Vec<EqBand> {
    bands.into_iter().filter_map(EqBand::sane).take(max).collect()
}

/// Of the items with one key only the last stays, in its own place.
fn last_wins<T>(items: Vec<T>, key: impl Fn(&T) -> &str) -> Vec<T> {
    let mut seen = HashSet::new();
    let mut kept: Vec<T> = items
        .into_iter()
        .rev()
        .filter(|item| seen.insert(key(item).to_owned()))
        .collect();
    kept.reverse();
    kept
}

/// `own:<n>`.
fn is_own_id(id: &str) -> bool {
    id.strip_prefix("own:")
        .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
}

impl EqSettings {
    /// Every number and list inside its limits: what is stored and what the engine gets.
    pub fn sanitised(self) -> Self {
        let own = self
            .own_presets
            .into_iter()
            .filter(|p| is_own_id(&p.id))
            .filter_map(|p| {
                let name: String = p.name.trim().chars().take(MAX_NAME_CHARS).collect();
                let name = name.trim_end().to_owned();
                (!name.is_empty()).then(|| EqPreset {
                    id: p.id,
                    name,
                    bands: sane_bands(p.bands, MAX_CURVE_BANDS),
                })
            })
            .collect();
        let mut own_presets = last_wins(own, |p: &EqPreset| &p.id);
        own_presets.truncate(MAX_OWN_PRESETS);

        let outputs = self
            .outputs
            .into_iter()
            .filter_map(|o| {
                let device = device_key(&o.device);
                (!device.is_empty()).then(|| OutputCorrection {
                    device,
                    strength: if o.strength.is_finite() { o.strength.clamp(0.0, 1.0) } else { 1.0 },
                    bands: sane_bands(o.bands, MAX_CORRECTION_BANDS),
                    ..o
                })
            })
            .collect();
        let mut outputs = last_wins(outputs, |o: &OutputCorrection| &o.device);
        // The oldest entries go.
        outputs.drain(..outputs.len().saturating_sub(MAX_OUTPUTS));

        let preset = self.preset.filter(|id| {
            PRESETS.iter().any(|p| p.id == id) || own_presets.iter().any(|p| &p.id == id)
        });
        Self {
            version: VERSION,
            preset,
            curve: sane_bands(self.curve, MAX_CURVE_BANDS),
            own_presets,
            outputs,
            ..self
        }
    }

    /// What the engine needs: corrections that are switched off are not sent.
    pub fn config(&self) -> EqConfig {
        EqConfig {
            on: self.on,
            curve: self.curve.clone(),
            corrections: self
                .outputs
                .iter()
                .filter(|o| o.on)
                .map(|o| Correction {
                    device: o.device.clone(),
                    strength: o.strength,
                    bands: o.bands.clone(),
                })
                .collect(),
        }
    }

    /// The stored settings; the defaults when there are none or they cannot be read. Nothing is
    /// written here, so an unreadable value stays until the next save.
    pub fn load(db: &Db) -> Self {
        let read = settings::get::<serde_json::Value>(db, KEY)
            .map_err(|e| e.to_string())
            .and_then(|value| {
                let Some(value) = value else { return Ok(Self::default()) };
                let version = value.get("version").and_then(serde_json::Value::as_u64);
                if version != Some(u64::from(VERSION)) {
                    return Err(format!("unknown version {version:?}"));
                }
                serde_json::from_value::<Self>(value).map_err(|e| e.to_string())
            });
        match read {
            Ok(s) => s.sanitised(),
            Err(e) => {
                tracing::warn!(error = %e, "equalizer settings not read, using the defaults");
                Self::default()
            }
        }
    }

    /// Stores the sanitised value and returns it.
    pub fn save(self, db: &Db) -> Result<Self, AppError> {
        let stored = self.sanitised();
        settings::set(db, KEY, &stored)?;
        Ok(stored)
    }
}

impl EqOutput {
    pub fn new(name: String, rate: u32) -> Self {
        Self { key: device_key(&name), name, rate }
    }
}

/// The built-in presets; the interface names them by id.
pub fn builtin_presets() -> Vec<EqPreset> {
    PRESETS
        .iter()
        .map(|p| EqPreset { id: p.id.to_owned(), name: p.id.to_owned(), bands: p.bands.to_vec() })
        .collect()
}

/// The headphone correction of one output.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct OutputCorrection {
    /// The output's `device_key`.
    pub device: String,
    pub on: bool,
    /// 0…1.
    pub strength: f32,
    pub profile: ProfileRef,
    pub bands: Vec<EqBand>,
}

/// Which profile the copied bands came from.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ProfileRef {
    pub model_id: Option<String>,
    pub model: String,
    pub author: String,
    pub details: String,
}

/// The output the equalizer plays on; also the `eq:output` event.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct EqOutput {
    pub key: String,
    pub name: String,
    pub rate: u32,
}

/// A text too long to be read is an error, so the interface can say so.
pub fn parse_text(text: &str) -> Result<Parsed, AppError> {
    if text.len() > MAX_TEXT {
        return Err(AppError::new(
            ErrorKind::Invalid,
            tr(
                "The text is too long (64 KB at most)",
                "Текст задовгий (не більше 64 КБ)",
                "Текст слишком длинный (не больше 64 КБ)"
            ),
        ));
    }
    Ok(eq_text::parse(text))
}

pub fn text_rate(output: Option<&EqOutput>) -> u32 {
    output.map_or(TEXT_RATE, |o| o.rate)
}

/// `bands` with their headroom at `rate` as the preamp.
pub fn format_text(bands: Vec<EqBand>, rate: u32) -> String {
    let bands = sane_bands(bands, usize::MAX);
    eq_text::format(&bands, headroom_db(&bands, rate))
}

#[cfg(test)]
mod tests {
    use super::*;

    use mixtape_audio::BandKind;

    fn db() -> (tempfile::TempDir, Db) {
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open(&dir.path().join("t.db")).unwrap();
        (dir, db)
    }

    fn peak(hz: f32) -> EqBand {
        EqBand { kind: BandKind::Peak, hz, gain_db: 3.0, q: 1.0, on: true }
    }

    fn peaks(n: usize) -> Vec<EqBand> {
        (0..n).map(|i| peak(100.0 + i as f32)).collect()
    }

    fn own(id: &str, name: &str) -> EqPreset {
        EqPreset { id: id.into(), name: name.into(), bands: peaks(1) }
    }

    fn output(device: &str) -> OutputCorrection {
        OutputCorrection {
            device: device.into(),
            on: true,
            strength: 0.5,
            profile: ProfileRef {
                model_id: None,
                model: "HD 600".into(),
                author: "a".into(),
                details: "d".into(),
            },
            bands: peaks(2),
        }
    }

    fn settings_with(edit: impl FnOnce(&mut EqSettings)) -> EqSettings {
        let mut s = EqSettings::default();
        edit(&mut s);
        s.sanitised()
    }

    #[test]
    fn a_good_value_is_not_changed_by_sanitising() {
        let mut s = EqSettings {
            on: true,
            expert: true,
            spectrum: Some(false),
            own_presets: vec![own("own:1", "Evening")],
            outputs: vec![output("DAC")],
            preset: Some("own:1".into()),
            ..Default::default()
        };
        assert_eq!(s.clone().sanitised(), s);
        s.preset = None;
        assert_eq!(s.clone().sanitised(), s);
        assert_eq!(EqSettings::default().sanitised(), EqSettings::default());
    }

    #[test]
    fn too_many_bands_are_cut_and_broken_ones_dropped() {
        let broken = EqBand { hz: f32::NAN, ..peak(1.0) };
        let loud = EqBand { gain_db: 99.0, ..peak(100.0) };
        let mut bands = vec![broken, loud];
        bands.extend(peaks(30));
        let s = settings_with(|s| {
            s.curve = bands.clone();
            s.own_presets = vec![EqPreset { bands: bands.clone(), ..own("own:1", "a") }];
            s.outputs = vec![OutputCorrection { bands: bands.clone(), ..output("DAC") }];
        });
        for (got, max) in [(&s.curve, 12), (&s.own_presets[0].bands, 12), (&s.outputs[0].bands, 20)] {
            assert_eq!(got.len(), max);
            assert_eq!(got[0].gain_db, 24.0, "the NaN band is gone, the loud one is at the limit");
        }
    }

    #[test]
    fn strength_stays_between_nothing_and_all() {
        for (given, want) in [
            (-1.0, 0.0),
            (0.0, 0.0),
            (0.3, 0.3),
            (1.0, 1.0),
            (7.0, 1.0),
            (f32::NAN, 1.0),
            (f32::INFINITY, 1.0),
        ] {
            let s = settings_with(|s| s.outputs = vec![OutputCorrection { strength: given, ..output("DAC") }]);
            assert_eq!(s.outputs[0].strength, want, "{given}");
        }
    }

    #[test]
    fn preset_names_are_1_to_40_characters_and_ids_are_own_numbers() {
        let long = "ї".repeat(41);
        let s = settings_with(|s| {
            s.own_presets = vec![
                own("own:1", "  Evening  "),
                own("own:2", "   "),
                own("own:3", ""),
                own("own:4", &long),
                own("own:5", &format!("{}  tail", "a".repeat(39))),
                own("flat", "mine"),
                own("own:", "no number"),
                own("own:x", "no number"),
                own("own:6", "first"),
                own("own:6", "second"),
            ];
        });
        let got: Vec<(&str, &str)> =
            s.own_presets.iter().map(|p| (p.id.as_str(), p.name.as_str())).collect();
        let forty = "ї".repeat(40);
        let cut = "a".repeat(39);
        assert_eq!(
            got,
            [("own:1", "Evening"), ("own:4", forty.as_str()), ("own:5", cut.as_str()), ("own:6", "second")]
        );
    }

    #[test]
    fn the_51st_preset_and_the_33rd_output_do_not_fit() {
        let s = settings_with(|s| {
            s.own_presets = (1..=51).map(|i| own(&format!("own:{i}"), "n")).collect();
            s.outputs = (1..=33).map(|i| output(&format!("DAC {i}"))).collect();
            s.preset = Some("own:51".into());
        });
        assert_eq!(s.own_presets.len(), 50);
        assert_eq!(s.own_presets[49].id, "own:50");
        assert_eq!(s.preset, None, "the preset that did not fit cannot be picked");
        assert_eq!(s.outputs.len(), 32);
        assert_eq!(s.outputs[0].device, "DAC 2", "the oldest went");
        assert_eq!(s.outputs[31].device, "DAC 33");
    }

    #[test]
    fn outputs_of_one_device_keep_the_last_and_need_a_name() {
        let s = settings_with(|s| {
            s.outputs = vec![
                OutputCorrection { strength: 0.1, ..output("Speakers (FiiO K11)") },
                output("Phones"),
                output("   "),
                OutputCorrection { strength: 0.9, ..output("Speakers (2- FiiO K11)") },
            ];
        });
        let got: Vec<(&str, f32)> =
            s.outputs.iter().map(|o| (o.device.as_str(), o.strength)).collect();
        assert_eq!(got, [("Phones", 0.5), ("Speakers (FiiO K11)", 0.9)]);
    }

    #[test]
    fn an_unknown_preset_is_none_and_the_version_is_one() {
        assert_eq!(settings_with(|s| s.preset = Some("loud".into())).preset, None);
        assert_eq!(settings_with(|s| s.preset = Some("own:1".into())).preset, None);
        assert_eq!(settings_with(|s| s.preset = Some("warm".into())).preset.as_deref(), Some("warm"));
        assert_eq!(settings_with(|s| s.version = 9).version, 1);
    }

    #[test]
    fn the_engine_gets_only_the_corrections_that_are_on() {
        let s = EqSettings {
            on: true,
            curve: peaks(3),
            outputs: vec![output("DAC"), OutputCorrection { on: false, ..output("Phones") }],
            ..Default::default()
        };
        assert_eq!(
            s.config(),
            EqConfig {
                on: true,
                curve: peaks(3),
                corrections: vec![Correction { device: "DAC".into(), strength: 0.5, bands: peaks(2) }],
            }
        );
        assert!(!EqSettings::default().config().on);
    }

    #[test]
    fn saving_stores_the_sanitised_value_and_it_reads_back() {
        let (_dir, db) = db();
        assert_eq!(EqSettings::load(&db), EqSettings::default(), "nothing stored");
        let given = EqSettings {
            on: true,
            preset: Some("nope".into()),
            curve: peaks(20),
            outputs: vec![output("2- DAC")],
            ..Default::default()
        };
        let stored = given.clone().save(&db).unwrap();
        assert_eq!(stored, given.sanitised());
        assert_eq!(stored.curve.len(), 12);
        assert_eq!(EqSettings::load(&db), stored);
        // On disk as well, not only after reading.
        let raw: EqSettings = settings::get(&db, "eq").unwrap().unwrap();
        assert_eq!(raw, stored);
    }

    #[test]
    fn a_stored_value_is_sanitised_when_read() {
        let (_dir, db) = db();
        settings::set(&db, "eq", &EqSettings { curve: peaks(20), ..Default::default() }).unwrap();
        assert_eq!(EqSettings::load(&db).curve.len(), 12);
    }

    #[test]
    fn a_damaged_or_newer_value_reads_as_the_defaults_and_stays() {
        let (_dir, db) = db();
        let mut newer = serde_json::to_value(EqSettings { on: true, ..Default::default() }).unwrap();
        newer["version"] = 2.into();
        let mut unversioned = serde_json::to_value(EqSettings { on: true, ..Default::default() }).unwrap();
        unversioned.as_object_mut().unwrap().remove("version");
        for value in [
            serde_json::json!("junk"),
            serde_json::json!({ "version": 1, "on": "yes" }),
            newer,
            unversioned,
        ] {
            settings::set(&db, "eq", &value).unwrap();
            assert_eq!(EqSettings::load(&db), EqSettings::default(), "{value}");
            let kept: serde_json::Value = settings::get(&db, "eq").unwrap().unwrap();
            assert_eq!(kept, value, "not overwritten by reading");
        }
        // Not even JSON.
        db.write(|t| {
            t.execute("UPDATE settings SET value = '{' WHERE key = 'eq'", [])?;
            Ok(())
        })
        .unwrap();
        assert_eq!(EqSettings::load(&db), EqSettings::default());
    }

    #[test]
    fn the_builtin_presets_are_the_engines() {
        let got = builtin_presets();
        assert_eq!(got.len(), PRESETS.len());
        for (g, p) in got.iter().zip(&PRESETS) {
            assert_eq!((g.id.as_str(), g.bands.as_slice()), (p.id, p.bands.as_slice()));
        }
    }

    #[test]
    fn a_text_too_long_to_read_is_an_error_not_an_empty_answer() {
        let line = "Filter 1: ON PK Fc 100 Hz Gain 1 dB Q 2\n";
        let mut text = line.to_owned();
        text.push_str(&"#".repeat(64 * 1024 - line.len()));
        assert_eq!(parse_text(&text).unwrap().bands.len(), 1, "the crate reads up to the same limit");
        text.push('#');
        assert_eq!(parse_text(&text).unwrap_err().kind, ErrorKind::Invalid);
        assert_eq!(parse_text("junk").unwrap().skipped, [1]);
    }

    #[test]
    fn formatting_takes_the_rate_of_the_output_or_48000() {
        assert_eq!(text_rate(None), 48_000);
        assert_eq!(text_rate(Some(&EqOutput::new("DAC".into(), 96_000))), 96_000);
        let bands = vec![peak(100.0), EqBand { hz: f32::NAN, ..peak(1.0) }];
        let text = format_text(bands, 48_000);
        assert_eq!(parse_text(&text).unwrap().bands, [peak(100.0)]);
        assert!(text.starts_with("Preamp: "), "{text}");
    }

    #[test]
    fn the_default_settings_are_off_and_flat_with_the_interfaces_json() {
        let json = serde_json::to_value(EqSettings::default()).unwrap();
        let flat = serde_json::to_value(PRESETS[0].bands).unwrap();
        assert_eq!(
            json,
            serde_json::json!({
                "version": 1, "on": false, "preset": "flat", "curve": flat,
                "ownPresets": [], "outputs": [], "expert": false, "spectrum": null,
            })
        );
        assert_eq!(serde_json::from_value::<EqSettings>(json).unwrap(), EqSettings::default());
    }

    #[test]
    fn everything_the_owner_set_survives_a_reopened_database() {
        let (dir, db) = db();
        let mut correction = output("DAC");
        correction.profile.model_id = Some("sennheiser::hd600".into());
        let given = EqSettings {
            on: true,
            preset: Some("own:2".into()),
            curve: peaks(12),
            own_presets: vec![own("own:2", "Вечер")],
            outputs: vec![correction, OutputCorrection { on: false, ..output("Phones") }],
            expert: true,
            spectrum: Some(false),
            ..Default::default()
        };
        assert_eq!(given.clone().save(&db).unwrap(), given);
        drop(db);
        let db = Db::open(&dir.path().join("t.db")).unwrap();
        assert_eq!(EqSettings::load(&db), given);
    }
}
