//! Diesel map-shape **signature library** for the single-image finder.
//!
//! [`find_maps`](super::find_maps) locates calibration tables and classifies
//! each *axis* by its raw values ([`AxisKind`]). It does not, on its own, know
//! that an rpm × pressure table *shaped like a torque limiter* probably is one.
//! This module adds that knowledge as **data**: a table of the common Bosch
//! EDC16/EDC17 diesel maps, each described by the axis roles it is built on, a
//! typical cell shape, an output unit and the **generic, publicly-documented
//! Bosch A2L label** usually given to that map. The classifier ([`map_hints`])
//! consults the table and tags a detected region with any signature it fits.
//!
//! ## This is a heuristic, not an address book
//!
//! Every entry here is a *generic Bosch-EDC convention* — the label names,
//! axis roles and rough shapes that are documented publicly across the EDC16/17
//! family. They are used only as **classification hints**: a match means the
//! region *looks like* that kind of map, so the candidate is offered that label
//! as a starting point. It is **never** a verified per-ECU address or a claim
//! that the map is at that offset in a particular software. A map shape alone
//! cannot tell, say, a rail-pressure target from an injection-timing map when
//! both are rpm × injected-quantity grids, so several labels may be offered for
//! one region; all are candidates. Confirm against a real definition or an A2L
//! before any read or write. The matcher works purely from the axis *kinds*
//! and cell shape the finder already extracted; it reads no ECU-specific data.
//!
//! ## Adding shapes
//!
//! Add a [`DieselSignature`] to [`DIESEL_SIGNATURES`]. No code changes are
//! needed — the matcher is generic over the table, so new shapes "drop in".

use super::{AxisCandidate, AxisKind};

/// The axis roles a signature is built on. Axes are matched **unordered**: the
/// finder's x/y (fast/slow) orientation is not fixed across softwares, so a
/// `Grid(a, b)` matches a candidate whose two axes are `{a, b}` in either order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SigAxes {
    /// A 2-D map with two input axes.
    Grid(AxisKind, AxisKind),
    /// A 1-D curve with a single input axis.
    Curve(AxisKind),
}

impl SigAxes {
    /// Human description of the input axes, e.g. `rpm x pressure`.
    pub fn describe(self) -> String {
        match self {
            SigAxes::Grid(a, b) => format!("{} x {}", a.as_str(), b.as_str()),
            SigAxes::Curve(a) => a.as_str().to_string(),
        }
    }

    fn matches(self, x: AxisKind, y: Option<AxisKind>) -> bool {
        match (self, y) {
            (SigAxes::Curve(k), None) => k == x,
            (SigAxes::Grid(a, b), Some(yy)) => (a == x && b == yy) || (a == yy && b == x),
            _ => false,
        }
    }
}

/// One known Bosch-EDC diesel map shape (a generic, public convention).
#[derive(Debug, Clone, Copy)]
pub struct DieselSignature {
    /// The generic Bosch A2L label name(s) usually given to this map. A
    /// *candidate* label only — not a per-ECU address.
    pub a2l_name: &'static str,
    /// What the map does, in plain words.
    pub role: &'static str,
    /// Which EDC family this shape is seen on.
    pub family: &'static str,
    /// The input axis roles (matched unordered).
    pub axes: SigAxes,
    /// The physical unit of the map's output cells.
    pub output_unit: &'static str,
    /// Typical cell shapes `(a, b)`, unordered. Empty = any shape (e.g. a
    /// curve whose length varies widely).
    pub typical_dims: &'static [(u32, u32)],
}

impl DieselSignature {
    /// One-line heuristic hint for this signature, always marked unverified.
    pub fn hint(&self) -> String {
        format!(
            "Bosch {} diesel shape (HEURISTIC, candidate label — NOT a verified address): \
             {} — {} ({} -> {})",
            self.family,
            self.a2l_name,
            self.role,
            self.axes.describe(),
            self.output_unit
        )
    }
}

/// The signature table. Generic Bosch EDC16/EDC17 diesel conventions; see the
/// module docs — names/shapes are public heuristics, used as candidate labels.
///
/// Several entries share the rpm × injected-quantity shape on purpose: a grid
/// of that shape genuinely cannot be told apart by shape alone, so all of them
/// are offered as candidates for such a region.
pub static DIESEL_SIGNATURES: &[DieselSignature] = &[
    // --- Torque path -------------------------------------------------------
    DieselSignature {
        a2l_name: "EngPrt_trqLimP_MAP / CoEng_trqLimAP_MAP",
        role: "torque limiter (engine-protection / ambient-pressure ceiling on torque)",
        family: "EDC16/17",
        axes: SigAxes::Grid(AxisKind::RpmLike, AxisKind::PressureLike),
        output_unit: "Nm",
        // EDC16 often ~4x24; EDC17 often ~16x8.
        typical_dims: &[(4, 24), (16, 8), (8, 16), (8, 8)],
    },
    DieselSignature {
        a2l_name: "(driver-wish / pedal-to-torque)",
        role: "driver wish (requested torque from pedal and engine speed)",
        family: "EDC16/17",
        axes: SigAxes::Grid(AxisKind::PercentLike, AxisKind::RpmLike),
        output_unit: "Nm",
        typical_dims: &[(16, 16), (12, 16), (16, 12), (16, 20)],
    },
    DieselSignature {
        a2l_name: "CnvSet_trq2qRgn1_MAP",
        role: "torque-to-injection-quantity conversion",
        family: "EDC16/17",
        axes: SigAxes::Curve(AxisKind::LoadLike),
        output_unit: "mg/stroke",
        typical_dims: &[], // curve length varies widely
    },
    // --- Rail pressure -----------------------------------------------------
    DieselSignature {
        a2l_name: "Rail_pSetPointBase1_MAP",
        role: "rail-pressure target (base)",
        family: "EDC16/17",
        axes: SigAxes::Grid(AxisKind::RpmLike, AxisKind::LoadLike),
        output_unit: "bar",
        typical_dims: &[(16, 16), (12, 16), (16, 12)],
    },
    DieselSignature {
        a2l_name: "Rail_pSetPointMax_MAP",
        role: "rail-pressure limit (maximum)",
        family: "EDC16/17",
        axes: SigAxes::Grid(AxisKind::RpmLike, AxisKind::LoadLike),
        output_unit: "bar",
        typical_dims: &[(16, 16), (12, 16), (16, 12)],
    },
    // --- Fuelling / smoke --------------------------------------------------
    DieselSignature {
        a2l_name: "(smoke / air-mass limiter)",
        role: "smoke limiter (max injected quantity vs air mass and engine speed)",
        family: "EDC16/17",
        axes: SigAxes::Grid(AxisKind::LoadLike, AxisKind::RpmLike),
        output_unit: "mg/stroke",
        typical_dims: &[(16, 16), (16, 12), (12, 16)],
    },
    DieselSignature {
        a2l_name: "InjVlv_tiET_MAP",
        role: "injection duration (energising time)",
        family: "EDC16/17",
        axes: SigAxes::Grid(AxisKind::RpmLike, AxisKind::LoadLike),
        output_unit: "us",
        typical_dims: &[(16, 16), (12, 16), (16, 12)],
    },
    DieselSignature {
        // Common-rail injector characteristic: energising time (or delivered
        // quantity) as a function of rail pressure and desired injected
        // quantity. A CR-specific shape (rail pressure x IQ); e.g. the six
        // 16x20 injector tables in the shipped Mercedes EDC15C6-CR def.
        a2l_name: "(injector characteristic: energising time / quantity vs rail pressure)",
        role: "injector energising-time / quantity characteristic (common rail)",
        family: "EDC15/16/17",
        axes: SigAxes::Grid(AxisKind::PressureLike, AxisKind::LoadLike),
        output_unit: "us",
        typical_dims: &[(16, 20), (16, 16), (12, 16)],
    },
    DieselSignature {
        a2l_name: "(SOI / main-injection timing)",
        role: "start-of-injection / main-injection timing",
        family: "EDC16/17",
        axes: SigAxes::Grid(AxisKind::RpmLike, AxisKind::LoadLike),
        output_unit: "degCrs",
        typical_dims: &[(16, 16), (12, 16), (16, 12)],
    },
    // --- Air path ----------------------------------------------------------
    DieselSignature {
        // Charge-pressure (boost) setpoint; drives the VNT/wastegate control.
        // e.g. the "boost pressure target" map in the shipped Mercedes
        // EDC15C6-CR def. Shares rpm x IQ with the rail/fuelling family.
        a2l_name: "(charge-pressure / boost setpoint)",
        role: "boost / charge-pressure target",
        family: "EDC15/16/17",
        axes: SigAxes::Grid(AxisKind::RpmLike, AxisKind::LoadLike),
        output_unit: "hPa",
        typical_dims: &[(16, 16), (12, 12), (12, 16)],
    },
    DieselSignature {
        // Boost-pressure-indexed smoke / injected-quantity limiter: the classic
        // Mercedes/EDC15-CR smoke limiter (max IQ vs engine speed and charge-air
        // pressure), distinct from the air-mass-indexed EDC16/17 variant above.
        a2l_name: "(smoke / IQ limiter, boost-pressure indexed)",
        role: "smoke limiter (max injected quantity vs engine speed and boost pressure)",
        family: "EDC15/16/17",
        axes: SigAxes::Grid(AxisKind::RpmLike, AxisKind::PressureLike),
        output_unit: "mg/stroke",
        typical_dims: &[(16, 16), (12, 16), (16, 12)],
    },
];

/// At most this many signatures are offered for a single region (the rpm ×
/// injected-quantity family is large; more than a handful is just noise).
const MAX_MATCHES: usize = 6;

/// `true` when `a` and `b` are within a factor of two of each other, exclusive
/// of exactly 2x: a shape half (or double) a signature's size is "too far" to
/// be called that map, so e.g. an 8x6 grid does not match a 12x16 rail shape.
fn within_2x(a: u32, b: u32) -> bool {
    let (lo, hi) = (a.min(b), a.max(b));
    lo > 0 && hi < lo * 2
}

/// Whether a `rows x cols` candidate is shape-compatible with a signature.
/// An empty `typical_dims` is a wildcard (any shape matches).
fn dims_match(typical: &[(u32, u32)], rows: u32, cols: u32) -> bool {
    if typical.is_empty() {
        return true;
    }
    let (clo, chi) = (rows.min(cols), rows.max(cols));
    typical.iter().any(|&(a, b)| {
        let (slo, shi) = (a.min(b), a.max(b));
        within_2x(clo, slo) && within_2x(chi, shi)
    })
}

/// Match the signature library against a detected region.
///
/// Returns the signatures whose axis roles match the region's axes (unordered)
/// **and** whose typical shape is compatible with `rows x cols`. The result is
/// a set of *heuristic candidate labels*, never a verified identification; see
/// the module docs. `x`/`y` are the region's axes; `y` is `None` for a curve.
pub fn match_signatures(
    x: &AxisCandidate,
    y: Option<&AxisCandidate>,
    rows: u32,
    cols: u32,
) -> Vec<&'static DieselSignature> {
    // An unrecognised axis carries no role evidence: do not guess a diesel map
    // from axes the finder could not classify.
    if x.kind == AxisKind::Unknown || y.is_some_and(|a| a.kind == AxisKind::Unknown) {
        return Vec::new();
    }
    let yk = y.map(|a| a.kind);
    DIESEL_SIGNATURES
        .iter()
        .filter(|s| s.axes.matches(x.kind, yk) && dims_match(s.typical_dims, rows, cols))
        .take(MAX_MATCHES)
        .collect()
}

/// The heuristic hint lines for a detected region (one per matching signature).
pub fn signature_hints(
    x: &AxisCandidate,
    y: Option<&AxisCandidate>,
    rows: u32,
    cols: u32,
) -> Vec<String> {
    match_signatures(x, y, rows, cols)
        .into_iter()
        .map(DieselSignature::hint)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use opentune_core::ecudef::Endian;

    fn axis(kind: AxisKind) -> AxisCandidate {
        AxisCandidate {
            address: 0,
            count: 16,
            width: 2,
            signed: false,
            endian: Endian::Big,
            values: vec![0, 1],
            quality: 1.0,
            kind,
            hint: String::new(),
        }
    }

    #[test]
    fn rpm_pressure_small_grid_is_a_torque_limiter() {
        let sigs = match_signatures(
            &axis(AxisKind::PressureLike),
            Some(&axis(AxisKind::RpmLike)),
            8,
            8,
        );
        assert!(sigs.iter().any(|s| s.a2l_name.contains("EngPrt_trqLimP")));
        // rpm x pressure is unique to the torque limiter in the table.
        assert_eq!(sigs.len(), 1);
    }

    #[test]
    fn rpm_load_16x16_offers_the_rail_and_fuelling_family() {
        let sigs = match_signatures(
            &axis(AxisKind::RpmLike),
            Some(&axis(AxisKind::LoadLike)),
            16,
            16,
        );
        assert!(sigs.iter().any(|s| s.a2l_name == "Rail_pSetPointBase1_MAP"));
        assert!(sigs.iter().any(|s| s.a2l_name == "InjVlv_tiET_MAP"));
        // Several candidates share this shape; that is expected and honest.
        assert!(sigs.len() >= 3);
    }

    #[test]
    fn small_rpm_load_grid_is_not_called_a_16x16_rail_map() {
        // 8x6 is too far from the ~16x16 rail/fuelling shapes.
        let sigs = match_signatures(
            &axis(AxisKind::RpmLike),
            Some(&axis(AxisKind::LoadLike)),
            8,
            6,
        );
        assert!(sigs.is_empty());
    }

    #[test]
    fn rpm_pressure_large_grid_is_the_boost_smoke_limiter() {
        // 16x16 rpm x pressure is too big for the ~4x24/16x8 torque limiter but
        // matches the boost-pressure-indexed smoke limiter (Mercedes/EDC15-CR).
        let sigs = match_signatures(
            &axis(AxisKind::RpmLike),
            Some(&axis(AxisKind::PressureLike)),
            16,
            16,
        );
        assert!(sigs
            .iter()
            .any(|s| s.a2l_name.contains("boost-pressure indexed")));
        assert!(sigs.iter().all(|s| !s.a2l_name.contains("EngPrt_trqLimP")));
    }

    #[test]
    fn rail_pressure_by_quantity_is_the_injector_characteristic() {
        // rail pressure x IQ (16x20) is the CR injector energising-time map.
        let sigs = match_signatures(
            &axis(AxisKind::PressureLike),
            Some(&axis(AxisKind::LoadLike)),
            16,
            20,
        );
        assert!(sigs
            .iter()
            .any(|s| s.a2l_name.contains("injector characteristic")));
        // pressure x load is unique to the injector characteristic in the table.
        assert_eq!(sigs.len(), 1);
    }

    #[test]
    fn rpm_load_grid_includes_the_boost_target() {
        let sigs = match_signatures(
            &axis(AxisKind::RpmLike),
            Some(&axis(AxisKind::LoadLike)),
            12,
            12,
        );
        assert!(sigs.iter().any(|s| s.a2l_name.contains("boost setpoint")));
    }

    #[test]
    fn unknown_axis_yields_no_signature() {
        let sigs = match_signatures(
            &axis(AxisKind::Unknown),
            Some(&axis(AxisKind::RpmLike)),
            16,
            16,
        );
        assert!(sigs.is_empty());
    }

    #[test]
    fn every_hint_is_marked_heuristic() {
        for s in DIESEL_SIGNATURES {
            let h = s.hint();
            assert!(h.contains("HEURISTIC"));
            assert!(h.contains("NOT a verified address"));
        }
    }
}
