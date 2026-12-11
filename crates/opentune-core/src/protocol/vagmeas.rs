//! VAG **measuring-block** cells: the records a VAG module returns for KWP2000
//! `readDataByLocalIdentifier` (`0x21 <group>`, see
//! [`Kwp2000Client::read_local_id`](crate::protocol::kwp2000::Kwp2000Client::read_local_id))
//! are a run of 3-byte cells `(formula, a, b)`, typically four per group.
//! The formula byte selects how `a` and `b` scale to a physical value.
//!
//! This is the one shared formula table (used by `opentune-drivetrain` and
//! `opentune-drivetrain`). It holds only formulas with a public, cross-checked source:
//! the six below come from Forbes-Automotive/OpenHaldex-C6 (MIT) — README
//! "Live Diagnostics" and `src/OpenHaldexC6_UDS.cpp` — which state they were
//! checked against a scan tool on a Haldex Gen4 unit, and OpenTune's Haldex
//! tests check them against that project's public real-unit capture.
//! **Community confidence.** Any other formula byte is reported raw, never
//! guessed. The formula byte is a VAG-wide convention, but a formula is only
//! confirmed for a module once a capture from that module agrees.
//!
//! The ten formula bytes `0x01, 0x07, 0x12, 0x15, 0x16, 0x17, 0x22, 0x23,
//! 0x31, 0x37` are ported from two GPL-licensed KWP/KW1281 decoders and added
//! only where **both** tables agree on the expression and unit:
//!
//! * `jazdw/vag-blocks` (GPL-3.0-or-later), `kwp2000.cpp`,
//!   `kwp2000::decodeBlockData` — the KWP2000 `0x61` block decoder
//!   <https://github.com/jazdw/vag-blocks/blob/master/kwp2000.cpp>
//! * `domnulvlad/KLineKWP1281Lib` (GPL-3.0), `src/KLineKWP1281Lib.cpp`,
//!   `getMeasurementValue(formula, NWb, MWb)` + `src/units.h`
//!   <https://github.com/domnulvlad/KLineKWP1281Lib/blob/main/src/KLineKWP1281Lib.cpp>
//!
//! Both map the first data byte to `a`/`NWb` and the second to `b`/`MWb`, so
//! the cell order matches ours. `0x22` and `0x31` were added from these two
//! sources after an EDC16 1.9 TDI capture surfaced them: both decoders give
//! `0x22 = (b-128)*0.01*a` kW and `0x31 = a*b/40` (vag-blocks `a*b/40`,
//! KLineKWP1281Lib `a*b*0.025` — identical). For `0x31` both describe air mass
//! per stroke — vag-blocks labels it `mg/stk`, and KLineKWP1281Lib's literal
//! `[mg/h]` bracket is a copy-paste slip its own description ("Air mass per
//! stroke") contradicts, confirmed by the idle capture decoding to a sane
//! ~450 mg/stroke (nonsensical as mg/h).
//!
//! Formula bytes where the two sources genuinely disagree are left out: `0x14`
//! differs in expression (`a*b/128-1` vs `a*b/128-a`), `0x27` in divisor
//! (`/256` vs `/255`), `0x33` in unit. So are the text/binary formulas
//! (`0x08/0x10/0x11/0x25/0x36`) that are not physical scalars (reported raw).
//! `0x05` (°C) and `0x34` (Nm) appear **only** in KLineKWP1281Lib — vag-blocks's
//! decoder has no case for them — so they are not cross-confirmed and stay raw,
//! even though the EDC16 capture would decode `0x05` to a plausible intake
//! temperature; the capture's `0x34` cells also carry a fixed `a=122` giving an
//! implausible ~170 Nm at idle, a second reason to leave it raw. `0x21` uses
//! the **ratio rule** `100*b/a %` (both GPL sources agree, and a discriminating
//! real capture confirms it — see the `0x21` arm below), not the product
//! `0.01*a*b` it once carried.
//!
//! A few formula bytes carry **ASCII text** rather than a numeric scalar.
//! `0x5F` is one: its two data bytes are ASCII characters (VAG uses it for
//! text measuring blocks such as a DSG mechatronic ID in groups 80/81, e.g.
//! `TFK-030 10.10.10 05351112 8503 1693`). [`scale`] cannot return text, so a
//! text-formula cell leaves [`Cell::value`] `None` and surfaces its characters
//! in [`Cell::text`]; a caller concatenates the cells and trims the string.

/// Scale a measuring-block cell: `Some((value, unit))` for a known formula,
/// `None` (report raw) for any other.
pub fn scale(formula: u8, a: u8, b: u8) -> Option<(f64, &'static str)> {
    let (a, b) = (a as f64, b as f64);
    Some(match formula {
        // Ported from jazdw/vag-blocks + domnulvlad/KLineKWP1281Lib (both
        // GPL-3.0); added only where the two agree. See the module comment.
        0x01 => (a * b / 5.0, "rpm"),
        0x06 => (0.001 * a * b, "V"),
        0x07 => (0.01 * a * b, "km/h"),
        0x0E => (0.01 * a * (b - 100.0), "bar"),
        0x12 => (a * b / 25.0, "mbar"),
        0x15 => (a * b / 1000.0, "V"),
        0x16 => (0.001 * a * b, "ms"),
        0x17 => (a * b / 256.0, "%"),
        0x18 => (0.001 * a * b, "A"),
        0x1A => (b - a, "°C"),
        // 0x21: ratio rule `100*b/a` %, with a zero guard (`a==0` -> `100*b`).
        // Both GPL sources use the ratio, not the product `0.01*a*b`:
        // jazdw/vag-blocks (GPL-3.0) and domnulvlad/KLineKWP1281Lib (GPL-3.0).
        // A discriminating real capture confirms it: Blafusel, ECU
        // 030-906-032E, a=133 b=133 reads 100% (ratio), not 176.9% (product).
        // https://www.blafusel.de/obd/obd2_kw1281.html
        0x21 => (if a == 0.0 { 100.0 * b } else { 100.0 * b / a }, "%"),
        // 0x22: idle/segment correction, `(b-128)*0.01*a` kW. Both GPL sources
        // agree exactly on expression and unit (jazdw/vag-blocks and
        // domnulvlad/KLineKWP1281Lib). EDC16 capture (groups 1/4) reads a few
        // kW, a plausible idle-correction magnitude.
        0x22 => ((b - 128.0) * 0.01 * a, "kW"),
        0x23 => (a * b / 100.0, "L/h"),
        // 0x31: air mass per stroke, `a*b/40`. Both GPL sources use the same
        // expression (vag-blocks `a*b/40`, KLineKWP1281Lib `a*b*0.025`); unit
        // mg/stroke (vag-blocks `mg/stk`; KLineKWP1281Lib's `[mg/h]` is a
        // mislabel — see the module comment). EDC16 idle capture: a=200, b=90
        // -> 450 mg/stroke, sane for a 1.9 TDI at idle.
        0x31 => (a * b / 40.0, "mg/stroke"),
        0x37 => (a * b / 200.0, "s"),
        0x5E => (0.1 * a * (b - 128.0), "Nm"),
        _ => return None,
    })
}

/// Formula bytes [`scale`] knows.
pub const KNOWN_FORMULAS: [u8; 16] = [
    0x01, 0x06, 0x07, 0x0E, 0x12, 0x15, 0x16, 0x17, 0x18, 0x1A, 0x21, 0x22, 0x23, 0x31, 0x37, 0x5E,
];

/// One decoded measuring-block cell.
#[derive(Debug, Clone, PartialEq)]
pub struct Cell {
    pub formula: u8,
    pub a: u8,
    pub b: u8,
    /// Scaled value, `None` for a formula not in the table.
    pub value: Option<f64>,
    /// Unit of `value` (empty when raw).
    pub unit: &'static str,
    /// Decoded ASCII text for a text formula (e.g. `0x5F`), else `None`. Text
    /// formulas carry characters rather than a numeric scalar, so `value`
    /// stays `None` and the characters surface here (see [`text`]).
    pub text: Option<String>,
}

/// Formula bytes whose cell carries ASCII **text** rather than a numeric
/// scalar. `0x5F`: the two data bytes `a` and `b` are ASCII characters, used
/// by VAG text measuring blocks such as a DSG mechatronic ID in groups 80/81
/// (e.g. `TFK-030 10.10.10 05351112 8503 1693`, two characters per cell).
pub const TEXT_FORMULAS: [u8; 1] = [0x5F];

/// Decode a text-formula cell to its characters, or `None` for a formula that
/// is not a text formula ([`scale`] handles the numeric ones; a byte is in at
/// most one of the two). For `0x5F` the two data bytes are ASCII; a
/// non-printable byte becomes a space so a caller can concatenate the cells
/// and trim the assembled string.
pub fn text(formula: u8, a: u8, b: u8) -> Option<String> {
    match formula {
        0x5F => Some([ascii_char(a), ascii_char(b)].into_iter().collect()),
        _ => None,
    }
}

/// A printable ASCII byte as a `char`, else a space.
fn ascii_char(c: u8) -> char {
    if (0x20..0x7F).contains(&c) {
        c as char
    } else {
        ' '
    }
}

/// Split a measuring-block record (after the echoed group) into cells. A
/// trailing partial cell is ignored; callers keep the raw record.
pub fn cells(rec: &[u8]) -> Vec<Cell> {
    rec.chunks_exact(3)
        .map(|c| {
            let s = scale(c[0], c[1], c[2]);
            Cell {
                formula: c[0],
                a: c[1],
                b: c[2],
                value: s.map(|(v, _)| v),
                unit: s.map(|(_, u)| u).unwrap_or(""),
                text: text(c[0], c[1], c[2]),
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn documented_examples() {
        assert_eq!(scale(0x1A, 0, 24), Some((24.0, "°C")));
        let (v, u) = scale(0x18, 10, 191).unwrap();
        assert!((v - 1.910).abs() < 1e-9 && u == "A");
        let (v, _) = scale(0x5E, 160, 255).unwrap();
        assert!((v - 2032.0).abs() < 1e-9);
        // One worked example per GPL-ported byte (both sources agree).
        assert_eq!(scale(0x01, 100, 10), Some((200.0, "rpm"))); // a*b/5
        assert_eq!(scale(0x07, 100, 100), Some((100.0, "km/h"))); // 0.01*a*b
        assert_eq!(scale(0x12, 100, 25), Some((100.0, "mbar"))); // a*b/25
        assert_eq!(scale(0x15, 100, 120), Some((12.0, "V"))); // a*b/1000
        assert_eq!(scale(0x16, 100, 50), Some((5.0, "ms"))); // 0.001*a*b
        assert_eq!(scale(0x17, 128, 128), Some((64.0, "%"))); // a*b/256
        assert_eq!(scale(0x23, 50, 20), Some((10.0, "L/h"))); // a*b/100
        assert_eq!(scale(0x37, 100, 20), Some((10.0, "s"))); // a*b/200
                                                             // EDC16 1.9 TDI capture additions (both GPL sources agree).
        assert_eq!(scale(0x22, 100, 138), Some((10.0, "kW"))); // (b-128)*0.01*a
                                                               // Air mass per stroke: the idle-capture cell a=200, b=90 -> 450.
        assert_eq!(scale(0x31, 200, 90), Some((450.0, "mg/stroke"))); // a*b/40

        // 0x21 ratio rule `100*b/a` %: the Blafusel 030-906-032E capture
        // (a=133, b=133) reads 100%, not the old product's 176.9%.
        assert_eq!(scale(0x21, 133, 133), Some((100.0, "%")));
        // Zero guard: a==0 -> 100*b (no division by zero).
        assert_eq!(scale(0x21, 0, 5), Some((500.0, "%")));
        // At a=100 the ratio equals the old product (100*b/100 == 0.01*100*b),
        // so OpenHaldex-C6's Gen4 cells stay unchanged.
        assert_eq!(scale(0x21, 100, 40), Some((40.0, "%")));
        for f in 0..=255u8 {
            assert_eq!(scale(f, 1, 2).is_some(), KNOWN_FORMULAS.contains(&f));
        }
    }

    #[test]
    fn cells_drop_partial_tail() {
        let c = cells(&[0x0E, 27, 200, 0x77, 1, 2, 0x21]);
        assert_eq!(c.len(), 2);
        assert!((c[0].value.unwrap() - 27.0).abs() < 1e-9);
        assert_eq!((c[1].value, c[1].unit), (None, ""));
        // Numeric cells carry no text.
        assert!(c[0].text.is_none() && c[1].text.is_none());
    }

    #[test]
    fn text_formula_0x5f_decodes_two_ascii_chars() {
        // 0x5F is an ASCII text formula: the two data bytes are characters.
        // scale() stays None (it is not a numeric scalar) and is not in
        // KNOWN_FORMULAS; the characters surface via `text` / Cell::text.
        assert_eq!(scale(0x5F, b'T', b'F'), None);
        assert!(!KNOWN_FORMULAS.contains(&0x5F));
        assert!(TEXT_FORMULAS.contains(&0x5F));
        assert_eq!(text(0x5F, b'T', b'F').as_deref(), Some("TF"));
        // A non-printable byte blanks to a space (callers trim the assembly).
        assert_eq!(text(0x5F, b'A', 0x00).as_deref(), Some("A "));
        assert_eq!(text(0x01, 1, 2), None);

        // Through cells(): each 0x5F cell surfaces two characters, no value.
        let c = cells(&[0x5F, b'T', b'F', 0x5F, b'K', b'-']);
        assert_eq!(c.len(), 2);
        assert_eq!(c[0].value, None);
        assert_eq!(c[0].text.as_deref(), Some("TF"));
        assert_eq!(c[1].text.as_deref(), Some("K-"));
    }
}
