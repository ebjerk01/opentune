//! The first KWP2000 coding pack, `packs/ultimate-nag52` (the open-source
//! Ultimate-NAG52 TCU's configuration record, local identifier 0xFE), end to
//! end over the `opentune-udssim` server's opt-in KWP2000 local identifiers
//! (via `SimTransport` + `CoreDiag`). The record used here is the firmware's
//! own default configuration (`ultimate-nag52-fw` `src/nvs/eeprom_config.cpp`
//! @ 02562b9), not a car's.

use std::path::PathBuf;

use opentune_core::{CoreDiag, RawDiag};
use opentune_diag::coding::{
    decode, get, read_coding, set, write_coding, Addressing, CodingDef, CodingError, ParamKind,
    Protocol, WriteOptions, WriteOutcome,
};
use opentune_udssim::server::{ServerConfig, UdsServer};
use opentune_udssim::transport::SimTransport;

const LID: u8 = 0xFE;
const LEN: usize = 28;

fn nag52_def() -> CodingDef {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../packs/ultimate-nag52/coding/un52-tcm-config.json");
    let def = CodingDef::from_json(&std::fs::read_to_string(path).unwrap()).unwrap();
    def.validate().unwrap();
    def
}

/// The firmware's default `TCM_CORE_CONFIG` (packed, little-endian).
fn firmware_defaults() -> Vec<u8> {
    let mut b = Vec::with_capacity(LEN);
    b.push(0); // deprecated_is_large_nag
    b.extend_from_slice(&1000u16.to_le_bytes()); // diff_ratio
    b.extend_from_slice(&2850u16.to_le_bytes()); // wheel_circumference
    b.push(0); // is_four_matic
    b.extend_from_slice(&1000u16.to_le_bytes()); // transfer_case_high_ratio
    b.extend_from_slice(&1000u16.to_le_bytes()); // transfer_case_low_ratio
    b.push(0); // default_profile
    b.extend_from_slice(&4500u16.to_le_bytes()); // red_line_rpm_diesel
    b.extend_from_slice(&6000u16.to_le_bytes()); // red_line_rpm_petrol
    b.extend_from_slice(&[0, 0, 0, 0, 1, 1, 0, 255]); // engine..throttle angle
    b.extend_from_slice(&1000u16.to_le_bytes()); // c_eng
    b.extend_from_slice(&400u16.to_le_bytes()); // engine_drag_torque
    b.push(0); // jeep_chrysler
    assert_eq!(b.len(), LEN);
    b
}

/// A simulated TCU: KWP2000 sessions 0x81 / 0x92, local id 0xFE, and `3B`
/// accepted only in the extended session (as the firmware gates it).
fn tcu(record: Vec<u8>) -> SimTransport {
    let mut s = UdsServer::with_config(ServerConfig {
        supported_sessions: vec![0x01, 0x81, 0x92],
        ..Default::default()
    });
    s.set_local_id(LID, record);
    s.restrict_service_to_sessions(0x3B, &[0x92]);
    SimTransport::new(s)
}

#[test]
fn pack_layout_matches_the_firmware_record() {
    let def = nag52_def();
    assert_eq!(def.addressing.protocol(), Protocol::Kwp2000);
    assert_eq!(
        def.addressing,
        Addressing::KwpLocalId {
            local_ids: vec![LID],
            session: 0x92,
            lengths: vec![LEN],
            applies_after_restart: true,
        }
    );
    assert!(!def.requires_security);
    assert_eq!(def.params.len(), 19);
    // No overlaps; everything inside the 28 bytes; byte 0 (deprecated) unused.
    let mut used = std::collections::HashSet::new();
    for p in &def.params {
        assert_eq!(p.bit, 0, "{}: the record has no bit fields", p.name);
        assert!(p.len == 8 || p.len == 16, "{}", p.name);
        for i in 0..p.len as usize {
            let abs = p.byte * 8 + i;
            assert!(
                (8..LEN * 8).contains(&abs),
                "{} outside bytes 1..=27",
                p.name
            );
            assert!(used.insert(abs), "{} overlaps another parameter", p.name);
        }
    }
    assert_eq!(used.len(), (LEN - 1) * 8, "bytes 1..=27 fully covered");
}

#[test]
fn firmware_defaults_decode_as_the_firmware_states() {
    let def = nag52_def();
    let mut io = tcu(firmware_defaults());
    let mut diag = CoreDiag::new(&mut io, 1000);
    let c = read_coding(&mut diag, &def).unwrap();
    let want = [
        ("Differential ratio", 1000),
        ("Wheel circumference", 2850),
        ("4MATIC", 0),
        ("Transfer case high ratio", 1000),
        ("Transfer case low ratio", 1000),
        ("Default profile", 0),
        ("Redline RPM (diesel)", 4500),
        ("Redline RPM (petrol)", 6000),
        ("Engine type", 0),
        ("EGS CAN layer", 0),
        ("Shifter style", 0),
        ("GPIO usage", 0),
        ("Input sensor pulses/rev", 1),
        ("Output pulse width per km/h", 1),
        ("General MOSFET usage", 0),
        ("Throttle valve max opening angle", 255),
        ("Engine torque constant (c_eng)", 1000),
        ("Engine drag torque", 400),
        ("Jeep/Chrysler", 0),
    ];
    for (name, v) in want {
        assert_eq!(get(&def, &c, name).unwrap(), v, "{name}");
    }
    let dec = decode(&def, &c).unwrap();
    let label = |n: &str| dec.iter().find(|p| p.name == n).unwrap().label.clone();
    assert_eq!(label("Default profile"), "Standard");
    assert_eq!(label("Engine type"), "Diesel");
    assert_eq!(label("Shifter style"), "Tiptronic (+/-)");
    // Only readDataByLocalIdentifier went to the module.
    assert_eq!(io.trace().requests(), vec![&[0x21, LID][..]]);
}

#[test]
fn every_option_encodes_alone() {
    let def = nag52_def();
    let mut io = tcu(firmware_defaults());
    let base = read_coding(&mut CoreDiag::new(&mut io, 1000), &def).unwrap();
    for p in &def.params {
        let values: Vec<u64> = match p.kind {
            ParamKind::Enum => p.options.iter().map(|o| o.value).collect(),
            _ => vec![0, (1u64 << p.len) - 1],
        };
        for v in values {
            let e = set(&def, &base, &p.name, v).unwrap();
            assert_eq!(get(&def, &e, &p.name).unwrap(), v, "{}", p.name);
            let ch = opentune_diag::coding::diff_params(&def, &base, &e).unwrap();
            assert!(ch.iter().all(|c| c.name == p.name), "{}", p.name);
            // Byte 0 is never touched.
            assert_eq!(e.blocks[0].bytes[0], base.blocks[0].bytes[0]);
        }
    }
}

#[test]
fn write_needs_the_kwp_session_then_verifies() {
    let def = nag52_def();
    let mut io = tcu(firmware_defaults());
    {
        let mut diag = CoreDiag::new(&mut io, 1000);
        let base = read_coding(&mut diag, &def).unwrap();
        let want = set(&def, &base, "Differential ratio", 3070).unwrap();

        // Default session: the module refuses 3B; the write reports the
        // uncertain block, nothing changes.
        let rep = write_coding(&mut diag, &def, &base, &want, &WriteOptions::default()).unwrap();
        assert!(
            matches!(
                rep.outcome,
                WriteOutcome::WriteError {
                    uncertain_did: 0xFE,
                    ..
                }
            ),
            "{:?}",
            rep.outcome
        );
        assert!(rep.written.is_empty());

        // The session the definition names (what the native panel starts).
        let s = def.addressing.kwp_session().unwrap();
        assert_eq!(&diag.request(&[0x10, s]).unwrap()[..2], &[0x50, 0x92]);
        let rep = write_coding(&mut diag, &def, &base, &want, &WriteOptions::default()).unwrap();
        // The simulator applies at once, so the read-back equals the target.
        assert_eq!(rep.outcome, WriteOutcome::Verified);
        assert_eq!(rep.written, vec![0x00FE]);
        assert_eq!(rep.backup.blocks[0].bytes, firmware_defaults());
        assert_eq!(rep.param_changes.len(), 1);
    }
    let rec = io.server().local_id(LID).unwrap().to_vec();
    assert_eq!(&rec[1..3], &3070u16.to_le_bytes());
    let mut rest = firmware_defaults();
    rest[1..3].copy_from_slice(&3070u16.to_le_bytes());
    assert_eq!(rec, rest, "only the edited field changed");
    // On the wire: KWP2000 services only, whole 28-byte record written.
    let reqs = io.trace().requests();
    let sids: Vec<u8> = reqs.iter().map(|r| r[0]).collect();
    assert!(
        sids.iter().all(|s| [0x10, 0x21, 0x3B].contains(s)),
        "{sids:02X?}"
    );
    let w: Vec<&&[u8]> = reqs.iter().filter(|r| r[0] == 0x3B).collect();
    assert_eq!(w.len(), 2, "the refused attempt and the real write");
    assert!(w.iter().all(|r| r.len() == 2 + LEN && r[1] == LID));
}

#[test]
fn a_record_of_another_firmware_length_is_refused() {
    let def = nag52_def();
    let mut short = firmware_defaults();
    short.pop(); // an older layout without the last field
    let mut io = tcu(short);
    let mut diag = CoreDiag::new(&mut io, 1000);
    assert!(matches!(
        read_coding(&mut diag, &def),
        Err(CodingError::ShapeMismatch(m)) if m.contains("27 byte(s)")
    ));
}
