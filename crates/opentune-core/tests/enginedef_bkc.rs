//! The shipped `enginedefs/vag-edc16-bkc.json` measuring-block profile parses,
//! selects on the real engine part number, and labels the cells of real
//! on-car capture bytes (from `/opt/nvme-fw/ot-wt/golf-idle-groups.json`) with
//! the expected names and values.
use opentune_core::enginedef::EngineMeasDef;
use opentune_core::protocol::engine_tp20::decode_group;
use std::path::Path;

fn hex(s: &str) -> Vec<u8> {
    assert!(s.len() % 2 == 0, "odd hex length");
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).expect("hex"))
        .collect()
}

fn load() -> EngineMeasDef {
    let p = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../enginedefs/vag-edc16-bkc.json");
    let text = std::fs::read_to_string(&p).expect("read enginedef");
    EngineMeasDef::from_json(&text).expect("parse enginedef")
}

#[test]
fn shipped_profile_parses_and_selects_on_part_number() {
    let d = load();
    assert_eq!(d.id, "vag-edc16-bkc");
    assert!(
        d.matches_part("03G906021PL"),
        "exact part number selects it"
    );
    assert!(d.matches_part("03G 906 021 PL"), "spaces/case ignored");
    assert!(!d.tier.is_empty(), "carries an explicit confidence tier");
    // The documented-unknown groups are left entirely unlabeled.
    for g in [14u8, 19, 24] {
        for c in 0..8u8 {
            assert!(
                d.label(g, c).is_none(),
                "group {g} cell {c} must stay unlabeled"
            );
        }
    }
    // The unknown cell 7.2 (0-based 1) and the 16 bit fields stay unlabeled.
    assert!(d.label(7, 1).is_none());
    assert!(d.label(16, 1).is_none());
    assert!(d.label(16, 2).is_none());
    assert!(d.label(25, 1).is_none());
}

#[test]
fn group_1_real_bytes_decode_and_label() {
    let d = load();
    // Real idle capture, group 1 (engine running ~882 rpm).
    let rec = hex("01692A27461A22338E05097725027A250000250000250000");
    let g = decode_group(1, &rec);
    // cell 0: formula 0x01 rpm = 0.2 * 105 * 42 = 882.
    let v = g.cells[0].value.expect("rpm value");
    assert!((v - 882.0).abs() < 0.001, "got {v}");
    assert_eq!(d.label(1, 0).unwrap().name, "Engine speed");
    assert_eq!(d.label(1, 0).unwrap().unit, "rpm");
    // cell 1: injected fuel quantity (mg/stroke), per 001.2 (quantity, not timing).
    assert_eq!(d.label(1, 1).unwrap().name, "Injected fuel quantity");
    assert_eq!(d.label(1, 1).unwrap().unit, "mg/stroke");
    // cell 2: commanded injection duration; cell 3: coolant temperature.
    assert_eq!(d.label(1, 2).unwrap().name, "Commanded injection duration");
    assert_eq!(d.label(1, 3).unwrap().name, "Coolant temperature");
}

#[test]
fn group_10_pressures_label_as_baro_and_charge() {
    let d = load();
    // Real idle capture, group 10.
    let rec = hex("31C85A12FF6212FF6021FF00250000250000250000250000");
    let g = decode_group(10, &rec);
    assert_eq!(d.label(10, 0).unwrap().name, "Measured intake air mass");
    // cell 1: barometric pressure, formula 0x12 mbar = 255*98/25 = 999.6.
    let baro = g.cells[1].value.expect("baro value");
    assert!((baro - 999.6).abs() < 0.001, "got {baro}");
    assert_eq!(d.label(10, 1).unwrap().name, "Barometric pressure");
    assert_eq!(d.label(10, 1).unwrap().unit, "mbar");
    // cell 2: measured charge pressure (absolute); cell 3: pedal.
    assert!(d.label(10, 2).unwrap().name.contains("charge pressure"));
    assert_eq!(d.label(10, 3).unwrap().name, "Accelerator pedal sensor 1");
}

#[test]
fn group_13_corrections_and_15_fuel_rate_are_labelled() {
    let d = load();
    // 013.1-4 signed per-cylinder fuel corrections.
    for c in 0..4u8 {
        let l = d.label(13, c).unwrap();
        assert!(l.name.contains("Idle fuel correction"), "{}", l.name);
        assert_eq!(l.unit, "mg/stroke");
    }
    // 015.3 fuel consumption rate L/h (capture ~0.8 L/h).
    let rec = hex("01692B347A45231404347A32250000250000250000250000");
    let g = decode_group(15, &rec);
    let fuel = g.cells[2].value.expect("fuel rate");
    assert!((fuel - 0.8).abs() < 0.001, "got {fuel}");
    assert_eq!(d.label(15, 2).unwrap().name, "Fuel consumption rate");
    assert_eq!(d.label(15, 2).unwrap().unit, "L/h");
    // 008/020 torque is N·m.
    assert_eq!(d.label(8, 1).unwrap().unit, "Nm");
    assert_eq!(d.label(20, 2).unwrap().unit, "Nm");
    // 023 injector switching-time deviation: labelled but unit left unverified.
    assert!(d
        .label(23, 0)
        .unwrap()
        .name
        .contains("switching-time deviation"));
    assert_eq!(
        d.label(23, 0).unwrap().unit,
        "",
        "023 unit is unverified on PL"
    );
}
