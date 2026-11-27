//! The guided tasks' wording lives in [`opentune_wizard::guided`] (shared with
//! the Android binding, unit-tested there). This module only fills its facts
//! from the engines this app has: Analyze bin's report (`analyze::report`),
//! Compare's diff (`compare::diff`) and the Maps view's XDF / A2L import
//! (`maps::import_file`).

pub use opentune_wizard::guided::*;

use crate::views::analyze::report::Report;
use crate::views::compare::diff::Outcome;
use crate::views::maps::Imported;

/// The precheck facts of an Analyze bin report (`edited`: the Flash view's
/// working copy has unsaved edits).
pub fn precheck_facts(r: &Report, edited: bool) -> PrecheckFacts {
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
    PrecheckFacts {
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

/// One side of a compare, from its Analyze bin report.
pub fn side_facts(r: &Report) -> SideFacts {
    SideFacts {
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

/// What Compare's diff found, for the findings.
pub fn compare_facts(stock: SideFacts, tuned: SideFacts, o: &Outcome) -> CompareFacts {
    let has_def = o.def.is_some();
    let changed: Vec<Changed> = o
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
    let mut x = CompareFacts {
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
    };
    x.sort_changed();
    x
}

/// The facts of a Maps-view import.
pub fn import_facts(imp: &Imported) -> ImportFacts<'_> {
    ImportFacts {
        kind: imp.kind,
        title: &imp.title,
        maps: &imp.maps,
        warnings: imp.warnings.len(),
    }
}

/// Findings of the preview step of a Maps-view import.
pub fn preview_findings(imp: &Imported) -> Vec<Finding> {
    opentune_wizard::guided::preview_findings(&import_facts(imp))
}

/// Findings of the fit check of a Maps-view import (see
/// [`opentune_wizard::guided::fit_findings`]).
pub fn fit_findings(
    imp: &Imported,
    len: Option<usize>,
    a2l_base: bool,
    dump_name: &str,
) -> Vec<Finding> {
    opentune_wizard::guided::fit_findings(&import_facts(imp), len, a2l_base, dump_name)
}
