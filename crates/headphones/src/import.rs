//! OPRA's `database_v1.jsonl` → the trimmed `opra.tsv` the crate bundles (spec 018). Run by
//! `scripts/update-opra.ps1` through the `build_opra` example; the app never calls it.
//!
//! The source is downloaded, so it is untrusted: it is only parsed, every string loses its
//! control characters and every number is checked.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt::Write as _;

use serde_json::Value;

/// The limits of the app's equalizer (`EqBand::sane`); a profile outside them is not kept.
const HZ: (f32, f32) = (5.0, 22_000.0);
const GAIN_DB: (f32, f32) = (-24.0, 24.0);
const Q: (f32, f32) = (0.1, 20.0);
/// The most bands a correction can have.
const MAX_BANDS: usize = 20;

/// What was kept, and what was left out and why.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Report {
    pub models: u32,
    pub profiles: u32,
    /// Profiles with a low-pass band, which the equalizer has not.
    pub low_pass: u32,
    /// Profiles with an unknown band type, a number missing or out of range, too many bands,
    /// no bands left or no author.
    pub unusable: u32,
    /// Profiles with the same bands as another of the model.
    pub duplicates: u32,
    /// Profiles whose product is not in the database.
    pub no_product: u32,
    /// Products whose vendor is not in the database.
    pub no_vendor: u32,
    /// Bands of 0 dB, dropped from profiles that were kept.
    pub zero_bands: u32,
}

/// (kind, hz, gain, q)
type Band = (u8, f32, f32, f32);

struct Row {
    slug: String,
    author: String,
    details: String,
    link: Option<String>,
    bands: Vec<Band>,
}

enum Refused {
    LowPass,
    Unusable,
}

/// `s` with tabs, line breaks and other control characters as spaces.
fn clean(s: &str) -> String {
    let spaced: String = s
        .chars()
        .map(|c| {
            if c.is_control() || c == '\u{2028}' || c == '\u{2029}' {
                ' '
            } else {
                c
            }
        })
        .collect();
    spaced.trim().to_owned()
}

fn text(data: &Value, key: &str) -> String {
    clean(data[key].as_str().unwrap_or_default())
}

/// The bands of an `eq` record without those of 0 dB, and how many those were.
fn bands(data: &Value) -> Result<(Vec<Band>, u32), Refused> {
    let list = data["parameters"]["bands"]
        .as_array()
        .ok_or(Refused::Unusable)?;
    if list.iter().any(|b| b["type"] == "low_pass") {
        return Err(Refused::LowPass);
    }
    let mut out = Vec::with_capacity(list.len());
    let mut zero = 0;
    for b in list {
        let kind = match b["type"].as_str() {
            Some("peak_dip") => 0,
            Some("low_shelf") => 1,
            Some("high_shelf") => 2,
            _ => return Err(Refused::Unusable),
        };
        let number = |key: &str, (low, high): (f32, f32)| {
            b[key]
                .as_f64()
                .map(|v| v as f32)
                .filter(|v| (low..=high).contains(v))
                .ok_or(Refused::Unusable)
        };
        let gain = number("gain_db", GAIN_DB)?;
        if gain == 0.0 {
            zero += 1;
            continue;
        }
        out.push((kind, number("frequency", HZ)?, gain, number("q", Q)?));
    }
    if out.is_empty() || out.len() > MAX_BANDS {
        return Err(Refused::Unusable);
    }
    Ok((out, zero))
}

fn json_string(s: &str) -> String {
    Value::from(s).to_string()
}

fn profiles_json(rows: &[Row]) -> String {
    let mut out = String::from("[");
    for (i, r) in rows.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        let link = r.link.as_deref().map_or("null".to_owned(), json_string);
        let _ = write!(
            out,
            "[{},{},{},{link},[",
            json_string(&r.slug),
            json_string(&r.author),
            json_string(&r.details)
        );
        for (j, (kind, hz, gain, q)) in r.bands.iter().enumerate() {
            let comma = if j > 0 { "," } else { "" };
            // `f32`'s own text is short (105, not 105.0) and valid JSON.
            let _ = write!(out, "{comma}[{kind},{hz},{gain},{q}]");
        }
        out.push_str("]]");
    }
    out.push(']');
    out
}

/// The text of `opra.tsv` for `source`. `date` and `sha256` go into the header as they are.
/// A line that is not JSON fails the whole build: a cut-off download must not pass.
pub fn build(source: &str, date: &str, sha256: &str) -> Result<(String, Report), String> {
    let mut vendors = HashMap::new();
    let mut products = HashMap::new();
    let mut eqs = Vec::new();
    for (number, line) in source.lines().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        let mut record: Value = serde_json::from_str(line)
            .map_err(|e| format!("line {}: not JSON: {e}", number + 1))?;
        let id = record["id"].as_str().unwrap_or_default().to_owned();
        let data = record["data"].take();
        match record["type"].as_str() {
            Some("vendor") => {
                vendors.insert(id, text(&data, "name"));
            }
            Some("product") => {
                products.insert(id, data);
            }
            Some("eq") => eqs.push((id, data)),
            _ => {}
        }
    }

    let mut report = Report::default();
    // By product id, so the output is sorted by it.
    let mut models: BTreeMap<String, (String, String, String, Vec<Row>)> = BTreeMap::new();
    let mut orphans = HashSet::new();
    for (id, data) in eqs {
        let product_id = data["product_id"].as_str().unwrap_or_default();
        let Some(product) = products.get(product_id) else {
            report.no_product += 1;
            continue;
        };
        let vendor_id = product["vendor_id"].as_str().unwrap_or_default();
        let (vendor, name) = (vendors.get(vendor_id), text(product, "name"));
        let Some(vendor) = vendor.filter(|v| !v.is_empty()) else {
            orphans.insert(product_id.to_owned());
            continue;
        };
        let author = text(&data, "author");
        let (bands, zero) = match bands(&data) {
            Ok(b) if !author.is_empty() && !name.is_empty() => b,
            Err(Refused::LowPass) => {
                report.low_pass += 1;
                continue;
            }
            _ => {
                report.unusable += 1;
                continue;
            }
        };
        report.zero_bands += zero;
        let link = Some(text(&data, "link")).filter(|l| l.starts_with("https://"));
        let slug = clean(id.rsplit("::").next().unwrap_or(&id));
        models
            .entry(clean(product_id))
            .or_insert_with(|| (vendor.clone(), name, text(product, "subtype"), Vec::new()))
            .3
            .push(Row {
                slug,
                author,
                details: text(&data, "details"),
                link,
                bands,
            });
    }
    report.no_vendor = orphans.len() as u32;

    let mut lines = String::new();
    for (id, (vendor, name, form, mut rows)) in models {
        // In the order they are offered, so of two equal ones the better placed stays.
        rows.sort_by_cached_key(|r| crate::order(&r.author, &r.details, &r.slug));
        let mut seen = HashSet::new();
        let before = rows.len();
        rows.retain(|r| {
            let mut key: Vec<[u32; 4]> = r
                .bands
                .iter()
                .map(|b| [u32::from(b.0), b.1.to_bits(), b.2.to_bits(), b.3.to_bits()])
                .collect();
            key.sort_unstable();
            seen.insert(key)
        });
        report.duplicates += (before - rows.len()) as u32;
        report.models += 1;
        report.profiles += rows.len() as u32;
        let _ = writeln!(
            lines,
            "{id}\t{vendor}\t{name}\t{form}\t{}",
            profiles_json(&rows)
        );
    }
    if report.profiles == 0 {
        return Err("no profiles in the source".into());
    }
    let out = format!(
        "# {}, {}, {} models, {} profiles\n{lines}",
        clean(date),
        clean(sha256),
        report.models,
        report.profiles
    );
    Ok((out, report))
}
