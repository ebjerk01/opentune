//! Community **CALID → known-stock CVN** reference.
//!
//! OpenTune reads a calibration ID (CALID) and calibration verification number
//! (CVN) over OBD mode 09 (infotypes `04` and `06`). A CVN is a checksum over
//! the calibration, so a CVN that differs from the *stock* value for its CALID
//! means the calibration was modified. Stating that principle is free; actually
//! making the call needs a reference of which CVNs are stock for a given CALID.
//!
//! That reference is **community / user data**, exactly like the VCDS label
//! files: OpenTune ships the *mechanism* and a schema (`data/stock-cvn.tsv`),
//! not a fabricated list of stock CVNs. The crate has no dependencies beyond
//! `std`; the table is embedded at compile time with [`include_str!`] and
//! parsed once on first use.
//!
//! # Honesty contract
//!
//! - An absent CALID yields [`Verdict::Unknown`] — **never** "stock". We do not
//!   guess.
//! - A CVN only ever "matches stock" ([`Verdict::Stock`]) against an
//!   explicitly-recorded, provenance-tagged stock pair.
//! - The bundled table ships empty of real-vehicle data; its only seeded
//!   entries are the OpenTune offline-simulator fixtures, clearly marked in the
//!   data file as not being claims about any real vehicle.
//!
//! ```
//! use opentune_cvnref::{verdict, Verdict};
//! // Not in the reference -> honest "unknown", not "stock".
//! assert_eq!(verdict("03L906018BNQ9977", "02808FA0"), Verdict::Unknown);
//! ```

use std::sync::OnceLock;

/// The embedded reference table, TSV `CALID<TAB>CVN<TAB>PROVENANCE`, one entry
/// per line (see `data/stock-cvn.tsv` and its honesty contract).
const STOCK_TSV: &str = include_str!("../data/stock-cvn.tsv");

/// One known-STOCK `CALID → CVN` pair with its provenance.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StockEntry {
    /// Calibration ID exactly as read over mode 09 infotype `04`.
    pub calid: String,
    /// A known-stock CVN, normalised (upper-case hex, no spaces / `0x`).
    pub cvn: String,
    /// Where this pair was verified; free text, may be empty.
    pub provenance: String,
}

/// The three-state answer to "is this (CALID, CVN) the stock calibration?".
///
/// The middle state is deliberate: we are honest about the case where we have
/// no reference for a CALID and therefore *cannot* say.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    /// The CALID is in the reference and the CVN matches a known stock CVN.
    Stock,
    /// The CALID is in the reference, but the CVN is not among its stock CVNs —
    /// the calibration was modified. Carries the known-stock CVN(s) for context.
    Modified { known_stock: Vec<String> },
    /// No reference entry for this CALID. We cannot say stock or modified.
    Unknown,
}

/// Normalise a CVN for comparison: drop ASCII whitespace and a leading `0x`,
/// upper-case the rest. (`"0x 1a2b 3c4d"` → `"1A2B3C4D"`.)
pub fn normalize_cvn(cvn: &str) -> String {
    let t = cvn.trim();
    let t = t
        .strip_prefix("0x")
        .or_else(|| t.strip_prefix("0X"))
        .unwrap_or(t);
    t.chars()
        .filter(|c| !c.is_ascii_whitespace())
        .map(|c| c.to_ascii_uppercase())
        .collect()
}

/// Parse a reference TSV into entries. Blank lines and `#` comments are skipped;
/// a line with fewer than two tab-separated fields, or whose normalised CVN is
/// empty, is ignored (so a malformed line can never masquerade as a stock pair).
pub fn parse_tsv(text: &str) -> Vec<StockEntry> {
    let mut out = Vec::new();
    for line in text.lines() {
        let trimmed = line.trim_start();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let mut fields = line.split('\t');
        let calid = fields.next().unwrap_or("").trim();
        let cvn = normalize_cvn(fields.next().unwrap_or(""));
        let provenance = fields.next().unwrap_or("").trim();
        if calid.is_empty() || cvn.is_empty() {
            continue;
        }
        out.push(StockEntry {
            calid: calid.to_string(),
            cvn,
            provenance: provenance.to_string(),
        });
    }
    out
}

/// The bundled reference table, parsed once and cached.
pub fn builtin() -> &'static [StockEntry] {
    static TABLE: OnceLock<Vec<StockEntry>> = OnceLock::new();
    TABLE.get_or_init(|| parse_tsv(STOCK_TSV))
}

/// Core three-state logic over an arbitrary entry slice.
fn verdict_over(entries: &[StockEntry], calid: &str, cvn: &str) -> Verdict {
    let calid = calid.trim();
    let want = normalize_cvn(cvn);
    let known: Vec<String> = entries
        .iter()
        .filter(|e| e.calid == calid)
        .map(|e| e.cvn.clone())
        .collect();
    if known.is_empty() {
        Verdict::Unknown
    } else if !want.is_empty() && known.iter().any(|c| *c == want) {
        Verdict::Stock
    } else {
        Verdict::Modified { known_stock: known }
    }
}

/// Known-stock CVNs recorded for `calid` in the bundled table (empty when the
/// CALID is unknown).
pub fn stock_cvns(calid: &str) -> Vec<&'static str> {
    let calid = calid.trim();
    builtin()
        .iter()
        .filter(|e| e.calid == calid)
        .map(|e| e.cvn.as_str())
        .collect()
}

/// Verdict for a `(CALID, CVN)` read against the bundled reference table.
pub fn verdict(calid: &str, cvn: &str) -> Verdict {
    verdict_over(builtin(), calid, cvn)
}

/// A reference table that can carry user-supplied entries on top of (or instead
/// of) the bundled data — e.g. the owner's own verified stock reads loaded from
/// a file. Resolution is identical to the free [`verdict`] function.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Reference {
    entries: Vec<StockEntry>,
}

impl Reference {
    /// An empty reference.
    pub fn new() -> Reference {
        Reference::default()
    }

    /// A reference seeded with the bundled table.
    pub fn with_builtin() -> Reference {
        Reference {
            entries: builtin().to_vec(),
        }
    }

    /// Parse `text` (same TSV schema as `data/stock-cvn.tsv`) into a reference.
    pub fn from_tsv(text: &str) -> Reference {
        Reference {
            entries: parse_tsv(text),
        }
    }

    /// Add the entries parsed from `text` to this reference.
    pub fn extend_from_tsv(&mut self, text: &str) {
        self.entries.extend(parse_tsv(text));
    }

    /// All entries.
    pub fn entries(&self) -> &[StockEntry] {
        &self.entries
    }

    /// Number of entries.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether the reference has no entries.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Verdict for a `(CALID, CVN)` read against this reference.
    pub fn verdict(&self, calid: &str, cvn: &str) -> Verdict {
        verdict_over(&self.entries, calid, cvn)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_cvn_forms() {
        assert_eq!(normalize_cvn("1a2b3c4d"), "1A2B3C4D");
        assert_eq!(normalize_cvn("  1A2B3C4D "), "1A2B3C4D");
        assert_eq!(normalize_cvn("0x1a2b3c4d"), "1A2B3C4D");
        assert_eq!(normalize_cvn("1A 2B 3C 4D"), "1A2B3C4D");
        assert_eq!(normalize_cvn(""), "");
    }

    #[test]
    fn parse_skips_comments_and_malformed() {
        let t = "\
# a comment
   # indented comment

CALID-A\tAABBCCDD\tsource one
CALID-B\t0x11223344
CALID-C
CALID-D\t\tno cvn
";
        let e = parse_tsv(t);
        assert_eq!(e.len(), 2);
        assert_eq!(e[0].calid, "CALID-A");
        assert_eq!(e[0].cvn, "AABBCCDD");
        assert_eq!(e[0].provenance, "source one");
        assert_eq!(e[1].calid, "CALID-B");
        assert_eq!(e[1].cvn, "11223344");
        assert_eq!(e[1].provenance, "");
    }

    #[test]
    fn verdict_three_states() {
        let entries = parse_tsv("CAL1\tAABBCCDD\tx\nCAL1\t11223344\ty\nCAL2\tDEADBEEF\tz\n");
        // Match against either recorded stock CVN for CAL1 (case/space-insensitive).
        assert_eq!(verdict_over(&entries, "CAL1", "AABBCCDD"), Verdict::Stock);
        assert_eq!(verdict_over(&entries, "CAL1", "0x11223344"), Verdict::Stock);
        assert_eq!(verdict_over(&entries, "CAL2", "deadbeef"), Verdict::Stock);
        // Known CALID, different CVN -> modified, with the stock set reported.
        match verdict_over(&entries, "CAL1", "99999999") {
            Verdict::Modified { known_stock } => {
                assert_eq!(known_stock, vec!["AABBCCDD", "11223344"]);
            }
            v => panic!("expected modified, got {v:?}"),
        }
        // Unknown CALID -> unknown (never "stock").
        assert_eq!(
            verdict_over(&entries, "CAL-NOPE", "AABBCCDD"),
            Verdict::Unknown
        );
        // Empty CVN against a known CALID is not a stock match.
        assert!(matches!(
            verdict_over(&entries, "CAL1", ""),
            Verdict::Modified { .. }
        ));
    }

    #[test]
    fn never_guesses_stock_for_absent_calid() {
        // The real-car example from the gap report: not in the reference.
        assert_eq!(verdict("03L906018BNQ9977", "02808FA0"), Verdict::Unknown);
    }

    #[test]
    fn builtin_only_holds_simulator_fixtures() {
        // The shipped table is the two clearly-marked simulator fixtures and
        // nothing that claims to be a real vehicle.
        let b = builtin();
        assert_eq!(b.len(), 2);
        assert!(b.iter().all(|e| e.provenance.contains("simulator")));
        assert_eq!(verdict("OT-DEMO-CAL-0001", "1A2B3C4D"), Verdict::Stock);
        assert_eq!(verdict("OT-DEMO-DPF-0001", "0000BEEF"), Verdict::Stock);
        assert!(matches!(
            verdict("OT-DEMO-CAL-0001", "DEADBEEF"),
            Verdict::Modified { .. }
        ));
    }

    #[test]
    fn reference_overlay() {
        let mut r = Reference::new();
        assert!(r.is_empty());
        assert_eq!(r.verdict("MY-CAL", "CAFEBABE"), Verdict::Unknown);
        r.extend_from_tsv("MY-CAL\tCAFEBABE\tmy own verified stock read\n");
        assert_eq!(r.len(), 1);
        assert_eq!(r.verdict("MY-CAL", "cafebabe"), Verdict::Stock);

        // Seeded with the builtin fixtures, then extended.
        let mut r = Reference::with_builtin();
        let n = r.len();
        r.extend_from_tsv("MY-CAL\tCAFEBABE\tmine\n");
        assert_eq!(r.len(), n + 1);
        assert_eq!(r.verdict("OT-DEMO-CAL-0001", "1A2B3C4D"), Verdict::Stock);
    }
}
