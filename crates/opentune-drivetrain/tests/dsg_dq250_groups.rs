//! Measuring-group decode fixtures for the DQ250 02E.
//!
//! The raw records are the measuring blocks read from the owner's Passat CC
//! (02E DSG) on 2026-11-30 (engine running, in Park); see
//! `/opt/nvme-fw/opentune-oncar/passat-cc-2026-11-30/`. They exercise two
//! things:
//!
//! * the shared VAG formula table decodes the real cells to the right physical
//!   values (supply voltage, solenoid currents, torque-shaped cells, a raw
//!   ASCII version string), and
//! * the measuring-block meanings from Skoda SSP 094 (pp.23-27) attach to the
//!   cells the SSP documents, while groups the SSP does not cover (e.g. 6 and
//!   30) stay **`unconfirmed`** - a plausible decoded value is not proof of a
//!   label. Several captured decodes corroborate the SSP labels: group 11
//!   cell 1 decodes to -600 Nm, the SSP's nominal-K1-torque range endpoint.
//!
//! Group 019 cell 0 (transmission fluid temperature) remains the Ross-Tech VCDS
//! wiki anchor and is checked separately with a representative record built from
//! the shared `0x1A` temperature formula, because group 019 was not in the
//! captured sweep (it truncated at group 13). The SSP labels are
//! documentation-sourced, not hardware-validated.
use opentune_drivetrain::ctrldef::ControllerDef;
use opentune_drivetrain::dsg::{decode_group, GroupLabels, MeaningState};
use std::path::Path;

/// Decode a hex string exactly as the sweep file prints the record after the
/// echoed group number.
fn rec(hex: &str) -> Vec<u8> {
    assert!(hex.len() % 2 == 0, "odd-length hex");
    (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
        .collect()
}

fn labels() -> GroupLabels {
    let p = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../ctrldefs/vag-dq250-02e.json");
    let def = ControllerDef::from_json(&std::fs::read_to_string(p).unwrap()).unwrap();
    GroupLabels::from_ctrldef(&def)
}

fn approx(a: Option<f64>, b: f64) {
    assert!(
        a.is_some_and(|v| (v - b).abs() < 1e-9),
        "expected ~{b}, got {a:?}"
    );
}

#[test]
fn captured_cells_decode_but_stay_unconfirmed() {
    let labels = labels();

    // group 5: "1120502500C1066491066491" - cells 2 and 3 are f=0x06 supply
    // voltage, 0.001 * a * b = 14.5 V.
    let g5 = decode_group(5, &rec("1120502500C1066491066491"), &labels);
    assert_eq!(g5.cells.len(), 4);
    assert_eq!(g5.cells[2].formula, 0x06);
    approx(g5.cells[2].value, 14.5);
    assert_eq!(g5.cells[2].unit, "V");
    approx(g5.cells[3].value, 14.5);

    // group 6: "112050180600178024180682" - f=0x18 current cells, 0.001*a*b.
    let g6 = decode_group(6, &rec("112050180600178024180682"), &labels);
    approx(g6.cells[1].value, 0.0);
    assert_eq!(g6.cells[1].unit, "A");
    approx(g6.cells[3].value, 0.78);
    // cell 2 is f=0x17 (duty cycle, a*b/256), now in the shared table:
    // 128 * 36 / 256 = 18.0 %. Its *meaning* stays unconfirmed (below).
    assert_eq!(g6.cells[2].formula, 0x17);
    approx(g6.cells[2].value, 18.0);
    assert_eq!(g6.cells[2].unit, "%");

    // group 11: "01A0005E300318060053000B" - cell 1 is f=0x5E, 0.1*a*(b-128).
    let g11 = decode_group(11, &rec("01A0005E300318060053000B"), &labels);
    assert_eq!(g11.cells[1].formula, 0x5E);
    approx(g11.cells[1].value, -600.0);
    assert_eq!(g11.cells[1].unit, "Nm");

    // group 30: "18053818053F1805A81805A8" - four f=0x18 current cells.
    let g30 = decode_group(30, &rec("18053818053F1805A81805A8"), &labels);
    approx(g30.cells[0].value, 0.28);
    approx(g30.cells[2].value, 0.84);

    // group 80: "5F23...1693" - f=0x5F ASCII (mechatronic version string);
    // not a scaled formula, so reported raw.
    let g80 = decode_group(
        80,
        &rec("5F2354464B2D3033302031302E31302E313020303533353131313220383530332031363933"),
        &labels,
    );
    assert_eq!(g80.cells[0].formula, 0x5F);
    assert_eq!(g80.cells[0].value, None);

    // With the SSP 094 labels in the definition, the captured groups split:
    // group 11 is fully documented (its cell 1 = nominal K1 torque matches the
    // captured -600 Nm), group 5 cell 1 (starter enable) and group 80 cell 0
    // (identification string) are documented, while groups 6 and 30 - which the
    // SSP does not cover - stay fully unconfirmed. The decoded physical values
    // above are unchanged; only the attached meanings are.
    assert_eq!(g11.cells[1].state, MeaningState::FromDefinition);
    assert_eq!(
        g11.cells[1].meaning.as_ref().unwrap().name,
        "Nominal torque of clutch K1"
    );
    assert_eq!(g5.cells[1].state, MeaningState::FromDefinition);
    assert!(
        [&g5.cells[0], &g5.cells[2], &g5.cells[3]]
            .iter()
            .all(|c| c.state == MeaningState::Unconfirmed),
        "group 5 supply-voltage cells stay unconfirmed (SSP documents only cell 1)"
    );
    assert_eq!(g80.cells[0].state, MeaningState::FromDefinition);
    for g in [&g6, &g30] {
        assert!(
            g.cells
                .iter()
                .all(|c| c.state == MeaningState::Unconfirmed && c.meaning.is_none()),
            "group {} is not covered by the SSP and stays unconfirmed",
            g.group
        );
    }
}

#[test]
fn group_019_cell_0_is_labelled_fluid_temperature() {
    let labels = labels();

    // Group 019 was not in the owner's sweep (it truncated at group 13), so
    // this record is representative, not captured: one 0x1A temperature cell
    // (the shared formula: degC = b - a), 0x50 - 0x00 = 80 degC. The point of
    // the test is that the *label* from the Ross-Tech wiki attaches to cell 0.
    let g = decode_group(19, &rec("1A0050"), &labels);
    assert_eq!(g.cells.len(), 1);
    let c = &g.cells[0];
    assert_eq!(c.state, MeaningState::FromDefinition);
    approx(c.value, 80.0);
    assert_eq!(c.unit, "\u{B0}C");
    let m = c.meaning.as_ref().expect("cell 0 meaning");
    assert_eq!(m.name, "Transmission fluid temperature");
    assert_eq!(m.unit, "\u{B0}C");
    assert_eq!(m.source, "vag-dq250-02e");

    // Group 019 cells 1-2 are now labelled from SSP 094 (control-unit and
    // multi-plate clutch oil temperature); cell 3 is not documented by the SSP
    // and stays unconfirmed.
    let g2 = decode_group(19, &rec("1A00501A00551A00501A0050"), &labels);
    assert_eq!(g2.cells[1].state, MeaningState::FromDefinition);
    assert_eq!(
        g2.cells[1].meaning.as_ref().unwrap().name,
        "Control unit temperature (G510)"
    );
    assert_eq!(g2.cells[3].state, MeaningState::Unconfirmed);
    assert!(g2.cells[3].meaning.is_none());
}

#[test]
fn ssp094_group_labels_attach_and_stay_honest() {
    let labels = labels();

    // Representative SSP-sourced labels with their units.
    assert_eq!(
        labels.get(11, 3).unwrap().name,
        "Actual clutch 1 pressure (G193)"
    );
    assert_eq!(labels.get(11, 3).unwrap().unit, "bar");
    assert_eq!(labels.get(12, 3).unwrap().unit, "bar");
    assert_eq!(labels.get(1, 3).unwrap().unit, "km/h");
    assert_eq!(labels.get(16, 0).unwrap().unit, "mm");

    // Fault snapshots are named as at-fault (not live) and the two banks differ.
    assert_eq!(
        labels.get(105, 0).unwrap().name,
        "Clutch K1 pressure (last fault)"
    );
    assert_eq!(
        labels.get(107, 0).unwrap().name,
        "Clutch K1 pressure (2nd-last fault)"
    );
    assert!(labels.get(90, 0).unwrap().notes.contains("snapshot"));

    // Anti-mislabel: 093.3 is the main-pressure valve CURRENT (A), not pressure.
    assert_eq!(
        labels.get(93, 2).unwrap().name,
        "Main-pressure valve current N217 (last fault)"
    );
    assert_eq!(labels.get(93, 2).unwrap().unit, "A");
    // Raw fork-actuator snapshots carry no unit.
    assert!(labels.get(92, 0).unwrap().unit.is_empty());
    // Oil-temperature time bins: unit deliberately left unstated; the max is degC.
    assert!(labels.get(140, 0).unwrap().unit.is_empty());
    assert_eq!(labels.get(141, 2).unwrap().unit, "\u{B0}C");

    // Deliberately NOT labelled: group-level-only identification blocks
    // (81/82/84) and undocumented live cells (group 5 voltage, group 19 cell 3).
    for (g, c) in [(81u8, 0u8), (82, 0), (84, 0), (5, 2), (19, 3)] {
        assert!(
            labels.get(g, c).is_none(),
            "group {g} cell {c} must stay unlabeled"
        );
    }
}
