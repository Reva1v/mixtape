#![windows_subsystem = "windows"]

fn main() {
    let mut args = std::env::args().skip(1);
    let pipe = args.next().unwrap_or_else(|| r"\\.\pipe\mixtape-engine-spike".to_owned());
    let idle = args.next().and_then(|s| s.parse().ok()).unwrap_or(120);
    mixtape_engine::run(tauri::generate_context!(), pipe, std::time::Duration::from_secs(idle));
}
