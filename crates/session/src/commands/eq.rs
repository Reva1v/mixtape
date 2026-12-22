//! The equalizer's commands (spec 018): settings, compare, spectrum, the text format.
//!
//! The settings are one JSON value under the key `eq`. `eq_apply` only tells the engine (used
//! while dragging), `eq_save` only writes the disk, so neither can undo the other.

use super::{CmdResult, blocking};
use crate::state::Session;
use mixtape_audio::eq_text::Parsed;
use mixtape_audio::{EqBand, EqConfig, SpectrumFrames, SpectrumSink, default_output};
use mixtape_library::Db;
use mixtape_player::eq_settings::{builtin_presets, format_text, parse_text, text_rate};
use mixtape_player::{Player, Status};
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::sync::Arc;
use tauri::State;
use tauri::ipc::Channel;
use ts_rs::TS;

pub use mixtape_player::eq_settings::{
    EqOutput, EqPreset, EqSettings, OutputCorrection, ProfileRef,
};

/// What the equalizer asks of the player.
pub(crate) trait EqSink {
    fn set_eq(&self, config: EqConfig);
    fn set_eq_compare(&self, on: bool);
    fn set_spectrum(&self, sink: Option<SpectrumSink>);
}

impl EqSink for Player {
    fn set_eq(&self, config: EqConfig) {
        Player::set_eq(self, config);
    }
    fn set_eq_compare(&self, on: bool) {
        Player::set_eq_compare(self, on);
    }
    fn set_spectrum(&self, sink: Option<SpectrumSink>) {
        Player::set_spectrum(self, sink);
    }
}

// The next four take the player only if the engine runs: the equalizer never starts it.

fn apply<S: EqSink>(player: Option<&S>, settings: EqSettings) {
    if let Some(p) = player {
        p.set_eq(settings.sanitised().config());
    }
}

fn compare<S: EqSink>(player: Option<&S>, on: bool) {
    if let Some(p) = player {
        p.set_eq_compare(on);
    }
}

/// The new sink replaces the old one.
fn watch_spectrum<S: EqSink>(player: Option<&S>, sink: SpectrumSink) {
    if let Some(p) = player {
        p.set_spectrum(Some(sink));
    }
}

fn stop_spectrum<S: EqSink>(player: Option<&S>) {
    if let Some(p) = player {
        p.set_spectrum(None);
    }
}

/// Hands the stored settings to a player that has just started or is about to take over.
pub(crate) fn apply_stored<S: EqSink>(db: &Db, player: &S) {
    player.set_eq(EqSettings::load(db).config());
}

/// The output the equalizer plays on. While something plays it is the one the engine opened
/// last; otherwise the engine may have closed it since and the default device may have
/// changed, so the default is asked first. A device without a name counts as none.
fn pick_output(
    active: bool,
    opened: Option<EqOutput>,
    default: impl FnOnce() -> Option<(String, u32)>,
) -> Option<EqOutput> {
    let opened = opened.filter(|o| !o.key.is_empty());
    if active && opened.is_some() {
        return opened;
    }
    default()
        .map(|(name, rate)| EqOutput::new(name, rate))
        .filter(|o| !o.key.is_empty())
        .or(opened)
}

fn current_output(st: &Session) -> Option<EqOutput> {
    let active = st.running_player().is_some_and(|p| {
        matches!(p.state().status, Status::Playing | Status::Buffering | Status::Loading)
    });
    let opened = st.eq_output.lock().expect("eq output poisoned").clone();
    pick_output(active, opened, default_output)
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
pub async fn eq_get(state: State<'_, Arc<Session>>) -> CmdResult<EqView> {
    let st = state.inner().clone();
    blocking(move || {
        Ok(EqView {
            settings: EqSettings::load(&st.db),
            builtin: builtin_presets(),
            output: current_output(&st),
        })
    })
    .await
}

/// To the engine only, in order; used while dragging.
#[tauri::command]
pub fn eq_apply(state: State<'_, Arc<Session>>, settings: EqSettings) {
    apply(state.running_player().as_deref(), settings);
}

/// To disk only; returns what was stored.
#[tauri::command]
pub async fn eq_save(state: State<'_, Arc<Session>>, settings: EqSettings) -> CmdResult<EqSettings> {
    let st = state.inner().clone();
    blocking(move || settings.save(&st.db)).await
}

#[tauri::command]
pub fn eq_compare(state: State<'_, Arc<Session>>, on: bool) {
    compare(state.running_player().as_deref(), on);
}

/// A new channel replaces the old one.
#[tauri::command]
pub fn eq_spectrum(state: State<'_, Arc<Session>>, channel: Channel<SpectrumFrames>) {
    let sink: SpectrumSink = Box::new(move |frames| {
        let _ = channel.send(frames);
    });
    watch_spectrum(state.running_player().as_deref(), sink);
}

#[tauri::command]
pub fn eq_spectrum_stop(state: State<'_, Arc<Session>>) {
    stop_spectrum(state.running_player().as_deref());
}

#[tauri::command]
pub async fn eq_text_parse(text: String) -> CmdResult<Parsed> {
    parse_text(&text)
}

#[tauri::command]
pub async fn eq_text_format(state: State<'_, Arc<Session>>, bands: Vec<EqBand>) -> CmdResult<String> {
    let st = state.inner().clone();
    blocking(move || Ok(format_text(bands, text_rate(current_output(&st).as_ref())))).await
}

/// The only two addresses the interface can have opened.
fn credit_url(what: EqCredit) -> &'static str {
    match what {
        EqCredit::Opra => "https://github.com/opra-project/OPRA",
        EqCredit::License => "https://creativecommons.org/licenses/by-sa/4.0/",
    }
}

#[tauri::command]
pub fn eq_credit_open(what: EqCredit) -> CmdResult<()> {
    // Explorer hands an address to the browser.
    crate::commands::settings::open_in_explorer(Path::new(credit_url(what)))
}

#[cfg(test)]
mod tests {
    use super::*;

    use mixtape_audio::BandKind;
    use std::sync::Mutex;

    #[derive(Default)]
    struct Fake {
        configs: Mutex<Vec<EqConfig>>,
        compare: Mutex<Vec<bool>>,
        spectrum: Mutex<Option<SpectrumSink>>,
        spectrum_calls: Mutex<u32>,
    }

    impl EqSink for Fake {
        fn set_eq(&self, config: EqConfig) {
            self.configs.lock().unwrap().push(config);
        }
        fn set_eq_compare(&self, on: bool) {
            self.compare.lock().unwrap().push(on);
        }
        fn set_spectrum(&self, sink: Option<SpectrumSink>) {
            *self.spectrum_calls.lock().unwrap() += 1;
            *self.spectrum.lock().unwrap() = sink;
        }
    }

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

    #[test]
    fn what_the_other_app_saved_is_used_the_next_time_it_is_applied() {
        let (_dir, db) = db();
        let player = Fake::default();
        apply_stored(&db, &player);
        EqSettings { on: true, curve: peaks(1), ..Default::default() }.save(&db).unwrap();
        apply_stored(&db, &player);
        let got = player.configs.lock().unwrap();
        assert_eq!(*got, [EqSettings::default().config(), EqConfig { on: true, curve: peaks(1), corrections: vec![] }]);
    }

    #[test]
    fn apply_sends_the_sanitised_settings_to_a_running_player() {
        let player = Fake::default();
        apply(Some(&player), EqSettings { on: true, curve: peaks(20), ..Default::default() });
        assert_eq!(player.configs.lock().unwrap()[0].curve.len(), 12);
        apply(None::<&Fake>, EqSettings::default());
        compare(Some(&player), true);
        compare(Some(&player), false);
        compare(None::<&Fake>, true);
        assert_eq!(*player.compare.lock().unwrap(), [true, false]);
    }

    #[test]
    fn a_second_spectrum_sink_replaces_the_first_and_stopping_twice_is_fine() {
        let player = Fake::default();
        let heard = Arc::new(Mutex::new(Vec::new()));
        let sink = |name: &'static str| -> SpectrumSink {
            let heard = heard.clone();
            Box::new(move |_| heard.lock().unwrap().push(name))
        };
        watch_spectrum(Some(&player), sink("first"));
        watch_spectrum(Some(&player), sink("second"));
        (player.spectrum.lock().unwrap().as_ref().unwrap())(SpectrumFrames { frames: vec![] });
        assert_eq!(*heard.lock().unwrap(), ["second"]);
        stop_spectrum(Some(&player));
        stop_spectrum(Some(&player));
        assert!(player.spectrum.lock().unwrap().is_none());
        assert_eq!(*player.spectrum_calls.lock().unwrap(), 4);
        // Without an engine there is nothing to do, and nothing fails.
        watch_spectrum(None::<&Fake>, sink("nobody"));
        stop_spectrum(None::<&Fake>);
    }

    /// The text of the function that starts with `head`, up to its closing brace.
    fn body<'a>(source: &'a str, head: &str) -> &'a str {
        let from = &source[source.find(head).expect(head)..];
        &from[..from.find("\n}").expect("closing brace")]
    }

    /// A `Session` cannot be built in a test, so the commands' own lines are checked.
    #[test]
    fn the_commands_keep_to_their_side() {
        let src = include_str!("eq.rs");
        for name in ["eq_apply", "eq_compare", "eq_spectrum", "eq_spectrum_stop"] {
            let body = body(src, &format!("pub fn {name}("));
            assert!(body.contains("running_player()"), "{name}");
            assert!(!body.contains(".player()") && !body.contains("engine()"), "{name} starts no engine");
            assert!(!body.contains(".db"), "{name} writes nothing");
        }
        let save = body(src, "pub async fn eq_save(");
        assert!(save.contains("save(&st.db)"));
        assert!(!save.contains("player") && !save.contains("apply"), "saving does not touch the engine");
    }

    #[test]
    fn the_output_is_the_opened_one_while_playing_and_the_default_otherwise() {
        let opened = || Some(EqOutput::new("2- K11".into(), 96_000));
        let default = || Some(("Speakers".to_owned(), 44_100));
        let speakers = Some(EqOutput { key: "Speakers".into(), name: "Speakers".into(), rate: 44_100 });
        assert_eq!(pick_output(true, opened(), default), opened());
        assert_eq!(opened().unwrap().key, "K11");
        assert_eq!(pick_output(false, opened(), default), speakers);
        assert_eq!(pick_output(true, None, default), speakers);
        assert_eq!(pick_output(false, opened(), || None), opened());
        assert_eq!(pick_output(false, None, || None), None);
        // No name, no output.
        let nameless = || Some(EqOutput::new(String::new(), 48_000));
        assert_eq!(pick_output(true, nameless(), || None), None);
        assert_eq!(pick_output(true, nameless(), default), speakers);
        assert_eq!(pick_output(false, None, || Some((String::new(), 48_000))), None);
    }

    #[test]
    fn only_the_two_credit_pages_can_be_opened() {
        assert_eq!(credit_url(EqCredit::Opra), "https://github.com/opra-project/OPRA");
        assert_eq!(credit_url(EqCredit::License), "https://creativecommons.org/licenses/by-sa/4.0/");
    }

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
