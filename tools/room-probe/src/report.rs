//! The log of a run (JSON lines) and the answers it gives to questions A and B of the spike.

use serde::{Deserialize, Serialize};

/// One try of a guest to join. Holds no address, name or device.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Try {
    /// What was tried: a word the person types, such as `home-phone`.
    pub pair: String,
    /// Unix seconds, to see the time of day.
    pub at: u64,
    pub portmap: bool,
    pub relay_only: bool,
    /// From starting the endpoint to the host's answer.
    pub connect_ms: Option<u64>,
    /// From the host's answer to the first direct path.
    pub direct_ms: Option<u64>,
    /// Smallest and median round trip of our own messages, by path.
    pub relay_rtt: Option<Rtt>,
    pub direct_rtt: Option<Rtt>,
    pub lost_pings: u32,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Rtt {
    pub min_ms: f64,
    pub median_ms: f64,
    pub count: usize,
}

impl Rtt {
    pub fn of(mut ms: Vec<f64>) -> Option<Self> {
        ms.retain(|v| v.is_finite());
        ms.sort_by(f64::total_cmp);
        Some(Self {
            min_ms: *ms.first()?,
            median_ms: median(&ms)?,
            count: ms.len(),
        })
    }
}

fn median(sorted: &[f64]) -> Option<f64> {
    let hi = *sorted.get(sorted.len() / 2)?;
    if sorted.len() % 2 == 1 {
        return Some(hi);
    }
    Some((sorted[sorted.len() / 2 - 1] + hi) / 2.0)
}

/// A try counts when the host answered within this time (design.md, section 8, A).
pub const IN_TIME_MS: u64 = 10_000;

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum Verdict {
    Pass,
    Between,
    Stop,
    /// Fewer than 20 tries: no verdict.
    TooFew,
}

/// A: 19 of 20 passes, under 16 of 20 stops; the same shares for more tries.
pub fn verdict(in_time: usize, tries: usize) -> Verdict {
    if tries < 20 {
        Verdict::TooFew
    } else if in_time * 20 >= tries * 19 {
        Verdict::Pass
    } else if in_time * 20 < tries * 16 {
        Verdict::Stop
    } else {
        Verdict::Between
    }
}

/// Lines that are not a try are skipped and counted: a log may have been cut by a crash.
pub fn read(log: &str) -> (Vec<Try>, usize) {
    let mut bad = 0;
    let tries = log
        .lines()
        .filter(|l| !l.trim().is_empty())
        .filter_map(|l| serde_json::from_str(l).inspect_err(|_| bad += 1).ok())
        .collect();
    (tries, bad)
}

pub fn summary(tries: &[Try]) -> String {
    let mut groups: Vec<(String, bool, bool)> = Vec::new();
    for t in tries {
        let g = (t.pair.clone(), t.portmap, t.relay_only);
        if !groups.contains(&g) {
            groups.push(g);
        }
    }
    let mut out = String::new();
    for (pair, portmap, relay_only) in groups {
        let of: Vec<&Try> = tries
            .iter()
            .filter(|t| t.pair == pair && t.portmap == portmap && t.relay_only == relay_only)
            .collect();
        let connected = of.iter().filter(|t| t.connect_ms.is_some()).count();
        let in_time = of
            .iter()
            .filter(|t| t.connect_ms.is_some_and(|ms| ms <= IN_TIME_MS))
            .count();
        let direct = of.iter().filter(|t| t.direct_ms.is_some()).count();
        let mid = |f: &dyn Fn(&Try) -> Option<f64>| {
            Rtt::of(of.iter().filter_map(|t| f(t)).collect())
                .map_or("-".into(), |r| format!("{:.0} ms", r.median_ms))
        };
        let mode = match (portmap, relay_only) {
            (_, true) => " (relay only)",
            (true, _) => " (portmap)",
            _ => "",
        };
        out += &format!(
            "{pair}{mode}: tries {}, in 10 s {in_time}, later {}, direct {direct}, A = {:?}\n  \
             connect {}, to direct {}, round trip relay {}, direct {}\n",
            of.len(),
            connected - in_time,
            verdict(in_time, of.len()),
            mid(&|t| t.connect_ms.map(|v| v as f64)),
            mid(&|t| t.direct_ms.map(|v| v as f64)),
            mid(&|t| t.relay_rtt.map(|r| r.median_ms)),
            mid(&|t| t.direct_rtt.map(|r| r.median_ms)),
        );
    }
    if out.is_empty() {
        out = "no tries in the log\n".into();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ok(connect_ms: u64, direct: bool) -> Try {
        Try {
            pair: "p".into(),
            at: 0,
            portmap: false,
            relay_only: false,
            connect_ms: Some(connect_ms),
            direct_ms: direct.then_some(500),
            relay_rtt: None,
            direct_rtt: None,
            lost_pings: 0,
            error: None,
        }
    }

    #[test]
    fn verdict_borders() {
        assert_eq!(verdict(19, 19), Verdict::TooFew);
        assert_eq!(verdict(19, 20), Verdict::Pass);
        assert_eq!(verdict(18, 20), Verdict::Between);
        assert_eq!(verdict(16, 20), Verdict::Between);
        assert_eq!(verdict(15, 20), Verdict::Stop);
        assert_eq!(verdict(38, 40), Verdict::Pass);
        assert_eq!(verdict(37, 40), Verdict::Between);
        assert_eq!(verdict(0, 0), Verdict::TooFew);
    }

    #[test]
    fn rtt_median_and_empty() {
        assert_eq!(Rtt::of(vec![]), None);
        assert_eq!(Rtt::of(vec![f64::NAN]), None);
        let r = Rtt::of(vec![30.0, 10.0, 20.0]).unwrap();
        assert_eq!((r.min_ms, r.median_ms, r.count), (10.0, 20.0, 3));
        assert_eq!(Rtt::of(vec![10.0, 20.0]).unwrap().median_ms, 15.0);
    }

    #[test]
    fn a_late_or_failed_try_is_not_in_time_and_modes_stay_apart() {
        let mut failed = ok(0, false);
        failed.connect_ms = None;
        failed.error = Some("x".into());
        let mut relay = ok(100, false);
        relay.relay_only = true;
        let s = summary(&[ok(10_000, true), ok(10_001, false), failed, relay]);
        assert!(
            s.contains("p: tries 3, in 10 s 1, later 1, direct 1"),
            "{s}"
        );
        assert!(s.contains("p (relay only): tries 1, in 10 s 1"), "{s}");
    }

    #[test]
    fn a_cut_log_is_read_as_far_as_it_goes() {
        let line = serde_json::to_string(&ok(1, true)).unwrap();
        let (tries, bad) = read(&format!("{line}\n\n{line}\n{}", &line[..20]));
        assert_eq!((tries.len(), bad), (2, 1));
        assert_eq!(tries[0], ok(1, true));
        assert_eq!(summary(&[]), "no tries in the log\n");
    }
}
