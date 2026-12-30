#![windows_subsystem = "windows"]

fn main() {
    match mixtape_engine::parse_args(std::env::args().skip(1)) {
        Ok(args) => mixtape_engine::run(tauri::generate_context!(), args),
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(mixtape_engine::serve::EXIT_ARGS);
        }
    }
}
