//! Headphone correction profiles from a bundled OPRA snapshot (spec 018).
//!
//! Contract stubs: the database is empty until the snapshot is added.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Model {
    pub id: String,
    pub vendor: String,
    pub name: String,
    pub form: String,
    /// How many profiles the model has.
    pub profiles: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Profile {
    pub id: String,
    pub author: String,
    pub details: String,
    pub link: Option<String>,
    pub bands: Vec<RawBand>,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct RawBand {
    /// 0 peak, 1 low shelf, 2 high shelf.
    pub kind: u8,
    pub hz: f32,
    pub gain_db: f32,
    pub q: f32,
}

/// What the bundled snapshot holds.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Snapshot {
    pub date: String,
    pub models: u32,
    pub profiles: u32,
}

/// At most `limit` models matching `query`, best first.
pub fn search(_query: &str, _limit: usize) -> Vec<Model> {
    Vec::new()
}

/// The profiles of one model; `None` for an unknown id.
pub fn profiles(_model_id: &str) -> Option<Vec<Profile>> {
    None
}

pub fn snapshot() -> Snapshot {
    Snapshot::default()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Holds for the empty stub and for the real snapshot alike.
    #[test]
    fn an_unknown_model_has_no_profiles_and_a_zero_limit_finds_nothing() {
        assert_eq!(profiles("no such model"), None);
        assert_eq!(search("hd 600", 0), Vec::new());
    }
}
