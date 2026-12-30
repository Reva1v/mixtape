//! `--probe` of the built engine, laid out in a folder of its own as the package is.

#![cfg(windows)]

use std::path::Path;
use std::process::{Command, Output, Stdio};

/// A package folder with the engine and every file but `without`; then `--probe` in it.
fn probe(without: &str) -> (Output, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let engine = dir.path().join("mixtape-engine.exe");
    std::fs::copy(env!("CARGO_BIN_EXE_mixtape-engine"), &engine).unwrap();
    for file in ["ui/index.html", "yt-dlp.exe", "deno.exe"] {
        if file != without {
            let path = dir.path().join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, "stub").unwrap();
        }
    }
    let out = Command::new(&engine)
        .arg("--probe")
        .env("MIXTAPE_DATA_DIR", dir.path().join("data"))
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(!Path::new(&dir.path().join("data")).exists());
    (out, dir)
}

#[test]
fn a_whole_package_says_its_version_and_protocol() {
    let (out, _dir) = probe("");
    assert_eq!(out.status.code(), Some(0));
    let line = String::from_utf8(out.stdout).unwrap();
    assert_eq!(
        line.trim_end(),
        format!(
            r#"{{"version":"{}","protocol":{{"min":1,"max":1}}}}"#,
            env!("CARGO_PKG_VERSION")
        )
    );
}

#[test]
fn a_missing_file_fails_the_probe() {
    for file in ["deno.exe", "yt-dlp.exe", "ui/index.html"] {
        let (out, _dir) = probe(file);
        assert_eq!(out.status.code(), Some(1), "{file}");
        assert!(out.stdout.is_empty());
        assert!(String::from_utf8_lossy(&out.stderr).contains(file));
    }
}
