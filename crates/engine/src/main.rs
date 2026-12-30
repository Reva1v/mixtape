#![windows_subsystem = "windows"]

use std::path::Path;

/// What the package holds beside the engine; `--probe` fails without any of them.
const PACKAGE_FILES: [&str; 3] = ["ui/index.html", "yt-dlp.exe", "deno.exe"];

/// `--probe` (the island's specs/054, `contracts/package.md` §3): says what this engine is,
/// if its package is whole. Opens no database, pipe, window, sound or network.
fn probe() -> Result<String, String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let dir = exe.parent().unwrap_or(Path::new("."));
    if let Some(missing) = PACKAGE_FILES.iter().find(|f| !dir.join(f).is_file()) {
        return Err(format!("missing beside the engine: {missing}"));
    }
    let v = mixtape_engine::proto::PROTOCOL;
    Ok(format!(
        r#"{{"version":"{}","protocol":{{"min":{},"max":{}}}}}"#,
        env!("CARGO_PKG_VERSION"),
        v.min,
        v.max
    ))
}

fn main() {
    if std::env::args().skip(1).eq(["--probe"]) {
        match probe() {
            Ok(line) => println!("{line}"),
            Err(e) => {
                eprintln!("{e}");
                std::process::exit(1);
            }
        }
        return;
    }
    match mixtape_engine::parse_args(std::env::args().skip(1)) {
        Ok(args) => mixtape_engine::run(tauri::generate_context!(), args),
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(mixtape_engine::serve::EXIT_ARGS);
        }
    }
}
