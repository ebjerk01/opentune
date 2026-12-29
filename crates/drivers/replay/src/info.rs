//! What a recording holds, for people.

use crate::format::{Failure, Link, Record, Recording};
use crate::refuse_on_replay;
use serde::Serialize;
use std::collections::{BTreeMap, HashMap, HashSet};

/// What was recorded from one module.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ModuleInfo {
    /// How it was reached.
    pub link: String,
    /// Requests recorded.
    pub requests: usize,
    /// Different requests among them.
    pub distinct: usize,
    /// Requests that got no answer in time.
    pub timeouts: usize,
    /// Refusals (negative responses).
    pub refused: usize,
    /// Other errors.
    pub errors: usize,
    /// Requests replay refuses because they can change something.
    pub not_replayed: usize,
}

/// See [`Info::of`].
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Info {
    /// Runs in the file (one per command or per time recording was started).
    pub runs: usize,
    /// Start of the first run, Unix milliseconds.
    pub started_unix_ms: Option<u64>,
    /// Recorded time of all runs together, seconds.
    pub seconds: f64,
    /// The programs that recorded it.
    pub apps: Vec<String>,
    /// The drivers it was recorded with.
    pub drivers: Vec<String>,
    /// Every module, in the order first contacted.
    pub modules: Vec<ModuleInfo>,
    /// Late replies.
    pub late: usize,
    /// Battery readings.
    pub voltages: usize,
    /// CAN frames.
    pub frames: usize,
    /// What was left out, and how often.
    pub gaps: BTreeMap<String, usize>,
    /// Lines that could not be read.
    pub damaged_lines: usize,
    /// The file ends in the middle of a line.
    pub cut_off: bool,
    /// Runs that were not stopped properly.
    pub interrupted_runs: usize,
    /// `sanitize` has been run on it.
    pub sanitized: bool,
    /// Notes from the headers.
    pub notes: Vec<String>,
}

fn add(list: &mut Vec<String>, s: &str) {
    if !s.is_empty() && !list.iter().any(|x| x == s) {
        list.push(s.to_string());
    }
}

impl Info {
    /// Summarise `rec`.
    pub fn of(rec: &Recording) -> Self {
        let mut out = Self {
            damaged_lines: rec.damaged,
            cut_off: rec.cut_off,
            sanitized: rec.sanitized(),
            ..Self::default()
        };
        for h in rec.headers() {
            out.runs += 1;
            if h.started_unix_ms > 0 && out.started_unix_ms.is_none() {
                out.started_unix_ms = Some(h.started_unix_ms);
            }
            add(&mut out.apps, &h.app);
            add(&mut out.notes, &h.note);
        }
        let mut links: Vec<(Link, ModuleInfo, HashSet<&[u8]>)> = Vec::new();
        let mut conns: HashMap<(usize, u32), usize> = HashMap::new();
        let mut last = vec![0u64; out.runs];
        let mut starts: HashMap<(usize, u32), u64> = HashMap::new();
        let mut ended = 0;
        for (run, r) in rec.records() {
            let t = match r {
                Record::Open(o) => {
                    add(&mut out.drivers, &o.drv);
                    let i = links.iter().position(|l| l.0 == o.link).unwrap_or_else(|| {
                        let m = ModuleInfo {
                            link: o.link.to_string(),
                            requests: 0,
                            distinct: 0,
                            timeouts: 0,
                            refused: 0,
                            errors: 0,
                            not_replayed: 0,
                        };
                        links.push((o.link.clone(), m, HashSet::new()));
                        links.len() - 1
                    });
                    conns.insert((run, o.c), i);
                    o.t
                }
                Record::X(x) => {
                    if let Some(i) = conns.get(&(run, x.c)) {
                        let (_, m, distinct) = &mut links[*i];
                        m.requests += 1;
                        distinct.insert(&x.q);
                        m.not_replayed += usize::from(refuse_on_replay(&x.q).is_err());
                        match (&x.e, x.a.first()) {
                            (None, Some(0x7F)) | (Some(Failure::Negative { .. }), _) => {
                                m.refused += 1;
                            }
                            (None, _) => {}
                            (Some(Failure::Timeout(_)), _) => m.timeouts += 1,
                            (Some(_), _) => m.errors += 1,
                        }
                    }
                    x.t + x.d
                }
                Record::Kline { t, c, w, .. } => {
                    if let Some(i) = conns.get(&(run, *c)) {
                        let (_, m, distinct) = &mut links[*i];
                        m.requests += 1;
                        distinct.insert(w);
                    }
                    *t
                }
                Record::Gap { t, why, .. } => {
                    // One entry per kind: numbers in the text do not matter.
                    let why = why.trim_start_matches(|c: char| c.is_ascii_digit() || c == ' ');
                    *out.gaps.entry(why.to_string()).or_default() += 1;
                    *t
                }
                Record::Late { t, .. } => {
                    out.late += 1;
                    *t
                }
                Record::Volt { t, .. } => {
                    out.voltages += 1;
                    *t
                }
                Record::Mon { t, c, drv, .. } => {
                    add(&mut out.drivers, drv);
                    starts.insert((run, *c), *t);
                    *t
                }
                Record::F(f) => {
                    out.frames += 1;
                    starts.get(&(run, f.c)).copied().unwrap_or(0) + f.t
                }
                Record::End { t } => {
                    ended += 1;
                    *t
                }
                Record::Close { t, .. } | Record::Id { t, .. } | Record::Mem { t, .. } => *t,
                Record::Unknown => 0,
            };
            last[run] = last[run].max(t);
        }
        out.seconds = last.iter().sum::<u64>() as f64 / 1e6;
        // A converted capture has no times and no end.
        out.interrupted_runs = if out.seconds > 0.0 {
            out.runs.saturating_sub(ended)
        } else {
            0
        };
        out.modules = links
            .into_iter()
            .map(|(_, mut m, d)| {
                m.distinct = d.len();
                m
            })
            .collect();
        out
    }
}

impl std::fmt::Display for Info {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let plural = |n: usize, what: &str| format!("{n} {what}{}", if n == 1 { "" } else { "s" });
        writeln!(
            f,
            "{}, {:.1} s, recorded with {} ({})",
            plural(self.runs, "run"),
            self.seconds,
            if self.drivers.is_empty() {
                "no driver".to_string()
            } else {
                self.drivers.join(", ")
            },
            if self.apps.is_empty() {
                "unknown program".to_string()
            } else {
                self.apps.join(", ")
            },
        )?;
        for n in &self.notes {
            writeln!(f, "Note: {n}")?;
        }
        writeln!(
            f,
            "{}",
            if self.sanitized {
                "Sanitized: the VIN and serial numbers that were recognised are replaced."
            } else {
                "Private: not sanitized, it can hold the VIN and serial numbers."
            }
        )?;
        for m in &self.modules {
            write!(
                f,
                "  {}: {} ({} different)",
                m.link,
                plural(m.requests, "request"),
                m.distinct
            )?;
            for (n, what) in [
                (m.timeouts, "without an answer"),
                (m.refused, "refused by the module"),
                (m.errors, "failed"),
                (m.not_replayed, "not replayed (they can change something)"),
            ] {
                if n > 0 {
                    write!(f, ", {n} {what}")?;
                }
            }
            writeln!(f)?;
        }
        if self.frames > 0 {
            writeln!(f, "  {}", plural(self.frames, "CAN frame"))?;
        }
        if self.voltages > 0 {
            writeln!(f, "  {}", plural(self.voltages, "battery reading"))?;
        }
        if self.late > 0 {
            writeln!(f, "  {}, too late to count", plural(self.late, "answer"))?;
        }
        for (why, n) in &self.gaps {
            writeln!(f, "  left out {n}x: {why}")?;
        }
        if self.cut_off {
            writeln!(
                f,
                "The file ends in the middle of a record; that one is lost."
            )?;
        }
        if self.damaged_lines > 0 {
            let n = plural(self.damaged_lines, "line");
            writeln!(f, "{n} could not be read and are skipped.")?;
        }
        if self.interrupted_runs > 0 {
            let n = plural(self.interrupted_runs, "run");
            writeln!(
                f,
                "{n} ended without being stopped (power, crash or a full disk)."
            )?;
        }
        Ok(())
    }
}
