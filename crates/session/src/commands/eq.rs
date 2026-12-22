//! The equalizer's commands (spec 018): settings, compare, spectrum, the text format.
//!
//! Contract stubs: nothing is stored, sent to the engine or opened yet.

use super::CmdResult;
use mixtape_audio::eq_text::{self, Parsed};
use mixtape_audio::{EqBand, PRESETS, SpectrumFrames};
use serde::{Deserialize, Serialize};
use tauri::ipc::Channel;
use ts_rs::TS;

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

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct EqView {
    pub settings: EqSettings,
    pub builtin: Vec<EqPreset>,
    pub output: Option<EqOutput>,
}

/// The two pages the credits link to; there is no free-form URL.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum EqCredit {
    Opra,
    License,
}

#[tauri::command]
pub async fn eq_get() -> CmdResult<EqView> {
    Ok(EqView { settings: EqSettings::default(), builtin: Vec::new(), output: None })
}

/// To the engine only, in order; used while dragging.
#[tauri::command]
pub fn eq_apply(settings: EqSettings) {
    let _ = settings;
}

/// To disk only; returns what was stored.
#[tauri::command]
pub async fn eq_save(settings: EqSettings) -> CmdResult<EqSettings> {
    Ok(settings)
}

#[tauri::command]
pub fn eq_compare(on: bool) {
    let _ = on;
}

/// A new channel replaces the old one.
#[tauri::command]
pub fn eq_spectrum(channel: Channel<SpectrumFrames>) {
    let _ = channel;
}

#[tauri::command]
pub fn eq_spectrum_stop() {}

#[tauri::command]
pub async fn eq_text_parse(text: String) -> CmdResult<Parsed> {
    Ok(eq_text::parse(&text))
}

#[tauri::command]
pub async fn eq_text_format(bands: Vec<EqBand>) -> CmdResult<String> {
    let _ = bands;
    Ok(String::new())
}

#[tauri::command]
pub fn eq_credit_open(what: EqCredit) {
    let _ = what;
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every command of this module and of `headphones`.
    const NEW: [(&str, &str); 11] = [
        ("eq", "eq_get"),
        ("eq", "eq_apply"),
        ("eq", "eq_save"),
        ("eq", "eq_compare"),
        ("eq", "eq_spectrum"),
        ("eq", "eq_spectrum_stop"),
        ("eq", "eq_text_parse"),
        ("eq", "eq_text_format"),
        ("eq", "eq_credit_open"),
        ("headphones", "headphones_search"),
        ("headphones", "headphones_profiles"),
    ];

    #[test]
    fn the_command_list_the_handler_and_the_capabilities_agree() {
        let handler = include_str!("../lib.rs");
        let list = include_str!("../../build.rs");
        let capabilities: serde_json::Value = serde_json::from_str(include_str!(
            "../../../../src-tauri/capabilities/default.json"
        ))
        .unwrap();
        let granted: Vec<&str> = capabilities["permissions"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|p| p.as_str())
            .collect();
        for (module, name) in NEW {
            assert!(handler.contains(&format!("commands::{module}::{name},")), "handler: {name}");
            assert!(list.contains(&format!("\"{name}\",")), "build.rs: {name}");
            let permission = format!("mixtape:allow-{}", name.replace('_', "-"));
            assert!(granted.contains(&permission.as_str()), "capabilities: {permission}");
        }
        // Nothing of these modules is registered without being in the table above.
        let registered = handler.matches("commands::eq::").count()
            + handler.matches("commands::headphones::").count();
        assert_eq!(registered, NEW.len());
        let declared = include_str!("eq.rs").matches("\n#[tauri::command]").count()
            + include_str!("headphones.rs").matches("\n#[tauri::command]").count();
        assert_eq!(declared, NEW.len());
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
    fn a_view_with_a_correction_has_the_interfaces_json() {
        let view = EqView {
            settings: EqSettings {
                preset: None,
                own_presets: vec![EqPreset { id: "own:1".into(), name: "Evening".into(), bands: vec![] }],
                outputs: vec![OutputCorrection {
                    device: "DAC".into(),
                    on: true,
                    strength: 0.5,
                    profile: ProfileRef {
                        model_id: None,
                        model: "HD 600".into(),
                        author: "a".into(),
                        details: "d".into(),
                    },
                    bands: vec![],
                }],
                ..Default::default()
            },
            builtin: vec![],
            output: Some(EqOutput { key: "DAC".into(), name: "2- DAC".into(), rate: 48_000 }),
        };
        let json = serde_json::to_value(&view).unwrap();
        assert_eq!(json["settings"]["preset"], serde_json::Value::Null);
        assert_eq!(
            json["settings"]["outputs"][0],
            serde_json::json!({
                "device": "DAC", "on": true, "strength": 0.5, "bands": [],
                "profile": { "modelId": null, "model": "HD 600", "author": "a", "details": "d" },
            })
        );
        assert_eq!(json["output"], serde_json::json!({ "key": "DAC", "name": "2- DAC", "rate": 48000 }));
        assert_eq!(serde_json::from_value::<EqView>(json).unwrap(), view);
    }

    #[test]
    fn the_credit_links_are_named_as_the_interface_sends_them() {
        assert_eq!(serde_json::from_str::<EqCredit>(r#""opra""#).unwrap(), EqCredit::Opra);
        assert_eq!(serde_json::from_str::<EqCredit>(r#""license""#).unwrap(), EqCredit::License);
        assert!(serde_json::from_str::<EqCredit>(r#""https://example.com""#).is_err());
    }
}
