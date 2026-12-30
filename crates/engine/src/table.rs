//! The command table, written by `build.rs` from the session's `generate_handler!`.

use crate::calls::{Sink, arg, channel, json, on_main, result, value};
use mixtape_session::{HostRef, Session};
use serde_json::Value;
use std::sync::Arc;
use tauri::{AppHandle, Manager};

include!(concat!(env!("OUT_DIR"), "/table.rs"));
