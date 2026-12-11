//! A scripted engine responder for tests and `--sim`: the KWP2000 application
//! behind a TP2.0 channel at the engine address `0x01`. **Synthetic only**:
//! the part number, texts, codes and cell values below are made up (an
//! EDC16-shaped identity, not any real unit's data) and the measuring groups
//! carry no confirmed meaning.
use super::{KWP_SESSION, TP20_LOGICAL_ADDRESS, TP20_SETUP_ID, TP20_TESTER_RX_ID};
use crate::protocol::isotp::CanLink;
use crate::protocol::tp20channel::{Tp20Channel, Tp20Options};
use crate::protocol::tp20sim::{Tp20Ecu, Tp20EcuConfig, Tp20SimLink};
use crate::Result;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

/// CAN id the simulated engine assigns the tester for its data channel.
pub const SIM_TESTER_TX_ID: u32 = 0x740;

/// The synthetic `0x9B` record: a 12-char part number, 4-char software
/// version, the `0x03` marker, coding, workshop and component text, laid out
/// the way the shared VAG-9B parser expects. Synthetic — not a captured unit.
pub fn synthetic_vag_record() -> Vec<u8> {
    let mut r = b"SIMEDC16U34 ".to_vec(); // 12-char part number
    r.extend_from_slice(b"0001"); // software version
    r.push(0x03); // marker
    r.extend_from_slice(&[0x00, 0x10, 0x20]); // coding
    r.extend_from_slice(&[0x01, 0x02, 0x03, 0x04, 0x05, 0x06]); // workshop
    r.extend_from_slice(b"SIM R4 1,9L EDC16   "); // component text
    r
}

// ---------------------------------------------------------------------------
// Real-data regression fixture (on-car capture, 2026-12-01)
// ---------------------------------------------------------------------------
//
// Unlike the synthetic data above, the bytes below were captured from a real
// car: a Golf 1.9 TDI PD, Bosch EDC16U34, part `03G906021PL` / HW
// `03G906021AN` / SW `1129`, component `R4 1,9L EDC G000SG`, over VW TP2.0 /
// KWP2000 at logical address `0x01`, at warm idle (~882-903 rpm). They give the
// engine-TP2.0 read path a regression test built from observed hardware bytes.
// Source: golf-idle-groups.json (raw_hex per group) and golf-capture-notes.md.

/// The 0x9B VAG identification record (the bytes after `5A 9B`) captured from
/// the Golf EDC16: 12-char part number `03G906021PL`, 4-char SW `1129`, the
/// `0x03` marker, coding `00 00 47`, workshop `01 02 03 04 05 06`, component
/// text `R4 1,9L EDC G000SG`. Real bytes, not synthetic.
pub fn golf_idle_vag_record() -> Vec<u8> {
    hexbytes("303347393036303231504C203131323903000047010203040506523420312C394C20454443204730303053472020")
}

/// Group records captured on-car at idle: group number -> the 24-byte
/// measuring-block record (8 cells of formula/a/b) that follows the echoed
/// `61 <group>`, exactly as the ECU sent it. Real bytes — a regression fixture,
/// not synthetic. Decoding them with the shared formula table reproduces the
/// values observed on the car (rpm 882, MAP ~1000 mbar, fuel 0.8 L/h, ...).
pub const GOLF_IDLE_GROUPS: &[(u8, &str)] = &[
    (1, "01692A27461A22338E05097725027A250000250000250000"),
    (2, "01692B21FF00105908050977250000250000250000250000"),
    (3, "01692A31C83431C85A1765F2250000250000250000250000"),
    (4, "01692A1B1F9222338E22317B080A0027461B250000050977"),
    (5, "01692A274641080A30050977250000250000250000250000"),
    (6, "07640010FF2821FF0010FF8101692B31C85712FF60080A00"),
    (7, "05097625000005097305097721FF61064CBE250000250000"),
    (8, "01692B347A32347A79347A77250000250000250000250000"),
    (9, "01692B5E6400250000347A77250000250000250000250000"),
    (10, "31C85A12FF6212FF6021FF00250000250000250000250000"),
    (11, "01692B12FF7512FF601765D0250000250000250000250000"),
    (12, "10FFB037A101064CBE050977250000250000250000250000"),
    (13, "33068633066D33067B33069325000025000010FF0610FF80"),
    (14, "250000250000250000250000250000250000250000250000"),
    (15, "01692B347A45231404347A32250000250000250000250000"),
    (16, "21FF5D10FFC0100300064CBF250000250000250000250000"),
    (17, "10FF0010FF0610FF8010FF80250000250000250000250000"),
    (18, "080A00080A00080A00080A00250000250000250000250000"),
    (19, "250000250000250000250000250000250000250000250000"),
    (20, "01692B347A455E64FF5E6400250000250000250000250000"),
];

/// A [`SimEngine`] scripted with the real on-car Golf EDC16 capture: the
/// captured identity ([`golf_idle_vag_record`] at `0x9B`, HW number at `0x91`)
/// and every [`GOLF_IDLE_GROUPS`] measuring block. A group outside the capture
/// is refused NRC `0x31`, as the real unit refuses an unimplemented group.
/// Reading these groups back over the core TP2.0 sim reproduces the values
/// observed on the car — a regression test anchored to hardware bytes.
pub fn golf_idle_engine() -> SimEngine {
    let mut ids = BTreeMap::new();
    ids.insert(0x9B, golf_idle_vag_record());
    ids.insert(0x91, b"03G906021AN".to_vec());
    let mut groups = BTreeMap::new();
    for (g, rec) in GOLF_IDLE_GROUPS {
        groups.insert(*g, hexbytes(rec));
    }
    SimEngine {
        ids,
        groups,
        ..SimEngine::default()
    }
}

/// Decode an even-length ASCII hex string into bytes. Panics on malformed
/// input — it is only ever called on the fixed fixture literals above.
fn hexbytes(s: &str) -> Vec<u8> {
    assert!(s.len() % 2 == 0, "odd-length hex literal: {s}");
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).expect("valid hex literal"))
        .collect()
}

/// The simulated engine. Records every request it saw.
#[derive(Debug, Clone)]
pub struct SimEngine {
    /// Identification records by option (the bytes after `5A <option>`); an
    /// option not in the map is refused with NRC 0x12.
    pub ids: BTreeMap<u8, Vec<u8>>,
    /// Stored codes `(code, status)`.
    pub dtcs: Vec<(u16, u8)>,
    /// The `0x18` request payload (after the SID) this engine accepts for a
    /// fault-memory read; every other `0x18` form is refused with
    /// [`dtc_reject_nrc`](Self::dtc_reject_nrc). Defaults to the documented VAG
    /// form `02 FF 00`; set it to `02 FF FF` or the short `02` to model an
    /// EDC16 that only answers one of the fallback forms.
    pub dtc_accept_form: Vec<u8>,
    /// NRC returned for an `0x18` request that is not [`dtc_accept_form`]
    /// (default `0x12`, subFunctionNotSupportedOrInvalidFormat — the on-car
    /// EDC16 symptom).
    pub dtc_reject_nrc: u8,
    /// Measuring groups: group -> record after the echoed group; others are
    /// refused with NRC 0x31.
    pub groups: BTreeMap<u8, Vec<u8>>,
    /// Memory the `0x23` read serves, keyed by address; a read that is not
    /// fully covered is refused with `memory_nrc` (default 0x33, security
    /// access denied — what a real EDC16 answers without a login).
    pub memory: BTreeMap<u32, u8>,
    /// NRC for a `0x23` read not covered by `memory`.
    pub memory_nrc: u8,
    /// Session byte accepted by `0x10`; `None` refuses every session.
    pub session: Option<u8>,
    /// Refuse reads until a session is open (NRC 0x22).
    pub require_session: bool,
    /// Requests seen, in order.
    pub seen: Vec<Vec<u8>>,
    /// Whether a session has been opened.
    pub session_open: bool,
}

impl Default for SimEngine {
    fn default() -> Self {
        let mut ids = BTreeMap::new();
        ids.insert(0x9B, synthetic_vag_record());
        ids.insert(0x91, b"SIMHW000001 ".to_vec());
        // 0x97 deliberately absent: identification must tolerate a refusal.
        let mut groups = BTreeMap::new();
        // Arbitrary cells: known formulas and an unknown one, no meaning.
        // Group 1: engine speed + coolant-temperature-shaped cells.
        groups.insert(
            1,
            vec![0x01, 10, 40, 0x05, 2, 80, 0x21, 100, 33, 0x25, 0x12, 0x34],
        );
        groups.insert(2, vec![0x06, 100, 140, 0x77, 0, 0, 0x18, 10, 50]);
        Self {
            ids,
            dtcs: Vec::new(),
            dtc_accept_form: vec![0x02, 0xFF, 0x00],
            dtc_reject_nrc: 0x12,
            groups,
            memory: BTreeMap::new(),
            memory_nrc: 0x33,
            session: Some(KWP_SESSION),
            require_session: true,
            seen: Vec::new(),
            session_open: false,
        }
    }
}

impl SimEngine {
    /// Service ids of every request seen.
    pub fn services(&self) -> Vec<u8> {
        self.seen
            .iter()
            .filter_map(|r| r.first().copied())
            .collect()
    }

    /// Answer one KWP2000 request telegram.
    pub fn answer(&mut self, req: &[u8]) -> Vec<u8> {
        self.seen.push(req.to_vec());
        let neg = |sid: u8, nrc: u8| vec![0x7F, sid, nrc];
        let Some(&sid) = req.first() else {
            return neg(0, 0x13);
        };
        match (sid, &req[1..]) {
            (0x10, [s]) if Some(*s) == self.session => {
                self.session_open = true;
                vec![0x50, *s]
            }
            (0x10, _) => neg(sid, 0x12),
            _ if self.require_session && !self.session_open => neg(sid, 0x22),
            (0x1A, [opt]) => match self.ids.get(opt) {
                Some(rec) => {
                    let mut r = vec![0x5A, *opt];
                    r.extend_from_slice(rec);
                    r
                }
                None => neg(sid, 0x12),
            },
            (0x18, rest) if rest == self.dtc_accept_form.as_slice() => {
                let mut r = vec![0x58, self.dtcs.len() as u8];
                for (c, s) in &self.dtcs {
                    r.extend_from_slice(&c.to_be_bytes());
                    r.push(*s);
                }
                r
            }
            (0x18, _) => neg(sid, self.dtc_reject_nrc),
            (0x21, [g]) => match self.groups.get(g) {
                Some(rec) => {
                    let mut r = vec![0x61, *g];
                    r.extend_from_slice(rec);
                    r
                }
                None => neg(sid, 0x31),
            },
            (0x23, [a1, a2, a3, len]) => {
                let addr = u32::from_be_bytes([0, *a1, *a2, *a3]);
                let mut r = vec![0x63];
                for i in 0..*len as u32 {
                    match self.memory.get(&(addr + i)) {
                        Some(b) => r.push(*b),
                        None => return neg(sid, self.memory_nrc),
                    }
                }
                r
            }
            _ => neg(sid, 0x11),
        }
    }
}

/// The ECU side of a TP2.0 channel at the engine address around `unit` (the
/// core [`Tp20Ecu`] simulator, configured by `cfg` apart from the address and
/// assigned id).
pub fn sim_bus(unit: Arc<Mutex<SimEngine>>, cfg: Tp20EcuConfig) -> Arc<Mutex<Tp20Ecu>> {
    Tp20Ecu::new(
        Tp20EcuConfig {
            addr: TP20_LOGICAL_ADDRESS,
            tester_tx_id: SIM_TESTER_TX_ID,
            ..cfg
        },
        Box::new(move |req| unit.lock().unwrap_or_else(|e| e.into_inner()).answer(req)),
    )
    .shared()
}

/// Open the core [`Tp20Channel`] (setup, parameters, background keep-alive) to
/// a simulated engine bus.
pub fn open_sim_channel(ecu: Arc<Mutex<Tp20Ecu>>, keepalive_ms: u64) -> Result<Tp20Channel> {
    let mut o = Tp20Options::new(TP20_LOGICAL_ADDRESS);
    o.rx_id = TP20_TESTER_RX_ID;
    o.keepalive_ms = keepalive_ms;
    o.timeout_ms = 200;
    Tp20Channel::open(Box::new(Tp20SimLink::new(ecu)), &o)
}

/// A [`CanLink`] in front of [`Tp20SimLink`] that closes the unit's KWP
/// session whenever the tester sets up a channel (a frame on [`TP20_SETUP_ID`]),
/// as a real module does: a re-opened channel starts in the default session.
pub struct SessionResetLink {
    inner: Tp20SimLink,
    unit: Arc<Mutex<SimEngine>>,
}

impl SessionResetLink {
    pub fn new(ecu: Arc<Mutex<Tp20Ecu>>, unit: Arc<Mutex<SimEngine>>) -> Self {
        Self {
            inner: Tp20SimLink::new(ecu),
            unit,
        }
    }
}

impl CanLink for SessionResetLink {
    fn send_frame(&mut self, id: u32, data: &[u8]) -> Result<()> {
        if id == TP20_SETUP_ID {
            self.unit
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .session_open = false;
        }
        self.inner.send_frame(id, data)
    }
    fn recv_frame(&mut self, timeout_ms: u64) -> Result<(u32, Vec<u8>)> {
        self.inner.recv_frame(timeout_ms)
    }
}

#[cfg(test)]
mod tests {
    use super::super::{EngineReader, DEFAULT_ID_OPTIONS, KWP_SESSION};
    use super::*;

    /// A full TP2.0 stack (core channel → core TP2.0 module → scripted engine)
    /// at address 0x01: identify returns the synthetic part/sw/component.
    #[test]
    fn identify_over_simulated_engine() {
        let unit = Arc::new(Mutex::new(SimEngine::default()));
        let ecu = sim_bus(unit, Tp20EcuConfig::default());
        let mut ch = open_sim_channel(ecu, 1000).unwrap();
        let rep = {
            let mut r = EngineReader::start(&mut ch, Some(KWP_SESSION), 2000);
            r.identify(&DEFAULT_ID_OPTIONS)
        };
        ch.close();
        assert!(rep.responded());
        let id = rep.identity.expect("identity");
        assert_eq!(id.part_number, "SIMEDC16U34");
        assert_eq!(id.sw_version, "0001");
        assert_eq!(id.component, "SIM R4 1,9L EDC16");
        assert_eq!(id.hardware_number.as_deref(), Some("SIMHW000001"));
        // 0x97 system name was refused — recorded, not fatal.
        assert!(id.system_name.is_none());
        assert!(rep.errors.iter().any(|e| e.option == 0x97));
    }

    /// A measuring-block read over the simulated engine decodes a group's
    /// cells with the shared formula table.
    #[test]
    fn measuring_block_over_simulated_engine() {
        let unit = Arc::new(Mutex::new(SimEngine::default()));
        let ecu = sim_bus(unit, Tp20EcuConfig::default());
        let mut ch = open_sim_channel(ecu, 1000).unwrap();
        let (g1, g9) = {
            let mut r = EngineReader::start(&mut ch, Some(KWP_SESSION), 2000);
            (r.group(1), r.group(9))
        };
        ch.close();
        assert!(g1.error.is_none(), "{:?}", g1.error);
        assert_eq!(g1.cells.len(), 4);
        assert!(g1.cells[0].value.is_some());
        // Group 9 is not implemented: a clean NRC 0x31 refusal.
        assert!(g9.error.is_some());
    }

    fn approx(a: f64, b: f64) -> bool {
        (a - b).abs() < 0.05
    }

    /// Real-data regression: the on-car Golf EDC16 capture read back over the
    /// core TP2.0 sim reproduces the identity and the decoded values observed
    /// on the car (rpm 882, MAP ~1000 mbar, fuel 0.8 L/h, 14.44 V), and each
    /// group's raw record round-trips the captured bytes unchanged.
    #[test]
    fn golf_idle_capture_reproduces_observed_values() {
        let unit = Arc::new(Mutex::new(golf_idle_engine()));
        let ecu = sim_bus(unit, Tp20EcuConfig::default());
        let mut ch = open_sim_channel(ecu, 1000).unwrap();
        let (id, g1, g7, g10, g15) = {
            let mut r = EngineReader::start(&mut ch, Some(KWP_SESSION), 2000);
            let id = r.identify(&DEFAULT_ID_OPTIONS);
            (id, r.group(1), r.group(7), r.group(10), r.group(15))
        };
        ch.close();

        // Identity decodes the captured part / software / component.
        let ident = id.identity.expect("identity");
        assert_eq!(ident.part_number, "03G906021PL");
        assert_eq!(ident.sw_version, "1129");
        assert_eq!(ident.component, "R4 1,9L EDC G000SG");

        // Group 1 cell 0: engine speed 882 rpm. Raw record round-trips exactly.
        assert!(g1.error.is_none(), "{:?}", g1.error);
        assert_eq!(
            g1.raw_hex,
            "01692A27461A22338E05097725027A250000250000250000"
        );
        assert_eq!(g1.cells[0].unit, "rpm");
        assert!(
            approx(g1.cells[0].value.unwrap(), 882.0),
            "{:?}",
            g1.cells[0]
        );

        // Group 7 cell 5: terminal-30 supply 14.44 V.
        assert_eq!(g7.cells[5].unit, "V");
        assert!(
            approx(g7.cells[5].value.unwrap(), 14.44),
            "{:?}",
            g7.cells[5]
        );

        // Group 10 cell 1: barometric/charge pressure ~1000 mbar.
        assert_eq!(g10.cells[1].unit, "mbar");
        assert!(
            approx(g10.cells[1].value.unwrap(), 999.6),
            "{:?}",
            g10.cells[1]
        );

        // Group 15 cell 2: fuel consumption 0.8 L/h.
        assert_eq!(g15.cells[2].unit, "L/h");
        assert!(
            approx(g15.cells[2].value.unwrap(), 0.8),
            "{:?}",
            g15.cells[2]
        );
    }

    /// Every captured group is served by the fixture and decodes into 8 cells
    /// without error, round-tripping its captured bytes.
    #[test]
    fn every_golf_idle_group_is_served_and_decodes() {
        let unit = Arc::new(Mutex::new(golf_idle_engine()));
        let ecu = sim_bus(unit, Tp20EcuConfig::default());
        let mut ch = open_sim_channel(ecu, 1000).unwrap();
        let groups: Vec<_> = {
            let mut r = EngineReader::start(&mut ch, Some(KWP_SESSION), 2000);
            GOLF_IDLE_GROUPS.iter().map(|(g, _)| r.group(*g)).collect()
        };
        ch.close();
        for (mg, (g, hexstr)) in groups.iter().zip(GOLF_IDLE_GROUPS) {
            assert!(mg.error.is_none(), "group {g}: {:?}", mg.error);
            assert_eq!(mg.cells.len(), 8, "group {g} cell count");
            assert_eq!(&mg.raw_hex, hexstr, "group {g} raw round-trip");
        }
    }

    /// A `0x23` memory read without SecurityAccess is refused, and the NRC is
    /// surfaced (not hidden) through the error string.
    #[test]
    fn memory_read_refusal_surfaces_nrc() {
        let unit = Arc::new(Mutex::new(SimEngine::default()));
        let ecu = sim_bus(unit, Tp20EcuConfig::default());
        let mut ch = open_sim_channel(ecu, 1000).unwrap();
        let res = {
            let mut r = EngineReader::start(&mut ch, Some(KWP_SESSION), 2000);
            r.read_memory(0x1D307E, 16)
        };
        ch.close();
        let err = res.expect_err("EDC16 refuses a map read without security");
        // 0x33 = securityAccessDenied; the KWP NRC name must show.
        assert!(err.contains("0x33"), "{err}");
    }

    /// A read the sim covers succeeds over the same channel (the plumbing
    /// works; only security gates a real unit).
    #[test]
    fn memory_read_succeeds_when_served() {
        let mut eng = SimEngine::default();
        for i in 0..8u32 {
            eng.memory.insert(0x2000 + i, i as u8);
        }
        let unit = Arc::new(Mutex::new(eng));
        let ecu = sim_bus(unit, Tp20EcuConfig::default());
        let mut ch = open_sim_channel(ecu, 1000).unwrap();
        let res = {
            let mut r = EngineReader::start(&mut ch, Some(KWP_SESSION), 2000);
            r.read_memory(0x2000, 8)
        };
        ch.close();
        assert_eq!(res.unwrap(), vec![0, 1, 2, 3, 4, 5, 6, 7]);
    }

    /// The engine DTC read walks the fallback chain: an EDC16 that refuses the
    /// two documented forms with NRC 0x12 but answers the TBK/vag-tool form
    /// `18 02 FF FF` still yields its stored codes.
    #[test]
    fn dtc_read_falls_through_to_the_ff_ff_form() {
        let eng = SimEngine {
            dtc_accept_form: vec![0x02, 0xFF, 0xFF],
            dtcs: vec![(0x3FE0, 0x21)],
            ..SimEngine::default()
        };
        let ecu = sim_bus(Arc::new(Mutex::new(eng)), Tp20EcuConfig::default());
        let mut ch = open_sim_channel(ecu, 1000).unwrap();
        let res = {
            let mut r = EngineReader::start(&mut ch, Some(KWP_SESSION), 2000);
            r.dtcs()
        };
        ch.close();
        let dtcs = res.expect("chain should read codes from 18 02 FF FF");
        assert_eq!(dtcs.len(), 1);
        assert_eq!(dtcs[0].vag_number, 16352);
        assert_eq!(dtcs[0].status, 0x21);
    }

    /// The short VW form `18 02` is the last link in the chain: an engine that
    /// answers only it still reads.
    #[test]
    fn dtc_read_reaches_the_short_form() {
        let eng = SimEngine {
            dtc_accept_form: vec![0x02],
            dtcs: vec![(0x0001, 0x24)],
            ..SimEngine::default()
        };
        let ecu = sim_bus(Arc::new(Mutex::new(eng)), Tp20EcuConfig::default());
        let mut ch = open_sim_channel(ecu, 1000).unwrap();
        let res = {
            let mut r = EngineReader::start(&mut ch, Some(KWP_SESSION), 2000);
            r.dtcs()
        };
        ch.close();
        let dtcs = res.expect("short 18 02 form should read");
        assert_eq!(dtcs.len(), 1);
        assert_eq!(dtcs[0].vag_number, 1);
    }

    /// Every form refused with a format NRC (0x12): the error names the chain
    /// that was tried rather than a single raw NRC, and the read fails cleanly.
    #[test]
    fn dtc_read_all_forms_refused_names_the_chain() {
        let eng = SimEngine {
            dtc_accept_form: vec![0xAA], // nothing the chain ever sends
            ..SimEngine::default()
        };
        let ecu = sim_bus(Arc::new(Mutex::new(eng)), Tp20EcuConfig::default());
        let mut ch = open_sim_channel(ecu, 1000).unwrap();
        let res = {
            let mut r = EngineReader::start(&mut ch, Some(KWP_SESSION), 2000);
            r.dtcs()
        };
        ch.close();
        let err = res.expect_err("all forms refused");
        assert!(err.contains("unsupported in this format"), "{err}");
        assert!(err.contains("18 02 FF FF"), "{err}");
    }
}
