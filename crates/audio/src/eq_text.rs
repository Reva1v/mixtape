//! The plain-text parametric format of AutoEq / squig.link (spec 018, P3).
//!
//! Contract stubs: nothing is read or written until the format is filled in.

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::eq::EqBand;

/// What [`parse`] understood.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct Parsed {
    pub bands: Vec<EqBand>,
    /// Numbers of the lines that were not understood, from 1.
    pub skipped: Vec<u32>,
}

pub fn parse(_text: &str) -> Parsed {
    Parsed::default()
}

pub fn format(_bands: &[EqBand], _headroom_db: f64) -> String {
    String::new()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::eq::BandKind;

    #[test]
    fn parsed_has_the_json_the_interface_reads() {
        let p = Parsed {
            bands: vec![EqBand { kind: BandKind::Peak, hz: 1_000.0, gain_db: 3.0, q: 1.0, on: true }],
            skipped: vec![3],
        };
        let json = r#"{"bands":[{"kind":"peak","hz":1000.0,"gainDb":3.0,"q":1.0,"on":true}],"skipped":[3]}"#;
        assert_eq!(serde_json::to_string(&p).unwrap(), json);
        assert_eq!(serde_json::from_str::<Parsed>(json).unwrap(), p);
    }
}
