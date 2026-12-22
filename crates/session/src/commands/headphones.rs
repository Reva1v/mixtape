//! The headphone picker's commands (spec 018): search and profiles of the bundled database.
//!
//! Contract stubs: nothing is found yet.

use super::CmdResult;
use mixtape_audio::EqBand;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct HeadphoneModel {
    pub id: String,
    pub vendor: String,
    pub name: String,
    pub form: String,
    /// How many profiles the model has.
    pub profiles: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct HeadphoneProfile {
    pub id: String,
    pub author: String,
    pub details: String,
    pub link: Option<String>,
    pub bands: Vec<EqBand>,
}

/// At most 50.
#[tauri::command]
pub async fn headphones_search(query: String) -> CmdResult<Vec<HeadphoneModel>> {
    let _ = query;
    Ok(Vec::new())
}

#[tauri::command]
pub async fn headphones_profiles(model_id: String) -> CmdResult<Vec<HeadphoneProfile>> {
    let _ = model_id;
    Ok(Vec::new())
}
