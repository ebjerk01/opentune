//! The recording file: one JSON object per line.
//!
//! The first line is a [`Header`]; a later run appended to the same file starts
//! with its own. Every other line is one [`Record`], written when it is
//! complete, so a file that was cut off loses at most its last line. The reader
//! skips lines it cannot read and says how many.

use opentune_core::protocol::nrc_name;
use opentune_core::protocol::tp20channel::{transport_kind, CanTransportKind, Tp20Options};
use opentune_core::{Capabilities, ConnectConfig, EcuId, Error, Protocol};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read};
use std::path::Path;

/// The format version this build writes, and the newest it reads.
pub const VERSION: u32 = 1;
/// File name extension of a recording.
pub const EXTENSION: &str = "otrec";
/// Longest line the reader accepts.
const MAX_LINE: u64 = 4 * 1024 * 1024;

fn is_default<T: Default + PartialEq>(v: &T) -> bool {
    *v == T::default()
}

/// Bytes as a hex string.
pub(crate) mod hex {
    use serde::{Deserialize, Deserializer, Serializer};

    const DIGITS: &[u8; 16] = b"0123456789ABCDEF";

    pub fn encode(b: &[u8]) -> String {
        let mut s = String::with_capacity(b.len() * 2);
        for x in b {
            s.push(char::from(DIGITS[usize::from(x >> 4)]));
            s.push(char::from(DIGITS[usize::from(x & 15)]));
        }
        s
    }

    pub fn decode(s: &str) -> Option<Vec<u8>> {
        let b = s.as_bytes();
        if b.len() % 2 != 0 {
            return None;
        }
        b.chunks(2)
            .map(|p| {
                let hi = char::from(p[0]).to_digit(16)?;
                let lo = char::from(p[1]).to_digit(16)?;
                Some((hi * 16 + lo) as u8)
            })
            .collect()
    }

    pub fn serialize<S: Serializer>(b: &[u8], s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&encode(b))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<u8>, D::Error> {
        let s = String::deserialize(d)?;
        decode(&s).ok_or_else(|| serde::de::Error::custom("not a hex string"))
    }
}

/// The first line of a recording (and of each run appended to it).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Header {
    /// The format version.
    pub opentune_recording: u32,
    /// The program that recorded it.
    #[serde(default, skip_serializing_if = "is_default")]
    pub app: String,
    /// When the run started, Unix milliseconds. Every `t` counts from here.
    #[serde(default, skip_serializing_if = "is_default")]
    pub started_unix_ms: u64,
    /// `sanitize` has been run on this file.
    #[serde(default, skip_serializing_if = "is_default")]
    pub sanitized: bool,
    /// Free text, e.g. where a converted capture came from.
    #[serde(default, skip_serializing_if = "is_default")]
    pub note: String,
}

/// How a module was reached.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Transport {
    /// ISO-TP on a pair of CAN ids.
    IsoTp,
    /// A VW TP2.0 channel to a logical address (`tx`).
    Tp20,
    /// K-line to an ECU address (`tx`).
    KLine,
    /// UDS over Ethernet.
    DoIp,
}

/// The module a connection talks to. Requests are looked up per link.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Link {
    /// How it is reached.
    pub via: Transport,
    /// The request CAN id, or the module's address (TP2.0, K-line).
    pub tx: u32,
    /// The response CAN id (0 where it has no meaning).
    #[serde(default, skip_serializing_if = "is_default")]
    pub rx: u32,
    /// The medium-speed bus of a two-bus adapter.
    #[serde(default, skip_serializing_if = "is_default")]
    pub ms: bool,
}

impl Link {
    /// The link `cfg` opens on an adapter with `caps`.
    pub fn of(cfg: &ConnectConfig, caps: &Capabilities) -> Self {
        let ms = cfg.options.get("bus").is_some_and(|b| {
            matches!(
                b.trim().to_ascii_lowercase().as_str(),
                "ms" | "mscan" | "ms-can" | "medium"
            )
        });
        let kline = matches!(cfg.protocol, Protocol::Iso14230Kline | Protocol::Iso9141);
        let (via, tx, rx) = if matches!(transport_kind(cfg), Ok(CanTransportKind::Tp20)) {
            let addr = Tp20Options::from_config(cfg).ok().flatten();
            (
                Transport::Tp20,
                addr.map_or(cfg.tx_id, |o| o.addr.into()),
                0,
            )
        } else if kline || (caps.kline && !caps.can) {
            (Transport::KLine, cfg.tx_id, 0)
        } else if caps.doip && !caps.can {
            (Transport::DoIp, cfg.tx_id, cfg.rx_id)
        } else {
            (Transport::IsoTp, cfg.tx_id, cfg.rx_id)
        };
        Self { via, tx, rx, ms }
    }

    /// Whether `cfg` asks for this link. The replay driver cannot tell a
    /// K-line or DoIP request from an ISO-TP one unless `cfg` says so, so those
    /// match on their addresses.
    pub fn serves(&self, cfg: &ConnectConfig) -> bool {
        let want = Link::of(cfg, &Capabilities::default());
        if want.ms != self.ms {
            return false;
        }
        match (want.via, self.via) {
            (Transport::Tp20, Transport::Tp20) => want.tx == self.tx,
            (Transport::Tp20, _) | (_, Transport::Tp20) => false,
            (_, Transport::KLine) => want.tx == self.tx,
            (Transport::KLine, _) => false,
            _ => want.tx == self.tx && want.rx == self.rx,
        }
    }
}

impl std::fmt::Display for Link {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.via {
            Transport::IsoTp => write!(f, "ISO-TP {:03X}/{:03X}", self.tx, self.rx)?,
            Transport::Tp20 => write!(f, "TP2.0 address {:02X}", self.tx)?,
            Transport::KLine => write!(f, "K-line address {:02X}", self.tx)?,
            Transport::DoIp => write!(f, "DoIP {:04X}/{:04X}", self.tx, self.rx)?,
        }
        if self.ms {
            f.write_str(" on MS-CAN")?;
        }
        Ok(())
    }
}

/// A failed call, as the caller saw it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Failure {
    /// No answer within this many ms.
    Timeout(u64),
    /// A negative response the driver reported as an error.
    Negative {
        /// The refused service.
        service: u8,
        /// The response code.
        code: u8,
    },
    /// See [`Error::Unsupported`].
    Unsupported(String),
    /// See [`Error::NotConnected`].
    NotConnected,
    /// See [`Error::Io`].
    Io(String),
    /// See [`Error::Protocol`].
    Protocol(String),
    /// See [`Error::SecurityDenied`].
    SecurityDenied,
    /// See [`Error::Verify`].
    Verify(String),
    /// See [`Error::Safety`].
    Safety(String),
    /// See [`Error::Config`].
    Config(String),
    /// See [`Error::AdapterReset`].
    AdapterReset(String),
    /// See [`Error::NotRecorded`].
    NotRecorded(String),
}

impl Failure {
    /// Describe `e`, with `clean` applied to its free text.
    pub fn of(e: &Error, clean: impl Fn(&str) -> String) -> Self {
        match e {
            Error::Timeout(ms) => Self::Timeout(*ms),
            Error::NegativeResponse { service, code, .. } => Self::Negative {
                service: *service,
                code: *code,
            },
            Error::NotConnected => Self::NotConnected,
            Error::SecurityDenied => Self::SecurityDenied,
            Error::Unsupported(m) => Self::Unsupported(clean(m)),
            Error::Io(m) => Self::Io(clean(&m.to_string())),
            Error::Protocol(m) => Self::Protocol(clean(m)),
            Error::Verify(m) => Self::Verify(clean(m)),
            Error::Safety(m) => Self::Safety(clean(m)),
            Error::Config(m) => Self::Config(clean(m)),
            Error::AdapterReset(m) => Self::AdapterReset(clean(m)),
            Error::NotRecorded(m) => Self::NotRecorded(clean(m)),
        }
    }

    /// The error again.
    pub fn to_error(&self) -> Error {
        match self.clone() {
            Self::Timeout(ms) => Error::Timeout(ms),
            Self::Negative { service, code } => Error::NegativeResponse {
                service,
                code,
                name: nrc_name(code),
            },
            Self::NotConnected => Error::NotConnected,
            Self::SecurityDenied => Error::SecurityDenied,
            Self::Unsupported(m) => Error::Unsupported(m),
            Self::Io(m) => Error::Io(std::io::Error::other(m)),
            Self::Protocol(m) => Error::Protocol(m),
            Self::Verify(m) => Error::Verify(m),
            Self::Safety(m) => Error::Safety(m),
            Self::Config(m) => Error::Config(m),
            Self::AdapterReset(m) => Error::AdapterReset(m),
            Self::NotRecorded(m) => Error::NotRecorded(m),
        }
    }

    /// The free text, for `sanitize`.
    pub(crate) fn text_mut(&mut self) -> Option<&mut String> {
        match self {
            Self::Unsupported(m)
            | Self::Io(m)
            | Self::Protocol(m)
            | Self::Verify(m)
            | Self::Safety(m)
            | Self::Config(m)
            | Self::AdapterReset(m)
            | Self::NotRecorded(m) => Some(m),
            Self::Timeout(_)
            | Self::Negative { .. }
            | Self::NotConnected
            | Self::SecurityDenied => None,
        }
    }
}

/// A connection was opened (or was already open when recording started).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Open {
    /// µs since the run started.
    pub t: u64,
    /// Connection number, unique within a run.
    pub c: u32,
    /// Driver id.
    pub drv: String,
    /// The adapter's name.
    #[serde(default, skip_serializing_if = "is_default")]
    pub name: String,
    /// The adapter's firmware.
    #[serde(default, skip_serializing_if = "is_default")]
    pub fw: String,
    /// The module.
    pub link: Link,
    /// Connection settings that change how the module answers. The port is
    /// left out: its name can hold the adapter's serial number.
    #[serde(default, skip_serializing_if = "is_default")]
    pub opts: BTreeMap<String, String>,
    /// How long opening took, µs.
    #[serde(default, skip_serializing_if = "is_default")]
    pub d: u64,
    /// Opening failed.
    #[serde(default, skip_serializing_if = "is_default")]
    pub e: Option<Failure>,
    /// It was open before recording started.
    #[serde(default, skip_serializing_if = "is_default")]
    pub mid: bool,
}

/// One request and what came of it.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Exchange {
    /// When it was sent, µs since the run started.
    pub t: u64,
    /// Connection number.
    pub c: u32,
    /// The request.
    #[serde(with = "hex")]
    pub q: Vec<u8>,
    /// The answer (empty when there was none).
    #[serde(default, with = "hex", skip_serializing_if = "is_default")]
    pub a: Vec<u8>,
    /// Why there is no answer.
    #[serde(default, skip_serializing_if = "is_default")]
    pub e: Option<Failure>,
    /// The timeout it was sent with, ms.
    #[serde(default, skip_serializing_if = "is_default")]
    pub to: u64,
    /// How long it took, µs.
    #[serde(default, skip_serializing_if = "is_default")]
    pub d: u64,
}

/// One raw CAN frame of a bus capture.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Frame {
    /// Connection number of the capture.
    pub c: u32,
    /// µs since the capture started.
    pub t: u64,
    /// CAN identifier.
    pub i: u32,
    /// 29-bit identifier.
    #[serde(default, skip_serializing_if = "is_default")]
    pub x: bool,
    /// Remote request.
    #[serde(default, skip_serializing_if = "is_default")]
    pub r: bool,
    /// CAN FD: 1, with bit rate switch: 2.
    #[serde(default, skip_serializing_if = "is_default")]
    pub fd: u8,
    /// The data.
    #[serde(default, with = "hex", skip_serializing_if = "is_default")]
    pub d: Vec<u8>,
}

/// One line of a recording.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "k", rename_all = "lowercase")]
pub enum Record {
    /// A connection opened.
    Open(Box<Open>),
    /// A connection closed.
    Close {
        /// µs since the run started.
        t: u64,
        /// Connection number.
        c: u32,
    },
    /// A request and its answer.
    X(Box<Exchange>),
    /// An answer that came after its request had timed out. For information:
    /// the caller never saw it.
    Late {
        /// µs since the run started.
        t: u64,
        /// Connection number.
        c: u32,
        /// The answer.
        #[serde(with = "hex")]
        a: Vec<u8>,
    },
    /// Something was left out here.
    Gap {
        /// µs since the run started.
        t: u64,
        /// Connection number.
        c: u32,
        /// What, in words. Never its contents.
        why: String,
    },
    /// The driver's own identity read.
    Id {
        /// µs since the run started.
        t: u64,
        /// Connection number.
        c: u32,
        /// What it returned.
        #[serde(default, skip_serializing_if = "is_default")]
        id: Option<Box<EcuId>>,
        /// Why it failed.
        #[serde(default, skip_serializing_if = "is_default")]
        e: Option<Failure>,
        /// How long it took, µs.
        #[serde(default, skip_serializing_if = "is_default")]
        d: u64,
    },
    /// The battery voltage.
    Volt {
        /// µs since the run started.
        t: u64,
        /// Connection number.
        c: u32,
        /// Millivolts, when the adapter can measure it.
        #[serde(default, skip_serializing_if = "is_default")]
        mv: Option<u32>,
        /// Why it failed.
        #[serde(default, skip_serializing_if = "is_default")]
        e: Option<Failure>,
    },
    /// The driver's own block read.
    Mem {
        /// µs since the run started.
        t: u64,
        /// Connection number.
        c: u32,
        /// Start address.
        addr: u32,
        /// Bytes asked for.
        len: u32,
        /// The bytes.
        #[serde(default, with = "hex", skip_serializing_if = "is_default")]
        a: Vec<u8>,
        /// Why it failed.
        #[serde(default, skip_serializing_if = "is_default")]
        e: Option<Failure>,
        /// How long it took, µs.
        #[serde(default, skip_serializing_if = "is_default")]
        d: u64,
    },
    /// A raw K-line burst (Subaru SSM) and everything read after it.
    Kline {
        /// µs since the run started.
        t: u64,
        /// Connection number.
        c: u32,
        /// Written.
        #[serde(with = "hex")]
        w: Vec<u8>,
        /// Read, the adapter's echo included.
        #[serde(default, with = "hex", skip_serializing_if = "is_default")]
        r: Vec<u8>,
        /// The adapter hears its own bytes.
        #[serde(default, skip_serializing_if = "is_default")]
        echo: bool,
        /// Time to the last byte, µs.
        #[serde(default, skip_serializing_if = "is_default")]
        d: u64,
    },
    /// A bus capture started.
    Mon {
        /// µs since the run started.
        t: u64,
        /// Connection number.
        c: u32,
        /// Driver id.
        drv: String,
        /// Bit rate.
        rate: u32,
        /// Channel name.
        ch: String,
        /// How silent the adapter was.
        listen: String,
        /// It failed to start.
        #[serde(default, skip_serializing_if = "is_default")]
        e: Option<Failure>,
    },
    /// One frame of it.
    F(Frame),
    /// The recording was stopped properly.
    End {
        /// µs since the run started.
        t: u64,
    },
    /// A kind this version does not know.
    #[serde(other)]
    Unknown,
}

/// One readable line.
#[derive(Debug, Clone, PartialEq)]
pub enum Line {
    /// A run starts.
    Header(Header),
    /// Something happened in it.
    Record(Record),
}

impl Line {
    /// The line as text, without the newline.
    pub fn to_text(&self) -> String {
        let r = match self {
            Line::Header(h) => serde_json::to_string(h),
            Line::Record(r) => serde_json::to_string(r),
        };
        // Plain structs with string keys: serializing them cannot fail.
        r.unwrap_or_default()
    }
}

/// A recording read into memory.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Recording {
    /// Every readable line, in order; the first is a header.
    pub lines: Vec<Line>,
    /// Lines that could not be read.
    pub damaged: usize,
    /// The file ends in the middle of a line.
    pub cut_off: bool,
}

fn parse_header(line: &[u8]) -> Result<Header, String> {
    let h: Header = serde_json::from_slice(line)
        .map_err(|_| "this is not an OpenTune session recording".to_string())?;
    if h.opentune_recording == 0 {
        return Err("this is not an OpenTune session recording".into());
    }
    if h.opentune_recording > VERSION {
        return Err(format!(
            "this recording uses format {}, and this OpenTune reads up to {VERSION}: update OpenTune",
            h.opentune_recording
        ));
    }
    Ok(h)
}

/// The header of the recording at `path`.
pub fn read_header(path: &Path) -> Result<Header, String> {
    let f = std::fs::File::open(path).map_err(|e| format!("open {}: {e}", path.display()))?;
    let mut line = Vec::new();
    BufReader::new(f)
        .take(MAX_LINE)
        .read_until(b'\n', &mut line)
        .map_err(|e| format!("read {}: {e}", path.display()))?;
    parse_header(&line).map_err(|e| format!("{}: {e}", path.display()))
}

impl Recording {
    /// Read the recording at `path`.
    pub fn load(path: &Path) -> Result<Self, String> {
        let f = std::fs::File::open(path).map_err(|e| format!("open {}: {e}", path.display()))?;
        Self::read(f).map_err(|e| format!("{}: {e}", path.display()))
    }

    /// Read a recording from `r`.
    pub fn read(r: impl Read) -> Result<Self, String> {
        let mut r = BufReader::new(r);
        let mut out = Self::default();
        let mut line = Vec::new();
        loop {
            line.clear();
            let n = (&mut r)
                .take(MAX_LINE)
                .read_until(b'\n', &mut line)
                .map_err(|e| format!("read error: {e}"))?;
            if n == 0 {
                break;
            }
            let whole = line.last() == Some(&b'\n');
            let text = line.trim_ascii();
            if out.lines.is_empty() {
                out.lines.push(Line::Header(parse_header(text)?));
                continue;
            }
            if text.is_empty() {
                continue;
            }
            if let Ok(r) = serde_json::from_slice::<Record>(text) {
                out.lines.push(Line::Record(r));
            } else if serde_json::from_slice::<Header>(text).is_ok() {
                out.lines.push(Line::Header(parse_header(text)?));
            } else if whole {
                out.damaged += 1;
            } else {
                out.cut_off = true;
            }
        }
        if out.lines.is_empty() {
            return Err("the file is empty".into());
        }
        Ok(out)
    }

    /// The recording as text.
    pub fn to_text(&self) -> String {
        let mut s = String::new();
        for l in &self.lines {
            s.push_str(&l.to_text());
            s.push('\n');
        }
        s
    }

    /// The records, each with the number of its run (from 0).
    pub fn records(&self) -> impl Iterator<Item = (usize, &Record)> {
        let mut run = 0usize;
        self.lines.iter().filter_map(move |l| match l {
            Line::Header(_) => {
                run += 1;
                None
            }
            Line::Record(r) => Some((run - 1, r)),
        })
    }

    /// The run headers.
    pub fn headers(&self) -> impl Iterator<Item = &Header> {
        self.lines.iter().filter_map(|l| match l {
            Line::Header(h) => Some(h),
            Line::Record(_) => None,
        })
    }

    /// Whether every run in it has been sanitized.
    pub fn sanitized(&self) -> bool {
        self.headers().all(|h| h.sanitized)
    }
}
