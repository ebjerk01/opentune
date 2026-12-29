//! **Engine over VW TP2.0 / KWP2000** — a read path to a VAG EDC16-era engine
//! ECU that does **not** answer UDS/ISO-TP.
//!
//! VAG PD-TDI engines of the EDC16 generation are diagnosed with **KWP2000
//! over a VW TP2.0 channel**, not UDS over ISO-TP. The engine sits at TP2.0
//! logical address **`0x01`** (channel setup request id `0x200`, response
//! `0x201`, the unit transmits on the core default `0x300`). This was proven
//! on-car on a Golf 1.9 TDI (Bosch EDC16, part `03G906021PL`): a UDS
//! `0x22 F1 90` to ISO-TP `0x7E0` timed out, while a TP2.0/KWP identify at
//! `0x01` returned the part number, software version and component text.
//!
//! This module is the engine counterpart of the drivetrain DSG/Haldex KWP
//! readers: it reuses the core [`Kwp2000Client`] over a
//! [`Tp20Channel`](crate::protocol::tp20channel::Tp20Channel) (or any
//! [`DiagTransport`]) and the shared VAG decoders
//! ([`vagident::parse_vag_9b`] for identification, [`vagmeas`] for measuring
//! blocks). It never duplicates the KWP client.
//!
//! * [`EngineReader::identify`] — `0x1A` readEcuIdentification (`0x9B` VAG
//!   record → part number / software version / component; `0x91` hardware
//!   number; `0x97` system name).
//! * [`EngineReader::dtcs`] — `0x18` readDTCByStatus (stored codes).
//! * [`EngineReader::group`] — `0x21` readDataByLocalIdentifier (a measuring
//!   block, decoded with the shared [`vagmeas`] formula table).
//! * [`EngineReader::read_memory`] — `0x23` readMemoryByAddress, chunked.
//!   Wiring only: a real EDC16 refuses this without SecurityAccess, and that
//!   negative response (NRC) is surfaced verbatim.
//!
//! No clear-codes, coding, security-access or flash service lives here — it is
//! a read path. The TP2.0 channel (setup, keep-alive, teardown) is the core's
//! [`Tp20Channel`]; [`engine_connect_config`] fills in the engine address for
//! a raw-CAN driver, exactly as the drivetrain readers do for their units.
#![allow(clippy::result_large_err)]

use crate::protocol::diag::DiagTransport;
use crate::protocol::kwp2000::Kwp2000Client;
use crate::protocol::tp20channel::{transport_kind, CanTransportKind};
use crate::protocol::vagident;
use crate::protocol::vagmeas;
use crate::Error;
use crate::{ConnectConfig, DiagLayer, EcuId, Protocol};
use serde::Serialize;

pub mod sim;

/// TP2.0 logical address of the engine control unit on VAG cars.
pub const TP20_LOGICAL_ADDRESS: u8 = 0x01;
/// CAN id the tester broadcasts TP2.0 channel setup on.
pub const TP20_SETUP_ID: u32 = 0x200;
/// CAN id the engine answers the channel setup on (`0x200 + 0x01`).
pub const TP20_SETUP_RESPONSE_ID: u32 = TP20_SETUP_ID + TP20_LOGICAL_ADDRESS as u32;
/// CAN id the tester asks the unit to transmit on (the core default).
pub const TP20_TESTER_RX_ID: u32 = 0x300;
/// KWP2000 diagnostic session started before the reads (the VAG default the
/// drivetrain readers use; seen in public PQ captures).
pub const KWP_SESSION: u8 = 0x89;
/// Per-request timeout for the identification read: the `1A 9B` reply is a
/// large multi-frame telegram, so it needs longer than a group read.
pub const DEFAULT_ID_TIMEOUT_MS: u64 = 5000;

/// The VAG identification record option of `0x1A`.
pub const ID_VAG_RECORD: u8 = 0x9B;
/// ISO 14230-3 `vehicleManufacturerECUHardwareNumber`.
pub const ID_HW_NUMBER: u8 = 0x91;
/// ISO 14230-3 system name.
pub const ID_SYSTEM_NAME: u8 = 0x97;
/// Identification options read by default.
pub const DEFAULT_ID_OPTIONS: [u8; 3] = [ID_VAG_RECORD, ID_HW_NUMBER, ID_SYSTEM_NAME];

/// Driver ids that can open a VW TP2.0 channel (raw-CAN adapters).
pub const TP20_DRIVERS: &[&str] = &["socketcan", "slcan", "gsusb", "openport2"];

/// Name of an identification option, or `None` when OpenTune has no source.
pub fn id_option_name(option: u8) -> Option<&'static str> {
    match option {
        ID_VAG_RECORD => Some("VAG identification record"),
        ID_HW_NUMBER => Some("hardware number (ISO 14230-3)"),
        ID_SYSTEM_NAME => Some("system name (ISO 14230-3)"),
        _ => None,
    }
}

/// Why a real engine read is refused with `driver`, or `None` when it can open
/// TP2.0. The engine KWP read needs a VW TP2.0 channel (ELM327 refuses it).
pub fn tp20_refusal(driver: &str) -> Option<String> {
    if TP20_DRIVERS.contains(&driver) || driver == crate::REPLAY_DRIVER {
        return None;
    }
    Some(format!(
        "driver '{driver}' cannot open a VW TP2.0 channel, which the engine KWP read needs \
         (KWP2000 over TP2.0 at logical address 0x01). Use the OpenPort 2.0 (openport2) or a \
         raw-CAN adapter: socketcan, slcan (CANable) or gsusb (candleLight). The ELM327 \
         drivers refuse TP2.0."
    ))
}

/// The connection for an engine read over a raw-CAN driver: `base` (port,
/// bitrate, extra options) with KWP2000 over a TP2.0 channel to the engine
/// [`TP20_LOGICAL_ADDRESS`] (`0x01`). Options the caller set (`tp20_rx_id`,
/// `tp20_keepalive_ms`, ...) are kept; `transport=isotp` is refused.
pub fn engine_connect_config(mut base: ConnectConfig) -> Result<ConnectConfig, String> {
    if matches!(transport_kind(&base), Ok(CanTransportKind::IsoTp))
        && base.options.contains_key("transport")
    {
        return Err(
            "the engine KWP read uses VW TP2.0, not ISO-TP: drop transport=isotp (or set \
             transport=tp20)"
                .into(),
        );
    }
    base.protocol = Protocol::Vwtp20;
    base.diag_layer = DiagLayer::Kwp2000;
    base.tx_id = TP20_LOGICAL_ADDRESS as u32;
    base.rx_id = TP20_TESTER_RX_ID;
    let o = &mut base.options;
    o.entry("transport".into()).or_insert_with(|| "tp20".into());
    o.entry("tp20_addr".into())
        .or_insert_with(|| format!("0x{TP20_LOGICAL_ADDRESS:02X}"));
    Ok(base)
}

fn ascii(b: &[u8]) -> String {
    b.iter()
        .map(|&c| {
            if (0x20..0x7F).contains(&c) {
                c as char
            } else {
                ' '
            }
        })
        .collect::<String>()
        .trim()
        .to_string()
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02X}")).collect()
}

/// The decoded engine identity (from the `0x9B` VAG record plus the ISO
/// 14230-3 hardware number / system name options).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct EngineIdentity {
    /// VAG part number from the `0x9B` record (e.g. `03G906021PL`).
    pub part_number: String,
    /// Software version (4 characters) from `0x9B`.
    pub sw_version: String,
    /// Component / system text from `0x9B` (e.g. `R4 1,9L EDC`).
    pub component: String,
    /// Coding bytes from the generic VAG-9B layout, hex (unverified split).
    pub coding_hex: String,
    /// Workshop / importer-equipment bytes, hex (unverified split).
    pub workshop_hex: String,
    /// Hardware number (`0x91`), when answered.
    pub hardware_number: Option<String>,
    /// System name (`0x97`), when answered.
    pub system_name: Option<String>,
}

/// Decode the `0x9B` record (the bytes after the echoed `9B` option) with the
/// shared generic VAG-9B parser. A record too short to hold the fixed layout
/// keeps whatever leading fields it has rather than being dropped.
pub fn parse_vag_record(rec: &[u8]) -> EngineIdentity {
    if let Some(v) = vagident::parse_vag_9b(rec) {
        return EngineIdentity {
            part_number: v.part_number,
            sw_version: v.sw_version,
            component: v.component,
            coding_hex: hex(&v.coding),
            workshop_hex: hex(&v.workshop),
            hardware_number: None,
            system_name: None,
        };
    }
    EngineIdentity {
        part_number: ascii(rec.get(..12.min(rec.len())).unwrap_or_default()),
        sw_version: ascii(rec.get(12..16.min(rec.len().max(12))).unwrap_or_default()),
        component: String::new(),
        coding_hex: String::new(),
        workshop_hex: String::new(),
        hardware_number: None,
        system_name: None,
    }
}

/// One identification option the unit answered, raw.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct IdRecord {
    pub option: u8,
    pub name: Option<&'static str>,
    pub ascii: String,
    pub hex: String,
}

/// One identification option that failed (refused, absent, malformed).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct IdError {
    pub option: u8,
    pub error: String,
}

/// Result of [`EngineReader::identify`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct IdentifyReport {
    /// Built when at least one known option answered.
    pub identity: Option<EngineIdentity>,
    /// Every option that answered, raw.
    pub records: Vec<IdRecord>,
    /// Every option that did not.
    pub errors: Vec<IdError>,
}

impl IdentifyReport {
    /// True when the engine answered at least one identification option.
    pub fn responded(&self) -> bool {
        !self.records.is_empty()
    }
}

/// Map an [`IdentifyReport`] onto the generic [`EcuId`] the `identify` command
/// matches against ecudefs/catalog: the part number is the hardware/part field
/// (ecudefs list engine part numbers like `03G906`), the software version the
/// software number, and the component text the ECU name.
pub fn engine_ecu_id(rep: &IdentifyReport) -> EcuId {
    let mut id = EcuId::default();
    if let Some(i) = &rep.identity {
        if !i.part_number.is_empty() {
            id.hw_number = Some(i.part_number.clone());
        }
        if !i.sw_version.is_empty() {
            id.sw_number = Some(i.sw_version.clone());
        }
        if !i.component.is_empty() {
            id.ecu_name = Some(i.component.clone());
        }
        if let Some(h) = &i.hardware_number {
            id.raw.insert("kwp_hardware_number".into(), h.clone());
        }
        if let Some(n) = &i.system_name {
            id.raw.insert("kwp_system_name".into(), n.clone());
        }
    }
    id
}

/// Whether a UDS/ISO-TP identity read returned anything usable. The `identify`
/// command's `auto` transport falls back to the engine TP2.0/KWP path when a
/// UDS read errors **or** returns an empty [`EcuId`] (as an EDC16 does: it
/// does not answer UDS at all).
pub fn uds_identity_answered(id: &EcuId) -> bool {
    id.vin.is_some()
        || id.hw_number.is_some()
        || id.sw_number.is_some()
        || id.supplier.is_some()
        || id.ecu_name.is_some()
        || !id.raw.is_empty()
}

/// A stored trouble code: VAG engines report their 5-digit fault number as the
/// 16-bit code (turning it into text is out of scope here) plus the KWP status
/// byte.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct EngineDtc {
    pub code: u16,
    /// The code as the 5-digit decimal number scan tools print.
    pub vag_number: u32,
    pub status: u8,
}

/// `readDTCByStatus` (`0x18`) request forms tried, in order, by
/// [`EngineReader::dtcs`] — each the whole application payload. Mirrors the
/// autoscan KWP DTC chain. A form refused with a format/subfunction NRC is
/// retried with the next (see [`is_dtc_format_rejection`]):
///
/// 1. `18 02 FF 00` — documented VAG stored/"identified" form, all groups.
/// 2. `18 00 FF 00` — alternate all-codes form (statusMask `0x00`).
/// 3. `18 02 FF FF` — the four bytes `TBK/vag-tool` (MIT) sends for its VW
///    TP2.0 fault-memory read; group `0xFFFF`.
/// 4. `18 02` — the short VW form with no group bytes (first-hand hardware
///    report reads faults from TP2.0 modules `08`/`09`/`19`/`61` with it).
///
/// Forms 3 and 4 are *unverified* on this exact Bosch EDC16 (no public wire
/// trace of an accepted `0x18` on engine `0x01`); they are candidates tried
/// before giving up. See golf-edc16-research.md §2.
pub const DTC_REQUEST_FORMS: &[&[u8]] = &[
    &[0x18, 0x02, 0xFF, 0x00],
    &[0x18, 0x00, 0xFF, 0x00],
    &[0x18, 0x02, 0xFF, 0xFF],
    &[0x18, 0x02],
];

/// Whether a KWP error is a `readDTCByStatus` format/subfunction rejection
/// worth retrying with the next `0x18` form: subFunctionNotSupported /
/// invalidFormat (`0x12`), serviceNotSupported (`0x11`) or requestOutOfRange
/// (`0x31`).
fn is_dtc_format_rejection(err: &Error) -> bool {
    matches!(
        err,
        Error::NegativeResponse {
            code: 0x12 | 0x11 | 0x31,
            ..
        }
    )
}

/// One decoded measuring-block cell (a serializable view of [`vagmeas::Cell`]).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct MeasCell {
    pub formula: u8,
    pub a: u8,
    pub b: u8,
    /// Scaled with the shared VAG formula table; `None` = raw only.
    pub value: Option<f64>,
    pub unit: &'static str,
    /// Decoded ASCII text for a text-formula cell (e.g. `0x5F`), else `None`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
}

/// A measuring-block read (KWP `0x21`).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct MeasuringGroup {
    pub group: u8,
    pub cells: Vec<MeasCell>,
    /// The record after the echoed group, hex (includes a partial tail cell).
    pub raw_hex: String,
    /// Set when the read failed (the unit may not implement the group, or
    /// refused it — the NRC name is in the message).
    pub error: Option<String>,
}

impl MeasuringGroup {
    /// Assembled ASCII text of a text group: each text-formula cell (`0x5F`)
    /// contributes its characters, concatenated in cell order and trimmed.
    pub fn text(&self) -> Option<String> {
        let mut s = String::new();
        let mut any = false;
        for c in &self.cells {
            if let Some(t) = &c.text {
                s.push_str(t);
                any = true;
            }
        }
        any.then(|| s.trim().to_string())
    }
}

/// Decode a measuring-block record (after the echoed group number) into
/// serializable cells with the shared [`vagmeas`] formula table.
pub fn decode_group(group: u8, rec: &[u8]) -> MeasuringGroup {
    let cells = vagmeas::cells(rec)
        .into_iter()
        .map(|c| MeasCell {
            formula: c.formula,
            a: c.a,
            b: c.b,
            value: c.value,
            unit: c.unit,
            text: c.text,
        })
        .collect();
    MeasuringGroup {
        group,
        cells,
        raw_hex: hex(rec),
        error: None,
    }
}

/// A read-only KWP2000 session on an open channel to the engine (address
/// `0x01`). It wraps the core client but only ever sends the read services
/// (`0x10` session, `0x1A` identify, `0x18` DTCs, `0x21` measuring blocks and
/// `0x23` readMemoryByAddress).
pub struct EngineReader<'a> {
    kwp: Kwp2000Client<'a>,
    /// `None` = session started (or not requested); `Some(err)` = it failed.
    /// The reads still run: some units answer them in the default session.
    pub session_error: Option<String>,
}

impl<'a> EngineReader<'a> {
    /// Start `session` (normally [`KWP_SESSION`]; `None` skips it) on
    /// `transport`, which must already be a TP2.0 channel to the engine (or a
    /// simulator).
    pub fn start(
        transport: &'a mut dyn DiagTransport,
        session: Option<u8>,
        timeout_ms: u64,
    ) -> Self {
        let mut kwp = Kwp2000Client::new(transport);
        kwp.timeout_ms = timeout_ms;
        let session_error = session.and_then(|s| kwp.start_session(s).err().map(|e| e.to_string()));
        Self { kwp, session_error }
    }

    /// Set the per-request timeout (the identify read wants longer than the
    /// short group/DTC reads).
    pub fn set_timeout_ms(&mut self, timeout_ms: u64) {
        self.kwp.timeout_ms = timeout_ms;
    }

    /// Read identification `options` (each in `0x80..=0x9F`, the ISO
    /// identification range). Missing or refused options are recorded.
    pub fn identify(&mut self, options: &[u8]) -> IdentifyReport {
        let mut r = IdentifyReport::default();
        let mut id: Option<EngineIdentity> = None;
        let mut hw = None;
        let mut name = None;
        for &opt in options {
            if !(0x80..=0x9F).contains(&opt) {
                r.errors.push(IdError {
                    option: opt,
                    error: "not an identification option (0x80..=0x9F); not sent".into(),
                });
                continue;
            }
            let rec = match self.kwp.read_ecu_id(opt) {
                // The client strips the SID; the record follows the echoed option.
                Ok(resp) if resp.first() == Some(&opt) => resp[1..].to_vec(),
                Ok(resp) => {
                    r.errors.push(IdError {
                        option: opt,
                        error: format!("unexpected identification reply {}", hex(&resp)),
                    });
                    continue;
                }
                Err(e) => {
                    r.errors.push(IdError {
                        option: opt,
                        error: e.to_string(),
                    });
                    continue;
                }
            };
            match opt {
                ID_VAG_RECORD => id = Some(parse_vag_record(&rec)),
                ID_HW_NUMBER => hw = Some(ascii(&rec)),
                ID_SYSTEM_NAME => name = Some(ascii(&rec)),
                _ => {}
            }
            r.records.push(IdRecord {
                option: opt,
                name: id_option_name(opt),
                ascii: ascii(&rec),
                hex: hex(&rec),
            });
        }
        if id.is_none() && (hw.is_some() || name.is_some()) {
            id = Some(EngineIdentity::default());
        }
        if let Some(i) = id.as_mut() {
            i.hardware_number = hw;
            i.system_name = name;
        }
        r.identity = id;
        r
    }

    /// Stored trouble codes, trying the [`DTC_REQUEST_FORMS`] chain in order
    /// until one is accepted: the documented VAG stored form `18 02 FF 00`, the
    /// all-codes form `18 00 FF 00`, the `TBK/vag-tool` form `18 02 FF FF`, then
    /// the short VW form `18 02`. A form refused with a format/subfunction NRC
    /// (`0x12`/`0x11`/`0x31`) advances to the next; any other failure is
    /// surfaced as-is. The on-car EDC16 (`03G906021PL`) refused the first two
    /// forms with NRC `0x12`, so the extra forms are tried before giving up
    /// (both unverified on this exact Bosch ECU — see golf-edc16-research.md
    /// §2). If every form is refused that way, the error names the chain rather
    /// than a single raw NRC.
    pub fn dtcs(&mut self) -> Result<Vec<EngineDtc>, String> {
        let mut last: Option<String> = None;
        for form in DTC_REQUEST_FORMS {
            match self.kwp.read_dtcs_request(form) {
                Ok(list) => {
                    return Ok(list
                        .into_iter()
                        .map(|d| EngineDtc {
                            code: d.code,
                            vag_number: d.code as u32,
                            status: d.status,
                        })
                        .collect())
                }
                Err(e) if is_dtc_format_rejection(&e) => {
                    last = Some(e.to_string());
                    continue;
                }
                Err(e) => return Err(e.to_string()),
            }
        }
        Err(format!(
            "DTC read unsupported in this format (readDTCByStatus 18 02 FF 00, \
             18 00 FF 00, 18 02 FF FF and 18 02 all refused{})",
            last.map(|e| format!("; last: {e}")).unwrap_or_default()
        ))
    }

    /// One measuring group; a refusal is recorded in [`MeasuringGroup::error`]
    /// (its message carries the NRC name).
    pub fn group(&mut self, group: u8) -> MeasuringGroup {
        match self.kwp.read_local_id(group) {
            Ok(rec) if rec.len() < 3 => MeasuringGroup {
                group,
                cells: Vec::new(),
                raw_hex: hex(&rec),
                error: Some(format!(
                    "the engine answered group {group} without a single cell ({})",
                    hex(&rec)
                )),
            },
            Ok(rec) => decode_group(group, &rec),
            Err(e) => MeasuringGroup {
                group,
                cells: Vec::new(),
                raw_hex: String::new(),
                error: Some(e.to_string()),
            },
        }
    }

    /// Read `len` bytes from `address` with `0x23` readMemoryByAddress,
    /// chunked into ≤254-byte reads (the KWP 1-byte length field). A real
    /// EDC16 refuses this without SecurityAccess; the negative response (NRC)
    /// is returned verbatim in the error, not hidden. No security is attempted
    /// here — this is the transport plumbing a later map-read would use.
    pub fn read_memory(&mut self, address: u32, len: u32) -> Result<Vec<u8>, String> {
        let mut out = Vec::with_capacity(len as usize);
        let mut addr = address;
        let mut left = len;
        while left > 0 {
            let chunk = left.min(0xFE) as u8;
            let part = self
                .kwp
                .read_memory_exact(addr, chunk)
                .map_err(|e| e.to_string())?;
            out.extend_from_slice(&part);
            addr = addr.wrapping_add(chunk as u32);
            left -= chunk as u32;
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn connect_config_targets_the_engine() {
        assert!(tp20_refusal("openport2").is_none());
        assert!(tp20_refusal("gsusb").is_none());
        assert!(tp20_refusal("elm327obd").unwrap().contains("0x01"));
        let mut base = ConnectConfig::default();
        base.options
            .insert("tp20_keepalive_ms".into(), "250".into());
        let c = engine_connect_config(base).unwrap();
        assert_eq!(c.protocol, Protocol::Vwtp20);
        assert_eq!(c.diag_layer, DiagLayer::Kwp2000);
        assert_eq!(c.tx_id, 0x01);
        assert_eq!(c.rx_id, 0x300);
        assert_eq!(c.options["transport"], "tp20");
        assert_eq!(c.options["tp20_addr"], "0x01");
        assert_eq!(c.options["tp20_keepalive_ms"], "250");
        assert_eq!(TP20_SETUP_RESPONSE_ID, 0x201);

        let mut iso = ConnectConfig::default();
        iso.options.insert("transport".into(), "isotp".into());
        assert!(engine_connect_config(iso).is_err());
    }

    #[test]
    fn vag_record_decodes_part_sw_component() {
        // A full-length 9B record: 12-char part, 4-char sw, 0x03 marker,
        // 3-byte coding, 6-byte workshop, component text.
        let mut rec = b"03G906021PL ".to_vec(); // 12 chars
        rec.extend_from_slice(b"1129"); // sw
        rec.push(0x03);
        rec.extend_from_slice(&[0xAA, 0xBB, 0xCC]); // coding
        rec.extend_from_slice(&[1, 2, 3, 4, 5, 6]); // workshop
        rec.extend_from_slice(b"R4 1,9L EDC   ");
        let id = parse_vag_record(&rec);
        assert_eq!(id.part_number, "03G906021PL");
        assert_eq!(id.sw_version, "1129");
        assert_eq!(id.component, "R4 1,9L EDC");
        assert_eq!(id.coding_hex, "AABBCC");
    }

    #[test]
    fn uds_identity_answered_is_false_for_empty() {
        assert!(!uds_identity_answered(&EcuId::default()));
        let id = EcuId {
            sw_number: Some("x".into()),
            ..EcuId::default()
        };
        assert!(uds_identity_answered(&id));
    }

    #[test]
    fn engine_ecu_id_maps_part_to_hw() {
        let rep = IdentifyReport {
            identity: Some(EngineIdentity {
                part_number: "03G906021PL".into(),
                sw_version: "1129".into(),
                component: "R4 1,9L EDC".into(),
                ..EngineIdentity::default()
            }),
            ..IdentifyReport::default()
        };
        let id = engine_ecu_id(&rep);
        assert_eq!(id.hw_number.as_deref(), Some("03G906021PL"));
        assert_eq!(id.sw_number.as_deref(), Some("1129"));
        assert_eq!(id.ecu_name.as_deref(), Some("R4 1,9L EDC"));
    }

    #[test]
    fn decode_group_scales_cells() {
        // formula 0x01 (rpm, 0.2*a*b per the shared table) + a raw formula.
        let g = decode_group(2, &[0x01, 10, 50, 0x77, 1, 2]);
        assert_eq!(g.group, 2);
        assert_eq!(g.cells.len(), 2);
        assert!(g.cells[0].value.is_some());
        assert_eq!(g.cells[1].value, None);
        assert_eq!(g.raw_hex, "010A32770102");
    }
}
