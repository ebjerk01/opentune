//! The live-data parameter model produced by parsing a RomRaider-style
//! `logger.xml`.
//!
//! Everything here is plain data with `serde` derives so a parsed definition
//! can be serialized to JSON (or any other serde format) and fed to OpenTune's
//! future logging engine. Nothing in this module performs I/O, transport or
//! value decoding — it only *describes* how a parameter would be read and
//! scaled.

use opentune_core::ecudef::{DataType, Endian};
use serde::{Deserialize, Serialize};

/// Which concrete on-the-wire definition format a [`LogDef`] was parsed from.
///
/// Both formats are "RomRaider-style" live-data definitions and map onto the
/// same model; the variant is kept so callers can report provenance.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SourceFormat {
    /// The canonical RomRaider logger format: `<logger><protocols><protocol>
    /// <parameters>/<ecuparams>…</protocol></protocols></logger>` (the format
    /// described by `romraider-logger.dtd`, also emitted by FastECU).
    RomRaiderLogger,
    /// The EcuFlash / FastECU "logprotocols" format: `<ecus><logprotocols>
    /// <logprotocol><ecu><parameter offset=… expr=… metric=…/></ecu>…`.
    EcuFlashLogProtocols,
}

/// Transport/service kind a parameter is read with.
///
/// This classifies *how* the addressing field should be interpreted; it does
/// not model the transport itself (that is the future logging engine's job).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ProtocolKind {
    /// OBD-II service `0x01` (show current data) — the addressing is a single
    /// PID byte.
    Obd2Mode01,
    /// UDS service `0x22` (ReadDataByIdentifier) — the addressing is a 2-byte
    /// Data Identifier (DID).
    UdsMode22,
    /// Direct memory read ("mode 23" / RomRaider `<address>` read) — the
    /// addressing is a raw ECU memory address + length.
    EcuMode23,
    /// Subaru Select Monitor (SSM) — Subaru's proprietary read-addresses
    /// protocol; the addressing is a raw ECU memory address + length.
    SubaruSsm,
    /// Any other / unrecognised protocol id. The original id is preserved so
    /// nothing is lost; addressing is treated as a raw memory address.
    Other {
        /// The protocol id as written in the definition (e.g. `MUT_DMA`).
        id: String,
    },
}

/// How a single parameter is addressed on its protocol.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "addressing", rename_all = "snake_case")]
pub enum Addressing {
    /// OBD-II service-01 PID (one byte, e.g. `0x0C` = engine RPM).
    ObdPid {
        /// The PID byte.
        pid: u8,
    },
    /// UDS service-22 Data Identifier (two bytes).
    UdsDid {
        /// The 16-bit DID.
        did: u16,
    },
    /// A raw ECU memory address (mode 23 / SSM read).
    Memory {
        /// Start address.
        address: u32,
        /// Number of bytes read, 1 for a bit/flag parameter.
        length: u8,
        /// Optional bit index (0..=31) for a single-bit flag parameter.
        #[serde(skip_serializing_if = "Option::is_none", default)]
        bit: Option<u8>,
    },
    /// Addressing could not be determined (missing/unparsable address). The
    /// parameter is still kept so the omission is visible, with a warning on
    /// the owning [`LogDef`].
    Unknown,
}

/// Classification of a conversion equation after fitting it to a linear scale.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "fit", rename_all = "snake_case")]
pub enum ConversionFit {
    /// The equation is affine: `physical = raw * factor + offset`.
    Linear {
        /// Multiplier applied to the raw value.
        factor: f64,
        /// Added after the multiply.
        offset: f64,
    },
    /// The equation is not affine but is in the safe expression grammar
    /// ([`LogExpr`](crate::logdef::LogExpr)): `1/x`, `14.7/(1+x)`, or a calculated
    /// parameter's `(P8*P21)/1200` / `[P7:psi]-[P24:psi]`. The live engine
    /// evaluates [`Conversion::expr`] per sample, reading any referenced
    /// parameters from the same round.
    Expression {
        /// Ids of the parameters the expression references, in first-use
        /// order (empty when it only uses the raw value).
        #[serde(skip_serializing_if = "Vec::is_empty", default)]
        refs: Vec<String>,
    },
    /// The equation could not be used: it is outside the supported grammar
    /// (comparisons, unknown functions, …) or the importer refused it. Flagged
    /// rather than approximated: the live engine logs the raw value with a
    /// note and no physical value.
    NonLinear {
        /// Why it could not be used.
        reason: String,
    },
}

/// One raw→physical conversion for a parameter (a `<conversion>` element, or a
/// Format-B parameter's inline `expr`/`metric`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Conversion {
    /// Physical units (`<conversion units>` / Format-B `metric`).
    pub units: String,
    /// The conversion expression, normalized so the raw value is the single
    /// uppercase variable `X` (Format-B `[value]` is rewritten to `X`).
    pub expr: String,
    /// The display format string (`<conversion format>`), if given.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub format: Option<String>,
    /// Result of fitting [`expr`](Self::expr) to a linear scale.
    pub fit: ConversionFit,
    /// Gauge lower bound (`gauge_min`), if given.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub gauge_min: Option<f64>,
    /// Gauge upper bound (`gauge_max`), if given.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub gauge_max: Option<f64>,
    /// Gauge tick step (`gauge_step`), if given.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub gauge_step: Option<f64>,
}

/// How a parameter's raw bytes are presented.
///
/// Most channels are numbers: the bytes are one integer, scaled by the
/// conversion. Identification data (part numbers, serial numbers, dates, the
/// VIN) is not a number; reading it as one shows a meaningless integer of its
/// first 8 bytes. A non-[`Number`](Self::Number) kind decodes the **whole**
/// record as text into [`Sample::text`](crate::logdef::Sample::text) instead, with
/// `raw`/`value` empty and no conversion applied.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ValueKind {
    /// An integer scaled by the conversion (the default).
    #[default]
    Number,
    /// ASCII text: printable bytes as characters, trailing `00`/`FF`/space
    /// padding dropped, any other non-printable byte shown as `.` (and noted).
    #[serde(alias = "ascii", alias = "string")]
    Text,
    /// Packed BCD: two decimal digits per byte (e.g. a `YY MM DD` date),
    /// trailing `F` filler nibbles dropped. A nibble above 9 is noted.
    Bcd,
    /// The record as upper-case hex, two digits per byte.
    Hex,
}

impl ValueKind {
    /// `true` for [`Number`](Self::Number) (used to keep it out of JSON).
    pub fn is_number(&self) -> bool {
        *self == ValueKind::Number
    }

    /// The kind a RomRaider/EcuFlash `storagetype` implies for non-numeric
    /// types (`string`/`ascii`/`text`, `bcd`, `hex`/`bytes`), or `None` for
    /// anything else (numeric types are mapped by the storage-type parser).
    pub fn from_storage(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "string" | "ascii" | "text" | "char" => Some(ValueKind::Text),
            "bcd" => Some(ValueKind::Bcd),
            "hex" | "bytes" | "raw" => Some(ValueKind::Hex),
            _ => None,
        }
    }

    /// Short name as written in definitions (`number`, `text`, `bcd`, `hex`).
    pub fn as_str(&self) -> &'static str {
        match self {
            ValueKind::Number => "number",
            ValueKind::Text => "text",
            ValueKind::Bcd => "bcd",
            ValueKind::Hex => "hex",
        }
    }
}

/// An alternate address for a parameter (Format-B `<alt>`), used when the same
/// logical channel lives at different addresses across ECU variants.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AltAddress {
    /// The alternate's id.
    pub id: String,
    /// The alternate addressing.
    pub addressing: Addressing,
}

/// A single live-data parameter: how to read it and how to scale it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LogParam {
    /// Stable parameter id (`id` attribute).
    pub id: String,
    /// Human-readable name.
    pub name: String,
    /// Long description (may be empty).
    pub description: String,
    /// Physical units of the primary conversion (convenience copy of
    /// `conversions[0].units`; empty if there is no conversion).
    pub units: String,
    /// The protocol/service this parameter is read with.
    pub protocol: ProtocolKind,
    /// How the parameter is addressed on that protocol.
    pub addressing: Addressing,
    /// Stored value type (`storagetype`), if declared.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub storagetype: Option<DataType>,
    /// Byte order of the stored value (defaults to big-endian, as SSM/RomRaider
    /// definitions are Motorola order).
    pub endian: Endian,
    /// How the raw bytes are presented: a scaled number (default) or text
    /// (ASCII / BCD / hex) for identification-style records.
    #[serde(skip_serializing_if = "ValueKind::is_number", default)]
    pub value_kind: ValueKind,
    /// The primary conversion (first `<conversion>` / the inline `expr`).
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub conversion: Option<Conversion>,
    /// All conversions declared for this parameter (a `<conversions>` block can
    /// list several unit alternatives).
    #[serde(skip_serializing_if = "Vec::is_empty", default)]
    pub conversions: Vec<Conversion>,
    /// Lower gauge bound of the primary conversion, if any.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub min: Option<f64>,
    /// Upper gauge bound of the primary conversion, if any.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub max: Option<f64>,
    /// Alternate addresses (`<alt>` entries), if any.
    #[serde(skip_serializing_if = "Vec::is_empty", default)]
    pub alternates: Vec<AltAddress>,
    /// Parameter ids this parameter's computation depends on
    /// (`<depends>`/`<dependson>` / `GetLogParam("…")` references). Captured,
    /// **not** resolved in v1 — the presence of entries flags that this
    /// parameter cannot be logged standalone.
    #[serde(skip_serializing_if = "Vec::is_empty", default)]
    pub depends_on: Vec<String>,
    /// Name of the Format-B `<convert_factor>` group (`type` attribute)
    /// offering alternate unit conversions for this parameter, if referenced.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub convert_group: Option<String>,
    /// Whether the parameter is marked enabled (`enabled` attribute), if given.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub enabled: Option<bool>,
    /// Subaru SSM selection metadata (`ecubyteindex`/`ecubit`/`target`), for
    /// [`ProtocolKind::SubaruSsm`] parameters that declare any.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub ssm: Option<SsmParamInfo>,
}

/// How a RomRaider `logger.xml` SSM parameter is selected for a connected
/// module. The SSM init reply carries a capability bitmap; a standard
/// parameter is logged only when its bit is set.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SsmParamInfo {
    /// `ecubyteindex`: the init-reply data byte holding the capability bit
    /// (index 0 = first SSM ID byte, 8 = first capability byte).
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub ecu_byte_index: Option<u16>,
    /// `ecubit`: the capability bit (0 = least significant) in that byte.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub ecu_bit: Option<u8>,
    /// `target`: which module answers it, 1 = engine ECU, 2 = TCU, 3 = both.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub target: Option<u8>,
}

impl SsmParamInfo {
    /// The `(byte index, bit)` capability flag, when both are declared.
    pub fn capability(&self) -> Option<(usize, u8)> {
        Some((usize::from(self.ecu_byte_index?), self.ecu_bit?))
    }
}

/// A group of parameters belonging to one ECU (or to the protocol's standard
/// parameter set when [`id`](Self::id) is `None`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EcuGroup {
    /// ECU calibration id this group's addresses apply to. `None` means the
    /// protocol's standard parameters (RomRaider `<parameters>`), which apply
    /// to every ECU on the protocol.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub id: Option<String>,
    /// ECU display name, if given.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub name: Option<String>,
    /// ECU type/definition id (`type` attribute), if given.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub ecu_type: Option<String>,
    /// The parameters defined for this ECU.
    pub params: Vec<LogParam>,
}

/// One protocol's worth of live-data parameters, grouped by ECU.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProtocolGroup {
    /// Protocol id as written (`SSM`, `OBD`, `MUT_DMA`, …).
    pub id: String,
    /// Classified protocol kind.
    pub kind: ProtocolKind,
    /// Serial baud rate (`<protocol baud>`), if declared.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub baud: Option<u32>,
    /// Parameters grouped by ECU.
    pub ecus: Vec<EcuGroup>,
}

/// A named Format-B unit-conversion factor (`<convert_factor>`), e.g. "Convert
/// Celsius to Fahrenheit". Parameters reference these by their `type`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ConvertFactor {
    /// The group key parameters reference (`type` attribute, e.g. `temp`).
    pub kind: String,
    /// Display name.
    pub name: String,
    /// Target metric/units.
    pub metric: String,
    /// The conversion expression, normalized to the uppercase variable `X`.
    pub expr: String,
    /// Result of fitting [`expr`](Self::expr) to a linear scale.
    pub fit: ConversionFit,
}

/// A parsed RomRaider-style logger definition.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LogDef {
    /// Which concrete format this was parsed from.
    pub format: SourceFormat,
    /// `version` attribute of the root element, if present.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub version: Option<String>,
    /// Named unit-conversion factors (Format-B `<ecu_tools><convert_factor>`).
    #[serde(skip_serializing_if = "Vec::is_empty", default)]
    pub convert_factors: Vec<ConvertFactor>,
    /// Protocols, each grouped by ECU.
    pub protocols: Vec<ProtocolGroup>,
    /// Non-fatal issues encountered while parsing (unknown storagetype, missing
    /// address, unsupported construct, …). Never silently dropped.
    #[serde(skip_serializing_if = "Vec::is_empty", default)]
    pub warnings: Vec<String>,
}

impl LogDef {
    /// Total number of parameters across every protocol and ECU group.
    pub fn param_count(&self) -> usize {
        self.protocols
            .iter()
            .flat_map(|p| p.ecus.iter())
            .map(|e| e.params.len())
            .sum()
    }

    /// Iterate every parameter together with its owning protocol and ECU group.
    pub fn params(&self) -> impl Iterator<Item = (&ProtocolGroup, &EcuGroup, &LogParam)> {
        self.protocols.iter().flat_map(|p| {
            p.ecus
                .iter()
                .flat_map(move |e| e.params.iter().map(move |param| (p, e, param)))
        })
    }
}
