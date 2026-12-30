//! The command table (`build/table.rs`) from the session's sources, then Tauri's own step
//! (name, icon and version of the executable).

#[allow(dead_code)] // the names are for the tests
#[path = "build/table.rs"]
mod table;

use std::path::PathBuf;

fn main() {
    let session = PathBuf::from("../session/src");
    println!("cargo:rerun-if-changed={}", session.display());
    println!("cargo:rerun-if-changed=build/table.rs");
    let read = |module: &[&str]| {
        let mut path = session.clone();
        path.extend(module);
        let file = match module {
            [] => session.join("lib.rs"),
            _ if path.with_extension("rs").is_file() => path.with_extension("rs"),
            _ => path.join("mod.rs"),
        };
        std::fs::read_to_string(&file).map_err(|e| format!("{}: {e}", file.display()))
    };
    let table = read(&[])
        .and_then(|lib| table::generate(&lib, &read))
        .unwrap_or_else(|e| panic!("engine command table: {e}"));
    let out = PathBuf::from(std::env::var_os("OUT_DIR").expect("OUT_DIR"));
    std::fs::write(out.join("table.rs"), table.code).expect("write table.rs");
    tauri_build::build();
}
