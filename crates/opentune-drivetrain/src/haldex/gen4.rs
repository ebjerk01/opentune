//! Read-only engine for the **Haldex Generation 4** controller (VAG PQ35/PQ46).
//!
//! The PQ-era Haldex controller ("J492") is diagnosed with **KWP2000 over VW
//! TP2.0**, not UDS. Public facts used here (no code copied):
//!
//! * TP2.0 channel setup to broadcast id `0x200` with logical address **`0x0A`**,
//!   the controller answering on `0x200 + 0x0A` = `0x20A`; KWP session `0x89`;
//!   identification `0x1A 0x9B`; trouble codes `0x18 02 FF 00`; measuring
//!   blocks `0x21 <group>`. All of this is visible in the public capture
//!   `documents/vehicle-logs/vw-pq/0AY 554C - clear codes, oil temp, ...csv`
//!   in Forbes-Automotive/OpenHaldex-C6 (MIT), taken from an `0AY 907 554 C`
//!   unit identifying itself as "Haldex 4Motion".
//! * Gen4 measuring groups 1 (oil temperature, plate temperature, supply
//!   voltage) and 3 (oil pressure, estimated torque, clutch valve duty,
//!   clutch valve current) and the six value formulas below: OpenHaldex-C6
//!   README "Live Diagnostics" and `src/OpenHaldexC6_UDS.cpp`, which state
//!   they were checked against a scan tool on a Gen4 unit. **Community
//!   confidence**; other formulas are reported raw, never guessed.
//! * Measuring-group *cell labels* for groups 4, 5, 6, 10, 125 and 126
//!   ([`gen4_label`]) are **documentation/screenshot-sourced, not a hardware
//!   capture**: Augie Ferron, *VW Haldex 4Motion Generation IV*, derFix
//!   V3 N1 (pp. 22–23), which prints VCDS "Measuring Blocks" screenshots of a
//!   real `0AY 907 554 C` SW `0041` unit, cross-checked against
//!   `Forbes-Automotive/OpenHaldex-C6` (MIT) `src/OpenHaldexC6_UDS.cpp`. The
//!   only cells anchored to OpenTune's own replayed capture stay in group 1.
//!   Group 3 keeps its OpenHaldex real-capture labels; Ferron's "group 003"
//!   is not shown in the PDF (its selector is blank in every screenshot) and
//!   is deliberately not added. Groups 011/012 exist (CAN-input monitoring)
//!   but no public per-cell breakdown does, so they get no labels.
//!
//! The engine only sends `0x10` (session), `0x1A` (identification), `0x18`
//! (read trouble codes) and `0x21` (measuring block). It never clears codes,
//! writes coding, adapts, runs routines or flashes. Validation state:
//! **synthetic-tested** (simulated unit); the first real read is planned in
//! `docs/FIRST-CAR-TEST.md`.
use opentune_core::protocol::diag::DiagTransport;
use opentune_core::protocol::kwp2000::Kwp2000Client;
use opentune_core::protocol::tp20channel::{transport_kind, CanTransportKind};
use opentune_core::protocol::vagident;
use opentune_core::{ConnectConfig, DiagLayer, Protocol};
use serde::Serialize;

/// TP2.0 logical address of the PQ Haldex (AWD) controller.
pub const TP20_LOGICAL_ADDRESS: u8 = 0x0A;
/// CAN id the tester broadcasts TP2.0 channel setup on.
pub const TP20_SETUP_ID: u32 = 0x200;
/// CAN id the controller answers the channel setup on (`0x200 + 0x0A`).
pub const TP20_SETUP_RESPONSE_ID: u32 = 0x200 + TP20_LOGICAL_ADDRESS as u32;
/// VAG/KWP **diagnostic address** of the AWD controller — what VCDS and other
/// scan tools call "Address 22 — AWD" (`0x22`). This is a *different layer*
/// from [`TP20_LOGICAL_ADDRESS`] (`0x0A`): `0x22` is the diagnostic-application
/// module number VAG assigns the AWD unit, while `0x0A` is the VW TP2.0
/// transport address used to open the channel to it. On PQ cars the two
/// namespaces are independent — there is no arithmetic relation between `0x22`
/// and `0x0A` — and the TP2.0 path never carries `0x22` on the wire: once the
/// channel to `0x0A` is open, the KWP requests ride inside it with no address
/// byte. Kept for documentation / cross-reference with scan-tool addressing;
/// it is **not** sent by this engine. See `docs/HALDEX.md`.
pub const VAG_DIAGNOSTIC_ADDRESS: u8 = 0x22;
/// CAN id the tester asks the controller to send data on (as in the public
/// capture; any free id works).
pub const TP20_TESTER_RX_ID: u32 = 0x300;
/// KWP2000 diagnostic session used by VAG scan tools on this unit.
pub const KWP_SESSION: u8 = 0x89;
/// `readEcuIdentification` option for the VAG identification record.
pub const ID_OPTION: u8 = 0x9B;
/// Measuring groups read by default (1 and 3 carry the documented Gen4
/// values; 125/126 are read raw for characterisation).
pub const DEFAULT_GROUPS: [u8; 4] = [1, 3, 125, 126];

/// Driver ids that can open a VW TP2.0 channel (option `transport=tp20`):
/// the raw-CAN adapters. The ELM327 drivers cannot.
pub const TP20_DRIVERS: &[&str] = &["socketcan", "slcan", "gsusb", "openport2"];

/// Why a real Gen4 read is refused with `driver`, or `None` when the driver
/// can open the TP2.0 channel the Gen4 needs.
pub fn tp20_refusal(driver: &str) -> Option<String> {
    if TP20_DRIVERS.contains(&driver) || driver == opentune_core::REPLAY_DRIVER {
        return None;
    }
    Some(format!(
        "driver '{driver}' cannot open a VW TP2.0 channel, which the Haldex Gen4 needs \
         (KWP2000 over TP2.0 at logical address 0x0A). Use the OpenPort 2.0 (openport2) or a \
         raw-CAN adapter: socketcan, slcan (CANable) or gsusb (candleLight), which open TP2.0 \
         with transport=tp20. The \
         ELM327 drivers refuse TP2.0 (an ELM327 cannot send the raw frames, per-block ACKs \
         and keep-alives a channel needs); with one, capture the drivetrain CAN and decode \
         it passively, or run the simulated read (docs/HALDEX.md)."
    ))
}

/// The connection for a Gen4 read over a raw-CAN driver: `base` (port,
/// bitrate, extra options) with KWP2000 over a TP2.0 channel to
/// [`TP20_LOGICAL_ADDRESS`], the module asked to transmit on
/// [`TP20_TESTER_RX_ID`]. Options the caller set (`tp20_rx_id`,
/// `tp20_keepalive_ms`, …) are kept; `transport=isotp` is refused.
pub fn gen4_connect_config(mut base: ConnectConfig) -> Result<ConnectConfig, String> {
    if matches!(transport_kind(&base), Ok(CanTransportKind::IsoTp))
        && base.options.contains_key("transport")
    {
        return Err(
            "the Haldex Gen4 is reached over VW TP2.0, not ISO-TP: drop \
                    transport=isotp (or set transport=tp20)"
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

/// Haldex generation suggested by a controller part number.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum GenerationHint {
    /// `1K0 907 554` / `7H0 907 554`.
    Gen2,
    /// `0AY 907 554` (except suffix F), `0BR/0BS/0BY 907 554`.
    Gen4,
    /// `0AY 907 554 F` — a PQ-fitted unit OpenHaldex-C6 treats as Gen5.
    Gen5Pq,
    /// `0CQ 907 554`.
    Gen5Mqb,
    /// Not a known Haldex controller number.
    Unknown,
}

/// Classify a controller part number (spaces ignored, case-insensitive).
pub fn classify_part(part: &str) -> GenerationHint {
    let p: String = part
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect::<String>()
        .to_ascii_uppercase();
    if p.starts_with("0AY907554F") {
        GenerationHint::Gen5Pq
    } else if ["0AY907554", "0BR907554", "0BS907554", "0BY907554"]
        .iter()
        .any(|x| p.starts_with(x))
    {
        GenerationHint::Gen4
    } else if p.starts_with("1K0907554") || p.starts_with("7H0907554") {
        GenerationHint::Gen2
    } else if p.starts_with("0CQ907554") {
        GenerationHint::Gen5Mqb
    } else {
        GenerationHint::Unknown
    }
}

/// Decoded `0x1A 0x9B` identification record.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Identity {
    /// VAG part number, e.g. `0AY907554C`.
    pub part_number: String,
    /// Software version (4 characters), e.g. `0041`.
    pub sw_version: String,
    /// Component text, e.g. `Haldex 4Motion`.
    pub component: String,
    /// The bytes between the version and the component text, hex (the `0x03`
    /// marker, coding and workshop block together).
    pub extra_hex: String,
    /// Coding bytes (hex) from the generic VAG-9B layout
    /// ([`vagident::parse_vag_9b`]); empty when the record is too short. The
    /// 9B coding/workshop split is **generic VAG, unverified for real Gen4**
    /// (no public Gen4 `1A 9B` trace) — see that module's honesty note.
    pub coding_hex: String,
    /// Workshop / importer-equipment bytes (hex) from the generic VAG-9B
    /// layout; empty when the record is too short. Same unverified caveat.
    pub workshop_hex: String,
    /// Generation suggested by the part number.
    pub generation: GenerationHint,
    /// The whole record, hex (for reports).
    pub raw_hex: String,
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

/// Parse the identification record (the bytes after `5A 9B`). Layout as seen
/// in the public capture: part number (12 ASCII, space padded), software
/// version (4 ASCII), 10 binary bytes, component text (20 ASCII). A shorter
/// record keeps whatever fields it has.
///
/// The structured `coding` / `workshop` split of those 10 binary bytes comes
/// from the shared generic VAG-9B parser ([`vagident::parse_vag_9b`]), which
/// is reusable by other VAG KWP modules. That split is the **generic VAG-9B
/// layout, unverified for a real Gen4 reply** — see the module honesty note;
/// it is surfaced for characterisation, not treated as a confirmed mapping.
pub fn parse_identity(rec: &[u8]) -> Identity {
    let part_number = ascii(rec.get(..12.min(rec.len())).unwrap_or_default());
    let sw_version = ascii(rec.get(12..16).unwrap_or_default());
    let extra = rec.get(16..26.min(rec.len().max(16))).unwrap_or_default();
    let component = ascii(rec.get(26..).unwrap_or_default());
    // Shared generic VAG-9B view (coding/workshop); `None` for a short record.
    let vag = vagident::parse_vag_9b(rec);
    Identity {
        generation: classify_part(&part_number),
        part_number,
        sw_version,
        component,
        extra_hex: hex(extra),
        coding_hex: vag.as_ref().map(|v| hex(&v.coding)).unwrap_or_default(),
        workshop_hex: vag.as_ref().map(|v| hex(&v.workshop)).unwrap_or_default(),
        raw_hex: hex(rec),
    }
}

/// One measured value of a measuring block: a 3-byte `(formula, a, b)` cell.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct MeasuredValue {
    pub formula: u8,
    pub a: u8,
    pub b: u8,
    /// Scaled value, `None` for a formula OpenTune does not know.
    pub value: Option<f64>,
    pub unit: &'static str,
    /// Gen4 meaning of this cell (group 1/3 real-capture, groups
    /// 4/5/6/10/125/126 documentation-sourced), community confidence.
    pub label: Option<&'static str>,
}

/// Scale a measuring-block cell: the shared VAG formula table in
/// [`opentune_core::protocol::vagmeas`] (only formulas with a public,
/// Gen4-checked source, OpenHaldex-C6); anything else is `None` (raw).
pub fn scale(formula: u8, a: u8, b: u8) -> Option<(f64, &'static str)> {
    opentune_core::protocol::vagmeas::scale(formula, a, b)
}

/// Gen4 meaning of cell `idx` in `group`, community confidence.
///
/// Groups 1 and 3 are from OpenHaldex-C6 (MIT), checked against a real unit.
/// Groups 4, 5, 6, 10, 125 and 126 are **documentation/screenshot-sourced**
/// (Ferron derFix *VW Haldex 4Motion Generation IV* pp. 22–23, cross-checked
/// against OpenHaldex-C6 `OpenHaldexC6_UDS.cpp`), not a hardware capture — see
/// the module comment. Ferron lists each monitoring block's descriptive header
/// as "Field 0" and the four measured cells as "Field 1–4", so those cells map
/// to our 0-based `idx` 0–3. Cells the article does not name are left raw.
pub fn gen4_label(group: u8, idx: usize) -> Option<&'static str> {
    match (group, idx) {
        // Group 1 and 3: OpenHaldex-C6, anchored to a real replayed capture.
        (1, 0) => Some("oil temperature"),
        (1, 1) => Some("clutch plate temperature"),
        (1, 2) => Some("supply voltage"),
        (3, 0) => Some("oil pressure"),
        (3, 1) => Some("estimated torque"),
        (3, 2) => Some("clutch valve duty"),
        (3, 3) => Some("clutch valve current"),
        // Group 4 "Pump Status" (Ferron p22 screenshot: HI / HI / 88.0% /
        // 2.960 A); OpenHaldex-C6 names the pump duty and current cells.
        (4, 0) => Some("pump activation status"),
        (4, 1) => Some("pump running"),
        (4, 2) => Some("pump duty"),
        (4, 3) => Some("pump current"),
        // Group 5 "Monitoring I" (Ferron p23 screenshot). Cell 0 is a bit
        // field (…1 emergency / fault memory / coupling error / warning lamp /
        // clutch open / overtemperature); the rest are mode/state codes.
        (5, 0) => Some("output-signal status flags"),
        (5, 1) => Some("vehicle mode"),
        (5, 2) => Some("current slip regulation"),
        (5, 3) => Some("current mode error-monitoring"),
        // Group 6 "Monitoring II" (Ferron p23): cell 0 is a plausibility bit
        // field (lateral accel / rotation rate / steering angle / wheel-speed
        // deviation); the other cells are blank in the screenshot — left raw.
        (6, 0) => Some("input-plausibility flags"),
        // Group 10 "Monitoring III" (Ferron p23 screenshot: 7.8 % / 0.0 km/h /
        // 0.00° / 0.0 bar). Engine torque stays % (no reference torque shown).
        (10, 0) => Some("engine torque"),
        (10, 1) => Some("vehicle speed"),
        (10, 2) => Some("steering angle"),
        (10, 3) => Some("target pressure"),
        // Groups 125/126 "CAN-Data Bus Communication" (Ferron p20 text):
        // each cell is a CAN participant's activity, 1 = active / 0 = inactive.
        (125, 0) => Some("engine ECU J623 CAN activity"),
        (125, 1) => Some("transmission ECU J217 CAN activity"),
        (125, 2) => Some("ABS ECU J104 CAN activity"),
        (125, 3) => Some("instrument cluster J285 CAN activity"),
        (126, 0) => Some("steering-angle sensor G85 CAN activity"),
        (126, 1) => Some("CAN gateway J533 CAN activity"),
        // 126 cells 2–3 undocumented; groups 011/012 have no public
        // per-cell breakdown — both left raw.
        _ => None,
    }
}

/// A measuring block read.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Group {
    pub group: u8,
    pub values: Vec<MeasuredValue>,
    /// The record after the echoed group, hex.
    pub raw_hex: String,
    /// Set when the read failed (the unit may not implement the group).
    pub error: Option<String>,
}

/// Decode a measuring-block record (after the echoed group) into cells. A
/// trailing partial cell is ignored (kept in `raw_hex`).
pub fn decode_group(group: u8, rec: &[u8]) -> Group {
    let values = rec
        .chunks_exact(3)
        .enumerate()
        .map(|(i, c)| {
            let s = scale(c[0], c[1], c[2]);
            MeasuredValue {
                formula: c[0],
                a: c[1],
                b: c[2],
                value: s.map(|(v, _)| v),
                unit: s.map(|(_, u)| u).unwrap_or(""),
                label: gen4_label(group, i),
            }
        })
        .collect();
    Group {
        group,
        values,
        raw_hex: hex(rec),
        error: None,
    }
}

/// A stored trouble code. VAG controllers report their 5-digit fault number
/// as the 16-bit code; turning it into text is not implemented.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Dtc {
    pub code: u16,
    /// The code as the 5-digit decimal number scan tools print.
    pub vag_number: u32,
    pub status: u8,
}

/// Options for [`read_gen4`].
#[derive(Debug, Clone)]
pub struct Gen4ReadOptions {
    /// Measuring groups to read (default [`DEFAULT_GROUPS`]).
    pub groups: Vec<u8>,
    /// Read stored trouble codes.
    pub read_dtcs: bool,
    /// Per-request timeout for the short reads (session, DTCs, groups).
    pub timeout_ms: u64,
    /// Per-request timeout for the identification read. The `1A 9B` reply is
    /// the one large multi-frame telegram (part number + version + component
    /// text, ~45 bytes = several TP2.0 frames with block ACKs), so on a real
    /// adapter it needs noticeably longer than the short single-frame group
    /// reads: the on-car identify timed out at 2000 ms while group reads on the
    /// same channel answered. The effective value is at least [`Self::timeout_ms`].
    pub id_timeout_ms: u64,
}

impl Default for Gen4ReadOptions {
    fn default() -> Self {
        Self {
            groups: DEFAULT_GROUPS.to_vec(),
            read_dtcs: true,
            timeout_ms: 2000,
            id_timeout_ms: 5000,
        }
    }
}

/// Everything one read-only pass collected. Each part records its own error so
/// a unit that refuses one request still yields the rest.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Gen4Report {
    /// `None` = session opened; `Some(err)` = it failed (the read continues).
    pub session_error: Option<String>,
    pub identity: Option<Identity>,
    pub identity_error: Option<String>,
    pub dtcs: Option<Vec<Dtc>>,
    pub dtc_error: Option<String>,
    pub groups: Vec<Group>,
    /// How many times a read failed like a lost session / channel and the
    /// reader restarted the KWP session on the (re-opened) channel and tried
    /// once more. 0 on a clean read; `>0` means the one channel was recovered
    /// mid-session rather than a fresh channel being opened per operation.
    pub reestablished: u32,
}

impl Gen4Report {
    /// True when the unit answered at least the identification.
    pub fn responded(&self) -> bool {
        self.identity.is_some()
    }
}

/// Whether a failed read looks like the KWP session (or the TP2.0 channel
/// under it) was lost, rather than a plain refusal of that one request.
///
/// A VW TP2.0 channel is torn down after any failed exchange (an ACK that
/// never came, a reply timeout, a module `A8`); the **next** request sets up a
/// fresh channel, and the module's KWP session does not survive that. The
/// Haldex holds only one channel, so when an operation fails and the reader
/// simply moves on, the next operation's silent re-setup is what the on-car
/// unit refuses with "no free resources". Treating the failure as a session
/// loss — restart the session on the re-opened channel and retry once — keeps
/// the whole read on one channel, exactly as the DSG reader does
/// (`opentune_drivetrain::dsg::is_session_loss`).
///
/// A negative response in `0x7E..=0x80` (service / session not active) is a
/// session loss, and so is any other error (timeout, protocol, config, a
/// torn-down channel). A plain KWP refusal (`0x31`, `0x22`, a leaked `0x78`, …)
/// is **not**: the session is fine, that one request is simply not available.
pub fn is_session_loss(e: &opentune_core::Error) -> bool {
    match e {
        opentune_core::Error::NegativeResponse { code, .. } => matches!(code, 0x7E..=0x80),
        _ => true,
    }
}

/// A read-only KWP2000 session on **one** open TP2.0 channel to the Haldex
/// Gen4 controller. Mirrors `opentune_drivetrain::dsg::Dq250Reader`: it starts
/// the session once and reuses the one channel for identification, trouble
/// codes and every measuring group, and on a session-loss symptom
/// ([`is_session_loss`]) it restarts the session on the (re-opened) channel and
/// retries the read once. Only the four read services (`0x10`, `0x1A`, `0x18`,
/// `0x21`) are ever sent.
pub struct Gen4Reader<'a> {
    kwp: Kwp2000Client<'a>,
    session: Option<u8>,
    /// Timeout for the short reads (session, DTCs, groups).
    timeout_ms: u64,
    /// Longer timeout for the multi-frame identification reply.
    id_timeout_ms: u64,
    /// `None` = session started (or not requested); `Some(err)` = it failed.
    /// The reads still run: some units answer them in the default session.
    pub session_error: Option<String>,
    /// Reads retried after restarting the session on a re-opened channel.
    pub reestablished: u32,
}

impl<'a> Gen4Reader<'a> {
    /// Start `session` (normally [`KWP_SESSION`]; `None` skips it) on
    /// `transport`, which must already be a VW TP2.0 channel to
    /// [`TP20_LOGICAL_ADDRESS`] (or a simulator). `id_timeout_ms` is clamped up
    /// to at least `timeout_ms`.
    pub fn start(
        transport: &'a mut dyn DiagTransport,
        session: Option<u8>,
        timeout_ms: u64,
        id_timeout_ms: u64,
    ) -> Self {
        let mut kwp = Kwp2000Client::new(transport);
        kwp.timeout_ms = timeout_ms;
        let session_error = session.and_then(|s| kwp.start_session(s).err().map(|e| e.to_string()));
        Self {
            kwp,
            session,
            timeout_ms,
            id_timeout_ms: id_timeout_ms.max(timeout_ms),
            session_error,
            reestablished: 0,
        }
    }

    /// Run one read; on a session-loss symptom restart the session (when one
    /// was requested) and run it once more. Reads only, so the retry is safe.
    fn read<T>(
        &mut self,
        f: impl Fn(&mut Kwp2000Client<'a>) -> opentune_core::Result<T>,
    ) -> opentune_core::Result<T> {
        match f(&mut self.kwp) {
            Err(e) if is_session_loss(&e) => {
                self.reestablished += 1;
                if let Some(s) = self.session {
                    self.session_error = self.kwp.start_session(s).err().map(|e| e.to_string());
                }
                f(&mut self.kwp)
            }
            r => r,
        }
    }

    /// Read and parse the identification record (`1A 9B`), using the longer
    /// identification timeout for its multi-frame reply.
    pub fn identify(&mut self) -> Result<Identity, String> {
        self.kwp.timeout_ms = self.id_timeout_ms;
        let out = self.read(|k| k.read_ecu_id(ID_OPTION));
        self.kwp.timeout_ms = self.timeout_ms;
        match out {
            // The client strips the SID; the record starts after the echoed option.
            Ok(resp) if resp.first() == Some(&ID_OPTION) => Ok(parse_identity(&resp[1..])),
            Ok(resp) => Err(format!("unexpected identification reply {}", hex(&resp))),
            Err(e) => Err(e.to_string()),
        }
    }

    /// Stored trouble codes (`18 02 FF 00`).
    pub fn dtcs(&mut self) -> Result<Vec<Dtc>, String> {
        self.read(|k| k.read_dtcs_by_status(0x02, 0xFF00))
            .map(|list| {
                list.into_iter()
                    .map(|d| Dtc {
                        code: d.code,
                        vag_number: d.code as u32,
                        status: d.status,
                    })
                    .collect()
            })
            .map_err(|e| e.to_string())
    }

    /// One measuring group; a refusal (or a cut-off answer) is recorded in
    /// [`Group::error`].
    pub fn group(&mut self, g: u8) -> Group {
        match self.read(|k| k.read_local_id(g)) {
            // The echo with not even one cell after it is a cut-off answer,
            // not an empty group (same rule as opentune-dsg).
            Ok(rec) if rec.len() < 3 => Group {
                group: g,
                values: Vec::new(),
                raw_hex: String::new(),
                error: Some(format!(
                    "the unit answered group {g} without a single cell ({})",
                    hex(&rec)
                )),
            },
            Ok(rec) => decode_group(g, &rec),
            Err(e) => Group {
                group: g,
                values: Vec::new(),
                raw_hex: String::new(),
                error: Some(e.to_string()),
            },
        }
    }
}

/// Run one read-only pass over `transport`, which must already be a VW TP2.0
/// channel to logical address [`TP20_LOGICAL_ADDRESS`] (or a simulator).
///
/// Opens the KWP session once and reuses that one channel for identification,
/// trouble codes and every group, recovering the session if the channel breaks
/// mid-read (see [`Gen4Reader`]) — it never opens a channel per operation.
pub fn read_gen4(transport: &mut dyn DiagTransport, opts: &Gen4ReadOptions) -> Gen4Report {
    let mut reader = Gen4Reader::start(
        transport,
        Some(KWP_SESSION),
        opts.timeout_ms,
        opts.id_timeout_ms,
    );
    let mut r = Gen4Report {
        session_error: reader.session_error.clone(),
        ..Default::default()
    };
    match reader.identify() {
        Ok(id) => r.identity = Some(id),
        Err(e) => r.identity_error = Some(e),
    }
    if opts.read_dtcs {
        match reader.dtcs() {
            Ok(list) => r.dtcs = Some(list),
            Err(e) => r.dtc_error = Some(e),
        }
    }
    for &g in &opts.groups {
        r.groups.push(reader.group(g));
    }
    // The session may have been restarted during the reads: report the final
    // state and how many times that happened.
    r.session_error = reader.session_error.clone();
    r.reestablished = reader.reestablished;
    r
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Answers each request from a fixed table; anything else is an error.
    struct Script(Vec<(Vec<u8>, Vec<u8>)>);
    impl DiagTransport for Script {
        fn request(&mut self, req: &[u8], _t: u64) -> opentune_core::Result<Vec<u8>> {
            self.0
                .iter()
                .find(|(q, _)| q.as_slice() == req)
                .map(|(_, a)| a.clone())
                .ok_or_else(|| opentune_core::Error::Protocol(format!("unscripted {req:02X?}")))
        }
    }

    #[test]
    fn a_cut_off_group_answer_is_an_error_not_an_empty_group() {
        // Regression: `61 07` (the echo, nothing after it) read as a group
        // with no cells and no error. A partial cell is cut off too.
        for answer in [vec![0x61, 0x07], vec![0x61, 0x07, 0x1A, 0x00]] {
            let mut t = Script(vec![
                (vec![0x10, 0x89], vec![0x50, 0x89]),
                (vec![0x21, 0x07], answer.clone()),
            ]);
            let opts = Gen4ReadOptions {
                groups: vec![7],
                read_dtcs: false,
                timeout_ms: 100,
                id_timeout_ms: 100,
            };
            let r = read_gen4(&mut t, &opts);
            let g = &r.groups[0];
            assert!(g.values.is_empty(), "{answer:02X?}");
            assert!(
                g.error
                    .as_deref()
                    .unwrap_or("")
                    .contains("without a single cell"),
                "{g:?}"
            );
        }
        // One whole cell still decodes.
        let mut t = Script(vec![
            (vec![0x10, 0x89], vec![0x50, 0x89]),
            (vec![0x21, 0x01], vec![0x61, 0x01, 0x1A, 0x00, 0x17]),
        ]);
        let opts = Gen4ReadOptions {
            groups: vec![1],
            read_dtcs: false,
            timeout_ms: 100,
            id_timeout_ms: 100,
        };
        let r = read_gen4(&mut t, &opts);
        assert!(r.groups[0].error.is_none() && r.groups[0].values.len() == 1);
    }

    #[test]
    fn tp20_drivers_and_connect_config() {
        assert!(tp20_refusal("slcan").is_none());
        assert!(tp20_refusal("gsusb").is_none());
        assert!(tp20_refusal("socketcan").is_none());
        assert!(tp20_refusal("openport2").is_none());
        let why = tp20_refusal("elm327obd").unwrap();
        assert!(why.contains("TP2.0") && why.contains("elm327obd"));

        let mut base = ConnectConfig::default();
        base.options.insert("port".into(), "/dev/ttyACM0".into());
        base.options
            .insert("tp20_keepalive_ms".into(), "500".into());
        let c = gen4_connect_config(base).unwrap();
        assert_eq!(c.protocol, Protocol::Vwtp20);
        assert_eq!(c.options["transport"], "tp20");
        assert_eq!(c.options["tp20_addr"], "0x0A");
        assert_eq!(c.options["tp20_keepalive_ms"], "500");
        let o = opentune_core::protocol::tp20channel::Tp20Options::from_config(&c)
            .unwrap()
            .unwrap();
        assert_eq!((o.addr, o.rx_id), (0x0A, 0x300));

        let mut iso = ConnectConfig::default();
        iso.options.insert("transport".into(), "isotp".into());
        assert!(gen4_connect_config(iso).is_err());
    }

    #[test]
    fn tp20_target_and_vag_diagnostic_address_are_different_layers() {
        // The working, on-car-proven value: the VW TP2.0 channel-setup target.
        assert_eq!(TP20_LOGICAL_ADDRESS, 0x0A);
        assert_eq!(TP20_SETUP_ID, 0x200);
        assert_eq!(TP20_SETUP_RESPONSE_ID, 0x20A);
        // VCDS's "Address 22 — AWD" is the VAG *diagnostic* address: a different
        // namespace, carried by neither the channel setup nor (inside the
        // channel) the KWP requests. Documentation only, and unrelated to 0x0A.
        assert_eq!(VAG_DIAGNOSTIC_ADDRESS, 0x22);
        assert_ne!(TP20_LOGICAL_ADDRESS, VAG_DIAGNOSTIC_ADDRESS);
    }

    #[test]
    fn classify_parts() {
        assert_eq!(classify_part("0AY 907 554 C"), GenerationHint::Gen4);
        assert_eq!(classify_part("0ay907554h"), GenerationHint::Gen4);
        assert_eq!(classify_part("0AY907554F"), GenerationHint::Gen5Pq);
        assert_eq!(classify_part("0BS907554B"), GenerationHint::Gen4);
        assert_eq!(classify_part("1K0907554B"), GenerationHint::Gen2);
        assert_eq!(classify_part("0CQ907554D"), GenerationHint::Gen5Mqb);
        assert_eq!(classify_part("03G906021"), GenerationHint::Unknown);
    }

    #[test]
    fn identity_layout() {
        let mut rec = b"0AY907554C  0041".to_vec();
        rec.extend_from_slice(&[3, 0, 0, 5, 0, 0, 0, 0, 0, 0]);
        rec.extend_from_slice(b"Haldex 4Motion      ");
        let id = parse_identity(&rec);
        assert_eq!(id.part_number, "0AY907554C");
        assert_eq!(id.sw_version, "0041");
        assert_eq!(id.component, "Haldex 4Motion");
        assert_eq!(id.extra_hex, "03000005000000000000");
        // Generic VAG-9B split of those 10 bytes: marker 0x03, coding (3),
        // workshop (6). Unverified for a real Gen4 reply (characterisation).
        assert_eq!(id.coding_hex, "000005");
        assert_eq!(id.workshop_hex, "000000000000");
        assert_eq!(id.generation, GenerationHint::Gen4);
        // Short record: keeps what it has, no panic; the structured 9B split
        // is absent (empty) because the record is below the fixed length.
        let short = parse_identity(b"0AY90");
        assert_eq!(short.part_number, "0AY90");
        assert!(short.sw_version.is_empty() && short.component.is_empty());
        assert!(short.coding_hex.is_empty() && short.workshop_hex.is_empty());
    }

    fn unhex(s: &str) -> Vec<u8> {
        (0..s.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
            .collect()
    }

    /// KWP replies reassembled from the public TP2.0 captures of a real
    /// `0AY 907 554 C` in Forbes-Automotive/OpenHaldex-C6 (MIT),
    /// `documents/vehicle-logs/vw-pq/0AY 554C - ...csv`. The second file's name
    /// records the scan-tool readings: oil pressure 27/5/4 bar, estimated torque
    /// 2032/464/384 Nm, valve duty 40/21/18 %, valve current 1.910/0.860/0.81 A.
    #[test]
    fn decodes_public_real_capture() {
        let id = unhex(concat!(
            "304159393037353534432020303034310300000500000000000048616c",
            "64657820344d6f74696f6e202020202020"
        ));
        let id = parse_identity(&id);
        assert_eq!(id.part_number, "0AY907554C");
        assert_eq!(id.sw_version, "0041");
        assert_eq!(id.component, "Haldex 4Motion");
        assert_eq!(id.generation, GenerationHint::Gen4);

        let expect = [
            ("0e1bc85ea0ff216428180abf", [27.0, 2032.0, 40.0, 1.910]),
            ("0e05c85ea09d216415180a56", [5.0, 464.0, 21.0, 0.860]),
            ("0e04c85ea098216412180a51", [4.0, 384.0, 18.0, 0.810]),
        ];
        for (rec, want) in expect {
            let g = decode_group(3, &unhex(rec));
            let got: Vec<f64> = g.values.iter().map(|v| v.value.unwrap()).collect();
            for (g, w) in got.iter().zip(want) {
                assert!((g - w).abs() < 1e-6, "{rec}: {got:?} vs {want:?}");
            }
        }
        // Group 1 from the first capture: oil 23 °C, plate 41 °C, then an
        // unknown formula 0x25 cell kept raw.
        let g = decode_group(1, &unhex("1a00171a0029066402250000"));
        assert_eq!(g.values[0].value, Some(23.0));
        assert_eq!(g.values[1].value, Some(41.0));
        assert_eq!(g.values[3].value, None);
    }

    #[test]
    fn formulas_match_documented_examples() {
        // Examples given next to each formula in OpenHaldex-C6.
        assert_eq!(scale(0x1A, 0, 24), Some((24.0, "°C")));
        let (v, u) = scale(0x18, 10, 191).unwrap();
        assert!((v - 1.910).abs() < 1e-9 && u == "A");
        let (v, _) = scale(0x21, 100, 40).unwrap();
        assert!((v - 40.0).abs() < 1e-9);
        let (v, _) = scale(0x0E, 27, 200).unwrap();
        assert!((v - 27.0).abs() < 1e-9);
        let (v, _) = scale(0x5E, 160, 255).unwrap();
        assert!((v - 2032.0).abs() < 1e-9);
        // 0xAA is not a formula either table documents, so it stays raw.
        assert_eq!(scale(0xAA, 1, 2), None);
        let g = decode_group(3, &[0x0E, 27, 200, 0x5E, 160, 255, 0x77, 1, 2, 0x21]);
        assert_eq!(g.values.len(), 3);
        assert_eq!(g.values[0].label, Some("oil pressure"));
        assert_eq!(g.values[2].value, None);
        assert_eq!(g.raw_hex, "0E1BC85EA0FF77010221");
    }

    /// Documentation/screenshot-sourced group labels (Ferron derFix pp. 22–23,
    /// cross-checked against OpenHaldex-C6). Not a hardware capture.
    #[test]
    fn documented_gen4_group_labels() {
        // Group 4 "Pump Status" (Ferron p22: HI / HI / 88.0% / 2.960 A).
        assert_eq!(gen4_label(4, 0), Some("pump activation status"));
        assert_eq!(gen4_label(4, 1), Some("pump running"));
        assert_eq!(gen4_label(4, 2), Some("pump duty"));
        assert_eq!(gen4_label(4, 3), Some("pump current"));
        // Group 5 "Monitoring I": a status bit field plus three mode/state cells.
        assert_eq!(gen4_label(5, 0), Some("output-signal status flags"));
        assert_eq!(gen4_label(5, 1), Some("vehicle mode"));
        assert_eq!(gen4_label(5, 2), Some("current slip regulation"));
        assert_eq!(gen4_label(5, 3), Some("current mode error-monitoring"));
        // Group 6 "Monitoring II": only cell 0 is documented; the rest stay raw.
        assert_eq!(gen4_label(6, 0), Some("input-plausibility flags"));
        assert_eq!(gen4_label(6, 1), None);
        assert_eq!(gen4_label(6, 3), None);
        // Group 10 "Monitoring III".
        assert_eq!(gen4_label(10, 0), Some("engine torque"));
        assert_eq!(gen4_label(10, 1), Some("vehicle speed"));
        assert_eq!(gen4_label(10, 2), Some("steering angle"));
        assert_eq!(gen4_label(10, 3), Some("target pressure"));
        // Groups 125/126: CAN participant activity (1 = active / 0 = inactive).
        assert_eq!(gen4_label(125, 0), Some("engine ECU J623 CAN activity"));
        assert_eq!(
            gen4_label(125, 1),
            Some("transmission ECU J217 CAN activity")
        );
        assert_eq!(gen4_label(125, 2), Some("ABS ECU J104 CAN activity"));
        assert_eq!(
            gen4_label(125, 3),
            Some("instrument cluster J285 CAN activity")
        );
        assert_eq!(
            gen4_label(126, 0),
            Some("steering-angle sensor G85 CAN activity")
        );
        assert_eq!(gen4_label(126, 1), Some("CAN gateway J533 CAN activity"));
        // 126 cells 2–3 are undocumented.
        assert_eq!(gen4_label(126, 2), None);
        assert_eq!(gen4_label(126, 3), None);
        // Group 3 keeps its OpenHaldex real-capture labels; Ferron's "group
        // 003" is not shown in the PDF and must not have been added over them.
        assert_eq!(gen4_label(3, 0), Some("oil pressure"));
        assert_eq!(gen4_label(3, 1), Some("estimated torque"));
        // Groups without a public per-cell breakdown get no labels.
        assert_eq!(gen4_label(11, 0), None);
        assert_eq!(gen4_label(12, 0), None);
        assert_eq!(gen4_label(2, 0), None);
    }
}
