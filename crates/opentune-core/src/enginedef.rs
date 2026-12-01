//! Engine measuring-block label definitions.
//!
//! A VAG EDC16-era engine is read over KWP2000 on a VW TP2.0 channel (see
//! [`crate::protocol::engine_tp20`]). A measuring block (`0x21 <group>`) comes
//! back as up to eight `(formula, a, b)` cells that [`vagmeas`](crate::protocol::vagmeas)
//! scales to a number + unit, but with **no names** — the ECU does not report
//! what each cell *is*. This module is the data-defined home for those names,
//! the engine counterpart of the drivetrain controller definition's `live[]`
//! `kwp_measuring_block` entries (`ctrldefs/*.json`): each entry maps one
//! `(group, cell)` to a label and an optional unit hint, keyed by engine part
//! number so `obd engine` can show the label next to each decoded cell.
//!
//! It is deliberately **separate from the ECU definition** (`ecudefs/*.json`):
//! an ecudef's flash maps are hardware-verified against real reads
//! (`evidence: real-image-tested`), whereas a measuring-block profile is
//! community/documented and only cross-checked against a capture. Keeping it in
//! its own file lets it carry its own, lower, provenance tier ([`EngineMeasDef::tier`]
//! and [`EngineMeasDef::provenance`]) without diluting the ecudef's.
//!
//! The scaling itself is **not** here — the shared [`vagmeas`](crate::protocol::vagmeas)
//! formula table already turns each cell's `(formula, a, b)` into a value and a
//! unit. A definition only adds the human label (and, where the documented unit
//! differs from or refines the formula's, a unit hint).

use crate::provenance::Provenance;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::Path;

/// Shortest identify key that may ever match a part number, as in
/// [`crate::ecudef::MIN_IDENTIFY_KEY_LEN`]: a shorter key is a generic prefix,
/// not an identity.
pub const MIN_PART_KEY_LEN: usize = 6;

/// One labelled measuring-block cell: a `(group, cell)` position and what it
/// means. Positions the research leaves unknown are simply absent — a cell with
/// no entry is reported unlabeled rather than guessed from a neighbour.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CellLabel {
    /// KWP measuring-block group number (decimal, as requested: `0x21 group`).
    pub group: u8,
    /// Cell index within the group, 0-based.
    pub cell: u8,
    /// Human label, e.g. `"Engine speed"` or `"Injected fuel quantity"`.
    pub name: String,
    /// Documented unit hint, e.g. `"mg/stroke"`, `"Nm"`, `"°BTDC"`. Empty when
    /// the cell is a status/flag/bit field with no physical unit, or when the
    /// unit is unverified (left to the formula table, or none).
    #[serde(default)]
    pub unit: String,
    /// Free text: source, cell-specific caveats (signedness, "unit unverified",
    /// cross-controller corroboration, ...).
    #[serde(default)]
    pub notes: String,
}

/// A labelled measuring-block profile for one engine (part-number keyed).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct EngineMeasDef {
    /// Stable id, lowercase, equal to the file stem (e.g. `vag-edc16-bkc`).
    pub id: String,
    /// Human-readable name.
    pub name: String,
    /// Free text: scope, what is unknown, how to confirm.
    #[serde(default)]
    pub notes: String,
    /// A short, honest confidence tier for the label set as a whole, distinct
    /// from a hardware-verified ecudef (e.g.
    /// `"community/documented, capture-cross-checked"`). Free text so it can say
    /// more than the fixed [`Provenance::evidence`] vocabulary.
    #[serde(default)]
    pub tier: String,
    /// Where the labels come from and under which licence they are shipped.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provenance: Option<Provenance>,
    /// Part numbers / prefixes that select this profile (matched like ecudef
    /// `identify.part_numbers`: a case/space-insensitive prefix or substring,
    /// keys shorter than [`MIN_PART_KEY_LEN`] ignored).
    #[serde(default)]
    pub part_numbers: Vec<String>,
    /// The labelled cells.
    #[serde(default)]
    pub cells: Vec<CellLabel>,
}

fn norm(s: &str) -> String {
    s.chars()
        .filter(|c| !c.is_whitespace())
        .flat_map(char::to_uppercase)
        .collect()
}

/// Does a part number `value` hit `key` (case/space-insensitive prefix or
/// substring)? Keys shorter than [`MIN_PART_KEY_LEN`] never match.
fn key_hits(key: &str, value: &str) -> bool {
    let (k, v) = (norm(key), norm(value));
    k.len() >= MIN_PART_KEY_LEN && !v.is_empty() && v.contains(&k)
}

impl EngineMeasDef {
    /// Parse one definition from JSON.
    pub fn from_json(s: &str) -> crate::Result<Self> {
        serde_json::from_str(s).map_err(|e| crate::Error::Config(e.to_string()))
    }

    /// Normalised length of the longest part-number key that `part` hits, or
    /// `None` when nothing hits. Longer (more specific) keys win in
    /// [`match_def`].
    pub fn match_specificity(&self, part: &str) -> Option<usize> {
        self.part_numbers
            .iter()
            .filter(|k| key_hits(k, part))
            .map(|k| norm(k).len())
            .max()
    }

    /// True if a reported part number selects this profile.
    pub fn matches_part(&self, part: &str) -> bool {
        self.match_specificity(part).is_some()
    }

    /// Label for a `(group, cell)`, or `None` when it is unlabeled.
    pub fn label(&self, group: u8, cell: u8) -> Option<&CellLabel> {
        self.cells
            .iter()
            .find(|c| c.group == group && c.cell == cell)
    }

    /// Every labelled cell as a `(group, cell) → label` map.
    pub fn labels(&self) -> BTreeMap<(u8, u8), &CellLabel> {
        self.cells
            .iter()
            .map(|c| ((c.group, c.cell), c))
            .collect()
    }
}

/// Pick the definition whose part-number keys match `part` most specifically
/// (the longest hitting key wins; ties keep the earlier definition).
pub fn match_def<'a>(defs: &'a [EngineMeasDef], part: &str) -> Option<&'a EngineMeasDef> {
    defs.iter()
        .filter_map(|d| d.match_specificity(part).map(|s| (s, d)))
        .max_by_key(|(s, _)| *s)
        .map(|(_, d)| d)
}

/// A JSON file in an `enginedefs/` directory that is not a measuring-block
/// definition: scaffolding (`TEMPLATE.json`, `_*`, `.*`) or a companion logger
/// definition (`*.logger.json`), which is a logdef, not an [`EngineMeasDef`].
pub fn is_non_def_file(file_name: &str) -> bool {
    crate::ecudef::is_scaffolding_file(file_name) || file_name.ends_with(".logger.json")
}

/// Load every measuring-block definition in `dir` (skipping scaffolding and
/// `*.logger.json` companions), sorted by id. A missing directory is not an
/// error — it yields an empty set, so `obd engine` runs without the file.
pub fn load_dir(dir: &Path) -> crate::Result<Vec<EngineMeasDef>> {
    let rd = match std::fs::read_dir(dir) {
        Ok(rd) => rd,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(crate::Error::Config(format!("{}: {e}", dir.display()))),
    };
    let mut out = Vec::new();
    for entry in rd {
        let path = entry.map_err(|e| crate::Error::Config(e.to_string()))?.path();
        if path.extension().and_then(|s| s.to_str()) != Some("json") {
            continue;
        }
        let name = path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or_default();
        if is_non_def_file(name) {
            continue;
        }
        let text = std::fs::read_to_string(&path)
            .map_err(|e| crate::Error::Config(format!("{}: {e}", path.display())))?;
        let def = EngineMeasDef::from_json(&text)
            .map_err(|e| crate::Error::Config(format!("{}: {e}", path.display())))?;
        out.push(def);
    }
    out.sort_by(|a, b| a.id.cmp(&b.id));
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn def() -> EngineMeasDef {
        EngineMeasDef {
            id: "x".into(),
            name: "x".into(),
            part_numbers: vec!["03G906".into(), "03G906021PL".into()],
            cells: vec![
                CellLabel {
                    group: 1,
                    cell: 0,
                    name: "Engine speed".into(),
                    unit: "rpm".into(),
                    notes: String::new(),
                },
                CellLabel {
                    group: 1,
                    cell: 1,
                    name: "Injected fuel quantity".into(),
                    unit: "mg/stroke".into(),
                    notes: String::new(),
                },
            ],
            ..EngineMeasDef::default()
        }
    }

    #[test]
    fn part_number_matching_is_prefix_insensitive() {
        let d = def();
        assert!(d.matches_part("03G906021PL"));
        assert!(d.matches_part("03g 906 021 pl"));
        assert!(d.matches_part("03G906021AB")); // family prefix still hits
        assert!(!d.matches_part("06A906"));
        // A short key never matches.
        assert_eq!(EngineMeasDef::default().match_specificity("03G906"), None);
    }

    #[test]
    fn most_specific_profile_wins() {
        let family = EngineMeasDef {
            id: "family".into(),
            part_numbers: vec!["03G906".into()],
            ..EngineMeasDef::default()
        };
        let exact = def();
        let defs = vec![family, exact];
        assert_eq!(match_def(&defs, "03G906021PL").unwrap().id, "x");
    }

    #[test]
    fn labels_map_and_lookup() {
        let d = def();
        assert_eq!(d.label(1, 0).unwrap().name, "Engine speed");
        assert!(d.label(1, 2).is_none());
        assert_eq!(d.labels().len(), 2);
    }

    #[test]
    fn logger_and_scaffolding_files_are_skipped() {
        assert!(is_non_def_file("vag-edc16-bkc.logger.json"));
        assert!(is_non_def_file("TEMPLATE.json"));
        assert!(is_non_def_file("_wip.json"));
        assert!(!is_non_def_file("vag-edc16-bkc.json"));
    }

    #[test]
    fn missing_directory_is_empty_not_an_error() {
        let defs = load_dir(Path::new("/no/such/enginedefs/dir")).unwrap();
        assert!(defs.is_empty());
    }
}
