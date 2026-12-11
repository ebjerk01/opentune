//! The guided offline tasks' logic (pure: no egui, no `Host`). Everything a
//! step SAYS is decided here so the tests can check it: the step bar, the
//! plain-language findings of each task and the verdict over them.
//!
//! The facts come from engines the app already has: Analyze bin's report
//! (`analyze::report`), Compare's diff (`compare::diff`) and the Maps view's
//! XDF / A2L import (`maps::import_file`). Nothing here writes a file or
//! talks to an adapter. A finding says what the data shows; it never claims
//! that a file is right for a car.

use crate::views::analyze::report::Report;
use crate::views::compare::diff::Outcome;
use crate::views::maps::Imported;
use opentune_core::ecudef::MapDef;

// ---------------------------------------------------------------------------
// Tasks and steps
// ---------------------------------------------------------------------------

/// The guided tasks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Task {
    /// Check a .bin before you flash it.
    Precheck,
    /// Compare a stock and a tuned file.
    Compare,
    /// Import an XDF / A2L definition.
    Import,
}

impl Task {
    pub const ALL: [Task; 3] = [Task::Precheck, Task::Compare, Task::Import];

    pub fn title(self) -> &'static str {
        match self {
            Task::Precheck => "Check a .bin before you flash",
            Task::Compare => "Compare stock vs tuned",
            Task::Import => "Import a definition",
        }
    }

    pub fn blurb(self) -> &'static str {
        match self {
            Task::Precheck => {
                "Identify a file, verify its checksums and get a plain-language verdict \
                 before it goes near a car."
            }
            Task::Compare => {
                "Pick a stock and a tuned file, choose a definition and see which maps \
                 changed and by how much."
            }
            Task::Import => {
                "Read a TunerPro XDF or an ASAM A2L, check that its maps fit your dump and \
                 add it for this session."
            }
        }
    }

    pub fn steps(self) -> &'static [&'static str] {
        match self {
            Task::Precheck => &["Choose the file", "Identify", "Checksums", "Verdict"],
            Task::Compare => &["Choose the files", "Definition", "Changes", "What it means"],
            Task::Import => &["Choose the file", "Preview", "Fit check", "Add"],
        }
    }
}

/// Where a task is: the step on screen and how far it has got. A step can
/// be opened once every step before it is done.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Steps {
    pub current: usize,
    /// Steps done (`0..done` can be revisited, `done` is the next one).
    pub done: usize,
}

impl Steps {
    pub fn reachable(&self, i: usize) -> bool {
        i <= self.done
    }

    pub fn go_to(&mut self, i: usize) {
        if self.reachable(i) {
            self.current = i;
        }
    }

    /// Finish the current step and show the next one.
    pub fn advance(&mut self, len: usize) {
        self.done = self.done.max(self.current + 1).min(len - 1);
        self.current = (self.current + 1).min(len - 1);
    }

    /// An input of step `i` changed: the later steps are stale.
    pub fn reset_from(&mut self, i: usize) {
        self.done = self.done.min(i);
        self.current = self.current.min(i);
    }
}

// ---------------------------------------------------------------------------
// Findings
// ---------------------------------------------------------------------------

/// How a finding rates, mildest first (`max` is the worst).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    Ok,
    Info,
    Warn,
    Bad,
}

impl Level {
    pub fn word(self) -> &'static str {
        match self {
            Level::Ok => "OK",
            Level::Info => "Note",
            Level::Warn => "Check",
            Level::Bad => "Problem",
        }
    }
}

/// One plain-language finding.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Finding {
    pub level: Level,
    pub title: String,
    pub text: String,
}

fn f(level: Level, title: impl Into<String>, text: impl Into<String>) -> Finding {
    Finding {
        level,
        title: title.into(),
        text: text.into(),
    }
}

/// The worst level of `items` (`Ok` when there are none).
pub fn worst(items: &[Finding]) -> Level {
    items.iter().map(|x| x.level).max().unwrap_or(Level::Ok)
}

/// `[A-Z0-9]` only: part numbers are written with spaces, dots and dashes.
pub fn norm_id(s: &str) -> String {
    s.chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_uppercase())
        .collect()
}

// ---------------------------------------------------------------------------
// Check a .bin before you flash
// ---------------------------------------------------------------------------

pub const PRECHECK_DISCLAIMER: &str = "These are offline checks of the file. They cannot \
     prove that it is the right file for your car or that a tune in it is safe. Keep your \
     own untouched backup of the ECU before writing anything.";

/// The checksum part of the facts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChecksumFacts {
    pub algo: String,
    pub ok: usize,
    pub total: usize,
    /// Every block's layout was structurally recognised.
    pub recognised: bool,
    /// Verification itself failed (the algorithm refused the image).
    pub error: Option<String>,
}

/// What the precheck rates, taken from an Analyze bin report.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PrecheckFacts {
    pub size: usize,
    /// `Unknown` when not recognised.
    pub family: String,
    pub confidence: Option<String>,
    pub contested: bool,
    /// Identity values found in the file (part / software numbers).
    pub ids: Vec<String>,
    pub part: Option<String>,
    /// The first definition candidate's name.
    pub def: Option<String>,
    /// `None`: no checksum algorithm is known for the family.
    pub checksum: Option<ChecksumFacts>,
    /// The opened dump holds unsaved edits.
    pub edited: bool,
}

impl PrecheckFacts {
    pub fn from_report(r: &Report, edited: bool) -> Self {
        let checksum = r.checksum.as_ref().map(|c| {
            let (ok, total) = c.tally();
            ChecksumFacts {
                algo: c.algo.clone(),
                ok,
                total,
                recognised: c.recognised,
                error: c.blocks.as_ref().err().cloned(),
            }
        });
        Self {
            size: r.size,
            family: r.family.clone(),
            confidence: r.family_confidence.map(str::to_string),
            contested: r.contested,
            ids: r
                .identity
                .iter()
                .filter(|i| i.kind != "vin")
                .map(|i| i.value.clone())
                .collect(),
            part: r.part.as_ref().map(|(p, _)| p.clone()),
            def: r.defs.first().map(|d| d.name.clone()),
            checksum,
            edited,
        }
    }

    pub fn recognised(&self) -> bool {
        !self.family.is_empty() && self.family != "Unknown"
    }
}

/// The identity findings (step 2). `label` is the number the user read off
/// the ECU or the car (empty: not given).
pub fn identify_findings(x: &PrecheckFacts, label: &str) -> Vec<Finding> {
    let mut out = Vec::new();
    if x.size == 0 {
        out.push(f(Level::Bad, "Empty file", "The file holds no data."));
        return out;
    }
    if !x.recognised() {
        out.push(f(
            Level::Warn,
            "ECU family not recognised",
            "OpenTune could not tell which ECU this file is for. It may be a partial read, \
             an encrypted or compressed container, or an ECU OpenTune does not know yet. \
             Without a family the checksums cannot be checked.",
        ));
    } else if x.contested {
        out.push(f(
            Level::Warn,
            format!("Family {} is uncertain", x.family),
            "Two different ECU families match this file about equally well. Confirm the ECU \
             type from its label before trusting the checks below.",
        ));
    } else if x.confidence.as_deref() == Some("low") {
        out.push(f(
            Level::Warn,
            format!("Family {} (low confidence)", x.family),
            "Only weak evidence points at this family. Confirm the ECU type from its label.",
        ));
    } else {
        out.push(f(
            Level::Ok,
            format!("Recognised as {}", x.family),
            match &x.confidence {
                Some(c) => format!("Structural evidence in the file, {c} confidence."),
                None => "Structural evidence in the file.".to_string(),
            },
        ));
    }
    match &x.part {
        Some(p) => out.push(f(
            Level::Info,
            format!("Part number {p}"),
            "Read from the file. It should match the label on the ECU it goes into.",
        )),
        None if x.ids.is_empty() => out.push(f(
            Level::Info,
            "No part or software number found",
            "The file carries no identity string OpenTune can read, so it cannot be matched \
             to an ECU automatically.",
        )),
        None => {}
    }
    let want = norm_id(label);
    if !want.is_empty() {
        let hit = x.ids.iter().chain(x.part.iter()).any(|v| {
            let v = norm_id(v);
            !v.is_empty() && (v.contains(&want) || want.contains(&v))
        });
        out.push(if hit {
            f(
                Level::Ok,
                format!("Matches {}", label.trim()),
                "The number you entered appears in the file's identity.",
            )
        } else if x.ids.is_empty() && x.part.is_none() {
            f(
                Level::Warn,
                format!("Cannot compare with {}", label.trim()),
                "The file has no identity to compare the number you entered with.",
            )
        } else {
            f(
                Level::Bad,
                format!("Does not match {}", label.trim()),
                "The number you entered is not in the file's identity. A file for another \
                 hardware or software version may not run, or may not be accepted, on your \
                 ECU. Make sure this is the right file.",
            )
        });
    }
    match &x.def {
        Some(d) => out.push(f(
            Level::Info,
            format!("Definition: {d}"),
            "A bundled definition matches, so its maps can be shown in the Flash and Maps \
             views.",
        )),
        None => out.push(f(
            Level::Info,
            "No bundled definition",
            "Maps cannot be shown by name. If you have an XDF or A2L for this software, use \
             the Import a definition task.",
        )),
    }
    out
}

/// The checksum findings (step 3).
pub fn checksum_findings(x: &PrecheckFacts) -> Vec<Finding> {
    let mut out = Vec::new();
    match &x.checksum {
        None => out.push(f(
            Level::Warn,
            "Checksums not checked",
            "OpenTune knows no validated checksum algorithm for this file, so it cannot tell \
             whether they are correct. An ECU may refuse to start with a wrong checksum: \
             flash an edited file only with a tool that corrects them for this ECU.",
        )),
        Some(c) => {
            if let Some(e) = &c.error {
                out.push(f(
                    Level::Warn,
                    format!("Checksum check ({}) refused", c.algo),
                    format!(
                        "The algorithm could not verify this file: {e}. OpenTune refuses \
                         rather than guess, so nothing is known about its checksums."
                    ),
                ));
            } else if c.total == 0 {
                out.push(f(
                    Level::Warn,
                    format!("No checksum blocks found ({})", c.algo),
                    "The algorithm found no checksum-protected block in this file.",
                ));
            } else if c.ok == c.total && c.recognised {
                out.push(f(
                    Level::Ok,
                    format!("All {} checksum blocks match ({})", c.total, c.algo),
                    "Every stored checksum equals the one computed from the data.",
                ));
            } else if c.ok == c.total {
                out.push(f(
                    Level::Warn,
                    format!("{} checksum blocks consistent ({})", c.total, c.algo),
                    "The stored values match, but the block layout was not structurally \
                     recognised, so treat this as unconfirmed.",
                ));
            } else {
                out.push(f(
                    Level::Bad,
                    format!(
                        "{} of {} checksum blocks do not match ({})",
                        c.total - c.ok,
                        c.total,
                        c.algo
                    ),
                    "The file was changed without correcting its checksums, or it is \
                     damaged. An ECU may refuse to start with it. Correct the checksums in \
                     the Flash view (it corrects only validated algorithms, against your \
                     stock dump where needed) and check again.",
                ));
            }
        }
    }
    if x.edited {
        out.push(f(
            Level::Info,
            "Unsaved edits",
            "This is the Flash view's working copy with edits that are not saved yet. The \
             file on disk may differ.",
        ));
    }
    out
}

/// The verdict's one-line headline of `task` for findings rated `level`.
pub fn headline(task: Task, level: Level) -> &'static str {
    match (task, level) {
        (Task::Precheck, Level::Bad) => "Not ready to flash: fix the problems below first.",
        (Task::Precheck, Level::Warn) => "Check the points below before you flash this file.",
        (Task::Precheck, _) => "No problems found by these checks.",
        (Task::Compare, Level::Bad) => "These two files are not a meaningful stock / tuned pair.",
        (Task::Compare, Level::Warn) => "Check the points below before relying on the compare.",
        (Task::Compare, _) => "What changed between the two files.",
        (Task::Import, Level::Bad) => "This definition does not fit the open dump.",
        (Task::Import, Level::Warn) => "Check the points below before using these maps.",
        (Task::Import, _) => "Ready to add.",
    }
}

/// A finding list as Markdown (Copy summary): the task, its headline, one bullet
/// per finding, then `footer`.
pub fn summary_markdown(task: Task, findings: &[Finding], footer: &str) -> String {
    let mut s = format!(
        "# {}\n\n**{}**\n\n",
        task.title(),
        headline(task, worst(findings))
    );
    for x in findings {
        s.push_str(&format!(
            "- **{}: {}** {}\n",
            x.level.word(),
            x.title,
            x.text
        ));
    }
    if !footer.is_empty() {
        s.push_str(&format!("\n{footer}\n"));
    }
    s
}

/// Every finding of the precheck, in step order.
pub fn precheck_findings(x: &PrecheckFacts, label: &str) -> Vec<Finding> {
    let mut v = identify_findings(x, label);
    v.extend(checksum_findings(x));
    v
}

// ---------------------------------------------------------------------------
// Compare stock vs tuned
// ---------------------------------------------------------------------------

/// What one side of a compare is (from its Analyze bin report).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SideFacts {
    pub name: String,
    pub size: usize,
    pub family: String,
    pub sw: Option<String>,
    /// `(ok, total)` checksum blocks, when verified.
    pub checksum: Option<(usize, usize)>,
}

impl SideFacts {
    pub fn from_report(r: &Report) -> Self {
        Self {
            name: r.name.clone(),
            size: r.size,
            family: r.family.clone(),
            sw: r
                .identity
                .iter()
                .find(|i| i.kind.ends_with("_sw") || i.kind == "calibration_id")
                .map(|i| i.value.clone()),
            checksum: r
                .checksum
                .as_ref()
                .filter(|c| c.blocks.is_ok())
                .map(|c| c.tally()),
        }
    }
}

/// One changed map, for the summary.
#[derive(Clone, Debug, PartialEq)]
pub struct Changed {
    pub idx: usize,
    pub name: String,
    pub cells: usize,
    pub d_max: f64,
    pub unit: String,
}

/// What a compare found, for the findings.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CompareFacts {
    pub stock: SideFacts,
    pub tuned: SideFacts,
    pub diff_bytes: usize,
    pub regions: usize,
    /// Regions that overlap no map of the definition (`regions` when there
    /// is no definition).
    pub outside: usize,
    /// The definition compared against.
    pub def: Option<String>,
    pub maps_total: usize,
    /// Changed maps, most changed cells first.
    pub changed: Vec<Changed>,
}

impl CompareFacts {
    pub fn new(stock: SideFacts, tuned: SideFacts, o: &Outcome) -> Self {
        let has_def = o.def.is_some();
        let mut changed: Vec<Changed> = o
            .maps
            .as_ref()
            .map(|m| {
                m.rows
                    .iter()
                    .filter(|r| r.changed > 0)
                    .map(|r| Changed {
                        idx: r.idx,
                        name: r.name.clone(),
                        cells: r.changed,
                        d_max: r.d_max,
                        unit: r.unit.clone(),
                    })
                    .collect()
            })
            .unwrap_or_default();
        changed.sort_by(|a, b| b.cells.cmp(&a.cells).then(a.idx.cmp(&b.idx)));
        Self {
            stock,
            tuned,
            diff_bytes: o.diff_bytes,
            regions: o.regions.len(),
            outside: o
                .regions
                .iter()
                .filter(|r| !has_def || r.maps.is_empty())
                .count(),
            def: o.def.as_ref().map(|d| d.name.clone()),
            maps_total: o.maps.as_ref().map_or(0, |m| m.rows.len()),
            changed,
        }
    }
}

/// Changed bytes above this share of the file suggest different software,
/// not a tune.
pub const LARGE_DIFF_PCT: usize = 25;

/// Findings about the two files themselves (before comparing).
pub fn pair_findings(s: &SideFacts, t: &SideFacts) -> Vec<Finding> {
    let mut out = Vec::new();
    if s.size != t.size {
        out.push(f(
            Level::Bad,
            "Different sizes",
            format!(
                "{} is {} bytes and {} is {} bytes. Two reads of the same ECU have the same \
                 size: one of them is partial, or they are for different ECUs. A map compare \
                 is not meaningful.",
                s.name, s.size, t.name, t.size
            ),
        ));
    }
    if s.family != t.family {
        out.push(f(
            Level::Warn,
            "Different ECU families",
            format!(
                "The stock file looks like {} and the tuned one like {}.",
                s.family, t.family
            ),
        ));
    }
    match (&s.sw, &t.sw) {
        (Some(a), Some(b)) if norm_id(a) != norm_id(b) => out.push(f(
            Level::Warn,
            "Different software versions",
            format!(
                "Stock {a}, tuned {b}. A tune is normally made on the same software as the \
                 stock file: differences may be a software update rather than a tune."
            ),
        )),
        (Some(a), Some(_)) => out.push(f(
            Level::Ok,
            format!("Same software {a}"),
            "Both files carry the same software number.",
        )),
        _ => {}
    }
    out
}

/// What the compare means (the last step).
pub fn compare_findings(x: &CompareFacts) -> Vec<Finding> {
    let mut out = pair_findings(&x.stock, &x.tuned);
    if x.diff_bytes == 0 {
        out.push(f(
            Level::Info,
            "The files are identical",
            "Not a single byte differs.",
        ));
        return out;
    }
    let size = x.stock.size.max(x.tuned.size).max(1);
    if x.diff_bytes * 100 / size >= LARGE_DIFF_PCT {
        out.push(f(
            Level::Warn,
            "A large part of the file differs",
            format!(
                "{} of {} bytes ({}%) differ. A tune usually changes a small part; this \
                 looks more like different software or a different read.",
                x.diff_bytes,
                size,
                x.diff_bytes * 100 / size
            ),
        ));
    }
    match &x.def {
        None => out.push(f(
            Level::Info,
            "No definition chosen",
            format!(
                "Only raw changes were compared: {} changed region(s). To see them as \
                 maps, choose a definition, or import an XDF / A2L with the Import a \
                 definition task.",
                x.regions
            ),
        )),
        Some(d) if x.changed.is_empty() => out.push(f(
            Level::Info,
            format!("No map of {d} changed"),
            format!(
                "None of its {} maps differ. The changes lie elsewhere.",
                x.maps_total
            ),
        )),
        Some(d) => {
            let top: Vec<String> = x
                .changed
                .iter()
                .take(5)
                .map(|c| format!("{} ({} cells)", c.name, c.cells))
                .collect();
            out.push(f(
                Level::Info,
                format!("{} of {} maps changed", x.changed.len(), x.maps_total),
                format!(
                    "Against {d}. Most changed: {}{}.",
                    top.join(", "),
                    if x.changed.len() > top.len() {
                        ", …"
                    } else {
                        ""
                    }
                ),
            ));
        }
    }
    if x.def.is_some() && x.outside > 0 {
        out.push(f(
            Level::Info,
            format!("{} changed region(s) outside the known maps", x.outside),
            "These are often checksums or identity areas, or maps the definition does not \
             describe. Look at them in the Compare view's Regions tab.",
        ));
    }
    if let Some((ok, total)) = x.tuned.checksum {
        if total > 0 && ok < total {
            out.push(f(
                Level::Warn,
                "The tuned file's checksums do not match",
                format!(
                    "{} of {total} blocks differ from their stored value. Run Check a .bin \
                     before you flash on it before writing it to an ECU.",
                    total - ok
                ),
            ));
        }
    }
    out
}

// ---------------------------------------------------------------------------
// Import a definition
// ---------------------------------------------------------------------------

/// Does the whole map lie inside an image of `len` bytes?
pub fn fits(len: usize, m: &MapDef) -> bool {
    let bytes = crate::image::data_len(m);
    bytes > 0 && m.address as u64 + bytes <= len as u64
}

/// `(maps that fit, all maps)` in an image of `len` bytes.
pub fn fit_count(maps: &[MapDef], len: usize) -> (usize, usize) {
    (maps.iter().filter(|m| fits(len, m)).count(), maps.len())
}

/// Findings of the preview step.
pub fn preview_findings(imp: &Imported) -> Vec<Finding> {
    let mut out = Vec::new();
    if imp.maps.is_empty() {
        out.push(f(
            Level::Bad,
            "No maps",
            "The file was read but describes no map OpenTune can use.",
        ));
    } else {
        out.push(f(
            Level::Ok,
            format!("{} map(s) read", imp.maps.len()),
            format!("{} file{}.", imp.kind.to_uppercase(), {
                let t = imp.title.trim();
                if t.is_empty() {
                    String::new()
                } else {
                    format!(" \u{201c}{t}\u{201d}")
                }
            }),
        ));
    }
    if !imp.warnings.is_empty() {
        out.push(f(
            Level::Info,
            format!("{} import note(s)", imp.warnings.len()),
            "Some parts of the file were adjusted or could not be carried over; the notes \
             are listed below.",
        ));
    }
    out
}

/// Findings of the fit check against the opened dump (`len`: its size,
/// `None` when no dump is open). `a2l_base`: a CPU base was given.
pub fn fit_findings(
    imp: &Imported,
    len: Option<usize>,
    a2l_base: bool,
    dump_name: &str,
) -> Vec<Finding> {
    let Some(len) = len else {
        return vec![f(
            Level::Info,
            "No dump open",
            "Open the dump these maps belong to (Flash view) to check that they fit. You can \
             still add the definition without it.",
        )];
    };
    let (ok, total) = fit_count(&imp.maps, len);
    if total == 0 {
        return Vec::new();
    }
    if ok == total {
        return vec![f(
            Level::Ok,
            format!("All {total} maps fit inside {dump_name}"),
            "Every map's data lies inside the open dump. That is necessary, not proof that \
             the definition belongs to this software: compare a few maps with what you \
             expect.",
        )];
    }
    let hint = if imp.kind == "a2l" && !a2l_base {
        " An A2L uses CPU addresses: go back and enter the CPU base address of the flash \
         so that it is subtracted from every map."
    } else {
        " The definition may be for another software version or another size of read."
    };
    if ok == 0 {
        vec![f(
            Level::Bad,
            format!("None of the {total} maps fit inside {dump_name}"),
            format!("Every map lies past the end of the open dump ({len} bytes).{hint}"),
        )]
    } else {
        vec![f(
            Level::Warn,
            format!(
                "{} of {total} maps do not fit inside {dump_name}",
                total - ok
            ),
            format!("Those maps lie past the end of the open dump ({len} bytes).{hint}"),
        )]
    }
}
