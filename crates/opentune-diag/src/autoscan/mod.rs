//! # opentune-autoscan
//!
//! Full-vehicle **module auto-scan** for OpenTune, in the spirit of ForScan or
//! VCDS' "Auto-Scan": walk a list of a vehicle's diagnostic modules and, for
//! each one, find out whether it answers, read its identity, and read its
//! stored **Diagnostic Trouble Codes**.
//!
//! ## Design
//!
//! * The engine talks to the vehicle through one tiny abstraction, [`RawDiag`]
//!   — a single `request(bytes) -> bytes` method, with a blanket impl so a
//!   closure is a transport. This crate deliberately does **not** depend on
//!   `opentune-coding` or `opentune-adaptation`; the only OpenTune dependency is
//!   [`opentune_dtc`], whose DTC database and decoder are reused rather than
//!   reimplemented.
//! * The vehicle's modules are **data, not code**: a [`VehicleModules`] list
//!   (serde JSON) of [`ModuleAddr`] entries — the known diagnostic addresses to
//!   probe. Supporting a new car is a new data file.
//! * [`scan`] is **read-only**. It never writes to a module. The one mutating
//!   operation, clearing stored codes, lives in [`clear_all`] and is only run
//!   when the caller asks for it explicitly.
//!
//! ## Addressing
//!
//! Each [`ModuleAddr`] carries the module's diagnostic `addr` and CAN
//! `req_id` / `resp_id`. [`RawDiag`] is intentionally a bare byte channel, so
//! wiring those arbitration IDs to the physical layer is the transport's job: a
//! production `RawDiag` either routes by the addresses carried in the model (a
//! multiplexing bus) or is re-bound per module by the application. The engine
//! itself issues each module's requests on `diag` **in module order**, pinging a
//! module exactly once before reading from it.
//!
//! For a transport whose addressing is fixed when it is opened (an ELM327's
//! `ATSH`/`ATCRA`, an ISO-TP socket), use the per-module building blocks
//! [`scan_module`] and [`clear_module`] and re-bind the transport to each
//! module's `req_id` / `resp_id` before calling them. Calling [`scan`] or
//! [`clear_all`] over such a transport sends every module's requests to the
//! one ECU it is bound to.
//!
//! ## Honest response checking
//!
//! Every UDS exchange is validated the way `opentune-coding`'s engine validates
//! its own: a positive response must carry the matching response SID
//! (`request + 0x40`); a negative response (`0x7F`) is rejected with the reason;
//! a truncated `0x7F`, or one that echoes a *different* service, is rejected as
//! mis-correlated. A module that does not answer at all is recorded
//! `present = false` — not a hard error — and the scan moves on.
//!
//! ## Example
//!
//! ```
//! use opentune_diag::autoscan::{scan, Protocol, ModuleAddr, VehicleModules};
//!
//! // One UDS engine module that answers TesterPresent and reports no DTCs.
//! let mut diag = |req: &[u8]| -> Result<Vec<u8>, String> {
//!     match req {
//!         [0x3E, 0x00] => Ok(vec![0x7E, 0x00]),            // TesterPresent ok
//!         [0x19, 0x02, _mask] => Ok(vec![0x59, 0x02, 0xFF]), // 0x19/02: no records
//!         [0x22, ..] => Err("no such DID".into()),          // identity: nothing
//!         _ => Err("no response".into()),
//!     }
//! };
//! let modules = VehicleModules {
//!     vehicle: "demo".into(),
//!     modules: vec![ModuleAddr {
//!         name: "Engine".into(),
//!         addr: 0x01,
//!         req_id: 0x7E0,
//!         resp_id: 0x7E8,
//!         protocol: Protocol::Uds,
//!         tp20_addr: None,
//!     }],
//! };
//! let report = scan(&mut diag, &modules);
//! assert!(report.modules[0].present);
//! assert!(report.modules[0].dtcs.is_empty());
//! ```

#![forbid(unsafe_code)]
#![warn(missing_docs)]

use serde::{Deserialize, Serialize};

// Re-export so callers can classify a scanned DTC's system without a second
// dependency on the DTC crate.
pub use opentune_dtc::{DtcState, System};

/// Serde adapter for [`System`] (which has no serde impls of its own): encode
/// it as its canonical one-letter code.
mod system_serde {
    use super::System;
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(system: &Option<System>, ser: S) -> Result<S::Ok, S::Error> {
        match system {
            Some(s) => ser.serialize_char(s.letter()),
            None => ser.serialize_none(),
        }
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(de: D) -> Result<Option<System>, D::Error> {
        match Option::<char>::deserialize(de)? {
            Some(c) => System::from_letter(c).map(Some).ok_or_else(|| {
                serde::de::Error::custom(format!("invalid DTC system letter {c:?}"))
            }),
            None => Ok(None),
        }
    }
}

// ---------------------------------------------------------------------------
// Transport
// ---------------------------------------------------------------------------

/// One UDS/OBD request → response exchange: send `req`, get the ECU's raw
/// response bytes back.
///
/// The response is returned **as received**, including a `0x7F` negative
/// response — the engine classifies that itself. An `Err` means the request did
/// not complete at the transport level (no answer, timeout, I/O error); the
/// engine treats that as "the module did not answer".
///
/// A blanket impl makes any `FnMut(&[u8]) -> Result<Vec<u8>, String>` a
/// `RawDiag`, so a closure (or a scripted responder in tests) is a transport.
pub use opentune_core::RawDiag;

// ---------------------------------------------------------------------------
// Module list (data-defined)
// ---------------------------------------------------------------------------

/// The diagnostic protocol spoken to a module.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Protocol {
    /// ISO 14229 Unified Diagnostic Services (TesterPresent, ReadDataByIdentifier,
    /// ReadDTCInformation, ClearDiagnosticInformation).
    Uds,
    /// Legacy ISO 15031 / SAE J1979 OBD-II service modes (01, 03, 04).
    Obd,
    /// KWP2000 (ISO 14230) carried over a **VW TP2.0** channel — the protocol
    /// of PQ-era VAG modules (DSG at logical `0x02`, Haldex at `0x0A`, ABS,
    /// airbag, …) that do not speak UDS. Identity is read with
    /// readEcuIdentification (`0x1A`) and stored codes with
    /// readDTCByStatus (`0x18`); the TP2.0 channel is opened by the transport
    /// (see [`ModuleAddr::tp20_addr`]).
    Kwp,
}

/// One known diagnostic module address to probe.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModuleAddr {
    /// Human-readable module name, e.g. `"Engine"` or `"ABS"`.
    pub name: String,
    /// The module's diagnostic address (ISO-TP target / logical ECU address).
    pub addr: u8,
    /// CAN arbitration id for requests sent to the module.
    pub req_id: u32,
    /// CAN arbitration id the module answers on.
    pub resp_id: u32,
    /// The protocol used to talk to this module.
    pub protocol: Protocol,
    /// VW TP2.0 **logical address** of the module (`0x02` = DSG, `0x0A` =
    /// Haldex, …). Only meaningful for [`Protocol::Kwp`], where the
    /// application opens the per-module TP2.0 channel to this address; `None`
    /// (and omitted from JSON) for UDS and OBD modules, which are addressed by
    /// `req_id` / `resp_id`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tp20_addr: Option<u8>,
}

/// A vehicle's full module list: the data that drives a scan.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VehicleModules {
    /// Vehicle identifier (model / platform label — free text).
    pub vehicle: String,
    /// The known diagnostic addresses to probe.
    pub modules: Vec<ModuleAddr>,
}

impl VehicleModules {
    /// Parse a module list from its JSON form.
    pub fn from_json(s: &str) -> Result<Self, serde_json::Error> {
        serde_json::from_str(s)
    }

    /// Serialise the module list to pretty JSON.
    pub fn to_json(&self) -> Result<String, serde_json::Error> {
        serde_json::to_string_pretty(self)
    }
}

// ---------------------------------------------------------------------------
// Scan result model
// ---------------------------------------------------------------------------

/// A diagnostic trouble code found on a module: its decoded code and
/// description (via [`opentune_dtc`]) plus the UDS status byte when one was
/// supplied.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Dtc {
    /// Canonical 5-character code, e.g. `"P0101"`.
    pub code: String,
    /// Human-readable description from the bundled DTC table, or a generic
    /// fallback for a code that is not in it.
    pub description: String,
    /// The vehicle system the code belongs to (from its first letter).
    /// Serialised as its one-letter code (`"P"`/`"C"`/`"B"`/`"U"`). `None` for
    /// a KWP2000 VAG fault number, which has no SAE system letter.
    #[serde(
        with = "system_serde",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub system: Option<System>,
    /// ISO 14229-1 `DTCStatusMask` byte for a UDS record, or the KWP2000
    /// status byte for a VAG code; `None` for an OBD mode-03 code, which
    /// carries no status.
    pub status: Option<u8>,
    /// For a KWP2000 (VAG) module: the 2-byte fault as the 5-digit decimal
    /// **fault number** scan tools print. `None` for a UDS/OBD SAE code (whose
    /// text is in [`code`](Self::code)). OpenTune ships no public table turning
    /// a VAG fault number into SAE text, so a KWP code keeps its number and
    /// status and leaves [`system`](Self::system) `None` rather than guess.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vag_number: Option<u32>,
    /// The three DTC bytes of a UDS record as received. The last one is the
    /// failure type byte, which [`code`](Self::code) leaves out. `None` for
    /// OBD and KWP codes, which have only two bytes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub raw: Option<[u8; 3]>,
}

impl Dtc {
    /// The code as it should be shown: with the failure type byte for a UDS
    /// record (`"P0012-08"`), otherwise just [`code`](Self::code).
    pub fn full_code(&self) -> String {
        match self.raw {
            Some([_, _, ftb]) => opentune_dtc::full_code(&self.code, ftb),
            None => self.code.clone(),
        }
    }

    /// The UDS record's three bytes as hex (`"001208"`), the form some scan
    /// tools and workshop manuals list; `None` for an OBD or KWP code.
    pub fn raw_hex(&self) -> Option<String> {
        self.raw
            .map(|b| b.iter().map(|x| format!("{x:02X}")).collect())
    }

    /// What the status byte says, for a UDS record. `None` for OBD (no status)
    /// and KWP2000 (a status byte with other bit meanings).
    pub fn state(&self) -> Option<DtcState> {
        self.raw.and(self.status).map(DtcState::from_status)
    }
}

/// One `DID -> value` reading taken while identifying a module.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DidValue {
    /// The data identifier that was read, e.g. `0xF187`.
    pub did: u16,
    /// A short label for the DID (e.g. `"part_number"`).
    pub label: String,
    /// The raw value bytes.
    pub raw: Vec<u8>,
    /// The value decoded as text, when every byte is printable ASCII.
    pub text: Option<String>,
}

/// Identity information read from a (UDS) module.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Identity {
    /// Vehicle Identification Number (DID `0xF190`), when the module returned
    /// a printable one.
    pub vin: Option<String>,
    /// Other identity DIDs that were read (part number, software version, …).
    pub dids: Vec<DidValue>,
}

/// The result of probing one module.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModuleResult {
    /// The module name, copied from its [`ModuleAddr`].
    pub name: String,
    /// Whether the module answered the presence probe.
    pub present: bool,
    /// Identity read from the module (UDS only); `None` if absent, not read, or
    /// the read failed.
    pub identity: Option<Identity>,
    /// Diagnostic trouble codes that report a fault.
    pub dtcs: Vec<Dtc>,
    /// UDS records the module listed **without** any failure bit: codes whose
    /// test has not completed yet (this cycle or since the last clear), or
    /// that passed. Not faults, so they are kept apart from
    /// [`dtcs`](Self::dtcs) and not counted by [`VehicleScan::dtc_count`].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub no_fault: Vec<Dtc>,
    /// A non-fatal error encountered while reading a *present* module's identity
    /// or DTCs, **or** the reason a module could not be reached at all (its
    /// per-module transport / VW TP2.0 channel failed to open). The module
    /// still appears in the report; the scan continues.
    pub error: Option<String>,
}

impl ModuleResult {
    /// A module that could **not be reached**: its per-module transport or VW
    /// TP2.0 channel failed to open (setup timed out, adapter I/O error, or the
    /// module entry was misconfigured). Recorded `present = false` with the
    /// reason in [`error`](Self::error) — distinct from a module that *was*
    /// reached but did not answer the presence probe (`present = false`, no
    /// error).
    ///
    /// A per-module open failure is **not** fatal to a whole-vehicle scan: the
    /// driver loop records this and continues to the next module instead of
    /// aborting. On the first on-car run, probing an absent module (a cluster
    /// at `0x17`, a gearbox at `0x02` on a manual car) made the whole autoscan
    /// hard-abort with `open openport2: protocol error: ... TP2.0 channel
    /// setup ... did not answer`; this is how that is caught at the per-module
    /// boundary. See [`scan_each`].
    pub fn unreachable(name: impl Into<String>, reason: impl Into<String>) -> Self {
        ModuleResult {
            name: name.into(),
            present: false,
            identity: None,
            dtcs: Vec::new(),
            no_fault: Vec::new(),
            error: Some(reason.into()),
        }
    }
}

/// The outcome of a whole-vehicle scan: one [`ModuleResult`] per module probed,
/// in the order they appear in the [`VehicleModules`] list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VehicleScan {
    /// Per-module results.
    pub modules: Vec<ModuleResult>,
}

impl VehicleScan {
    /// The modules that answered the presence probe.
    pub fn present(&self) -> impl Iterator<Item = &ModuleResult> {
        self.modules.iter().filter(|m| m.present)
    }

    /// Total number of DTCs reporting a fault, across all modules.
    pub fn dtc_count(&self) -> usize {
        self.modules.iter().map(|m| m.dtcs.len()).sum()
    }

    /// Total number of records without a fault (not tested yet, or passed).
    pub fn no_fault_count(&self) -> usize {
        self.modules.iter().map(|m| m.no_fault.len()).sum()
    }
}

/// The result of clearing one module's stored codes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClearResult {
    /// The module name.
    pub name: String,
    /// Whether the module was present and acknowledged the clear.
    pub cleared: bool,
    /// Why the clear did not happen, when it did not.
    pub error: Option<String>,
}

// ---------------------------------------------------------------------------
// UDS / OBD service constants
// ---------------------------------------------------------------------------

const SID_TESTER_PRESENT: u8 = 0x3E;
const SID_READ_DATA_BY_ID: u8 = 0x22;
const SID_READ_DTC_INFO: u8 = 0x19;
const SID_CLEAR_DTC: u8 = 0x14;
const DTC_SUBFN_BY_STATUS_MASK: u8 = 0x02;
const DTC_STATUS_MASK_ALL: u8 = 0xFF;

const OBD_MODE_CURRENT_DATA: u8 = 0x01;
const OBD_MODE_READ_DTC: u8 = 0x03;
const OBD_MODE_CLEAR_DTC: u8 = 0x04;
const OBD_PID_SUPPORTED: u8 = 0x00;

// --- KWP2000 over VW TP2.0 (PQ-era VAG modules) ---
/// `startDiagnosticSession`; also the KWP presence probe (a module that
/// answers has the session open for the identity / DTC reads).
const KWP_SID_START_SESSION: u8 = 0x10;
/// `readEcuIdentification`.
const KWP_SID_READ_ECU_ID: u8 = 0x1A;
/// `readDiagnosticTroubleCodesByStatus`.
const KWP_SID_READ_DTC_BY_STATUS: u8 = 0x18;
/// `clearDiagnosticInformation`.
const KWP_SID_CLEAR_DTC: u8 = 0x14;
/// The diagnostic session VAG scan tools open on a PQ module (seen in public
/// PQ TP2.0 captures; the one opentune-dsg / -haldex use).
const KWP_DIAG_SESSION: u8 = 0x89;
/// `0x1A` option: the VAG identification record (part number, SW version,
/// component text).
const KWP_ID_VAG_RECORD: u8 = 0x9B;
/// `0x1A` option: ISO 14230-3 vehicleManufacturerECUHardwareNumber.
const KWP_ID_HW_NUMBER: u8 = 0x91;
/// `0x1A` option: ISO 14230-3 system name.
const KWP_ID_SYSTEM_NAME: u8 = 0x97;
/// Identification options read from a KWP module, in order.
const KWP_ID_OPTIONS: &[u8] = &[KWP_ID_VAG_RECORD, KWP_ID_HW_NUMBER, KWP_ID_SYSTEM_NAME];
/// `readDTCByStatus` request forms tried, in order, for a KWP/TP2.0 module —
/// each the whole `0x18` application payload. A VAG EDC16 that refuses one with
/// a format/subfunction NRC (`0x12`/`0x11`/`0x31`, see
/// [`is_dtc_format_rejection`]) is retried with the next form before DTC read is
/// reported unsupported; a non-format failure on any form stops the chain and
/// is surfaced as-is.
///
/// 1. `18 02 FF 00` — the documented VAG "identified"/stored form, group
///    `0xFF00` (all groups); what a PQ-era VAG module expects.
/// 2. `18 00 FF 00` — the alternate all-codes form (statusMask `0x00`); some
///    EDC16 units reject the `0x02` selector and want this.
/// 3. `18 02 FF FF` — stored codes, group `0xFFFF`. `TBK/vag-tool` (MIT) sends
///    exactly these four bytes for its VW TP2.0 fault-memory read; the on-car
///    `03G906021PL` refused forms 1 and 2 with NRC `0x12` (which ISO/DIS
///    14230-3 defines as *subfunction unsupported OR invalid format*), so the
///    group bytes, not SID `0x18`, may be what it rejects.
/// 4. `18 02` — the short VW form with no group bytes. A first-hand hardware
///    report has this two-byte request reading faults from VW TP2.0 modules
///    `08`/`09`/`19`/`61`.
///
/// Both new forms are *unverified* on this exact Bosch ECU (no public wire
/// trace of an accepted `0x18` on engine `0x01`); they are candidates tried
/// before giving up, not a confirmed default. Sources: `TBK/vag-tool`
/// `src/kwp2000.rs` (MIT); the VW TP2.0 hardware report on goingelectric.de;
/// ISO/DIS 14230-3 NRC table. See golf-edc16-research.md §2.
const KWP_DTC_FORMS: &[&[u8]] = &[
    &[KWP_SID_READ_DTC_BY_STATUS, 0x02, 0xFF, 0x00],
    &[KWP_SID_READ_DTC_BY_STATUS, 0x00, 0xFF, 0x00],
    &[KWP_SID_READ_DTC_BY_STATUS, 0x02, 0xFF, 0xFF],
    &[KWP_SID_READ_DTC_BY_STATUS, 0x02],
];

/// DID `0xF190` — VIN (ISO 14229-1 identification DID).
const DID_VIN: u16 = 0xF190;

/// Identity DIDs read from a UDS module, with their labels. `0xF190` (VIN) is
/// handled separately and lifted into [`Identity::vin`].
const IDENTITY_DIDS: &[(u16, &str)] = &[
    (0xF187, "part_number"),       // VehicleManufacturerSparePartNumber
    (0xF189, "sw_version"),        // VehicleManufacturerECUSoftwareVersionNumber
    (0xF191, "hw_number"),         // VehicleManufacturerECUHardwareNumber
    (0xF195, "sw_version_number"), // SystemSupplierECUSoftwareVersionNumber
];

// ---------------------------------------------------------------------------
// Response checking (mirrors opentune-coding's `check`)
// ---------------------------------------------------------------------------

/// Validate a UDS response against the request's service id (`req_sid`): accept
/// a positive response (`req_sid + 0x40`), map a negative response (`0x7F`) to a
/// descriptive error, and reject a truncated `0x7F` or one that echoes a
/// *different* requested service (a mis-correlated response).
fn check(req_sid: u8, resp: &[u8]) -> Result<(), String> {
    if resp.is_empty() {
        return Err("empty response".into());
    }
    if resp[0] == 0x7F {
        if resp.len() < 3 {
            return Err("truncated negative response".into());
        }
        if resp[1] != req_sid {
            return Err(format!(
                "negative response echoes service 0x{:02X}, expected 0x{req_sid:02X}",
                resp[1]
            ));
        }
        return Err(format!(
            "negative response 0x{:02X} to service 0x{req_sid:02X}",
            resp[2]
        ));
    }
    let want = req_sid.wrapping_add(0x40);
    if resp[0] != want {
        return Err(format!(
            "unexpected response SID 0x{:02X} (wanted 0x{want:02X})",
            resp[0]
        ));
    }
    Ok(())
}

/// Whether `resp` is a well-formed reply to our own service `req_sid` — a
/// positive response, or a negative response that correctly echoes our service.
/// Used for presence probing, where even a "service not supported" refusal
/// proves the module is on the bus and answering.
fn responded(req_sid: u8, resp: &[u8]) -> bool {
    match resp.first() {
        None => false,
        Some(&0x7F) => resp.len() >= 3 && resp[1] == req_sid,
        Some(&sid) => sid == req_sid.wrapping_add(0x40),
    }
}

// ---------------------------------------------------------------------------
// Per-module reads
// ---------------------------------------------------------------------------

/// Presence probe: TesterPresent (UDS) or a cheap "supported PIDs" read (OBD).
/// Returns `true` only if the module produced a well-formed reply to the probe.
fn ping(diag: &mut dyn RawDiag, module: &ModuleAddr) -> bool {
    let (req, sid): (Vec<u8>, u8) = match module.protocol {
        Protocol::Uds => (vec![SID_TESTER_PRESENT, 0x00], SID_TESTER_PRESENT),
        Protocol::Obd => (
            vec![OBD_MODE_CURRENT_DATA, OBD_PID_SUPPORTED],
            OBD_MODE_CURRENT_DATA,
        ),
        // KWP over TP2.0: startDiagnosticSession both proves presence and
        // opens the session the identity / DTC reads need.
        Protocol::Kwp => (
            vec![KWP_SID_START_SESSION, KWP_DIAG_SESSION],
            KWP_SID_START_SESSION,
        ),
    };
    match diag.request(&req) {
        Ok(resp) => responded(sid, &resp),
        Err(_) => false,
    }
}

/// Read one DID with ReadDataByIdentifier (0x22); returns its data bytes. The
/// positive response must echo the requested DID, so a mis-correlated reply is
/// rejected rather than taken as this DID's value.
fn read_did(diag: &mut dyn RawDiag, did: u16) -> Result<Vec<u8>, String> {
    let req = [SID_READ_DATA_BY_ID, (did >> 8) as u8, did as u8];
    let resp = diag.request(&req)?;
    check(SID_READ_DATA_BY_ID, &resp)?;
    if resp.len() < 3 || resp[1] != (did >> 8) as u8 || resp[2] != did as u8 {
        return Err(format!("0x22 response did not echo DID 0x{did:04X}"));
    }
    Ok(resp[3..].to_vec())
}

/// Decode a byte string as trimmed printable ASCII, or `None` if any byte is
/// non-printable (ignoring trailing NULs and spaces used as padding).
fn decode_ascii(raw: &[u8]) -> Option<String> {
    let trimmed: &[u8] = {
        let end = raw
            .iter()
            .rposition(|&b| b != 0x00 && b != b' ')
            .map(|i| i + 1)
            .unwrap_or(0);
        &raw[..end]
    };
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.iter().all(|&b| (0x20..=0x7E).contains(&b)) {
        Some(trimmed.iter().map(|&b| b as char).collect())
    } else {
        None
    }
}

/// Read a UDS module's identity: VIN (`0xF190`) plus the part/SW DIDs. A DID the
/// module does not provide is skipped, not treated as a failure; only an
/// unexpected protocol error (mis-correlated / truncated) stops identity read.
fn read_identity(diag: &mut dyn RawDiag) -> Result<Identity, String> {
    let mut identity = Identity::default();

    match read_did(diag, DID_VIN) {
        Ok(raw) => identity.vin = decode_ascii(&raw),
        Err(e) if is_unsupported(&e) => {}
        Err(e) => return Err(e),
    }

    for &(did, label) in IDENTITY_DIDS {
        match read_did(diag, did) {
            Ok(raw) => {
                let text = decode_ascii(&raw);
                identity.dids.push(DidValue {
                    did,
                    label: label.to_string(),
                    raw,
                    text,
                });
            }
            Err(e) if is_unsupported(&e) => {}
            Err(e) => return Err(e),
        }
    }

    Ok(identity)
}

/// Whether an error is a benign "this module does not offer that DID" — a UDS
/// negative response (the module answered, just not with data). A transport
/// failure or a mis-correlated reply is not benign.
fn is_unsupported(err: &str) -> bool {
    err.starts_with("negative response")
}

/// What one module's DTC read returned.
#[derive(Debug, Default)]
struct DtcRead {
    /// Codes reporting a fault.
    dtcs: Vec<Dtc>,
    /// UDS records without a failure bit ([`ModuleResult::no_fault`]).
    no_fault: Vec<Dtc>,
    /// The codes above are real, but the list may be incomplete or odd.
    warning: Option<String>,
}

/// Read stored DTCs from a module, choosing the service by its protocol:
/// UDS ReadDTCInformation (0x19 sub 0x02 reportDTCByStatusMask), or OBD mode 03.
fn read_dtcs(diag: &mut dyn RawDiag, module: &ModuleAddr) -> Result<DtcRead, String> {
    match module.protocol {
        Protocol::Uds => read_dtcs_uds(diag),
        Protocol::Obd => read_dtcs_obd(diag).map(|dtcs| DtcRead {
            dtcs,
            ..DtcRead::default()
        }),
        Protocol::Kwp => read_dtcs_kwp(diag),
    }
}

/// UDS path: `19 02 FF`, response `59 02 <availabilityMask> <records…>`, each
/// record `[dtc_hi, dtc_mid, dtc_lo, status]`. The records are handed to
/// [`opentune_dtc::decode_uds`] for code + status decoding, then split into
/// faults and records without a failure bit: mask `FF` also matches "test not
/// completed", so a healthy module can list every code it knows.
///
fn read_dtcs_uds(diag: &mut dyn RawDiag) -> Result<DtcRead, String> {
    let req = [
        SID_READ_DTC_INFO,
        DTC_SUBFN_BY_STATUS_MASK,
        DTC_STATUS_MASK_ALL,
    ];
    let resp = diag.request(&req)?;
    check(SID_READ_DTC_INFO, &resp)?;
    // resp[0] = 0x59, resp[1] must echo the sub-function, resp[2] = availability
    // mask. Everything after is the 4-byte record list.
    if resp.len() < 2 || resp[1] != DTC_SUBFN_BY_STATUS_MASK {
        return Err(format!(
            "0x19 response did not echo sub-function 0x{DTC_SUBFN_BY_STATUS_MASK:02X}"
        ));
    }
    if resp.len() < 3 {
        return Err("0x19 response missing status-availability mask".into());
    }
    let records = &resp[3..];
    let mut out = DtcRead::default();
    for rec in opentune_dtc::decode_uds(records) {
        let fault = rec.is_fault(resp[2]);
        let dtc = Dtc {
            code: rec.dtc.code,
            description: rec.dtc.description,
            system: Some(rec.dtc.system),
            status: Some(rec.status),
            vag_number: None,
            raw: Some(rec.raw),
        };
        if fault {
            out.dtcs.push(dtc);
        } else {
            out.no_fault.push(dtc);
        }
    }
    if records.len() % 4 != 0 {
        out.warning = Some(format!(
            "0x19 response ends in {} stray byte(s); a code may be missing",
            records.len() % 4
        ));
    }
    Ok(out)
}

/// OBD path: mode `03`, response `43 [count] <2-byte DTCs…>`. ISO 15031-5 codes
/// carry no status byte. Each 2-byte code uses the same bit layout as the first
/// two UDS DTC bytes, so [`opentune_dtc::format_code`] + [`opentune_dtc::lookup`]
/// decode it. `0x0000` pairs (no code / padding) are skipped.
fn read_dtcs_obd(diag: &mut dyn RawDiag) -> Result<Vec<Dtc>, String> {
    let resp = diag.request(&[OBD_MODE_READ_DTC])?;
    if resp.first() != Some(&(OBD_MODE_READ_DTC + 0x40)) {
        return Err(format!(
            "unexpected OBD mode-03 response 0x{:02X} (wanted 0x43)",
            resp.first().copied().unwrap_or(0)
        ));
    }
    let mut body = &resp[1..];
    // Some stacks prefix the DTC pairs with a count byte. If what remains is an
    // odd number of bytes, the leading byte can only be that count; drop it so
    // the rest parses as whole 2-byte codes.
    if body.len() % 2 == 1 {
        body = &body[1..];
    }
    let mut out = Vec::new();
    for pair in body.chunks_exact(2) {
        if pair == [0x00, 0x00] {
            continue; // no code / padding
        }
        let code = opentune_dtc::format_code(pair[0], pair[1], 0x00);
        let dtc = opentune_dtc::lookup(&code).unwrap_or(opentune_dtc::Dtc {
            code: code.clone(),
            description: "Manufacturer-specific / unknown code".to_string(),
            system: System::Powertrain,
        });
        out.push(Dtc {
            code: dtc.code,
            description: dtc.description,
            system: Some(dtc.system),
            status: None,
            vag_number: None,
            raw: None,
        });
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// KWP2000-over-VW-TP2.0 reads (PQ-era VAG modules: DSG, Haldex, ABS, …)
// ---------------------------------------------------------------------------

/// Read one `readEcuIdentification` option (`0x1A <option>`): the positive
/// response is `5A <option> <record…>`. The echoed option is verified and the
/// record (the bytes after it) returned.
fn read_ecu_id_kwp(diag: &mut dyn RawDiag, option: u8) -> Result<Vec<u8>, String> {
    let resp = diag.request(&[KWP_SID_READ_ECU_ID, option])?;
    check(KWP_SID_READ_ECU_ID, &resp)?;
    if resp.len() < 2 || resp[1] != option {
        return Err(format!(
            "0x1A response did not echo identification option 0x{option:02X}"
        ));
    }
    Ok(resp[2..].to_vec())
}

/// Decode a byte run as VAG-record ASCII: every non-printable byte becomes a
/// space, then the ends are trimmed (the binary middle bytes of a `0x9B`
/// record never pretend to be text).
fn kwp_ascii(raw: &[u8]) -> String {
    raw.iter()
        .map(|&b| {
            if (0x20..0x7F).contains(&b) {
                b as char
            } else {
                ' '
            }
        })
        .collect::<String>()
        .trim()
        .to_string()
}

/// Lift a `readEcuIdentification` option into [`Identity::dids`]: the VAG
/// `0x9B` record's part number / software version / component text, or the
/// ISO 14230-3 hardware number (`0x91`) / system name (`0x97`). Each
/// [`DidValue`] carries the option byte as its `did` and the raw bytes it was
/// taken from. "Decode where you can": the record's binary middle bytes have
/// no public layout, so they are left out rather than guessed.
fn push_kwp_identity(id: &mut Identity, option: u8, rec: &[u8]) {
    let mut push = |label: &str, bytes: &[u8]| {
        let text = kwp_ascii(bytes);
        if !text.is_empty() {
            id.dids.push(DidValue {
                did: u16::from(option),
                label: label.to_string(),
                raw: bytes.to_vec(),
                text: Some(text),
            });
        }
    };
    match option {
        // VAG 0x9B layout (opentune-dsg / -haldex, from a public PQ capture):
        // 12 ASCII part number, 4 ASCII software version, 10 binary bytes,
        // then component text.
        KWP_ID_VAG_RECORD => {
            push(
                "part_number",
                rec.get(..12.min(rec.len())).unwrap_or_default(),
            );
            if rec.len() > 12 {
                push(
                    "sw_version",
                    rec.get(12..16.min(rec.len())).unwrap_or_default(),
                );
            }
            if rec.len() > 26 {
                push("component", rec.get(26..).unwrap_or_default());
            }
        }
        KWP_ID_HW_NUMBER => push("hw_number", rec),
        KWP_ID_SYSTEM_NAME => push("system_name", rec),
        _ => push("id_record", rec),
    }
}

/// Read a KWP2000 (VAG) module's identity: the identification options in
/// [`KWP_ID_OPTIONS`]. An option the module refuses with a negative response is
/// skipped (it simply does not offer it); only an unexpected protocol error
/// (mis-correlated / truncated) stops the identity read. A KWP module reports
/// no VIN through `0x1A`, so [`Identity::vin`] stays `None`.
fn read_identity_kwp(diag: &mut dyn RawDiag) -> Result<Identity, String> {
    let mut identity = Identity::default();
    for &option in KWP_ID_OPTIONS {
        match read_ecu_id_kwp(diag, option) {
            Ok(rec) => push_kwp_identity(&mut identity, option, &rec),
            Err(e) if is_unsupported(&e) => {}
            Err(e) => return Err(e),
        }
    }
    Ok(identity)
}

/// KWP2000 path: `readDTCByStatus` (`0x18`), response
/// `58 <count> (dtc_hi dtc_lo status)*`. Unlike a UDS/OBD code, a VAG module's
/// code is a 2-byte **fault number** (the 5-digit value scan tools print) with
/// a KWP status byte — OpenTune ships no public table turning it into SAE text,
/// so it is stored as its number ([`Dtc::vag_number`]) and status, with no SAE
/// [`System`]. `0x0000` records (padding) are skipped.
///
/// The forms are tried in [`KWP_DTC_FORMS`] order — the documented VAG form
/// `18 02 FF 00`, the alternate all-codes form `18 00 FF 00`, then the two
/// untried-on-this-ECU candidates `18 02 FF FF` (TBK/vag-tool) and the short
/// `18 02`. A VAG EDC16 that rejects a form with a format/subfunction NRC
/// (`0x12` subFunctionNotSupported/invalidFormat, `0x11` serviceNotSupported,
/// or `0x31` requestOutOfRange) is retried with the next form. If every form is
/// refused that way, DTC read is reported *unsupported in this format* rather
/// than erroring the module out: the module still appears in the report
/// (present, with its identity), and the scan continues. A non-format failure
/// (mis-correlated or truncated reply, transport error) on any form stops the
/// chain and is surfaced as-is. This matches the on-car EDC16 (`03G906021PL`,
/// 1.9 TDI), which answered KWP identity but returned `negative response 0x12
/// to service 0x18` for the stored-codes selector.
fn read_dtcs_kwp(diag: &mut dyn RawDiag) -> Result<DtcRead, String> {
    for form in KWP_DTC_FORMS {
        match read_dtcs_kwp_form(diag, form) {
            Ok(read) => return Ok(read),
            // This form was refused with a format/subfunction NRC: try the next.
            Err(e) if is_dtc_format_rejection(&e) => continue,
            // A different failure (mis-correlated/truncated reply, transport
            // error) is surfaced as-is rather than masked by the next form.
            Err(e) => return Err(e),
        }
    }
    Err(
        "DTC read unsupported in this format (readDTCByStatus 18 02 FF 00, \
         18 00 FF 00, 18 02 FF FF and 18 02 all refused)"
            .into(),
    )
}

/// Issue one `readDTCByStatus` form (the whole `0x18` application payload) and
/// decode the `58 <count> (dtc_hi dtc_lo status)*` response into [`Dtc`]s (see
/// [`read_dtcs_kwp`] for the fallback chain that chooses the form).
///
/// The count byte is checked against the records received. Every record that
/// did arrive is kept, and a mismatch is reported next to them, so a cut-off
/// reply cannot pass for a complete (or empty) fault memory.
fn read_dtcs_kwp_form(diag: &mut dyn RawDiag, req: &[u8]) -> Result<DtcRead, String> {
    let resp = diag.request(req)?;
    check(KWP_SID_READ_DTC_BY_STATUS, &resp)?;
    // resp[0] = 0x58, resp[1] = count; the records are the 3-byte run after it.
    if resp.len() < 2 {
        return Err("0x18 response missing the DTC count byte".into());
    }
    let count = usize::from(resp[1]);
    let body = &resp[2..];
    let mut out = DtcRead::default();
    let mut beyond = 0;
    for (i, rec) in body.chunks_exact(3).enumerate() {
        let code = u16::from_be_bytes([rec[0], rec[1]]);
        if code == 0 {
            continue; // no code / padding
        }
        if i >= count {
            beyond += 1;
        }
        out.dtcs.push(Dtc {
            code: code.to_string(),
            description: format!(
                "VAG fault number {code} (KWP2000; no public fault-number-to-text table)"
            ),
            system: None,
            status: Some(rec[2]),
            vag_number: Some(u32::from(code)),
            raw: None,
        });
    }
    if body.len() < count * 3 {
        out.warning = Some(format!(
            "the module reports {count} stored code(s) but only {} arrived; the list is incomplete",
            body.len() / 3
        ));
    } else if beyond > 0 {
        out.warning = Some(format!(
            "the module reports {count} stored code(s) but sent {beyond} more; all are listed"
        ));
    }
    Ok(out)
}

/// Whether a KWP error is a `readDTCByStatus` format/subfunction rejection
/// worth retrying with the alternate `0x18` form: subFunctionNotSupported
/// (`0x12`), serviceNotSupported (`0x11`) or requestOutOfRange (`0x31`). These
/// are produced by [`check`] as `"negative response 0xNN to service 0x18"`.
fn is_dtc_format_rejection(err: &str) -> bool {
    err.starts_with("negative response 0x12")
        || err.starts_with("negative response 0x11")
        || err.starts_with("negative response 0x31")
}

// ---------------------------------------------------------------------------
// Engine
// ---------------------------------------------------------------------------

/// Scan a whole vehicle: probe each module in the list, and for every one that
/// answers, read its identity (UDS only) and its stored DTCs.
///
/// This is **read-only** — no module is ever written to. A module that does not
/// answer the presence probe is recorded with `present = false` and no error;
/// the scan always continues to the next module. A *present* module whose
/// identity or DTC read fails is still reported, with the reason in
/// [`ModuleResult::error`].
pub fn scan(diag: &mut dyn RawDiag, modules: &VehicleModules) -> VehicleScan {
    VehicleScan {
        modules: modules
            .modules
            .iter()
            .map(|module| scan_module(diag, module))
            .collect(),
    }
}

/// Scan a whole vehicle where **each module is reached over its own
/// transport**, opened on demand — the shape an application needs when the
/// adapter is re-bound per module (an ELM327's fixed request/receive headers)
/// or when a KWP module needs its own VW TP2.0 channel set up to its logical
/// address.
///
/// For each module in order, `open_and_scan` is called to open that module's
/// transport and scan it (typically: open a channel / re-bind the adapter,
/// build a [`RawDiag`], then return [`scan_module`]'s result). The crucial
/// property this adds over a bare loop: if `open_and_scan` returns `Err` — a
/// **TP2.0 channel that never set up**, an adapter I/O error, a misconfigured
/// module entry — that one module is recorded [`ModuleResult::unreachable`]
/// with the reason and the scan **continues** to the next module, instead of a
/// single non-answering module aborting the whole scan. The report still lists
/// every module.
///
/// This is the non-fatal per-module boundary: a closure that opens a transport
/// and propagates its open error with `?` is enough, and the failure is
/// contained here. Modules that *do* open are scanned exactly as [`scan`] would
/// scan them.
pub fn scan_each<F>(modules: &VehicleModules, mut open_and_scan: F) -> VehicleScan
where
    F: FnMut(&ModuleAddr) -> Result<ModuleResult, String>,
{
    VehicleScan {
        modules: modules
            .modules
            .iter()
            .map(|module| {
                open_and_scan(module)
                    .unwrap_or_else(|reason| ModuleResult::unreachable(&module.name, reason))
            })
            .collect(),
    }
}

/// Scan **one** module over a transport that is already bound to that module's
/// address (`req_id` / `resp_id`): probe presence, then read its identity (UDS
/// only) and stored DTCs. Read-only.
///
/// This is the building block [`scan`] loops over. An application whose
/// transport must be re-bound per module (e.g. an ELM327, whose request/receive
/// headers are fixed when the adapter is opened) calls this once per module with
/// a transport opened on that module's arbitration IDs, so every module is
/// probed on its own address instead of all of them hitting one ECU.
pub fn scan_module(diag: &mut dyn RawDiag, module: &ModuleAddr) -> ModuleResult {
    if !ping(diag, module) {
        return ModuleResult {
            name: module.name.clone(),
            present: false,
            identity: None,
            dtcs: Vec::new(),
            no_fault: Vec::new(),
            error: None,
        };
    }

    let mut errors: Vec<String> = Vec::new();

    let identity = match module.protocol {
        Protocol::Uds => match read_identity(diag) {
            Ok(id) => Some(id),
            Err(e) => {
                errors.push(format!("identity: {e}"));
                None
            }
        },
        // Generic OBD modules are not identified by DID; mode 09 is out of
        // scope for this engine.
        Protocol::Obd => None,
        Protocol::Kwp => match read_identity_kwp(diag) {
            Ok(id) => Some(id),
            Err(e) => {
                errors.push(format!("identity: {e}"));
                None
            }
        },
    };

    let read = match read_dtcs(diag, module) {
        Ok(d) => d,
        Err(e) => {
            errors.push(format!("dtc: {e}"));
            DtcRead::default()
        }
    };
    if let Some(w) = read.warning {
        errors.push(format!("dtc: {w}"));
    }

    ModuleResult {
        name: module.name.clone(),
        present: true,
        identity,
        dtcs: read.dtcs,
        no_fault: read.no_fault,
        error: if errors.is_empty() {
            None
        } else {
            Some(errors.join("; "))
        },
    }
}

/// Clear stored DTCs on **every present module** with ClearDiagnosticInformation
/// (UDS `0x14` all-groups `FF FF FF`, or OBD mode `04`).
///
/// This is the engine's only mutating operation, and it is deliberately **not**
/// part of [`scan`]: the caller invokes it explicitly. Each module is pinged
/// first; absent modules are skipped (recorded `cleared = false`, no error).
///
/// Every module's requests go to the same `diag`, so this is only correct when
/// that transport routes by module address. A transport bound to one fixed
/// address must instead call [`clear_module`] once per module, re-bound to that
/// module's `req_id` / `resp_id` — otherwise every "clear" lands on one ECU.
pub fn clear_all(diag: &mut dyn RawDiag, modules: &VehicleModules) -> Vec<ClearResult> {
    modules
        .modules
        .iter()
        .map(|module| clear_module(diag, module))
        .collect()
}

/// Clear stored DTCs on **one** module over a transport already bound to that
/// module's address. Pings first; an absent module is reported `cleared = false`
/// with no error. `cleared = true` only when the module acknowledged the clear
/// with the matching positive response.
pub fn clear_module(diag: &mut dyn RawDiag, module: &ModuleAddr) -> ClearResult {
    if !ping(diag, module) {
        return ClearResult {
            name: module.name.clone(),
            cleared: false,
            error: None,
        };
    }

    let result = match module.protocol {
        Protocol::Uds => {
            let req = [SID_CLEAR_DTC, 0xFF, 0xFF, 0xFF];
            diag.request(&req)
                .and_then(|resp| check(SID_CLEAR_DTC, &resp))
        }
        Protocol::Obd => diag.request(&[OBD_MODE_CLEAR_DTC]).and_then(|resp| {
            if resp.first() == Some(&(OBD_MODE_CLEAR_DTC + 0x40)) {
                Ok(())
            } else {
                Err(format!(
                    "unexpected OBD mode-04 response 0x{:02X} (wanted 0x44)",
                    resp.first().copied().unwrap_or(0)
                ))
            }
        }),
        // KWP2000 clearDiagnosticInformation, all groups (0xFF00).
        Protocol::Kwp => diag
            .request(&[KWP_SID_CLEAR_DTC, 0xFF, 0x00])
            .and_then(|resp| check(KWP_SID_CLEAR_DTC, &resp)),
    };

    match result {
        Ok(()) => ClearResult {
            name: module.name.clone(),
            cleared: true,
            error: None,
        },
        Err(e) => ClearResult {
            name: module.name.clone(),
            cleared: false,
            error: Some(e),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    /// A scripted transport for a multi-module vehicle on a single simulated
    /// bus. The engine pings each module exactly once before reading from it, so
    /// each ping advances an internal cursor to the next module; every request
    /// after a ping (and before the next) is routed to that module's script.
    struct ScriptDiag {
        /// Per-module request→response tables, in module order.
        scripts: Vec<ModuleScript>,
        /// Index of the module currently selected (`None` before the first ping).
        cursor: Option<usize>,
    }

    /// One module's scripted behaviour.
    struct ModuleScript {
        /// `true` if the module answers the presence probe.
        present: bool,
        /// Exact-request → response map for everything after the ping.
        responses: HashMap<Vec<u8>, Vec<u8>>,
    }

    impl ScriptDiag {
        fn new(scripts: Vec<ModuleScript>) -> Self {
            ScriptDiag {
                scripts,
                cursor: None,
            }
        }

        fn is_ping(req: &[u8]) -> bool {
            matches!(
                req,
                [SID_TESTER_PRESENT, 0x00]
                    | [OBD_MODE_CURRENT_DATA, OBD_PID_SUPPORTED]
                    | [KWP_SID_START_SESSION, KWP_DIAG_SESSION]
            )
        }
    }

    impl RawDiag for ScriptDiag {
        fn request(&mut self, req: &[u8]) -> Result<Vec<u8>, String> {
            if Self::is_ping(req) {
                // Advance to the next module and answer the probe.
                let next = self.cursor.map(|c| c + 1).unwrap_or(0);
                self.cursor = Some(next);
                let script = self
                    .scripts
                    .get(next)
                    .ok_or_else(|| "ping past end of vehicle".to_string())?;
                return if script.present {
                    // A positive TesterPresent / session / supported-PID reply.
                    match req {
                        [SID_TESTER_PRESENT, 0x00] => Ok(vec![0x7E, 0x00]),
                        [KWP_SID_START_SESSION, s] => Ok(vec![0x50, *s]),
                        _ => Ok(vec![0x41, 0x00, 0x00, 0x00, 0x00]),
                    }
                } else {
                    Err("no response (module absent)".to_string())
                };
            }

            let idx = self
                .cursor
                .ok_or_else(|| "request before any ping".to_string())?;
            let script = &self.scripts[idx];
            script
                .responses
                .get(req)
                .cloned()
                .ok_or_else(|| format!("no scripted response for {req:02X?}"))
        }
    }

    fn uds(name: &str, addr: u8) -> ModuleAddr {
        ModuleAddr {
            name: name.into(),
            addr,
            req_id: 0x700 + addr as u32,
            resp_id: 0x708 + addr as u32,
            protocol: Protocol::Uds,
            tp20_addr: None,
        }
    }

    fn obd(name: &str, addr: u8) -> ModuleAddr {
        ModuleAddr {
            name: name.into(),
            addr,
            req_id: 0x7DF,
            resp_id: 0x7E8,
            protocol: Protocol::Obd,
            tp20_addr: None,
        }
    }

    fn kwp(name: &str, tp20_addr: u8) -> ModuleAddr {
        ModuleAddr {
            name: name.into(),
            addr: tp20_addr,
            // TP2.0 setup is on the 0x200 broadcast; these ids are informational
            // for a KWP module (the channel is opened by tp20_addr).
            req_id: 0x200,
            resp_id: 0x200 + tp20_addr as u32,
            protocol: Protocol::Kwp,
            tp20_addr: Some(tp20_addr),
        }
    }

    /// Build the ASCII payload of a 0x22 positive response for `did`.
    fn did_resp(did: u16, text: &str) -> Vec<u8> {
        let mut v = vec![0x62, (did >> 8) as u8, did as u8];
        v.extend_from_slice(text.as_bytes());
        v
    }

    #[test]
    fn three_module_vehicle_two_present_one_absent() {
        // Module 0: UDS Engine, present, VIN + part/SW, two DTCs (P0101, U0100).
        let mut engine = HashMap::new();
        engine.insert(
            vec![0x22, 0xF1, 0x90],
            did_resp(0xF190, "WVWZZZ1KZAW000001"),
        );
        engine.insert(vec![0x22, 0xF1, 0x87], did_resp(0xF187, "04E906016AD"));
        engine.insert(vec![0x22, 0xF1, 0x89], did_resp(0xF189, "0004"));
        // DIDs the module does not offer answer with a UDS negative response.
        engine.insert(vec![0x22, 0xF1, 0x91], vec![0x7F, 0x22, 0x31]);
        engine.insert(vec![0x22, 0xF1, 0x95], vec![0x7F, 0x22, 0x31]);
        // 0x19/02: availability 0xFF, then P0101 (status 0x24) and U0100 (0x2F).
        engine.insert(
            vec![0x19, 0x02, 0xFF],
            vec![
                0x59, 0x02, 0xFF, 0x01, 0x01, 0x00, 0x24, 0xC1, 0x00, 0x00, 0x2F,
            ],
        );
        let engine_script = ModuleScript {
            present: true,
            responses: engine,
        };

        // Module 1: OBD Transmission, present, no identity (OBD), one DTC P0700.
        let mut trans = HashMap::new();
        // mode 03: count byte 0x01, then P0700 (0x07 0x00).
        trans.insert(vec![0x03], vec![0x43, 0x01, 0x07, 0x00]);
        let trans_script = ModuleScript {
            present: true,
            responses: trans,
        };

        // Module 2: UDS ABS, absent.
        let abs_script = ModuleScript {
            present: false,
            responses: HashMap::new(),
        };

        let mut diag = ScriptDiag::new(vec![engine_script, trans_script, abs_script]);

        let modules = VehicleModules {
            vehicle: "test-vehicle".into(),
            modules: vec![
                uds("Engine", 0x01),
                obd("Transmission", 0x02),
                uds("ABS", 0x03),
            ],
        };

        let report = scan(&mut diag, &modules);
        assert_eq!(report.modules.len(), 3);

        // --- Engine (UDS) ---
        let eng = &report.modules[0];
        assert_eq!(eng.name, "Engine");
        assert!(eng.present);
        assert!(eng.error.is_none(), "unexpected error: {:?}", eng.error);
        let id = eng.identity.as_ref().expect("engine identity");
        assert_eq!(id.vin.as_deref(), Some("WVWZZZ1KZAW000001"));
        // Only the two offered DIDs were recorded; unsupported ones were skipped.
        assert_eq!(id.dids.len(), 2);
        assert_eq!(id.dids[0].did, 0xF187);
        assert_eq!(id.dids[0].text.as_deref(), Some("04E906016AD"));
        // DTCs decoded + status via opentune-dtc.
        assert_eq!(eng.dtcs.len(), 2);
        assert_eq!(eng.dtcs[0].code, "P0101");
        assert_eq!(eng.dtcs[0].status, Some(0x24));
        assert_eq!(eng.dtcs[0].system, Some(System::Powertrain));
        assert_eq!(eng.dtcs[1].code, "U0100");
        assert_eq!(eng.dtcs[1].status, Some(0x2F));
        assert_eq!(eng.dtcs[1].system, Some(System::Network));
        // The DTC description came from the bundled table (reused, not invented).
        assert_eq!(
            eng.dtcs[0].description,
            opentune_dtc::lookup("P0101").unwrap().description
        );

        // --- Transmission (OBD) ---
        let trans = &report.modules[1];
        assert!(trans.present);
        assert!(trans.identity.is_none(), "OBD module has no DID identity");
        assert_eq!(trans.dtcs.len(), 1);
        assert_eq!(trans.dtcs[0].code, "P0700");
        assert_eq!(trans.dtcs[0].status, None, "OBD codes carry no status");

        // --- ABS (absent) ---
        let abs = &report.modules[2];
        assert!(!abs.present);
        assert!(abs.identity.is_none());
        assert!(abs.dtcs.is_empty());
        assert!(abs.error.is_none(), "absent module is not a hard error");

        // Aggregate helpers.
        assert_eq!(report.present().count(), 2);
        assert_eq!(report.dtc_count(), 3);
    }

    #[test]
    fn negative_response_to_dtc_read_is_handled_gracefully() {
        // A present UDS module that refuses ReadDTCInformation with a negative
        // response. The module is still reported; the error is captured; the
        // scan does not panic or abort.
        let mut m = HashMap::new();
        m.insert(vec![0x22, 0xF1, 0x90], did_resp(0xF190, "VIN0000000000001"));
        // Unsupported identity DIDs.
        for did in [0xF187u16, 0xF189, 0xF191, 0xF195] {
            m.insert(
                vec![0x22, (did >> 8) as u8, did as u8],
                vec![0x7F, 0x22, 0x31],
            );
        }
        // 0x19 → negative response 0x31 (requestOutOfRange).
        m.insert(vec![0x19, 0x02, 0xFF], vec![0x7F, 0x19, 0x31]);
        let script = ModuleScript {
            present: true,
            responses: m,
        };
        let mut diag = ScriptDiag::new(vec![script]);
        let modules = VehicleModules {
            vehicle: "neg".into(),
            modules: vec![uds("Engine", 0x01)],
        };
        let report = scan(&mut diag, &modules);
        let eng = &report.modules[0];
        assert!(eng.present);
        assert!(eng.dtcs.is_empty());
        let err = eng.error.as_ref().expect("error should be recorded");
        assert!(
            err.contains("dtc:"),
            "error should name the dtc read: {err}"
        );
        assert!(err.contains("0x31"), "error should carry the NRC: {err}");
        // Identity still succeeded despite the DTC failure.
        assert_eq!(
            eng.identity.as_ref().and_then(|i| i.vin.as_deref()),
            Some("VIN0000000000001")
        );
    }

    #[test]
    fn mis_correlated_response_is_rejected() {
        // The module answers 0x22 for a *different* DID than requested; the read
        // must reject it rather than accept the wrong value.
        let mut m = HashMap::new();
        // Asked for 0xF190, module echoes 0xF191.
        m.insert(vec![0x22, 0xF1, 0x90], vec![0x62, 0xF1, 0x91, b'X']);
        let script = ModuleScript {
            present: true,
            responses: m,
        };
        let mut diag = ScriptDiag::new(vec![script]);
        let modules = VehicleModules {
            vehicle: "mis".into(),
            modules: vec![uds("Engine", 0x01)],
        };
        let report = scan(&mut diag, &modules);
        let eng = &report.modules[0];
        assert!(eng.present);
        assert!(eng.identity.is_none(), "mis-correlated DID is not accepted");
        let err = eng.error.as_ref().expect("error recorded");
        assert!(err.contains("identity:"), "{err}");
        assert!(err.contains("did not echo DID"), "{err}");
    }

    #[test]
    fn clear_all_targets_only_present_modules() {
        let present_uds = ModuleScript {
            present: true,
            responses: {
                let mut m = HashMap::new();
                m.insert(vec![0x14, 0xFF, 0xFF, 0xFF], vec![0x54]);
                m
            },
        };
        let present_obd = ModuleScript {
            present: true,
            responses: {
                let mut m = HashMap::new();
                m.insert(vec![0x04], vec![0x44]);
                m
            },
        };
        let absent = ModuleScript {
            present: false,
            responses: HashMap::new(),
        };
        let mut diag = ScriptDiag::new(vec![present_uds, present_obd, absent]);
        let modules = VehicleModules {
            vehicle: "clear".into(),
            modules: vec![
                uds("Engine", 0x01),
                obd("Transmission", 0x02),
                uds("ABS", 0x03),
            ],
        };
        let results = clear_all(&mut diag, &modules);
        assert_eq!(results.len(), 3);
        assert!(results[0].cleared);
        assert!(results[1].cleared);
        assert!(!results[2].cleared, "absent module is not cleared");
        assert!(results[2].error.is_none());
    }

    #[test]
    fn vehicle_modules_json_round_trip() {
        // A mixed vehicle: a UDS engine, a generic OBD module, and a PQ-era
        // DSG spoken to with KWP2000 over VW TP2.0 (protocol "kwp" + a logical
        // tp20_addr). UDS/OBD modules omit tp20_addr entirely.
        let json = r#"{
            "vehicle": "VW Passat B7",
            "modules": [
                {"name": "Engine", "addr": 1, "req_id": 2016, "resp_id": 2024, "protocol": "uds"},
                {"name": "OBD", "addr": 0, "req_id": 2015, "resp_id": 2024, "protocol": "obd"},
                {"name": "DSG", "addr": 2, "req_id": 512, "resp_id": 514, "protocol": "kwp", "tp20_addr": 2}
            ]
        }"#;
        let vm = VehicleModules::from_json(json).expect("parse");
        assert_eq!(vm.vehicle, "VW Passat B7");
        assert_eq!(vm.modules.len(), 3);
        assert_eq!(vm.modules[0].protocol, Protocol::Uds);
        assert_eq!(vm.modules[0].tp20_addr, None);
        assert_eq!(vm.modules[1].protocol, Protocol::Obd);
        assert_eq!(vm.modules[2].protocol, Protocol::Kwp);
        assert_eq!(vm.modules[2].tp20_addr, Some(0x02));
        // Round-trips through serialisation (a UDS module stays tp20_addr-less).
        let text = vm.to_json().unwrap();
        assert!(!text.contains("\"tp20_addr\": 0"), "UDS/OBD omit tp20_addr");
        let round = VehicleModules::from_json(&text).unwrap();
        assert_eq!(round, vm);
    }

    #[test]
    fn scans_a_kwp_module_over_a_scripted_transport() {
        // A present KWP (VW TP2.0) module: it opens the 0x89 session on the
        // ping, answers 0x1A 0x9B with a VAG record, and reports two VAG fault
        // numbers with KWP status bytes via 0x18 02 FF 00.
        let mut m = HashMap::new();
        // 0x9B VAG record: 12 ASCII part, 4 ASCII sw, 10 binary, component text.
        let mut rec = b"02E300040H  1234".to_vec();
        rec.extend_from_slice(&[0, 1, 2, 3, 4, 5, 6, 7, 8, 9]);
        rec.extend_from_slice(b"SIMULATED DSG");
        let mut id = vec![0x5A, 0x9B];
        id.extend_from_slice(&rec);
        m.insert(vec![0x1A, 0x9B], id);
        // 0x91 hardware number answers; 0x97 system name is refused (not fatal).
        m.insert(vec![0x1A, 0x91], {
            let mut v = vec![0x5A, 0x91];
            v.extend_from_slice(b"02E300040H");
            v
        });
        m.insert(vec![0x1A, 0x97], vec![0x7F, 0x1A, 0x12]);
        // Two codes: fault 18034 (status 0xE3) and 544 (status 0x23), plus a
        // 0x0000 padding record that must be skipped.
        m.insert(
            vec![0x18, 0x02, 0xFF, 0x00],
            vec![
                0x58, 0x02, 0x46, 0x72, 0xE3, 0x02, 0x20, 0x23, 0x00, 0x00, 0x00,
            ],
        );
        let script = ModuleScript {
            present: true,
            responses: m,
        };
        let mut diag = ScriptDiag::new(vec![script]);
        let modules = VehicleModules {
            vehicle: "pq".into(),
            modules: vec![kwp("DSG", 0x02)],
        };
        let report = scan(&mut diag, &modules);
        let dsg = &report.modules[0];
        assert!(dsg.present);
        assert!(dsg.error.is_none(), "unexpected error: {:?}", dsg.error);
        let id = dsg.identity.as_ref().expect("kwp identity");
        assert!(id.vin.is_none(), "KWP 0x1A reports no VIN");
        // part_number + sw_version + component (from 0x9B) + hw_number (0x91).
        assert_eq!(id.dids.len(), 4);
        assert_eq!(id.dids[0].label, "part_number");
        assert_eq!(id.dids[0].text.as_deref(), Some("02E300040H"));
        assert_eq!(id.dids[2].label, "component");
        assert_eq!(id.dids[2].text.as_deref(), Some("SIMULATED DSG"));
        // DTCs: VAG fault numbers + KWP status, no SAE system, padding skipped.
        assert_eq!(dsg.dtcs.len(), 2);
        assert_eq!(dsg.dtcs[0].vag_number, Some(18034));
        assert_eq!(dsg.dtcs[0].code, "18034");
        assert_eq!(dsg.dtcs[0].status, Some(0xE3));
        assert_eq!(dsg.dtcs[0].system, None);
        assert_eq!(dsg.dtcs[1].vag_number, Some(544));
        assert_eq!(dsg.dtcs[1].status, Some(0x23));
        assert_eq!(report.dtc_count(), 2);
    }

    /// Scan one present module whose DTC read answers `resp`.
    fn scan_dtc_reply(module: ModuleAddr, req: &[u8], resp: &[u8]) -> ModuleResult {
        let is_kwp = module.protocol == Protocol::Kwp;
        let mut diag = |r: &[u8]| -> Result<Vec<u8>, String> {
            match r {
                [0x3E, ..] => Ok(vec![0x7E, 0x00]),
                [0x10, s] if is_kwp => Ok(vec![0x50, *s]),
                [sid @ (0x22 | 0x1A), ..] => Ok(vec![0x7F, *sid, 0x12]),
                r if r == req => Ok(resp.to_vec()),
                _ => Err("no response".into()),
            }
        };
        scan_module(&mut diag, &module)
    }

    #[test]
    fn untested_uds_codes_are_not_counted_as_faults() {
        // One of each: confirmed (2F), not tested since clear (50), not tested
        // this cycle (40), passed (00), pending (04).
        let r = scan_dtc_reply(
            uds("Engine", 1),
            &[0x19, 0x02, 0xFF],
            &[
                0x59, 0x02, 0xFF, 0x00, 0x12, 0x08, 0x2F, 0x00, 0x10, 0x13, 0x50, 0x00, 0x35, 0x12,
                0x40, 0x01, 0x71, 0x00, 0x00, 0x04, 0x20, 0x00, 0x04,
            ],
        );
        let codes = |v: &[Dtc]| v.iter().map(Dtc::full_code).collect::<Vec<_>>();
        assert_eq!(codes(&r.dtcs), ["P0012-08", "P0420-00"]);
        assert_eq!(codes(&r.no_fault), ["P0010-13", "P0035-12", "P0171-00"]);
        assert_eq!(r.dtcs[0].raw_hex().as_deref(), Some("001208"));
        assert_eq!(r.no_fault[0].state(), Some(DtcState::NotTestedSinceClear));
        assert_eq!(r.no_fault[1].state(), Some(DtcState::NotTestedThisCycle));
        assert_eq!(r.no_fault[2].state(), Some(DtcState::Passed));
        assert_eq!(r.error, None);
        let scan = VehicleScan { modules: vec![r] };
        assert_eq!((scan.dtc_count(), scan.no_fault_count()), (2, 3));
        // The JSON keeps both lists and reads back; older files have neither
        // `no_fault` nor `raw`.
        let text = serde_json::to_string(&scan).unwrap();
        assert_eq!(serde_json::from_str::<VehicleScan>(&text).unwrap(), scan);
        let old = r#"{"code":"P0101","description":"","system":"P","status":36}"#;
        assert_eq!(
            serde_json::from_str::<Dtc>(old).unwrap().full_code(),
            "P0101"
        );
    }

    #[test]
    fn a_module_without_failure_bits_cannot_report_a_pass() {
        let r = scan_dtc_reply(
            uds("Engine", 1),
            &[0x19, 0x02, 0xFF],
            &[
                0x59, 0x02, 0x50, 0x00, 0x10, 0x13, 0x50, 0x00, 0x12, 0x08, 0x00,
            ],
        );
        assert_eq!(r.dtcs[0].full_code(), "P0012-08");
        assert_eq!((r.dtcs.len(), r.no_fault.len()), (1, 1));
    }

    #[test]
    fn the_kwp_count_byte_is_checked_against_the_records() {
        let read = |resp: &[u8]| scan_dtc_reply(kwp("ABS", 3), &[0x18, 0x02, 0xFF, 0x00], resp);
        // Three announced, one and a half received: the one is kept, and the
        // module says the list is incomplete.
        let r = read(&[0x58, 0x03, 0x46, 0x72, 0xE3, 0x02, 0x20]);
        assert_eq!(r.dtcs.len(), 1);
        assert!(r.error.as_deref().unwrap().contains("incomplete"), "{r:?}");
        // Codes announced but none sent is not an empty fault memory.
        let r = read(&[0x58, 0x02]);
        assert!(r.dtcs.is_empty());
        assert!(
            r.error.as_deref().unwrap().contains("2 stored code(s)"),
            "{r:?}"
        );
        // More than announced: listed, with a note.
        let r = read(&[0x58, 0x01, 0x46, 0x72, 0xE3, 0x02, 0x20, 0x23]);
        assert_eq!(r.dtcs.len(), 2);
        assert!(r.error.as_deref().unwrap().contains("1 more"), "{r:?}");
        // Zero padding after the announced records is normal.
        let r = read(&[0x58, 0x01, 0x46, 0x72, 0xE3, 0, 0, 0]);
        assert_eq!((r.dtcs.len(), r.error), (1, None));
        let r = read(&[0x58, 0x00]);
        assert_eq!((r.dtcs.len(), r.error), (0, None));
    }

    #[test]
    fn ping_rejects_mis_correlated_and_truncated_replies() {
        // A positive reply to the wrong service, and a truncated negative, must
        // not count as "present".
        assert!(!responded(0x3E, &[0x50, 0x00])); // wrong positive SID
        assert!(!responded(0x3E, &[0x7F, 0x3E])); // truncated negative
        assert!(!responded(0x3E, &[0x7F, 0x22, 0x11])); // negative for other svc
        assert!(responded(0x3E, &[0x7E, 0x00])); // correct positive
        assert!(responded(0x3E, &[0x7F, 0x3E, 0x11])); // well-formed refusal = present
    }

    #[test]
    fn per_module_helpers_scan_and_clear_one_bound_module() {
        let m = uds("BCM", 0x26);
        let mut bound = |req: &[u8]| -> Result<Vec<u8>, String> {
            match req {
                [0x3E, 0x00] => Ok(vec![0x7E, 0x00]),
                [0x19, 0x02, _] => Ok(vec![0x59, 0x02, 0xFF]),
                [0x14, 0xFF, 0xFF, 0xFF] => Ok(vec![0x54]),
                _ => Err("no response".into()),
            }
        };
        let r = scan_module(&mut bound, &m);
        assert!(r.present && r.dtcs.is_empty());
        assert!(clear_module(&mut bound, &m).cleared);

        let mut absent = |_req: &[u8]| -> Result<Vec<u8>, String> { Err("timeout".into()) };
        let c = clear_module(&mut absent, &m);
        assert!(!c.cleared && c.error.is_none());
        assert!(!scan_module(&mut absent, &m).present);
    }

    #[test]
    fn kwp_dtc_falls_back_to_plain_form_on_subfunction_not_supported() {
        // An EDC16-style engine on KWP/TP2.0: identity ok, but the documented
        // VAG DTC form `18 02 FF 00` is refused with NRC 0x12
        // (subFunctionNotSupported) — the on-car `03G906021PL` symptom. The
        // engine answers the alternate all-codes form `18 00 FF 00`, so the
        // fallback must read its codes rather than erroring the module out.
        let mut m = HashMap::new();
        m.insert(vec![0x1A, 0x9B], vec![0x7F, 0x1A, 0x12]); // VAG record refused
        m.insert(vec![0x1A, 0x91], {
            let mut v = vec![0x5A, 0x91];
            v.extend_from_slice(b"03G906021PL");
            v
        });
        m.insert(vec![0x1A, 0x97], vec![0x7F, 0x1A, 0x12]); // system name refused
                                                            // Primary stored-codes form refused; alternate all-codes form answers
                                                            // one fault (0x3FE0 = 16352, status 0x21).
        m.insert(vec![0x18, 0x02, 0xFF, 0x00], vec![0x7F, 0x18, 0x12]);
        m.insert(
            vec![0x18, 0x00, 0xFF, 0x00],
            vec![0x58, 0x01, 0x3F, 0xE0, 0x21],
        );
        let script = ModuleScript {
            present: true,
            responses: m,
        };
        let mut diag = ScriptDiag::new(vec![script]);
        let modules = VehicleModules {
            vehicle: "edc16".into(),
            modules: vec![kwp("Engine", 0x01)],
        };
        let report = scan(&mut diag, &modules);
        let eng = &report.modules[0];
        assert!(eng.present);
        assert!(
            eng.error.is_none(),
            "fallback should read codes cleanly: {:?}",
            eng.error
        );
        assert_eq!(eng.dtcs.len(), 1);
        assert_eq!(eng.dtcs[0].vag_number, Some(16352));
        assert_eq!(eng.dtcs[0].code, "16352");
        assert_eq!(eng.dtcs[0].status, Some(0x21));
        assert_eq!(eng.dtcs[0].system, None);
    }

    #[test]
    fn kwp_dtc_falls_through_to_the_ff_ff_form_when_the_first_two_are_refused() {
        // The on-car EDC16 symptom extended: both documented forms
        // (`18 02 FF 00`, `18 00 FF 00`) are refused with NRC 0x12, but the
        // TBK/vag-tool form `18 02 FF FF` answers. The chain must walk past the
        // first two format rejections and read the codes from the third form
        // rather than giving up — and must not need the short `18 02` form.
        let mut m = HashMap::new();
        m.insert(vec![0x1A, 0x9B], vec![0x7F, 0x1A, 0x12]); // VAG record refused
        m.insert(vec![0x1A, 0x91], {
            let mut v = vec![0x5A, 0x91];
            v.extend_from_slice(b"03G906021PL");
            v
        });
        m.insert(vec![0x1A, 0x97], vec![0x7F, 0x1A, 0x12]); // system name refused
        m.insert(vec![0x18, 0x02, 0xFF, 0x00], vec![0x7F, 0x18, 0x12]);
        m.insert(vec![0x18, 0x00, 0xFF, 0x00], vec![0x7F, 0x18, 0x12]);
        // Third form answers one fault (0x3FE0 = 16352, status 0x21).
        m.insert(
            vec![0x18, 0x02, 0xFF, 0xFF],
            vec![0x58, 0x01, 0x3F, 0xE0, 0x21],
        );
        let script = ModuleScript {
            present: true,
            responses: m,
        };
        let mut diag = ScriptDiag::new(vec![script]);
        let modules = VehicleModules {
            vehicle: "edc16".into(),
            modules: vec![kwp("Engine", 0x01)],
        };
        let report = scan(&mut diag, &modules);
        let eng = &report.modules[0];
        assert!(eng.present);
        assert!(
            eng.error.is_none(),
            "18 02 FF FF should read codes cleanly: {:?}",
            eng.error
        );
        assert_eq!(eng.dtcs.len(), 1);
        assert_eq!(eng.dtcs[0].vag_number, Some(16352));
        assert_eq!(eng.dtcs[0].code, "16352");
        assert_eq!(eng.dtcs[0].status, Some(0x21));
        assert_eq!(eng.dtcs[0].system, None);
    }

    #[test]
    fn kwp_dtc_all_forms_refused_is_reported_gently_without_dropping_module() {
        // Every DTC form in the chain refused (0x12/0x11/0x31): the module stays
        // present with its identity, and the error is the gentle "unsupported in
        // this format" note — not the raw NRC, and never a dropped module.
        let mut m = HashMap::new();
        m.insert(vec![0x1A, 0x9B], vec![0x7F, 0x1A, 0x12]);
        m.insert(vec![0x1A, 0x91], {
            let mut v = vec![0x5A, 0x91];
            v.extend_from_slice(b"03G906021PL");
            v
        });
        m.insert(vec![0x1A, 0x97], vec![0x7F, 0x1A, 0x12]);
        // Every form in the chain is refused with a format/subfunction NRC.
        m.insert(vec![0x18, 0x02, 0xFF, 0x00], vec![0x7F, 0x18, 0x12]);
        m.insert(vec![0x18, 0x00, 0xFF, 0x00], vec![0x7F, 0x18, 0x11]);
        m.insert(vec![0x18, 0x02, 0xFF, 0xFF], vec![0x7F, 0x18, 0x12]);
        m.insert(vec![0x18, 0x02], vec![0x7F, 0x18, 0x31]);
        let script = ModuleScript {
            present: true,
            responses: m,
        };
        let mut diag = ScriptDiag::new(vec![script]);
        let modules = VehicleModules {
            vehicle: "edc16".into(),
            modules: vec![kwp("Engine", 0x01)],
        };
        let report = scan(&mut diag, &modules);
        let eng = &report.modules[0];
        assert!(
            eng.present,
            "module still present despite unsupported DTC read"
        );
        assert!(eng.dtcs.is_empty());
        let err = eng.error.as_ref().expect("gentle dtc error recorded");
        assert!(
            err.contains("dtc:") && err.contains("unsupported in this format"),
            "{err}"
        );
        assert!(!err.contains("0x12"), "raw NRC should not leak: {err}");
        assert!(
            eng.identity
                .as_ref()
                .unwrap()
                .dids
                .iter()
                .any(|d| d.label == "hw_number"),
            "identity still read"
        );
    }

    #[test]
    fn scan_each_marks_an_unopenable_module_unreachable_and_continues() {
        // Three modules; the middle one's transport refuses to open (a TP2.0
        // channel that never set up). scan_each must record it unreachable
        // (present=false, with the reason) and still scan the others — no hard
        // abort of the whole scan.
        let modules = VehicleModules {
            vehicle: "mixed".into(),
            modules: vec![uds("Engine", 0x01), kwp("Gearbox", 0x02), uds("ABS", 0x03)],
        };
        let report = scan_each(&modules, |m| -> Result<ModuleResult, String> {
            if m.name == "Gearbox" {
                return Err("open openport2: protocol error: TP2.0 channel setup to \
                            logical address 0x02 did not answer within 1000 ms"
                    .to_string());
            }
            // A present module that answers the probe and refuses everything
            // else with a negative response (no identity, no codes).
            let mut bound = |req: &[u8]| -> Result<Vec<u8>, String> {
                match req {
                    [0x3E, 0x00] => Ok(vec![0x7E, 0x00]),
                    [0x19, 0x02, _] => Ok(vec![0x59, 0x02, 0xFF]),
                    _ => Ok(vec![0x7F, req[0], 0x31]),
                }
            };
            Ok(scan_module(&mut bound, m))
        });
        assert_eq!(report.modules.len(), 3);
        assert!(report.modules[0].present, "engine scanned");
        let gb = &report.modules[1];
        assert!(!gb.present, "unopenable module is not present");
        let err = gb.error.as_ref().expect("unreachable reason recorded");
        assert!(err.contains("did not answer"), "reason carried: {err}");
        assert!(
            report.modules[2].present,
            "ABS still scanned after the middle module failed to open"
        );
        assert_eq!(report.present().count(), 2);
    }
}
