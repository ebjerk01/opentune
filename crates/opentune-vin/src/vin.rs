//! ISO 3779 VIN decoding and validation.
//!
//! A VIN is 17 characters split into three fields:
//!
//! | Positions | Field | Meaning                                              |
//! |-----------|-------|------------------------------------------------------|
//! | 1–3       | WMI   | World Manufacturer Identifier (make + region)        |
//! | 4–9       | VDS   | Vehicle Descriptor Section (model/body/engine + chk) |
//! | 10–17     | VIS   | Vehicle Identifier Section (year, plant, serial)     |
//!
//! Position 9 is the **check digit** (mandatory for North-American VINs, used
//! by some others, and an ordinary character elsewhere). Position 10 is the
//! **model year**. The letters `I`, `O`, `Q` never appear in a valid VIN.
//!
//! [`decode_vin`] validates the shape and checks position 9 against the
//! North-American algorithm. Only a North-American VIN (first character 1–5)
//! can *fail* that check, and only there does position 7 tell which 30-year
//! cycle the model year belongs to (49 CFR 565). It then returns everything it could decode in a [`Vin`], flagging what it
//! could not. It never invents a model, body style or engine from the VDS —
//! those are manufacturer-specific and not decodable from the VIN alone.

use crate::wmi::{lookup_wmi, WmiInfo};

/// Why a string is not a decodable VIN.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VinError {
    /// Not exactly 17 characters.
    BadLength(usize),
    /// Contains a character not allowed in a VIN (`I`, `O`, `Q`, or non
    /// alphanumeric). Carries the offending character and its 1-based position.
    IllegalChar(char, usize),
}

impl std::fmt::Display for VinError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            VinError::BadLength(n) => {
                write!(f, "VIN must be 17 characters, got {n}")
            }
            VinError::IllegalChar(c, pos) => {
                write!(f, "illegal character {c:?} at position {pos} (I/O/Q and non-alphanumerics are not allowed)")
            }
        }
    }
}

impl std::error::Error for VinError {}

/// A decoded model-year character (VIN position 10).
///
/// The same letter/digit repeats on a 30-year cycle, so a single character is
/// genuinely ambiguous. We surface **both** candidate years rather than pick
/// one, unless one of them is still in the future. For North-American VINs the
/// character at position 7 disambiguates (alpha → 2010+, numeric → pre-2010);
/// elsewhere position 7 says nothing about the year.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelYear {
    /// The raw position-10 character.
    pub code: char,
    /// All plausible calendar years for this code within 1980..=2039, without
    /// years later than the next one.
    pub candidates: Vec<u16>,
    /// The year when only one candidate is left or the position-7 hint decides,
    /// otherwise `None` (ambiguous — do not guess).
    pub resolved: Option<u16>,
}

/// A fully-parsed VIN.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Vin {
    /// The normalised 17-character VIN (upper-cased).
    pub vin: String,
    /// Positions 1–3.
    pub wmi: String,
    /// Positions 4–9 (includes the check digit at position 9).
    pub vds: String,
    /// Positions 10–17.
    pub vis: String,
    /// Manufacturer/country resolved from the WMI.
    pub wmi_info: WmiInfo,
    /// Position 9 as written.
    pub check_digit: char,
    /// `Some(true/false)` if the North-American check digit was verifiable,
    /// `None` if this VIN does not use a verifiable check digit: outside North
    /// America position 9 is an ordinary character, so a mismatch means nothing.
    pub check_digit_valid: Option<bool>,
    /// Decoded position-10 model year.
    pub model_year: ModelYear,
    /// Position 11: assembly plant code (manufacturer-specific, not decoded).
    pub plant_code: char,
    /// Positions 12–17: production serial number.
    pub serial: String,
    /// Positions 4–8: the descriptor part of the VDS (body/engine/model), which
    /// is manufacturer-specific and intentionally **not** interpreted here.
    pub vds_descriptor: String,
    /// Human-readable notes about anything uncertain or un-decodable.
    pub flags: Vec<String>,
}

/// Transliteration value of a VIN character for the check-digit calculation
/// (ISO 3779 / 49 CFR 565). Digits map to themselves; letters map per the
/// standard table (I/O/Q are excluded upstream).
fn translit(c: char) -> Option<u32> {
    match c {
        '0'..='9' => Some(c as u32 - '0' as u32),
        'A' | 'J' => Some(1),
        'B' | 'K' | 'S' => Some(2),
        'C' | 'L' | 'T' => Some(3),
        'D' | 'M' | 'U' => Some(4),
        'E' | 'N' | 'V' => Some(5),
        'F' | 'W' => Some(6),
        'G' | 'P' | 'X' => Some(7),
        'H' | 'Y' => Some(8),
        'R' | 'Z' => Some(9),
        _ => None,
    }
}

/// Positional weights for the check-digit sum (position 9 itself has weight 0).
const WEIGHTS: [u32; 17] = [8, 7, 6, 5, 4, 3, 2, 10, 0, 9, 8, 7, 6, 5, 4, 3, 2];

/// Model-year code → the year within a given 30-year window base.
/// The code sequence skips I, O, Q, U, Z and 0; it covers 1980..2009 then
/// repeats from 2010. See [`ModelYear`].
fn year_codes() -> &'static [(char, u16)] {
    // Base window 1980..=2009; add 30 for the next cycle.
    &[
        ('A', 1980),
        ('B', 1981),
        ('C', 1982),
        ('D', 1983),
        ('E', 1984),
        ('F', 1985),
        ('G', 1986),
        ('H', 1987),
        ('J', 1988),
        ('K', 1989),
        ('L', 1990),
        ('M', 1991),
        ('N', 1992),
        ('P', 1993),
        ('R', 1994),
        ('S', 1995),
        ('T', 1996),
        ('V', 1997),
        ('W', 1998),
        ('X', 1999),
        ('Y', 2000),
        ('1', 2001),
        ('2', 2002),
        ('3', 2003),
        ('4', 2004),
        ('5', 2005),
        ('6', 2006),
        ('7', 2007),
        ('8', 2008),
        ('9', 2009),
    ]
}

/// Decode the model-year character. `pos7_is_alpha` is the North-American
/// disambiguation hint: for the 2010+ cycle, position 7 is a letter; for the
/// pre-2010 cycle it is a digit. Pass `None` when the hint is unavailable.
/// Candidates after `latest` (next year's models) are left out.
fn decode_model_year(code: char, pos7_is_alpha: Option<bool>, latest: u16) -> ModelYear {
    let base = year_codes()
        .iter()
        .find(|(c, _)| *c == code)
        .map(|(_, y)| *y);
    let mut candidates = Vec::new();
    if let Some(y0) = base {
        candidates.push(y0);
        candidates.push(y0 + 30); // next 30-year cycle
        candidates.retain(|y| *y <= latest);
    }
    let resolved = match (candidates.as_slice(), pos7_is_alpha) {
        ([only], _) => Some(*only),
        ([_, later], Some(true)) => Some(*later),
        ([earlier, _], Some(false)) => Some(*earlier),
        _ => None,
    };
    ModelYear {
        code,
        candidates,
        resolved,
    }
}

/// The latest model year a car can have today: next year. A clock that is
/// clearly wrong does not rule out years that already exist.
fn latest_model_year() -> u16 {
    const YEAR: u64 = 31_556_952; // mean Gregorian year in seconds
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let year = 1970 + secs / YEAR;
    year.clamp(2026, 2100) as u16 + 1
}

/// Validate and decode a VIN. Input may be any case and may contain surrounding
/// whitespace; it is normalised first.
pub fn decode_vin(input: &str) -> Result<Vin, VinError> {
    decode_vin_at(input, latest_model_year())
}

/// [`decode_vin`] with the latest possible model year given.
fn decode_vin_at(input: &str, latest: u16) -> Result<Vin, VinError> {
    let vin: String = input.trim().to_ascii_uppercase();
    let chars: Vec<char> = vin.chars().collect();
    if chars.len() != 17 {
        return Err(VinError::BadLength(chars.len()));
    }
    for (i, &c) in chars.iter().enumerate() {
        let ok = c.is_ascii_digit() || (c.is_ascii_uppercase() && !matches!(c, 'I' | 'O' | 'Q'));
        if !ok {
            return Err(VinError::IllegalChar(c, i + 1));
        }
    }

    let wmi: String = chars[0..3].iter().collect();
    let vds: String = chars[3..9].iter().collect();
    let vis: String = chars[9..17].iter().collect();
    let vds_descriptor: String = chars[3..8].iter().collect();
    let check_digit = chars[8];
    let plant_code = chars[10];
    let serial: String = chars[11..17].iter().collect();

    let mut flags: Vec<String> = Vec::new();
    // First character 1-5: North America, where 49 CFR 565 fixes positions 7,
    // 9 and 10. Everywhere else the manufacturer decides what 7 and 9 hold.
    let north_american = matches!(chars[0], '1'..='5');

    // --- check digit (position 9) ---
    // Compute the North-American check digit. A match is self-consistent on any
    // VIN; a mismatch is a failure only where the digit is mandatory.
    let mut sum = 0u32;
    let mut computable = true;
    for (i, &c) in chars.iter().enumerate() {
        match translit(c) {
            Some(v) => sum += v * WEIGHTS[i],
            None => {
                computable = false;
                break;
            }
        }
    }
    let check_digit_valid = if computable {
        let rem = sum % 11;
        let expected = if rem == 10 {
            'X'
        } else {
            (b'0' + rem as u8) as char
        };
        if check_digit == expected {
            Some(true)
        } else if north_american {
            flags.push(format!(
                "check digit mismatch: position 9 is '{check_digit}', North-American algorithm expects '{expected}'"
            ));
            Some(false)
        } else {
            flags.push(
                "position 9 is not a check digit here (only mandatory in North America)"
                    .to_string(),
            );
            None
        }
    } else {
        None
    };

    // --- model year (position 10), with the position-7 hint where it exists ---
    let pos7_is_alpha = north_american.then(|| chars[6].is_ascii_alphabetic());
    let model_year = decode_model_year(chars[9], pos7_is_alpha, latest);
    if model_year.candidates.is_empty() {
        flags.push(format!(
            "model-year character '{}' (position 10) is not a recognised year code",
            chars[9]
        ));
    } else if model_year.resolved.is_none() {
        flags.push(format!(
            "model year ambiguous: '{}' could be {:?} (30-year VIN cycle)",
            chars[9], model_year.candidates
        ));
    }

    let wmi_info = lookup_wmi(&wmi);
    if wmi_info.manufacturer.is_none() {
        flags.push(format!("WMI '{wmi}' not in manufacturer table"));
    }
    if wmi_info.country.is_none() {
        flags.push(format!("country not derivable from WMI '{wmi}'"));
    }

    Ok(Vin {
        vin,
        wmi,
        vds,
        vis,
        wmi_info,
        check_digit,
        check_digit_valid,
        model_year,
        plant_code,
        serial,
        vds_descriptor,
        flags,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_bad_length() {
        assert_eq!(decode_vin("WVWZZZ").unwrap_err(), VinError::BadLength(6));
    }

    #[test]
    fn rejects_illegal_char() {
        // 'O' at position 4.
        let e = decode_vin("WVWOZZZ1J2345678X").unwrap_err();
        assert_eq!(e, VinError::IllegalChar('O', 4));
    }

    #[test]
    fn na_check_digit_valid() {
        // Canonical NHTSA worked example: 1M8GDM9AXKP042788, check digit 'X'.
        let v = decode_vin("1M8GDM9AXKP042788").unwrap();
        assert_eq!(v.check_digit, 'X');
        assert_eq!(v.check_digit_valid, Some(true));
    }

    #[test]
    fn na_check_digit_invalid_when_corrupted() {
        // Flip a character so the check digit no longer matches.
        let v = decode_vin("1M8GDM9AXKP042789").unwrap();
        assert_eq!(v.check_digit_valid, Some(false));
    }

    #[test]
    fn real_vw_vin_fields() {
        // A real-form VW Golf VIN (check digit position is a filler letter on
        // many EU VINs; here position 9 'Z' → no verifiable check digit).
        let v = decode_vin("WVWZZZ1KZ8W123456").unwrap();
        assert_eq!(v.wmi, "WVW");
        assert_eq!(v.wmi_info.manufacturer, Some("Volkswagen (passenger)"));
        assert_eq!(v.wmi_info.country, Some("Germany"));
        assert_eq!(v.vds, "ZZZ1KZ");
        assert_eq!(v.vis, "8W123456");
        assert_eq!(v.plant_code, 'W');
        assert_eq!(v.serial, "123456");
        assert_eq!(v.check_digit_valid, None);
        // Model year code '8' → 2008: 2038 is still to come.
        assert!(v.model_year.candidates.contains(&2008));
        assert_eq!(v.model_year.resolved, Some(2008));
    }

    #[test]
    fn mercedes_vin_wmi() {
        // Mercedes-Benz WDD (passenger). Synthetic but well-formed VIN.
        let v = decode_vin("WDD2040081A123456").unwrap();
        assert_eq!(v.wmi_info.manufacturer, Some("Mercedes-Benz (passenger)"));
        assert_eq!(v.wmi_info.country, Some("Germany"));
    }

    #[test]
    fn bmw_vin_wmi() {
        let v = decode_vin("WBAVA71050VT12345").unwrap();
        assert_eq!(v.wmi_info.manufacturer, Some("BMW (passenger)"));
    }

    #[test]
    fn model_year_ambiguous_without_hint_is_flagged() {
        // Force the pos-7 hint to numeric vs alpha via the helper directly.
        let my = decode_model_year('L', None, 2027);
        assert_eq!(my.candidates, vec![1990, 2020]);
        assert_eq!(my.resolved, None);
        let my2 = decode_model_year('L', Some(true), 2027);
        assert_eq!(my2.resolved, Some(2020));
        let my3 = decode_model_year('L', Some(false), 2027);
        assert_eq!(my3.resolved, Some(1990));
    }

    /// Positions 7 and 9 follow the North-American rules only on VINs from
    /// there. All numbers here are made up.
    #[test]
    fn north_american_rules_do_not_apply_elsewhere() {
        // Position 7 is the model type on a VW ("3C"): a digit there does not
        // make a 'B' car a 1981 one, and a digit in position 9 is no failure.
        let v = decode_vin_at("WVWZZZ3C1BE000001", 2027).unwrap();
        assert_eq!(v.model_year.candidates, [1981, 2011]);
        assert_eq!(v.model_year.resolved, None);
        assert_eq!(v.check_digit_valid, None);
        assert!(!v.flags.iter().any(|f| f.contains("mismatch")));
        // A letter there does not make it a 2011 one either.
        let v = decode_vin_at("WVWZZZAC1BE000001", 2027).unwrap();
        assert_eq!(v.model_year.resolved, None);
        // Only one of the two years has happened: no ambiguity.
        let v = decode_vin_at("WVWZZZ3C1WE000001", 2027).unwrap();
        assert_eq!(v.model_year.candidates, [1998]);
        assert_eq!(v.model_year.resolved, Some(1998));
        assert_eq!(
            decode_vin_at("WVWZZZ3C1WE000001", 2028)
                .unwrap()
                .model_year
                .resolved,
            None
        );
        // The same descriptor on a North-American VIN: both rules apply, and a
        // letter in position 9 is as wrong as a wrong digit.
        let v = decode_vin_at("3VWZZZ3C1BE000001", 2027).unwrap();
        assert_eq!(v.model_year.resolved, Some(1981));
        assert_eq!(v.check_digit_valid, Some(false));
        let v = decode_vin_at("3VWZZZACZBE000001", 2027).unwrap();
        assert_eq!(v.model_year.resolved, Some(2011));
        assert_eq!(v.check_digit_valid, Some(false));
    }

    #[test]
    fn year_code_zero_is_unknown() {
        let my = decode_model_year('0', None, 2027);
        assert!(my.candidates.is_empty());
        assert_eq!(my.resolved, None);
    }
}
