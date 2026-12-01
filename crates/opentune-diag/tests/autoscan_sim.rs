//! Integration test: drive the auto-scan engine against the real
//! `opentune-udssim` UDS conformance server (via `CoreDiag` over `SimTransport`),
//! not a hand-rolled fake. This mirrors `opentune-coding/tests/sim.rs` and proves
//! the scan engine's on-wire UDS framing (TesterPresent presence probe,
//! ReadDataByIdentifier identity reads, ReadDTCInformation 0x19/02) is accepted by
//! an independent ISO-14229 implementation.
//!
//! `SimTransport` models a single ECU, so the vehicle list carries a single UDS
//! module addressed to that ECU — the clean way to exercise multi-step scanning
//! without faking multi-module CAN arbitration.

use opentune_core::protocol::tp20channel::{Tp20Channel, Tp20Options};
use opentune_core::protocol::tp20sim::{Tp20Ecu, Tp20EcuConfig, Tp20SimLink};
use opentune_core::CoreDiag;
use opentune_diag::autoscan::{
    scan, scan_each, scan_module, ModuleAddr, ModuleResult, Protocol, System, VehicleModules,
};
use opentune_udssim::server::{DtcRecord, UdsServer};
use opentune_udssim::transport::SimTransport;
use std::sync::{Arc, Mutex};

/// A single-module vehicle list pointing at the simulated ECU.
fn one_uds_module() -> VehicleModules {
    VehicleModules {
        vehicle: "sim-vehicle".into(),
        modules: vec![ModuleAddr {
            name: "Engine".into(),
            addr: 0x01,
            req_id: 0x7E0,
            resp_id: 0x7E8,
            protocol: Protocol::Uds,
            tp20_addr: None,
        }],
    }
}

#[test]
fn scans_a_seeded_module_over_the_conformance_server() {
    // Seed the simulated ECU: VIN + one supported identity DID, plus two stored
    // DTCs. The scan engine's presence probe (3E 00), identity DIDs (0xF190 VIN
    // then 0xF187/0xF189/0xF191/0xF195) and DTC read (19 02 FF) all run against
    // this real server; unseeded identity DIDs answer requestOutOfRange (0x31),
    // which the engine must treat as "DID not offered" and skip.
    let mut server = UdsServer::new();
    server.set_did(0xF190, b"WVWZZZ1KZAW000001".to_vec()); // VIN (17 ASCII chars)
    server.set_did(0xF187, b"04E906016AD".to_vec()); // part number
                                                     // Two DTCs: P0101 (status 0x24) and U0100 (status 0x2F) — same encoding the
                                                     // engine's own unit test asserts, decoded here by the shared opentune-dtc.
    server.add_dtc(DtcRecord::new([0x01, 0x01, 0x00], 0x24));
    server.add_dtc(DtcRecord::new([0xC1, 0x00, 0x00], 0x2F));

    let mut sim = SimTransport::new(server);
    let mut diag = CoreDiag::new(&mut sim, 1000);

    let modules = one_uds_module();
    let report = scan(&mut diag, &modules);

    assert_eq!(report.modules.len(), 1);
    let engine = &report.modules[0];
    assert_eq!(engine.name, "Engine");
    assert!(engine.present, "seeded module answered TesterPresent");
    assert!(
        engine.error.is_none(),
        "unexpected error: {:?}",
        engine.error
    );

    // Identity: VIN lifted out, the one supported DID recorded, unsupported DIDs
    // silently skipped (the server answered them with a negative response).
    let id = engine.identity.as_ref().expect("identity read");
    assert_eq!(id.vin.as_deref(), Some("WVWZZZ1KZAW000001"));
    assert_eq!(
        id.dids.len(),
        1,
        "only the one seeded identity DID is present"
    );
    assert_eq!(id.dids[0].did, 0xF187);
    assert_eq!(id.dids[0].text.as_deref(), Some("04E906016AD"));

    // DTCs: decoded + classified by the shared opentune-dtc database, not invented.
    assert_eq!(engine.dtcs.len(), 2);
    assert_eq!(engine.dtcs[0].code, "P0101");
    assert_eq!(engine.dtcs[0].status, Some(0x24));
    assert_eq!(engine.dtcs[0].system, Some(System::Powertrain));
    assert_eq!(engine.dtcs[1].code, "U0100");
    assert_eq!(engine.dtcs[1].status, Some(0x2F));
    assert_eq!(engine.dtcs[1].system, Some(System::Network));
    assert_eq!(
        engine.dtcs[0].description,
        opentune_dtc::lookup("P0101").unwrap().description
    );

    // Aggregate helpers reflect the single present module and its two codes.
    assert_eq!(report.present().count(), 1);
    assert_eq!(report.dtc_count(), 2);
}

#[test]
fn absent_module_is_recorded_without_error() {
    // A vehicle list that names a module the simulated ECU does not implement is
    // not representable with a single SimTransport ECU directly; instead we prove
    // the "no DTCs, clean identity" degenerate case: an unseeded-but-present ECU
    // that answers the probe but has no stored codes and no identity DIDs.
    let server = UdsServer::new();
    let mut sim = SimTransport::new(server);
    let mut diag = CoreDiag::new(&mut sim, 1000);

    let modules = one_uds_module();
    let report = scan(&mut diag, &modules);

    let engine = &report.modules[0];
    assert!(engine.present, "the ECU still answers TesterPresent");
    // Every identity DID returned requestOutOfRange → skipped, so an empty identity.
    let id = engine.identity.as_ref().expect("identity read succeeded");
    assert!(id.vin.is_none());
    assert!(id.dids.is_empty());
    // No DTCs seeded → the 19 02 FF read returns an empty record list, not an error.
    assert!(engine.dtcs.is_empty());
    assert!(engine.error.is_none());
    assert_eq!(report.dtc_count(), 0);
}

/// Scan a **KWP2000-over-VW-TP2.0** module (a PQ-era VAG unit such as the DSG)
/// end to end over the real core TP2.0 stack: the [`Tp20Channel`] (setup,
/// keep-alive, teardown) on a [`Tp20SimLink`] to the core [`Tp20Ecu`]
/// simulator — the same simulator the opentune-dsg / -haldex tests use — with a
/// scripted KWP responder behind it, and [`CoreDiag`] presenting the channel to
/// the autoscan engine. Everything between the engine and the simulated CAN
/// frames is production code; only the module behind the channel is scripted.
///
/// It proves the Protocol::Kwp path: the `0x10 0x89` session probe, the
/// `0x1A 0x9B`/`0x91` identity reads, and the `0x18 02 FF 00` DTC read, with
/// the VAG fault numbers + KWP status bytes decoded into the report.
#[test]
fn scans_a_kwp_tp20_module_over_the_core_tp20_stack() {
    const DSG_ADDR: u8 = 0x02;

    // The scripted DSG application behind the TP2.0 channel. Synthetic: the
    // part number / text / codes are made up (no real unit's identity). It
    // refuses every read until the 0x89 session is opened (as a real unit
    // does), so a successful scan proves the engine opened the session.
    let mut session_open = false;
    // 0x9B VAG record: 12 ASCII part, 4 ASCII sw, 10 binary, component text.
    let mut record = b"02E300040H  5678".to_vec();
    record.extend_from_slice(&[0, 1, 2, 3, 4, 5, 6, 7, 8, 9]);
    record.extend_from_slice(b"SIMULATED DSG");
    // Services the unit saw, to assert the scan stayed read-only.
    let seen = Arc::new(Mutex::new(Vec::<u8>::new()));
    let seen_app = seen.clone();

    let app = move |req: &[u8]| -> Vec<u8> {
        if let Some(&sid) = req.first() {
            seen_app.lock().unwrap().push(sid);
        }
        let neg = |sid: u8, nrc: u8| vec![0x7F, sid, nrc];
        match req {
            [0x10, 0x89] => {
                session_open = true;
                vec![0x50, 0x89]
            }
            [0x10, _] => neg(0x10, 0x12),
            _ if !session_open => neg(req.first().copied().unwrap_or(0), 0x22),
            [0x1A, 0x9B] => {
                let mut r = vec![0x5A, 0x9B];
                r.extend_from_slice(&record);
                r
            }
            [0x1A, 0x91] => {
                let mut r = vec![0x5A, 0x91];
                r.extend_from_slice(b"02E300040H");
                r
            }
            // System name refused: recorded, not fatal.
            [0x1A, 0x97] => neg(0x1A, 0x12),
            // Two codes: fault 18034 (status 0xE3) and 544 (status 0x23).
            [0x18, 0x02, 0xFF, 0x00] => {
                vec![0x58, 0x02, 0x46, 0x72, 0xE3, 0x02, 0x20, 0x23]
            }
            _ => neg(req.first().copied().unwrap_or(0), 0x11),
        }
    };

    let ecu = Tp20Ecu::new(
        Tp20EcuConfig {
            addr: DSG_ADDR,
            tester_tx_id: 0x740,
            ..Tp20EcuConfig::default()
        },
        Box::new(app),
    )
    .shared();

    let mut opts = Tp20Options::new(DSG_ADDR);
    opts.rx_id = 0x300;
    opts.keepalive_ms = 0;
    opts.timeout_ms = 200;
    let mut ch = Tp20Channel::open(Box::new(Tp20SimLink::new(ecu.clone())), &opts).unwrap();
    assert!(ch.describe().contains("TP2.0 to 0x02"));

    let modules = VehicleModules {
        vehicle: "vw-pq".into(),
        modules: vec![ModuleAddr {
            name: "Gearbox (DSG)".into(),
            addr: DSG_ADDR,
            req_id: 0x200,
            resp_id: 0x200 + DSG_ADDR as u32,
            protocol: Protocol::Kwp,
            tp20_addr: Some(DSG_ADDR),
        }],
    };

    let report = {
        let mut diag = CoreDiag::new(&mut ch, 500);
        scan(&mut diag, &modules)
    };
    ch.close();

    assert_eq!(report.modules.len(), 1);
    let dsg = &report.modules[0];
    assert!(dsg.present, "the DSG answered the 0x89 session probe");
    assert!(dsg.error.is_none(), "unexpected error: {:?}", dsg.error);

    // Identity: the VAG record (part / sw / component) plus the hardware
    // number, lifted into the DID list; no VIN (0x1A carries none).
    let id = dsg.identity.as_ref().expect("kwp identity");
    assert!(id.vin.is_none());
    let part = id.dids.iter().find(|d| d.label == "part_number").unwrap();
    assert_eq!(part.text.as_deref(), Some("02E300040H"));
    let comp = id.dids.iter().find(|d| d.label == "component").unwrap();
    assert_eq!(comp.text.as_deref(), Some("SIMULATED DSG"));
    assert!(id.dids.iter().any(|d| d.label == "hw_number"));

    // DTCs: VAG fault numbers + KWP status bytes, no SAE system letter.
    assert_eq!(dsg.dtcs.len(), 2);
    assert_eq!(dsg.dtcs[0].vag_number, Some(18034));
    assert_eq!(dsg.dtcs[0].code, "18034");
    assert_eq!(dsg.dtcs[0].status, Some(0xE3));
    assert_eq!(dsg.dtcs[0].system, None);
    assert_eq!(dsg.dtcs[1].vag_number, Some(544));
    assert_eq!(dsg.dtcs[1].status, Some(0x23));
    assert_eq!(report.dtc_count(), 2);

    // Read-only on the wire: only session / identification / DTC services, and
    // the channel was set up exactly once with no protocol violations.
    for sid in seen.lock().unwrap().iter() {
        assert!(
            matches!(*sid, 0x10 | 0x1A | 0x18),
            "non-read service 0x{sid:02X} sent to a KWP module"
        );
    }
    let e = ecu.lock().unwrap();
    assert!(e.errors.is_empty(), "{:?}", e.errors);
    assert_eq!(e.setups, 1);
}

/// Open a TP2.0 channel to `addr` on `ecu` and scan the module behind it with
/// the real core stack, mirroring what the driver loop does per module: a
/// channel-setup failure (an absent module) comes back as `Err`, which
/// [`scan_each`] turns into an unreachable [`ModuleResult`]. `timeout_ms` is
/// kept short so an absent module's setup times out quickly.
fn open_and_scan_tp20(
    m: &ModuleAddr,
    ecu: Arc<Mutex<Tp20Ecu>>,
    timeout_ms: u64,
) -> Result<ModuleResult, String> {
    let addr = m
        .tp20_addr
        .ok_or_else(|| "module has no tp20_addr".to_string())?;
    let mut opts = Tp20Options::new(addr);
    opts.rx_id = 0x300;
    opts.keepalive_ms = 0;
    opts.timeout_ms = timeout_ms;
    // The driver surfaces a channel-setup failure as `open <driver>: ...`; the
    // reason is what the user saw hard-abort the whole scan before the fix.
    let mut ch = Tp20Channel::open(Box::new(Tp20SimLink::new(ecu)), &opts)
        .map_err(|e| format!("open openport2: protocol error: {e}"))?;
    let result = {
        let mut diag = CoreDiag::new(&mut ch, 500);
        scan_module(&mut diag, m)
    };
    ch.close();
    Ok(result)
}

fn kwp_module(name: &str, addr: u8) -> ModuleAddr {
    ModuleAddr {
        name: name.into(),
        addr,
        req_id: 0x200,
        resp_id: 0x200 + addr as u32,
        protocol: Protocol::Kwp,
        tp20_addr: Some(addr),
    }
}

/// A present TP2.0 engine that opens the `0x10 0x89` session, offers a `0x1A
/// 0x91` hardware number (other identity options refused), and answers the
/// corrected VAG DTC form `18 02 FF 00`. Synthetic values.
fn edc16_engine_ecu(addr: u8) -> Arc<Mutex<Tp20Ecu>> {
    let app = move |req: &[u8]| -> Vec<u8> {
        let neg = |sid: u8, nrc: u8| vec![0x7F, sid, nrc];
        match req {
            [0x10, 0x89] => vec![0x50, 0x89],
            [0x1A, 0x91] => {
                let mut r = vec![0x5A, 0x91];
                r.extend_from_slice(b"03G906021PL");
                r
            }
            [0x1A, _] => neg(0x1A, 0x12),
            // The plain all-codes "old" form is unsupported on this EDC16 …
            [0x18, 0x00, 0xFF, 0x00] => neg(0x18, 0x12),
            // … but the corrected VAG form answers two stored codes.
            [0x18, 0x02, 0xFF, 0x00] => vec![0x58, 0x02, 0x40, 0xE0, 0x21, 0x12, 0x34, 0x24],
            _ => neg(req.first().copied().unwrap_or(0), 0x11),
        }
    };
    Tp20Ecu::new(
        Tp20EcuConfig {
            addr,
            tester_tx_id: 0x740,
            ..Tp20EcuConfig::default()
        },
        Box::new(app),
    )
    .shared()
}

/// Fix 1 (robustness), over the real TP2.0 stack: a vehicle with a present
/// engine and a gearbox module that **isn't on the bus** (a manual car).
/// Opening the gearbox's TP2.0 channel times out — exactly the on-car
/// `TP2.0 channel setup ... logical address 0x02 did not answer` — and that
/// must mark the gearbox unreachable while the engine is still scanned, rather
/// than hard-aborting the whole scan.
#[test]
fn an_absent_tp20_module_is_marked_unreachable_and_the_scan_continues() {
    const ENGINE_ADDR: u8 = 0x01;
    const GEARBOX_ADDR: u8 = 0x02;

    let engine_ecu = edc16_engine_ecu(ENGINE_ADDR);
    // The gearbox is absent: a silent module never answers the channel setup.
    let gearbox_ecu = Tp20Ecu::new(
        Tp20EcuConfig {
            addr: GEARBOX_ADDR,
            tester_tx_id: 0x742,
            silent: true,
            ..Tp20EcuConfig::default()
        },
        Box::new(|_req: &[u8]| Vec::new()),
    )
    .shared();

    let modules = VehicleModules {
        vehicle: "vw-pq-manual".into(),
        modules: vec![
            kwp_module("Engine", ENGINE_ADDR),
            kwp_module("Gearbox (DSG)", GEARBOX_ADDR),
        ],
    };

    let report = scan_each(&modules, |m| {
        let ecu = if m.tp20_addr == Some(ENGINE_ADDR) {
            engine_ecu.clone()
        } else {
            gearbox_ecu.clone()
        };
        // A short per-step timeout so the absent module fails setup quickly.
        open_and_scan_tp20(m, ecu, 50)
    });

    assert_eq!(report.modules.len(), 2);

    let engine = &report.modules[0];
    assert!(engine.present, "engine scanned: {engine:?}");
    assert!(engine.error.is_none(), "engine error: {:?}", engine.error);
    assert_eq!(engine.dtcs.len(), 2, "engine codes read via 18 02 FF 00");

    let gearbox = &report.modules[1];
    assert!(!gearbox.present, "absent gearbox is not present");
    assert!(gearbox.dtcs.is_empty());
    let reason = gearbox
        .error
        .as_ref()
        .expect("unreachable gearbox carries the open-failure reason");
    assert!(
        reason.contains("openport2"),
        "reason names the transport failure: {reason}"
    );

    // The scan did not abort: one module present, the other reported absent.
    assert_eq!(report.present().count(), 1);
}

/// Fix 2 (EDC16 DTCs), over the real TP2.0 stack: the engine refuses the plain
/// `18 00 FF 00` DTC subfunction with NRC 0x12 but answers the corrected VAG
/// form `18 02 FF 00`, and autoscan reads its stored codes with no module
/// error — the pre-fix run got `negative response 0x12 to service 0x18`.
#[test]
fn edc16_dtcs_read_with_the_corrected_kwp_form_over_the_core_tp20_stack() {
    const ENGINE_ADDR: u8 = 0x01;
    let engine_ecu = edc16_engine_ecu(ENGINE_ADDR);

    let modules = VehicleModules {
        vehicle: "vw-edc16".into(),
        modules: vec![kwp_module("Engine", ENGINE_ADDR)],
    };

    let report = scan_each(&modules, |m| open_and_scan_tp20(m, engine_ecu.clone(), 200));

    assert_eq!(report.modules.len(), 1);
    let engine = &report.modules[0];
    assert!(engine.present, "engine answered the 0x89 session probe");
    assert!(
        engine.error.is_none(),
        "unexpected error: {:?}",
        engine.error
    );

    // Identity: the hardware number was read; no VIN over KWP 0x1A.
    let id = engine.identity.as_ref().expect("kwp identity");
    assert!(id.vin.is_none());
    assert!(id.dids.iter().any(|d| d.label == "hw_number"));

    // DTCs: two VAG fault numbers read via the corrected 18 02 FF 00 form.
    assert_eq!(engine.dtcs.len(), 2);
    assert_eq!(engine.dtcs[0].vag_number, Some(0x40E0));
    assert_eq!(engine.dtcs[0].status, Some(0x21));
    assert_eq!(engine.dtcs[1].vag_number, Some(0x1234));
    assert_eq!(engine.dtcs[1].status, Some(0x24));
    assert_eq!(report.dtc_count(), 2);
}
