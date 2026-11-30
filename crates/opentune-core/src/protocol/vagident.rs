//! Generic VAG `readEcuIdentification 0x1A 0x9B` long-identification record.
//!
//! Many VAG control units (engine / DSG / Haldex / …) answer the KWP2000
//! `readEcuIdentification` service with option `0x9B` by returning a long
//! identification record `5A 9B …`. This module parses the **generic VAG-9B
//! layout** of that record into structured identity fields, best-effort, so
//! the different VAG KWP modules can share one parser instead of each
//! re-slicing the bytes.
//!
//! ## Layout (offsets 0-based, **after the `5A` service byte**)
//!
//! | offset    | field                                      |
//! |-----------|--------------------------------------------|
//! | `0`       | `0x9B` (the echoed identification option)  |
//! | `1..=12`  | part number, 12 ASCII chars                |
//! | `13..=16` | software version, 4 ASCII chars            |
//! | `17`      | `0x03` marker                              |
//! | `18..=20` | coding, 3 bytes                            |
//! | `21..=26` | workshop / importer-equipment, 6 bytes     |
//! | `27..`    | component / description text, ASCII         |
//!
//! [`parse_vag_9b`] takes the record **after the echoed `9B` option** (i.e.
//! after `5A 9B`), as [`Kwp2000Client::read_ecu_id`] returns it with the
//! service id stripped and the caller having dropped the echoed option; its
//! offsets are therefore the table's minus one.
//!
//! [`Kwp2000Client::read_ecu_id`]: crate::protocol::kwp2000::Kwp2000Client::read_ecu_id
//!
//! ## Sources (both license-compatible with GPL-3.0)
//!
//! * `jazdw/vag-blocks` (GPL-3.0-or-later), `kwp2000.cpp` `longIdHandler`
//!   (~L595-659) <https://github.com/jazdw/vag-blocks/blob/master/kwp2000.cpp>
//! * `gmenounos/kw1281test` (MIT), `Tester.Kwp2000Diag.cs`
//!   `FormatKwp2000Identity` <https://github.com/gmenounos/kw1281test>
//!
//! ## Honesty
//!
//! This is the **generic VAG-9B layout**, parsed best-effort. Its exact
//! applicability to a real `0AY`/`0BR` Haldex **Gen4** reply is **unverified**:
//! no public Gen4 raw `1A 9B` trace exists, so the marker/coding/workshop split
//! is **not** a hardware-confirmed Gen4 mapping. A parsed record is not Gen4
//! validation; the part number and software/component text are the fields a
//! Gen4 reply is most likely to carry in these positions.

/// Structured generic VAG `9B` identification record. ASCII fields are
/// trimmed of surrounding whitespace; `coding` / `workshop` are the raw bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VagIdentity {
    /// Part number, 12 ASCII chars trimmed (e.g. `0AY907554C`).
    pub part_number: String,
    /// Software version, 4 ASCII chars trimmed (e.g. `0041`).
    pub sw_version: String,
    /// Coding, 3 bytes (the bytes after the `0x03` marker).
    pub coding: Vec<u8>,
    /// Workshop / importer-equipment data, 6 bytes.
    pub workshop: Vec<u8>,
    /// Component / description text, ASCII trimmed (e.g. `Haldex 4Motion`).
    pub component: String,
}

/// Minimum record length (after the echoed `9B`): part number (12) + software
/// version (4) + `0x03` marker (1) + coding (3) + workshop (6) = 26 bytes. The
/// component text that follows may be empty.
pub const MIN_LEN: usize = 26;

/// Parse the generic VAG `9B` record — the bytes **after** the echoed `9B`
/// option (i.e. after `5A 9B`). Returns `None` for a record too short to hold
/// the fixed structure, so a truncated or garbage reply yields `None` rather
/// than panicking or inventing fields.
///
/// The `0x03` marker at offset `16` is documented but not required here: the
/// record is decoded best-effort (see the module honesty note), so a reply
/// that reaches the fixed length is parsed even if its marker differs.
pub fn parse_vag_9b(rec: &[u8]) -> Option<VagIdentity> {
    if rec.len() < MIN_LEN {
        return None;
    }
    Some(VagIdentity {
        part_number: ascii(&rec[0..12]),
        sw_version: ascii(&rec[12..16]),
        // rec[16] is the 0x03 marker.
        coding: rec[17..20].to_vec(),
        workshop: rec[20..26].to_vec(),
        component: ascii(&rec[26..]),
    })
}

/// Printable ASCII, other bytes blanked, trimmed.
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

#[cfg(test)]
mod tests {
    use super::*;

    /// A fabricated (not hardware-captured) `5A 9B` record parses into every
    /// field. Part `0AY 907 554 C`, SW `0041`, a coding/workshop block and a
    /// component string.
    #[test]
    fn parses_synthetic_full_record() {
        let mut rec = b"0AY907554C  0041".to_vec(); // part (12) + sw (4)
        rec.push(0x03); // marker
        rec.extend_from_slice(&[0x12, 0x34, 0x56]); // coding (3)
        rec.extend_from_slice(&[0x00, 0x19, 0x07, 0x14, 0x03, 0x00]); // workshop (6)
        rec.extend_from_slice(b"Haldex 4Motion      "); // component text
        let id = parse_vag_9b(&rec).unwrap();
        assert_eq!(id.part_number, "0AY907554C");
        assert_eq!(id.sw_version, "0041");
        assert_eq!(id.coding, vec![0x12, 0x34, 0x56]);
        assert_eq!(id.workshop, vec![0x00, 0x19, 0x07, 0x14, 0x03, 0x00]);
        assert_eq!(id.component, "Haldex 4Motion");
    }

    /// The component text is optional: a record that ends at the workshop
    /// block still parses, with an empty component.
    #[test]
    fn empty_component_is_allowed() {
        let mut rec = b"0AY907554C  0041".to_vec();
        rec.push(0x03);
        rec.extend_from_slice(&[0, 0, 0]);
        rec.extend_from_slice(&[0, 0, 0, 0, 0, 0]);
        assert_eq!(rec.len(), MIN_LEN);
        let id = parse_vag_9b(&rec).unwrap();
        assert_eq!(id.part_number, "0AY907554C");
        assert!(id.component.is_empty());
    }

    /// A short / truncated record returns `None` cleanly (no panic).
    #[test]
    fn truncated_record_is_none() {
        assert!(parse_vag_9b(b"").is_none());
        assert!(parse_vag_9b(b"0AY90").is_none());
        // Part number and software present but the coding/workshop block is
        // cut off (25 bytes < MIN_LEN): still refused rather than half-parsed.
        let mut rec = b"0AY907554C  0041".to_vec();
        rec.push(0x03);
        rec.extend_from_slice(&[0x12, 0x34, 0x56]); // coding only, no workshop
        rec.extend_from_slice(&[0, 0, 0, 0, 0]); // 5, one short of 6
        assert_eq!(rec.len(), MIN_LEN - 1);
        assert!(parse_vag_9b(&rec).is_none());
    }
}
