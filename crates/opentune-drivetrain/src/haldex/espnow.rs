//! Decoders for the OpenHaldex **ESP-NOW** wire formats (read-only).
//!
//! Recent OpenHaldex-C6 firmware also talks over ESP-NOW (Wi-Fi peer frames,
//! no association): it broadcasts an `OHX` status packet every 100 ms, and it
//! can relay the car's CAN frames in `CANN` packets so a display with no CAN
//! wire sees them. Both layouts are published as shared headers in
//! **Forbes-Automotive/OpenHaldex-C6** (MIT, (c) 2026 Forbes Automotive):
//! `include/ohx_proto.h` (OHX v1) and `include/cannow_proto.h` (CANN v1),
//! read at commit `b8ca302` (2026-11-23). Written fresh from those headers; no
//! code copied.
//!
//! Only the **receive** side is modelled. The OHX command packet changes the
//! unit (mode, generation, learn, controller on/off) and is HMAC-signed with
//! the unit's Wi-Fi password; OpenTune neither builds nor sends it.
//!
//! How the packets reach OpenTune (an ESP32 sniffer, a pcap export) is up to
//! the caller: these functions take the ESP-NOW payload bytes.
//!
//! Validation state: **synthetic-tested** (packets built from the published
//! layout; no capture from a real unit yet).
use crate::haldex::openhaldex::Mode;
use serde::Serialize;

/// OHX packet magic.
pub const OHX_MAGIC: [u8; 2] = *b"OH";
/// OHX wire-format version this decoder implements.
pub const OHX_PROTO: u8 = 1;
/// OHX packet type: status.
pub const OHX_T_STATUS: u8 = 1;
/// OHX packet type: command (recognised, never decoded or built).
pub const OHX_T_COMMAND: u8 = 2;
/// Size of an OHX v1 status packet.
pub const OHX_STATUS_LEN: usize = 84;

/// CANN packet magic.
pub const CANN_MAGIC: [u8; 2] = *b"CN";
/// CANN wire-format version this decoder implements.
pub const CANN_PROTO: u8 = 1;
/// CANN header size.
pub const CANN_HDR_LEN: usize = 8;

/// OHX status flag names: `flags[0]` bits 0-7, `flags[1]` bits 0-7, then
/// `flags[2]`, then `flags[3]` bits 0-1 (index = byte * 8 + bit).
pub const OHX_FLAGS: [&str; 26] = [
    // flags[0]
    "standalone",
    "chassis-can-alive",
    "haldex-can-alive",
    "controller-off",
    "bus-failure",
    "force-mode-override",
    "can-broadcast-enabled",
    "learned-table-in-use",
    // flags[1]
    "tc-off-force",
    "hazard-force",
    "external-button-force",
    "brake",
    "handbrake",
    "haldex-temp-protection",
    "haldex-coupling-open",
    "haldex-speed-limit",
    // flags[2]
    "learn-running",
    "long-learn-running",
    "espnow-control-accepted",
    "commands-need-key",
    "fix-hunting",
    "steering-scaling-active",
    "analyzer-mode",
    "live-diagnostics",
    // flags[3]
    "asr-off",
    "standalone-use-can",
];

/// Name of an OHX command result code (`ackResult`).
pub fn ohx_result_name(v: u8) -> &'static str {
    match v {
        0 => "none",
        1 => "ok",
        2 => "stale-nonce",
        3 => "bad-signature",
        4 => "control-disabled",
        5 => "car-moving",
        6 => "no-haldex-data",
        7 => "busy",
        8 => "invalid",
        9 => "unsupported",
        10 => "controller-off",
        _ => "unknown",
    }
}

/// A decoded OHX v1 status packet. `None` = the unit has no value (the
/// header's `0xFF` / `0xFFFF` / `-32768` sentinels).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct OhxStatus {
    /// Random per boot / per accepted command (commands must echo it).
    pub nonce: u32,
    pub seq: u8,
    /// Firmware version `[major, minor, patch]`.
    pub firmware: [u8; 3],
    /// The unit's Haldex generation setting, raw (e.g. 1, 2, 4, 41, 50-52).
    pub generation: u8,
    pub mode_index: u8,
    pub mode: Option<Mode>,
    /// `flags[0..4]` as one little-endian word (see [`OHX_FLAGS`]).
    pub flags: u32,
    pub lock_target_pct: u8,
    pub lock_actual_pct: Option<u8>,
    /// Raw engagement byte (as in `0x6B0` byte 2).
    pub engagement_raw: u8,
    /// Raw Haldex status byte.
    pub haldex_state: u8,
    pub speed_kmh: Option<u16>,
    pub rpm: Option<u16>,
    /// Boost, mbar above ambient.
    pub boost_mbar: Option<u16>,
    pub throttle_pct: Option<u8>,
    /// Setting: lock released under this pedal %.
    pub disable_throttle_pct: u8,
    /// Setting: no lock below this speed, km/h.
    pub disengage_under_kmh: u16,
    /// Setting: no lock above this speed, km/h.
    pub disengage_above_kmh: u16,
    /// Steering-wheel angle magnitude, degrees.
    pub steering_abs_deg: Option<u16>,
    /// Per-wheel slip `[FL, FR, RL, RR]`, percent.
    pub slip_pct: [Option<i8>; 4],
    pub learn_step: u8,
    pub long_phase: u8,
    pub long_sweep: u8,
    pub long_total: u8,
    pub clutch_temp_c: Option<f32>,
    pub oil_temp_c: Option<f32>,
    pub module_temp_c: Option<f32>,
    pub supply_v: Option<f32>,
    /// Last command: sender MAC bytes 4-5, its seq and the result.
    pub ack_src: [u8; 2],
    pub ack_seq: u8,
    pub ack_result: u8,
    pub ack_result_name: &'static str,
    /// The unit's Wi-Fi channel.
    pub channel: u8,
    /// The unit's access-point SSID.
    pub name: String,
}

impl OhxStatus {
    /// Decode an OHX status packet. Errors on a wrong magic, a command packet,
    /// another protocol version or a short payload; trailing bytes are
    /// ignored.
    pub fn decode(d: &[u8]) -> Result<Self, String> {
        if d.len() < 4 || d[..2] != OHX_MAGIC {
            return Err("not an OHX packet (magic 'OH' missing)".into());
        }
        if d[3] != OHX_PROTO {
            return Err(format!("unsupported OHX protocol version {}", d[3]));
        }
        match d[2] {
            OHX_T_STATUS => {}
            OHX_T_COMMAND => return Err("OHX command packet (signed write; not decoded)".into()),
            t => return Err(format!("unknown OHX packet type {t}")),
        }
        if d.len() < OHX_STATUS_LEN {
            return Err(format!(
                "OHX status too short: {} bytes (need {OHX_STATUS_LEN})",
                d.len()
            ));
        }
        let u16le = |i: usize| u16::from_le_bytes([d[i], d[i + 1]]);
        let opt8 = |v: u8| (v != 0xFF).then_some(v);
        let opt16 = |v: u16| (v != 0xFFFF).then_some(v);
        let temp = |i: usize| {
            let v = i16::from_le_bytes([d[i], d[i + 1]]);
            (v != i16::MIN).then_some(v as f32 / 10.0)
        };
        let slip = |b: u8| (b != 0x80).then_some(b as i8);
        let name_bytes = &d[60..84];
        let end = name_bytes.iter().position(|&b| b == 0).unwrap_or(24);
        Ok(Self {
            nonce: u32::from_le_bytes([d[4], d[5], d[6], d[7]]),
            seq: d[8],
            firmware: [d[9], d[10], d[11]],
            generation: d[12],
            mode_index: d[13],
            mode: Mode::from_index(d[13]),
            flags: u32::from_le_bytes([d[14], d[15], d[16], d[17]]),
            lock_target_pct: d[18],
            lock_actual_pct: opt8(d[19]),
            engagement_raw: d[20],
            haldex_state: d[21],
            speed_kmh: opt16(u16le(22)),
            rpm: opt16(u16le(24)),
            boost_mbar: opt16(u16le(26)),
            throttle_pct: opt8(d[28]),
            disable_throttle_pct: d[29],
            disengage_under_kmh: u16le(30),
            disengage_above_kmh: u16le(32),
            steering_abs_deg: opt16(u16le(34)),
            slip_pct: [slip(d[36]), slip(d[37]), slip(d[38]), slip(d[39])],
            learn_step: d[40],
            long_phase: d[41],
            long_sweep: d[42],
            long_total: d[43],
            clutch_temp_c: temp(44),
            oil_temp_c: temp(46),
            module_temp_c: temp(48),
            supply_v: opt16(u16le(50)).map(|mv| mv as f32 / 1000.0),
            ack_src: [d[52], d[53]],
            ack_seq: d[54],
            ack_result: d[55],
            ack_result_name: ohx_result_name(d[55]),
            channel: d[56],
            name: String::from_utf8_lossy(&name_bytes[..end]).into_owned(),
        })
    }

    /// Names of the set flags.
    pub fn flag_names(&self) -> Vec<&'static str> {
        OHX_FLAGS
            .iter()
            .enumerate()
            .filter(|(i, _)| self.flags & (1 << i) != 0)
            .map(|(_, n)| *n)
            .collect()
    }

    /// Encode back to an 84-byte packet (simulator and tests). Spare bytes
    /// are zero; temperatures and voltage are rounded to the wire units.
    pub fn encode(&self) -> Vec<u8> {
        let mut d = vec![0u8; OHX_STATUS_LEN];
        d[..2].copy_from_slice(&OHX_MAGIC);
        d[2] = OHX_T_STATUS;
        d[3] = OHX_PROTO;
        d[4..8].copy_from_slice(&self.nonce.to_le_bytes());
        d[8] = self.seq;
        d[9..12].copy_from_slice(&self.firmware);
        d[12] = self.generation;
        d[13] = self.mode_index;
        d[14..18].copy_from_slice(&self.flags.to_le_bytes());
        d[18] = self.lock_target_pct;
        d[19] = self.lock_actual_pct.unwrap_or(0xFF);
        d[20] = self.engagement_raw;
        d[21] = self.haldex_state;
        let put16 = |d: &mut [u8], i: usize, v: u16| d[i..i + 2].copy_from_slice(&v.to_le_bytes());
        put16(&mut d, 22, self.speed_kmh.unwrap_or(0xFFFF));
        put16(&mut d, 24, self.rpm.unwrap_or(0xFFFF));
        put16(&mut d, 26, self.boost_mbar.unwrap_or(0xFFFF));
        d[28] = self.throttle_pct.unwrap_or(0xFF);
        d[29] = self.disable_throttle_pct;
        put16(&mut d, 30, self.disengage_under_kmh);
        put16(&mut d, 32, self.disengage_above_kmh);
        put16(&mut d, 34, self.steering_abs_deg.unwrap_or(0xFFFF));
        for (i, s) in self.slip_pct.iter().enumerate() {
            d[36 + i] = s.map(|v| v as u8).unwrap_or(0x80);
        }
        d[40] = self.learn_step;
        d[41] = self.long_phase;
        d[42] = self.long_sweep;
        d[43] = self.long_total;
        let t = |v: Option<f32>| v.map(|c| (c * 10.0).round() as i16).unwrap_or(i16::MIN) as u16;
        put16(&mut d, 44, t(self.clutch_temp_c));
        put16(&mut d, 46, t(self.oil_temp_c));
        put16(&mut d, 48, t(self.module_temp_c));
        put16(
            &mut d,
            50,
            self.supply_v
                .map(|v| (v * 1000.0).round() as u16)
                .unwrap_or(0xFFFF),
        );
        d[52..54].copy_from_slice(&self.ack_src);
        d[54] = self.ack_seq;
        d[55] = self.ack_result;
        d[56] = self.channel;
        let n = self.name.as_bytes();
        let k = n.len().min(23);
        d[60..60 + k].copy_from_slice(&n[..k]);
        d
    }
}

/// Who sent a CANN packet.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CannSender {
    OpenHaldex,
    Adc2Can,
    Other(u8),
}

/// One CAN frame relayed in a CANN packet.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RelayedFrame {
    pub id: u32,
    pub extended: bool,
    pub data: Vec<u8>,
}

/// A decoded CANN v1 packet: the car's CAN frames relayed over ESP-NOW.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CannPacket {
    pub sender: CannSender,
    /// +1 per packet; a gap means packets lost in the air.
    pub seq: u8,
    /// The sender's bus (0 = the car's CAN).
    pub bus: u8,
    /// Frames the sender could not relay since its previous packet.
    pub lost: u8,
    pub frames: Vec<RelayedFrame>,
}

impl CannPacket {
    /// Decode a CANN packet. Errors on a wrong magic or version, a length
    /// field above 8, or a packet that ends inside a frame; bytes after the
    /// declared `count` frames are ignored.
    pub fn decode(d: &[u8]) -> Result<Self, String> {
        if d.len() < CANN_HDR_LEN || d[..2] != CANN_MAGIC {
            return Err("not a CANN packet (magic 'CN' missing)".into());
        }
        if d[2] != CANN_PROTO {
            return Err(format!("unsupported CANN protocol version {}", d[2]));
        }
        let count = d[6] as usize;
        let mut frames = Vec::with_capacity(count);
        let mut p = CANN_HDR_LEN;
        for n in 0..count {
            let short = || format!("CANN packet ends inside frame {n}");
            let tag = u16::from_le_bytes([
                *d.get(p).ok_or_else(short)?,
                *d.get(p + 1).ok_or_else(short)?,
            ]);
            p += 2;
            let len = ((tag >> 11) & 0x0F) as usize;
            if len > 8 {
                return Err(format!("CANN frame {n}: length {len} > 8"));
            }
            let extended = tag & 0x8000 != 0;
            let id = if extended {
                let b = d.get(p..p + 4).ok_or_else(short)?;
                p += 4;
                u32::from_le_bytes([b[0], b[1], b[2], b[3]]) & 0x1FFF_FFFF
            } else {
                (tag & 0x07FF) as u32
            };
            let data = d.get(p..p + len).ok_or_else(short)?.to_vec();
            p += len;
            frames.push(RelayedFrame { id, extended, data });
        }
        Ok(Self {
            sender: match d[3] {
                1 => CannSender::OpenHaldex,
                2 => CannSender::Adc2Can,
                v => CannSender::Other(v),
            },
            seq: d[4],
            bus: d[5],
            lost: d[7],
            frames,
        })
    }

    /// Encode (simulator and tests).
    pub fn encode(&self) -> Vec<u8> {
        let kind = match self.sender {
            CannSender::OpenHaldex => 1,
            CannSender::Adc2Can => 2,
            CannSender::Other(v) => v,
        };
        let mut d = vec![
            CANN_MAGIC[0],
            CANN_MAGIC[1],
            CANN_PROTO,
            kind,
            self.seq,
            self.bus,
            self.frames.len() as u8,
            self.lost,
        ];
        for f in &self.frames {
            let len = (f.data.len().min(8) as u16) << 11;
            if f.extended {
                d.extend_from_slice(&(0x8000 | len).to_le_bytes());
                d.extend_from_slice(&f.id.to_le_bytes());
            } else {
                d.extend_from_slice(&(len | (f.id as u16 & 0x07FF)).to_le_bytes());
            }
            d.extend_from_slice(&f.data[..f.data.len().min(8)]);
        }
        d
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> OhxStatus {
        OhxStatus {
            nonce: 0xDEAD_BEEF,
            seq: 42,
            firmware: [11, 0, 12],
            generation: 4,
            mode_index: 3,
            mode: Some(Mode::Split6040),
            flags: 0b110 | (1 << 11) | (1 << 23),
            lock_target_pct: 40,
            lock_actual_pct: None,
            engagement_raw: 0xA8,
            haldex_state: 0x00,
            speed_kmh: Some(87),
            rpm: Some(2400),
            boost_mbar: None,
            throttle_pct: Some(35),
            disable_throttle_pct: 5,
            disengage_under_kmh: 0,
            disengage_above_kmh: 180,
            steering_abs_deg: Some(12),
            slip_pct: [Some(1), Some(-2), None, None],
            learn_step: 0,
            long_phase: 0,
            long_sweep: 0,
            long_total: 0,
            clutch_temp_c: Some(45.5),
            oil_temp_c: Some(-3.2),
            module_temp_c: None,
            supply_v: Some(13.85),
            ack_src: [0x12, 0x34],
            ack_seq: 7,
            ack_result: 1,
            ack_result_name: "ok",
            channel: 1,
            name: "OpenHaldex-TEST".into(),
        }
    }

    #[test]
    fn ohx_status_layout_and_round_trip() {
        let s = sample();
        let d = s.encode();
        assert_eq!(d.len(), OHX_STATUS_LEN);
        // Spot-check offsets against the packed struct in ohx_proto.h.
        assert_eq!(&d[..4], b"OH\x01\x01");
        assert_eq!(d[13], 3); // mode
        assert_eq!(d[18], 40); // lockTarget
        assert_eq!(d[19], 0xFF); // lockActual unknown
        assert_eq!(u16::from_le_bytes([d[22], d[23]]), 87); // speed
        assert_eq!(d[38], 0x80); // slip RL none
        assert_eq!(u16::from_le_bytes([d[50], d[51]]), 13850); // supplyMv
        assert_eq!(d[56], 1); // channel
        assert_eq!(&d[60..75], b"OpenHaldex-TEST");
        let back = OhxStatus::decode(&d).unwrap();
        assert_eq!(back, s);
        assert_eq!(
            back.flag_names(),
            vec![
                "chassis-can-alive",
                "haldex-can-alive",
                "brake",
                "live-diagnostics"
            ]
        );
        // Appended future fields are ignored.
        let mut longer = d.clone();
        longer.extend_from_slice(&[9, 9, 9]);
        assert_eq!(OhxStatus::decode(&longer).unwrap(), s);
    }

    #[test]
    fn ohx_rejects_what_it_should() {
        let d = sample().encode();
        assert!(OhxStatus::decode(&d[..83]).is_err());
        let mut cmd = d.clone();
        cmd[2] = OHX_T_COMMAND;
        assert!(OhxStatus::decode(&cmd).unwrap_err().contains("command"));
        let mut v2 = d.clone();
        v2[3] = 2;
        assert!(OhxStatus::decode(&v2).is_err());
        assert!(OhxStatus::decode(b"XX\x01\x01").is_err());
        assert_eq!(ohx_result_name(3), "bad-signature");
        assert_eq!(ohx_result_name(200), "unknown");
    }

    #[test]
    fn cann_round_trip_and_errors() {
        let p = CannPacket {
            sender: CannSender::OpenHaldex,
            seq: 5,
            bus: 0,
            lost: 2,
            frames: vec![
                RelayedFrame {
                    id: 0x2C0,
                    extended: false,
                    data: vec![0x00, 0xA8, 0, 0, 0x50, 0, 0, 0x10],
                },
                RelayedFrame {
                    id: 0x18DA_F110,
                    extended: true,
                    data: vec![1, 2, 3],
                },
                RelayedFrame {
                    id: 0x7FF,
                    extended: false,
                    data: vec![],
                },
            ],
        };
        let d = p.encode();
        // 8-byte 11-bit frame = 10 bytes on the wire (cannow_proto.h).
        assert_eq!(&d[8..10], &(0x2C0u16 | (8 << 11)).to_le_bytes());
        assert_eq!(d.len(), 8 + 10 + (2 + 4 + 3) + 2);
        assert_eq!(CannPacket::decode(&d).unwrap(), p);
        assert!(CannPacket::decode(&d[..d.len() - 3]).is_err());
        let mut bad = d.clone();
        bad[2] = 9;
        assert!(CannPacket::decode(&bad).is_err());
        let mut long = d.clone();
        long[9] = 0x48; // length 9 in the tag
        assert!(CannPacket::decode(&long).is_err());
    }
}
