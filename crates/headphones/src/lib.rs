//! Headphone correction profiles from a bundled OPRA snapshot (spec 018).
//!
//! The data (`data/opra.tsv`, CC BY-SA 4.0, see `data/README.md`) is one model per line:
//! `id ⇥ vendor ⇥ name ⇥ form ⇥ [[slug, author, details, link|null, [[kind, hz, gain, q], …]], …]`
//! after a header line. Profiles are only read from their JSON for the models asked about.

#[doc(hidden)]
pub mod import;

use std::collections::HashMap;
use std::sync::LazyLock;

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

static DATA: &str = include_str!("../data/opra.tsv");
static DB: LazyLock<Db> = LazyLock::new(|| Db::new(DATA));

/// At most `limit` models matching `query`, best first.
pub fn search(query: &str, limit: usize) -> Vec<Model> {
    DB.search(query, limit)
}

/// The profiles of one model; `None` for an unknown id.
pub fn profiles(model_id: &str) -> Option<Vec<Profile>> {
    DB.profiles(model_id)
}

pub fn snapshot() -> Snapshot {
    DB.snapshot.clone()
}

/// One line of the data, with what search needs worked out once.
struct Entry<'a> {
    id: &'a str,
    vendor: &'a str,
    /// Without the vendor's own name in front.
    name: &'a str,
    form: &'a str,
    profiles: &'a str,
    /// «vendor name» as lower-case words with single spaces.
    spaced: String,
    /// The same without the spaces, so «hd600» finds «HD 600».
    compact: String,
    /// Where each word starts in `compact`.
    starts: Vec<usize>,
    /// Where the name's words begin in `compact`.
    name_at: usize,
}

struct Db<'a> {
    snapshot: Snapshot,
    entries: Vec<Entry<'a>>,
    by_id: HashMap<&'a str, usize>,
}

/// The lower-case words of `text`: anything not a letter or a digit separates them.
fn words(text: &str) -> Vec<String> {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_lowercase)
        .collect()
}

/// `name` without `vendor` in front of it, unless nothing would be left.
fn without_vendor<'a>(name: &'a str, vendor: &str) -> &'a str {
    let rest = name
        .get(..vendor.len())
        .filter(|head| head.eq_ignore_ascii_case(vendor))
        .and_then(|_| name[vendor.len()..].strip_prefix(' '))
        .map(str::trim_start);
    match rest {
        Some(rest) if !rest.is_empty() => rest,
        _ => name,
    }
}

/// «# date, sha256, N models, M profiles»; zeros for anything that is not that.
fn header(line: &str) -> Snapshot {
    let mut parts = line.strip_prefix("# ").unwrap_or_default().split(", ");
    let date = parts.next().unwrap_or_default().to_owned();
    let mut count = || {
        parts
            .find_map(|p| p.split_once(' ')?.0.parse().ok())
            .unwrap_or(0)
    };
    let models = count();
    let profiles = count();
    Snapshot {
        date,
        models,
        profiles,
    }
}

/// The profiles of one line, in the order they are offered, with equal labels numbered;
/// `None` when the line is damaged.
fn parse_profiles(json: &str) -> Option<Vec<Profile>> {
    type Row = (
        String,
        String,
        String,
        Option<String>,
        Vec<(u8, f32, f32, f32)>,
    );
    let rows: Vec<Row> = serde_json::from_str(json).ok()?;
    let mut list: Vec<Profile> = rows
        .into_iter()
        .map(|(id, author, details, link, bands)| Profile {
            id,
            author,
            details,
            link,
            bands: bands
                .into_iter()
                .map(|(kind, hz, gain_db, q)| RawBand {
                    kind,
                    hz,
                    gain_db,
                    q,
                })
                .collect(),
        })
        .collect();
    list.sort_by_cached_key(|p| order(&p.author, &p.details, &p.id));
    let mut seen: HashMap<(String, String), u32> = HashMap::new();
    for p in &mut list {
        let n = seen
            .entry((p.author.clone(), p.details.clone()))
            .or_insert(0);
        *n += 1;
        if *n > 1 {
            p.details = format!("{} ({n})", p.details);
        }
    }
    Some(list)
}

/// Where a profile stands among those of its model: oratory1990's own first, then what was
/// measured by oratory1990, crinacle and Rtings, then the rest by author and details.
fn order(author: &str, details: &str, id: &str) -> (u8, String, String, String) {
    let (author, details) = (author.to_lowercase(), details.to_lowercase());
    let rank = if author == "oratory1990" {
        0
    } else if details.starts_with("measured by oratory1990") {
        1
    } else if details.starts_with("measured by crinacle") {
        2
    } else if details.starts_with("measured by rtings") || author.starts_with("rtings") {
        3
    } else {
        4
    };
    (rank, author, details, id.to_owned())
}

impl<'a> Db<'a> {
    /// Damaged lines are left out.
    fn new(data: &'a str) -> Self {
        let snapshot = header(data.lines().next().unwrap_or_default());
        let entries: Vec<Entry<'a>> = data
            .lines()
            .filter(|l| !l.starts_with('#'))
            .filter_map(Entry::new)
            .collect();
        let by_id = entries.iter().enumerate().map(|(i, e)| (e.id, i)).collect();
        Self {
            snapshot,
            entries,
            by_id,
        }
    }

    fn profiles(&self, model_id: &str) -> Option<Vec<Profile>> {
        parse_profiles(self.entries[*self.by_id.get(model_id)?].profiles)
    }

    fn search(&self, query: &str, limit: usize) -> Vec<Model> {
        let words = words(query);
        if words.is_empty() {
            return Vec::new();
        }
        let joined = words.concat();
        let mut found: Vec<(u8, usize, &Entry)> = self
            .entries
            .iter()
            .filter(|e| words.iter().all(|w| e.holds(w)))
            .map(|e| (e.rank(&joined), e.name.chars().count(), e))
            .collect();
        found.sort_by(|a, b| (a.0, a.1, &a.2.spaced, a.2.id).cmp(&(b.0, b.1, &b.2.spaced, b.2.id)));
        found
            .into_iter()
            .filter_map(|(_, _, e)| {
                Some(Model {
                    id: e.id.to_owned(),
                    vendor: e.vendor.to_owned(),
                    name: e.name.to_owned(),
                    form: e.form.to_owned(),
                    profiles: parse_profiles(e.profiles)?.len() as u32,
                })
            })
            .take(limit)
            .collect()
    }
}

impl<'a> Entry<'a> {
    fn new(line: &'a str) -> Option<Self> {
        let mut fields = line.splitn(5, '\t');
        let (id, vendor, name, form, profiles) = (
            fields.next()?,
            fields.next()?,
            fields.next()?,
            fields.next()?,
            fields.next()?,
        );
        let name = without_vendor(name, vendor);
        // One pass without a string per word: this runs for every line before the first answer.
        let mut spaced = String::with_capacity(vendor.len() + name.len() + 1);
        let mut compact = String::with_capacity(vendor.len() + name.len());
        let mut starts = Vec::with_capacity(8);
        let mut name_at = 0;
        for text in [vendor, name] {
            name_at = compact.len();
            for word in text.split(|c: char| !c.is_alphanumeric()) {
                if word.is_empty() {
                    continue;
                }
                if !spaced.is_empty() {
                    spaced.push(' ');
                }
                let at = compact.len();
                starts.push(at);
                if word.is_ascii() {
                    compact.extend(word.chars().map(|c| c.to_ascii_lowercase()));
                } else {
                    compact.push_str(&word.to_lowercase());
                }
                spaced.push_str(&compact[at..]);
            }
        }
        Some(Self {
            id,
            vendor,
            name,
            form,
            profiles,
            spaced,
            compact,
            starts,
            name_at,
        })
    }

    /// Whether «vendor name» has `word` in it, or has it from the start of a word on once the
    /// spaces are gone.
    fn holds(&self, word: &str) -> bool {
        self.spaced.contains(word)
            || self
                .starts
                .iter()
                .any(|&i| self.compact[i..].starts_with(word))
    }

    /// 0 when the name (or «vendor name») starts with the query, 1 when one of its words does.
    fn rank(&self, joined: &str) -> u8 {
        if self.compact[self.name_at..].starts_with(joined) || self.compact.starts_with(joined) {
            0
        } else if self
            .starts
            .iter()
            .any(|&i| self.compact[i..].starts_with(joined))
        {
            1
        } else {
            2
        }
    }
}

#[cfg(test)]
mod tests;
