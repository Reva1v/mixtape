//! The command table against the session's `generate_handler!`, and what the generator
//! refuses.

#[allow(dead_code)]
#[path = "../build/table.rs"]
mod generator;

use std::collections::BTreeSet;

/// The commands of `generate_handler!`, read here on their own: without the excluded helper
/// and without the rooms, which the engine is built without.
fn handler_names() -> Vec<String> {
    let lib = include_str!("../../session/src/lib.rs");
    let (_, block) = lib.split_once("generate_handler![").unwrap();
    let (block, _) = block.split_once("])").unwrap();
    let mut off = false;
    let mut names = Vec::new();
    for line in block.lines().map(str::trim) {
        if line.starts_with("#[") {
            off = line.contains("feature = \"rooms\"");
        } else if !line.is_empty() && !line.starts_with("//") {
            let name = line.trim_end_matches(',').rsplit("::").next().unwrap();
            if !std::mem::take(&mut off) && name != "dev_import_folder" {
                names.push(name.to_owned());
            }
        }
    }
    names
}

#[test]
fn the_table_is_the_plugin_s_commands() {
    let expected = handler_names();
    assert!(expected.len() > 100, "{}", expected.len());
    assert_eq!(mixtape_engine::table::COMMANDS, expected.as_slice());
    let unique: BTreeSet<_> = expected.iter().collect();
    assert_eq!(unique.len(), expected.len());
    assert!(!expected.iter().any(|n| n == "dev_import_folder"));
}

fn table(handlers: &str, module: &str) -> Result<generator::Table, String> {
    let lib = format!("x(tauri::generate_handler![\n{handlers}\n])");
    generator::generate(&lib, &|_| Ok(module.to_owned()))
}

fn refused(params: &str) -> String {
    let module = format!("#[tauri::command]\npub async fn odd({params}) {{}}\n");
    table("commands::m::odd,", &module).err().expect(params)
}

#[test]
fn a_parameter_of_an_unknown_kind_stops_the_build_with_the_command_s_name() {
    for params in [
        "window: tauri::Window",
        "w: WebviewWindow",
        "webview: tauri::Webview",
        "request: tauri::ipc::Request<'_>",
        "scope: tauri::ipc::CommandScope<'_, Allowed>",
        "other: State<'_, Settings>",
        "window: Option<Window>",
        "state: St<'_>, name: &str",
        "(a, b): (u32, u32)",
    ] {
        let why = refused(params);
        assert!(
            why.starts_with("command `odd`: unknown kind"),
            "{params}: {why}"
        );
    }
}

#[test]
fn what_the_generator_does_not_know_is_refused_by_name() {
    for (handlers, module) in [
        ("commands::m::odd,", "pub fn odd() {}\n"),
        (
            "commands::m::odd,",
            "#[tauri::command(rename_all = \"snake_case\")]\nfn odd(a_b: u32) {}\n",
        ),
        (
            "#[cfg(unix)]\ncommands::m::odd,",
            "#[tauri::command]\nfn odd() {}\n",
        ),
        (
            "commands::m::odd,",
            "#[tauri::command]\nfn odd() -> tauri::ipc::Response {}\n",
        ),
    ] {
        let why = table(handlers, module).err().expect(module);
        assert!(why.starts_with("command `odd`: "), "{why}");
    }
}

#[test]
fn every_kind_of_parameter_and_answer_is_wired() {
    let module = r#"
/// Says `fn odd(` in a comment too.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub(crate) async fn odd(
    app: tauri::AppHandle,
    state: St<'_>,
    host: tauri::State<'_, HostRef>,
    request: SleepRequest, // a data type, not Tauri's
    _track_id: Option<TrackId>,
    on_event: tauri::ipc::Channel<Progress>,
    pairs: Vec<(u32, String)>,
) -> CmdResult<u32> {
}
#[tauri::command]
fn odder(state: State<'_, Arc<Session>>, position_ms: u64) {}
#[tauri::command]
fn oddest() -> Vec<String> {}
"#;
    let out = table(
        "a::odd, a::odder,\n// a comment, with a comma\na::oddest",
        module,
    )
    .unwrap();
    assert_eq!(out.names, ["odd", "odder", "oddest"]);
    for part in [
        r#"arg(&args, "odd", "request")"#,
        r#"arg(&args, "odd", "trackId")"#,
        r#"channel(&args, "odd", "onEvent", sink)"#,
        r#"arg(&args, "odd", "pairs")"#,
        "result(mixtape_session::a::odd(app.clone(), app.state::<Arc<Session>>(), app.state::<HostRef>(), a3, a4, a5, a6).await)",
        r#"arg(&args, "odder", "positionMs")"#,
        "{ mixtape_session::a::odder(app.state::<Arc<Session>>(), a1); value(()) }",
        "value(mixtape_session::a::oddest())",
    ] {
        assert!(out.code.contains(part), "no {part} in\n{}", out.code);
    }
}

#[test]
fn keys_are_tauri_s() {
    for (name, key) in [
        ("id", "id"),
        ("track_id", "trackId"),
        ("_tz_offset_min", "tzOffsetMin"),
    ] {
        assert_eq!(generator::camel(name), key);
    }
}

#[test]
fn another_name_of_the_session_is_the_session() {
    let module = "use crate::state::Session as AppState;\n\
                  #[tauri::command]\nfn odd(state: State<'_, Arc<AppState>>) {}\n";
    let out = table("a::odd,", module).unwrap();
    assert!(
        out.code.contains("a::odd(app.state::<Arc<Session>>())"),
        "{}",
        out.code
    );
    // Without the import the same name is some other state.
    let module = "#[tauri::command]\nfn odd(state: State<'_, Arc<AppState>>) {}\n";
    assert!(table("a::odd,", module).is_err());
}
