//! Ultimate-NAG52 custom CAN layer (`ctrldefs/ultimate-nag52-custom-can.json`)
//! against frames built the way the firmware builds them.
//!
//! Two independent references, neither of which reads the definition's DBC
//! start bits:
//!
//! * **Golden vectors**: the payloads below were produced by compiling the
//!   firmware's generated headers (`lib/customcan_ecus/src/*.h`,
//!   ultimate-nag52-fw @ 02562b9) with GCC on a little-endian host, setting
//!   the struct fields, and serialising `raw` with the firmware's `to_bytes`
//!   (`dst[7 - i] = raw & 0xFF`). GCC lays packed bit-fields out the same way
//!   on the ESP32 (little-endian Xtensa).
//! * **Struct builder**: [`fw`] places each field at its bit offset from the
//!   least-significant bit of the u64, in declaration order, exactly like the
//!   packed bit-field struct, then serialises big-endian. It is checked against
//!   the golden vectors first, then used to round-trip every signal.
//!
//! Validation state: synthetic-tested only. Nothing here comes from a car.
use opentune_drivetrain::ctrldef::decode::{summarize, RawFrame};
use opentune_drivetrain::ctrldef::{ControllerDef, DecodedFrame, Decoder, Severity, Value};
use std::path::Path;

fn def() -> ControllerDef {
    let p =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../ctrldefs/ultimate-nag52-custom-can.json");
    ControllerDef::from_json(&std::fs::read_to_string(p).unwrap()).unwrap()
}

/// Build a payload like the firmware: `(lsb, len, value)` fields of the packed
/// bit-field struct, OR-ed into a u64, then `to_bytes` (big-endian).
fn fw(fields: &[(u32, u32, u64)]) -> [u8; 8] {
    let mut raw: u64 = 0;
    for &(lsb, len, v) in fields {
        assert!(lsb + len <= 64, "field beyond the u64 the firmware sends");
        let mask = if len == 64 {
            u64::MAX
        } else {
            (1u64 << len) - 1
        };
        assert!(v <= mask);
        raw |= v << lsb;
    }
    raw.to_be_bytes()
}

fn hex(s: &str) -> Vec<u8> {
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
        .collect()
}

/// The struct layouts of the generated headers, as `(frame id, field, lsb,
/// len)`, declaration order. Fields that fall beyond bit 63 (`T_GEAR` of
/// 0x400, `RPM_2X_FL` of 0x300) are not on the wire and are not listed.
/// The two 2-bit enums of 0x410 stand for CTRL0/CTRL1 (bits 63/62) and
/// MIN/MAX (bits 61/60).
const LAYOUT: &[(u32, &str, u32, u32)] = &[
    // ENGINE_100: PAD 23, KD 1, PEDAL 8, RPM 16, T_OIL 8, T_COOLANT 8
    (0x100, "KD", 23, 1),
    (0x100, "PEDAL", 24, 8),
    (0x100, "RPM", 32, 16),
    (0x100, "T_OIL", 48, 8),
    (0x100, "T_COOLANT", 56, 8),
    // ENGINE_102: STATIC 16, DRIVER 16, MIN 16, MAX 16
    (0x120, "STATIC_TORQUE", 0, 16),
    (0x120, "DRIVER_TORQUE", 16, 16),
    (0x120, "MIN_TORQUE", 32, 16),
    (0x120, "MAX_TORQUE", 48, 16),
    // WHEELS_300: PAD 16, RR 16, RL 16, FR 16, (FL 16 beyond bit 63)
    (0x300, "RPM_2X_RR", 16, 16),
    (0x300, "RPM_2X_RL", 32, 16),
    (0x300, "RPM_2X_FR", 48, 16),
    // EWM_230: PAD 56, WHC 4, SPERR 1, KD 1, FPT 1, W_S 1
    (0x230, "WHC", 56, 4),
    (0x230, "SPERR", 60, 1),
    (0x230, "KD", 61, 1),
    (0x230, "FPT", 62, 1),
    (0x230, "W_S", 63, 1),
    // UN52_400: PAD 6, GB_OK 1, G_SHIFT 1, T_OEL 8, OUTPUT 16, INPUT 16,
    // PROFILE 8, A_GEAR 8, (T_GEAR 8 beyond bit 63)
    (0x400, "GB_OK", 6, 1),
    (0x400, "G_SHIFT", 7, 1),
    (0x400, "T_OEL", 8, 8),
    (0x400, "OUTPUT_RPM", 16, 16),
    (0x400, "INPUT_RPM", 32, 16),
    (0x400, "PROFILE", 48, 8),
    (0x400, "A_GEAR", 56, 8),
    // UN52_410: TRQ 16, PAD 43, TOGGLE 1, MAX 1, MIN 1, CTRL1 1, CTRL0 1
    (0x410, "TRQ_REQ_TRQ", 0, 16),
    (0x410, "TRQ_REQ_TOGGLE", 59, 1),
    (0x410, "TRQ_REQ_BOUND", 60, 2),
    (0x410, "TRQ_REQ_CTRL", 62, 2),
];

fn dec(d: &ControllerDef) -> Decoder<'_> {
    Decoder::new(d, None).unwrap()
}

fn val<'a>(f: &'a DecodedFrame, name: &str) -> &'a Value {
    &f.get(name)
        .unwrap_or_else(|| panic!("no signal {name} in {}", f.frame))
        .value
}

fn en(f: &DecodedFrame, name: &str) -> String {
    match val(f, name) {
        Value::Enum(Some(n)) => n.clone(),
        v => panic!("{name} is {v:?}"),
    }
}

#[test]
fn definition_is_clean_and_has_one_set() {
    let d = def();
    let issues = d.validate();
    assert!(
        issues.is_empty(),
        "errors or warnings: {:?}",
        issues.iter().map(|i| i.to_string()).collect::<Vec<_>>()
    );
    assert!(issues.iter().all(|i| i.severity != Severity::Error));
    let sets: Vec<&str> = d.buses.iter().map(|b| b.name.as_str()).collect();
    assert_eq!(sets, vec!["customcan"]);
    assert_eq!(d.buses[0].bitrate, 500_000);
    assert_eq!(
        dec(&d).ids(),
        vec![0x100, 0x120, 0x230, 0x300, 0x400, 0x410]
    );
    // The monitor profile has no diagnostic channel and nothing writable.
    assert!(d.diagnostics.is_empty() && d.adaptations.is_empty());
    assert!(d.matches("Ultimate-NAG52") && d.matches("UN52"));
    // Not ambiguous with the stock 722.6 definition.
    assert!(!d.matches("722.6"));
}

/// Every signal in the file is cross-checked by [`LAYOUT`] and vice versa.
#[test]
fn layout_table_covers_every_signal() {
    let d = def();
    let mut in_def: Vec<(u32, String)> = d.buses[0]
        .frames
        .iter()
        .flat_map(|f| f.signals.iter().map(move |s| (f.id, s.name.clone())))
        .collect();
    let mut in_table: Vec<(u32, String)> = LAYOUT.iter().map(|l| (l.0, l.1.to_string())).collect();
    in_def.sort();
    in_table.sort();
    assert_eq!(in_def, in_table);
}

#[test]
fn struct_builder_matches_the_compiled_headers() {
    // ENGINE_100: T_COOLANT 130, T_OIL 125, RPM 2150, PEDAL 100, KD 1.
    assert_eq!(
        fw(&[
            (56, 8, 130),
            (48, 8, 125),
            (32, 16, 2150),
            (24, 8, 100),
            (23, 1, 1)
        ])
        .to_vec(),
        hex("827D086664800000")
    );
    // ENGINE_102: STATIC 3000, DRIVER 3200, MIN 1800, MAX 3920.
    assert_eq!(
        fw(&[
            (0, 16, 3000),
            (16, 16, 3200),
            (32, 16, 1800),
            (48, 16, 3920)
        ])
        .to_vec(),
        hex("0F5007080C800BB8")
    );
    // WHEELS_300: FR 1500, RL 1490, RR 1495 (FL 1234 was set too and is lost).
    assert_eq!(
        fw(&[(48, 16, 1500), (32, 16, 1490), (16, 16, 1495)]).to_vec(),
        hex("05DC05D205D70000")
    );
    // EWM_230: WHC D (5), SPERR 1, FPT 1.
    assert_eq!(
        fw(&[(56, 4, 5), (60, 1, 1), (62, 1, 1)]).to_vec(),
        hex("5500000000000000")
    );
    // UN52_400: GB_OK 1, T_OEL 110, OUTPUT 1200, INPUT 1850, PROFILE C (1),
    // A_GEAR D2 (5) (T_GEAR D3 was set too and is lost).
    assert_eq!(
        fw(&[
            (6, 1, 1),
            (8, 8, 110),
            (16, 16, 1200),
            (32, 16, 1850),
            (48, 8, 1),
            (56, 8, 5)
        ])
        .to_vec(),
        hex("0501073A04B06E40")
    );
    assert_eq!(fw(&[(7, 1, 1)]).to_vec(), hex("0000000000000080"));
    // UN52_410: TRQ 2480, TOGGLE 1, MIN 1, CTRL0 1.
    assert_eq!(
        fw(&[(0, 16, 2480), (59, 1, 1), (61, 1, 1), (63, 1, 1)]).to_vec(),
        hex("A8000000000009B0")
    );
    // UN52_410: CTRL1 1, MAX 1.
    assert_eq!(
        fw(&[(62, 1, 1), (60, 1, 1)]).to_vec(),
        hex("5000000000000000")
    );
}

#[test]
fn golden_engine_frames() {
    let d = def();
    let dec = dec(&d);
    let f = dec.decode(0x100, false, &hex("827D086664800000")).unwrap();
    assert_eq!(f.frame, "ENGINE_100");
    assert_eq!(f.num("T_COOLANT"), Some(90.0));
    assert_eq!(f.num("T_OIL"), Some(85.0));
    assert_eq!(f.num("RPM"), Some(2150.0));
    assert_eq!(f.num("PEDAL"), Some(40.0));
    assert_eq!(val(&f, "KD"), &Value::Bool(true));
    let f = dec.decode(0x120, false, &hex("0F5007080C800BB8")).unwrap();
    assert_eq!(f.frame, "ENGINE_102");
    assert_eq!(f.num("STATIC_TORQUE"), Some(250.0));
    assert_eq!(f.num("DRIVER_TORQUE"), Some(300.0));
    assert_eq!(f.num("MIN_TORQUE"), Some(-50.0));
    assert_eq!(f.num("MAX_TORQUE"), Some(480.0));
    // Firmware 'not available' markers.
    let f = dec.decode(0x120, false, &[0xFF; 8]).unwrap();
    for s in ["STATIC_TORQUE", "DRIVER_TORQUE", "MIN_TORQUE", "MAX_TORQUE"] {
        assert_eq!(val(&f, s), &Value::Invalid, "{s}");
    }
    let f = dec
        .decode(
            0x100,
            false,
            &fw(&[
                (56, 8, 0xFF),
                (48, 8, 0xFF),
                (32, 16, 0xFFFF),
                (24, 8, 0xFF),
            ]),
        )
        .unwrap();
    for s in ["T_COOLANT", "T_OIL", "RPM", "PEDAL"] {
        assert_eq!(val(&f, s), &Value::Invalid, "{s}");
    }
    // Cold engine: raw 0 = -40 degC.
    let f = dec.decode(0x100, false, &fw(&[(56, 8, 0)])).unwrap();
    assert_eq!(f.num("T_COOLANT"), Some(-40.0));
}

#[test]
fn golden_wheel_and_selector_frames() {
    let d = def();
    let dec = dec(&d);
    let f = dec.decode(0x300, false, &hex("05DC05D205D70000")).unwrap();
    assert_eq!(f.num("RPM_2X_FR"), Some(750.0));
    assert_eq!(f.num("RPM_2X_RL"), Some(745.0));
    assert_eq!(f.num("RPM_2X_RR"), Some(747.5));
    assert!(
        f.get("RPM_2X_FL").is_none(),
        "front-left is not on the wire"
    );
    let f = dec.decode(0x230, false, &hex("5500000000000000")).unwrap();
    assert_eq!(en(&f, "WHC"), "D");
    assert_eq!(val(&f, "SPERR"), &Value::Bool(true));
    assert_eq!(val(&f, "KD"), &Value::Bool(false));
    assert_eq!(val(&f, "FPT"), &Value::Bool(true));
    assert_eq!(val(&f, "W_S"), &Value::Bool(false));
    for (raw, name) in [(6, "N"), (7, "R"), (8, "P"), (13, "P_ZW_R"), (15, "SNV")] {
        let f = dec.decode(0x230, false, &fw(&[(56, 4, raw)])).unwrap();
        assert_eq!(en(&f, "WHC"), name);
    }
}

#[test]
fn golden_tcu_status_frame() {
    let d = def();
    let dec = dec(&d);
    let f = dec.decode(0x400, false, &hex("0501073A04B06E40")).unwrap();
    assert_eq!(f.frame, "UN52_400");
    assert_eq!(en(&f, "A_GEAR"), "D2");
    assert_eq!(en(&f, "PROFILE"), "C");
    assert_eq!(f.num("INPUT_RPM"), Some(1850.0));
    assert_eq!(f.num("OUTPUT_RPM"), Some(1200.0));
    assert_eq!(f.num("T_OEL"), Some(60.0));
    assert_eq!(val(&f, "GB_OK"), &Value::Bool(true));
    assert_eq!(val(&f, "G_SHIFT"), &Value::Bool(false));
    assert!(f.get("T_GEAR").is_none(), "target gear is not on the wire");
    let f = dec.decode(0x400, false, &hex("0000000000000080")).unwrap();
    assert_eq!(val(&f, "G_SHIFT"), &Value::Bool(true));
    assert_eq!(val(&f, "GB_OK"), &Value::Bool(false));
    assert_eq!(en(&f, "A_GEAR"), "P");
    // ATF clamp at -50 degC; gear codes of set_actual_gear.
    assert_eq!(f.num("T_OEL"), Some(-50.0));
    for (raw, name) in [
        (1, "N"),
        (2, "R1"),
        (3, "R2"),
        (4, "D1"),
        (8, "D5"),
        (13, "P_FREE"),
        (255, "SNV"),
    ] {
        let f = dec.decode(0x400, false, &fw(&[(56, 8, raw)])).unwrap();
        assert_eq!(en(&f, "A_GEAR"), name);
    }
}

/// `CustomCan::set_torque_request` → wire → decode, for every control type
/// and bound, with the firmware's bit assignments.
#[test]
fn torque_request_follows_set_torque_request() {
    let d = def();
    let dec = dec(&d);
    let f = dec.decode(0x410, false, &hex("A8000000000009B0")).unwrap();
    assert_eq!(f.frame, "UN52_410");
    assert_eq!(en(&f, "TRQ_REQ_CTRL"), "normal_speed");
    assert_eq!(en(&f, "TRQ_REQ_BOUND"), "less_than");
    assert_eq!(val(&f, "TRQ_REQ_TOGGLE"), &Value::Bool(true));
    assert_eq!(f.num("TRQ_REQ_TRQ"), Some(120.0));
    let f = dec.decode(0x410, false, &hex("5000000000000000")).unwrap();
    assert_eq!(en(&f, "TRQ_REQ_CTRL"), "fast_as_possible");
    assert_eq!(en(&f, "TRQ_REQ_BOUND"), "more_than");
    assert_eq!(val(&f, "TRQ_REQ_TRQ"), &Value::Invalid);

    // (CTRL0, CTRL1) per control type, (MIN, MAX) per bound, as
    // set_torque_request writes them.
    let ctrl = [
        ((0, 0), "none"),
        ((0, 1), "fast_as_possible"),
        ((1, 0), "normal_speed"),
        ((1, 1), "back_to_demand"),
    ];
    let bound = [
        ((1, 0), "less_than"),
        ((0, 1), "more_than"),
        ((1, 1), "exact"),
    ];
    for ((c0, c1), cname) in ctrl {
        for ((min, max), bname) in bound {
            let active = cname != "none";
            // set_torque_request: no request clears the bounds and the torque.
            let (min, max, trq) = if active {
                (min, max, ((-35.5f64 + 500.0) * 4.0) as u64)
            } else {
                (0, 0, 0)
            };
            for toggle in [0, 1] {
                let data = fw(&[
                    (0, 16, trq),
                    (59, 1, toggle),
                    (60, 1, max),
                    (61, 1, min),
                    (62, 1, c1),
                    (63, 1, c0),
                ]);
                let f = dec.decode(0x410, false, &data).unwrap();
                assert_eq!(en(&f, "TRQ_REQ_CTRL"), cname);
                assert_eq!(val(&f, "TRQ_REQ_TOGGLE"), &Value::Bool(toggle == 1));
                if active {
                    assert_eq!(en(&f, "TRQ_REQ_BOUND"), bname);
                    assert_eq!(f.num("TRQ_REQ_TRQ"), Some(-35.5));
                } else {
                    assert_eq!(en(&f, "TRQ_REQ_BOUND"), "none");
                    assert_eq!(val(&f, "TRQ_REQ_TRQ"), &Value::Invalid);
                }
            }
        }
    }
}

/// Round trip every signal: walk raw values across its width (0, 1, a
/// pattern, max) with all other bits set to the inverse, place it with the
/// struct layout, decode, and read back the same raw value.
#[test]
fn every_signal_round_trips_through_the_struct_layout() {
    let d = def();
    let dec = dec(&d);
    for &(id, name, lsb, len) in LAYOUT {
        let max = if len == 64 {
            u64::MAX
        } else {
            (1u64 << len) - 1
        };
        for v in [0, 1, 0xA5A5 & max, max / 3, max] {
            // Every other field of the frame at all-ones, so a misplaced
            // signal reads the neighbours' bits.
            let mut fields = vec![(lsb, len, v)];
            for &(oid, oname, olsb, olen) in LAYOUT {
                if oid == id && oname != name {
                    fields.push((olsb, olen, (1u64 << olen) - 1));
                }
            }
            let f = dec.decode(id, false, &fw(&fields)).unwrap();
            let got = f.get(name).unwrap_or_else(|| panic!("0x{id:X} {name}"));
            assert_eq!(got.raw, v, "0x{id:X} {name} raw {v:#X}");
        }
    }
}

#[test]
fn short_frames_decode_what_fits_and_unknown_ids_are_skipped() {
    let d = def();
    let dec = dec(&d);
    // A 4-byte 0x100: coolant, oil and rpm fit; pedal and kickdown do not.
    let f = dec.decode(0x100, false, &[0x82, 0x7D, 0x08, 0x66]).unwrap();
    assert_eq!(f.num("RPM"), Some(2150.0));
    assert!(f.get("PEDAL").is_none() && f.get("KD").is_none());
    assert!(dec.decode(0x418, false, &[0; 8]).is_none());
    assert!(dec.decode(0x400, true, &[0; 8]).is_none(), "29-bit id");
}

#[test]
fn summary_of_a_synthetic_session() {
    let d = def();
    let dec = dec(&d);
    // 1-2 upshift under a torque request, toggling watchdog, 20 ms cycle.
    let mut log: Vec<(f64, u32, [u8; 8])> = Vec::new();
    for i in 0..10u64 {
        let t = i as f64 * 0.02;
        let gear = if i < 5 { 4 } else { 5 };
        log.push((
            t,
            0x100,
            fw(&[
                (56, 8, 125),
                (48, 8, 120),
                (32, 16, 1800 + i * 10),
                (24, 8, 125),
            ]),
        ));
        log.push((
            t,
            0x120,
            fw(&[
                (0, 16, 2800),
                (16, 16, 2900),
                (32, 16, 1800),
                (48, 16, 3920),
            ]),
        ));
        log.push((t, 0x400, fw(&[(6, 1, 1), (8, 8, 120), (56, 8, gear)])));
        let req = (3..6).contains(&i);
        log.push((
            t,
            0x410,
            fw(&[
                (0, 16, if req { 2400 } else { 0 }),
                (59, 1, i % 2),
                (61, 1, u64::from(req)),
                (63, 1, u64::from(req)),
            ]),
        ));
        log.push((t, 0x7E8, [0; 8]));
    }
    let (s, frames) = summarize(
        &dec,
        "customcan",
        log.iter().map(|(ts, id, data)| RawFrame {
            ts: Some(*ts),
            id: *id,
            extended: false,
            data,
        }),
    );
    assert_eq!((s.frames, s.decoded), (50, 40));
    assert_eq!(frames.len(), 40);
    let gear = &s.live["Actual gear"];
    assert_eq!((gear.counts["D1"], gear.counts["D2"]), (5, 5));
    assert_eq!(s.live["ATF temperature"].max, Some(70.0));
    let req = &s.live["Torque request"];
    assert_eq!(
        (req.min, req.max, req.invalid),
        (Some(100.0), Some(100.0), 7)
    );
    let ty = &s.live["Torque request type"];
    assert_eq!((ty.counts["normal_speed"], ty.counts["none"]), (3, 7));
    let tog = &s.per_frame["UN52_410"].signals["TRQ_REQ_TOGGLE"];
    assert_eq!((tog.counts["0"], tog.counts["1"]), (5, 5));
    assert_eq!(s.live["Engine speed"].max, Some(1890.0));
    assert_eq!(s.live["Pedal"].max, Some(50.0));
    assert_eq!(s.live["Static engine torque"].max, Some(200.0));
}
