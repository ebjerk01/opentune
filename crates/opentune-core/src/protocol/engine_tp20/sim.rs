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

/// The simulated engine. Records every request it saw.
#[derive(Debug, Clone)]
pub struct SimEngine {
    /// Identification records by option (the bytes after `5A <option>`); an
    /// option not in the map is refused with NRC 0x12.
    pub ids: BTreeMap<u8, Vec<u8>>,
    /// Stored codes `(code, status)`.
    pub dtcs: Vec<(u16, u8)>,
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
            (0x18, [0x02, 0xFF, 0x00]) => {
                let mut r = vec![0x58, self.dtcs.len() as u8];
                for (c, s) in &self.dtcs {
                    r.extend_from_slice(&c.to_be_bytes());
                    r.push(*s);
                }
                r
            }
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
}
