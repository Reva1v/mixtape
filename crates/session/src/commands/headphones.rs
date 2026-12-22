//! The headphone picker's commands (spec 018): search and profiles of the bundled database.

use super::{CmdResult, blocking};
use mixtape_audio::{BandKind, EqBand};
use mixtape_headphones::{Model, Profile, RawBand};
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

/// Models per search.
const LIMIT: usize = 50;

impl From<Model> for HeadphoneModel {
    fn from(m: Model) -> Self {
        Self { id: m.id, vendor: m.vendor, name: m.name, form: m.form, profiles: m.profiles }
    }
}

/// `None` for a kind or a number the equalizer has no use for.
fn band(raw: &RawBand) -> Option<EqBand> {
    let kind = match raw.kind {
        0 => BandKind::Peak,
        1 => BandKind::LowShelf,
        2 => BandKind::HighShelf,
        _ => return None,
    };
    EqBand { kind, hz: raw.hz, gain_db: raw.gain_db, q: raw.q, on: true }.sane()
}

impl From<Profile> for HeadphoneProfile {
    fn from(p: Profile) -> Self {
        Self {
            bands: p.bands.iter().filter_map(band).collect(),
            id: p.id,
            author: p.author,
            details: p.details,
            link: p.link,
        }
    }
}

fn search(query: &str) -> Vec<HeadphoneModel> {
    mixtape_headphones::search(query, LIMIT).into_iter().map(Into::into).collect()
}

/// Empty for a model the database does not have.
fn profiles(model_id: &str) -> Vec<HeadphoneProfile> {
    mixtape_headphones::profiles(model_id).unwrap_or_default().into_iter().map(Into::into).collect()
}

/// At most 50.
#[tauri::command]
pub async fn headphones_search(query: String) -> CmdResult<Vec<HeadphoneModel>> {
    blocking(move || Ok(search(&query))).await
}

#[tauri::command]
pub async fn headphones_profiles(model_id: String) -> CmdResult<Vec<HeadphoneProfile>> {
    blocking(move || Ok(profiles(&model_id))).await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn raw(kind: u8, hz: f32) -> RawBand {
        RawBand { kind, hz, gain_db: -2.5, q: 0.7 }
    }

    #[test]
    fn a_profile_becomes_bands_the_equalizer_takes() {
        let p = Profile {
            id: "i".into(),
            author: "a".into(),
            details: "d".into(),
            link: Some("https://example.invalid".into()),
            bands: vec![raw(0, 100.0), raw(1, 105.0), raw(2, 10_000.0), raw(3, 50.0), raw(0, f32::NAN), raw(0, 1.0)],
        };
        let got = HeadphoneProfile::from(p);
        let band = |kind, hz| EqBand { kind, hz, gain_db: -2.5, q: 0.7, on: true };
        assert_eq!(
            got.bands,
            [
                band(BandKind::Peak, 100.0),
                band(BandKind::LowShelf, 105.0),
                band(BandKind::HighShelf, 10_000.0),
                band(BandKind::Peak, 5.0),
            ]
        );
        assert_eq!(
            (got.id.as_str(), got.author.as_str(), got.details.as_str(), got.link.as_deref()),
            ("i", "a", "d", Some("https://example.invalid"))
        );
    }

    #[test]
    fn search_answers_from_the_bundled_database_with_at_most_50() {
        assert_eq!(search("a").len(), 50);
        assert!(search("").is_empty());
        let found = search("HD 600");
        let first = found.first().expect("HD 600 is in the database");
        let got = profiles(&first.id);
        assert_eq!(got.len(), first.profiles as usize);
        assert!(got.iter().all(|p| !p.bands.is_empty() && !p.author.is_empty()));
        let source = mixtape_headphones::search("HD 600", 1).remove(0);
        assert_eq!(
            (&first.id, &first.vendor, &first.name, &first.form),
            (&source.id, &source.vendor, &source.name, &source.form)
        );
    }

    #[test]
    fn an_unknown_model_has_no_profiles() {
        assert!(profiles("no such model").is_empty());
    }
}
