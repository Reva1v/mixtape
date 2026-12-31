use std::path::Path;

/// Every command of the plugin (`generate_handler!` in `src/lib.rs`). Each gets an
/// `allow-<command>` permission, granted to an app's windows as `mixtape:allow-<command>`
/// in its capabilities; a command missing here or there is "not allowed" in the interface.
const COMMANDS: &[&str] = &[
    "host_caps",
    "library_view",
    "library_rows",
    "library_search",
    "track_get",
    "album_get",
    "artist_get",
    "playlist_get",
    "playlist_edit",
    "catalog_search",
    "catalog_more",
    "catalog_suggest",
    "artist_catalog",
    "artist_songs",
    "catalog_download",
    "track_set_audio_version",
    "audio_versions",
    "library_remove",
    "library_restore",
    "track_set_liked",
    "track_download",
    "mix_start",
    "mix_start_seeds",
    "recognize_start",
    "recognize_cancel",
    "recognize_level",
    "recognize_settings",
    "mix_select_chip",
    "mix_continue_local",
    "home_get",
    "home_shelves",
    "mix_start_playlist",
    "player_subscribe",
    "play",
    "player_toggle",
    "player_next",
    "player_prev",
    "player_seek",
    "player_set_volume",
    "player_set_repeat",
    "player_set_shuffle",
    "player_sleep_set",
    "player_sleep_cancel",
    "queue_get",
    "queue_add",
    "queue_remove",
    "queue_move",
    "queue_clear",
    "queue_jump",
    "lyrics_get",
    "stats_get",
    "peer_status",
    "peer_pair_start",
    "peer_pair_cancel",
    "peer_unpair",
    "peer_firewall_add",
    "carry_status",
    "carry_send",
    "carry_hint",
    "carry_accept_hint",
    "carry_dismiss_hint",
    // With the feature `rooms` only.
    "room_status",
    "room_open",
    "room_check",
    "room_join",
    "room_leave",
    "room_admit",
    "room_remove",
    "room_rights",
    "room_qr",
    "recent_searches",
    "recent_add",
    "recent_remove",
    "recent_clear",
    "recent_import",
    "dev_import_folder",
    "prefs_get",
    "prefs_set",
    "stream_links_status",
    "storage_get",
    "storage_set_cache_limit",
    "storage_set_autosave",
    "cache_clear",
    "net_status",
    "open_data_dir",
    "link_parse",
    "link_track",
    "link_share_url",
    "extension_open_folder",
    "integrations_status",
    "lastfm_connect",
    "lastfm_confirm",
    "lastfm_disconnect",
    "account_status",
    "account_connect_cookies",
    "account_connect_webview",
    "account_connect_browser",
    "account_connect_cancel",
    "account_disconnect",
    "sync_preview",
    "sync_start",
    "import_url",
    "spotify_import",
    "spotify_cancel",
    "spotify_download",
    "downloads_pause",
    "downloads_resume",
    "download_retry",
    "downloads_failed",
    "downloads_subscribe",
    "discover_status",
    "discover_start",
    "discover_play",
    "discover_replay",
    "discover_full",
    "discover_judge",
    "discover_undo",
    "discover_end",
    "discover_close",
    "discover_play_finds",
    "discover_mix_finds",
    "eq_get",
    "eq_apply",
    "eq_save",
    "eq_compare",
    "eq_spectrum",
    "eq_spectrum_stop",
    "eq_text_parse",
    "eq_text_format",
    "eq_credit_open",
    "headphones_search",
    "headphones_profiles",
    "track_related",
    "open_url",
];

fn main() {
    secrets();
    tauri_plugin::Builder::new(COMMANDS).build();
}

/// Last.fm, Discord and Google keys are not in the repository. They come from the environment at
/// compile time (`MIXTAPE_LASTFM_KEY`, `MIXTAPE_LASTFM_SECRET`, `MIXTAPE_DISCORD_APP_ID`)
/// or, when those are unset, from the gitignored `.secrets/lastfm.json`
/// (`{"key": "...", "secret": "..."}`) and `.secrets/discord.json` (`{"appId": "..."}`).
/// Google's (`MIXTAPE_GOOGLE_ID`, `MIXTAPE_GOOGLE_SECRET`) are read from `.secrets/google-desktop.json`,
/// the client file Google Cloud offers. Without them the features are hidden.
fn secrets() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.secrets");
    from_file(
        &dir.join("lastfm.json"),
        &[
            ("/key", "MIXTAPE_LASTFM_KEY"),
            ("/secret", "MIXTAPE_LASTFM_SECRET"),
        ],
    );
    from_file(
        &dir.join("discord.json"),
        &[("/appId", "MIXTAPE_DISCORD_APP_ID")],
    );
    // As Google Cloud gives it, for the sign-in through the browser.
    from_file(
        &dir.join("google-desktop.json"),
        &[
            ("/installed/client_id", "MIXTAPE_GOOGLE_ID"),
            ("/installed/client_secret", "MIXTAPE_GOOGLE_SECRET"),
        ],
    );
    // Watch only what exists: a missing path would rerun this script on every build.
    // The folder's listing changes when a file appears in it; without the folder, the
    // workspace root's does when it is created.
    let watch = [
        dir.join("lastfm.json"),
        dir.join("discord.json"),
        dir.join("google-desktop.json"),
        dir.clone(),
    ];
    let existing: Vec<_> = watch.iter().filter(|p| p.exists()).collect();
    if existing.is_empty() {
        println!(
            "cargo:rerun-if-changed={}",
            dir.parent().unwrap_or(&dir).display()
        );
    }
    for p in existing {
        println!("cargo:rerun-if-changed={}", p.display());
    }
}

/// `fields`: a JSON pointer in the file and the variable it becomes.
fn from_file(path: &Path, fields: &[(&str, &str)]) {
    for (_, var) in fields {
        println!("cargo:rerun-if-env-changed={var}");
    }
    let Ok(text) = std::fs::read_to_string(path) else {
        return;
    };
    let Ok(json) = serde_json::from_str::<serde_json::Value>(&text) else {
        println!("cargo:warning={} is not valid JSON", path.display());
        return;
    };
    for (field, var) in fields {
        if std::env::var_os(var).is_some() {
            continue;
        }
        if let Some(v) = json
            .pointer(field)
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|v| !v.is_empty())
        {
            println!("cargo:rustc-env={var}={v}");
        }
    }
}
