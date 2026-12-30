//! The engine's log: it has no console and the island does not read its output, so without a
//! file a user's trouble leaves no trace. `engine.log` in Mixtape's data folder, the last one
//! kept as `engine.old.log` once it has grown over [`MAX_BYTES`].

use std::fs::{File, OpenOptions};
use std::io;
use std::path::Path;
use std::sync::Mutex;

const NAME: &str = "engine.log";
const OLD: &str = "engine.old.log";
const MAX_BYTES: u64 = 1024 * 1024;

fn open(dir: &Path, max: u64) -> io::Result<File> {
    let path = dir.join(NAME);
    if std::fs::metadata(&path).is_ok_and(|m| m.len() > max) {
        // A log that cannot be moved is written on.
        let _ = std::fs::rename(&path, dir.join(OLD));
    }
    OpenOptions::new().create(true).append(true).open(path)
}

/// Starts the log. Without a file the engine works silently, as before.
pub fn start() {
    // Only the folder: the library's own ones come with the session.
    let Ok(root) = mixtape_library::DataPaths::default_root() else {
        return;
    };
    let _ = std::fs::create_dir_all(&root);
    let Ok(file) = open(&root, MAX_BYTES) else {
        return;
    };
    let filter = tracing_subscriber::EnvFilter::new("warn,mixtape=info");
    let _ = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_ansi(false)
        .with_writer(Mutex::new(file))
        .try_init();
    std::panic::set_hook(Box::new(|info| tracing::error!("engine: {info}")));
    tracing::info!(version = env!("CARGO_PKG_VERSION"), "engine: started");
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn a_log_goes_on_until_it_is_large_and_the_last_one_is_kept() {
        let dir = tempfile::tempdir().unwrap();
        let read = |name: &str| std::fs::read_to_string(dir.path().join(name)).ok();
        open(dir.path(), 4).unwrap().write_all(b"abcd").unwrap();
        open(dir.path(), 4).unwrap().write_all(b"e").unwrap();
        assert_eq!((read(NAME), read(OLD)), (Some("abcde".into()), None));
        open(dir.path(), 4).unwrap().write_all(b"new").unwrap();
        assert_eq!(read(NAME).as_deref(), Some("new"));
        assert_eq!(read(OLD).as_deref(), Some("abcde"));
    }

    #[test]
    fn no_folder_is_an_error_and_not_a_panic() {
        assert!(open(Path::new("Z:/no/such/folder"), 4).is_err());
    }
}
