//! Bosch EDC17 (Infineon TriCore) flash checksum engine — REVERSE-ENGINEERED.
//!
//! # The scheme (cracked from real full dumps)
//!
//! EDC17 is the TriCore (TC1796 / TC1797) generation. Unlike the EDC16 MPC56x
//! additive-sum-to-constant scheme, EDC17 protects each flash block with a
//! **reflected IEEE CRC-32** (the standard zlib/PNG CRC: polynomial `0xEDB88320`
//! reflected, `init = 0xFFFFFFFF`, final XOR `0xFFFFFFFF`, `refin = refout =
//! true`) that is **held equal to a fixed per-block family constant** by a
//! compensation word — exactly the EDC16 philosophy, but with a CRC instead of a
//! plain sum.
//!
//! ## Block directory
//!
//! The image carries a directory of 16-byte records, located by the SAME magic
//! pair EDC16 uses:
//!
//! ```text
//! struct DirRecord {           // little-endian (TriCore)
//!     u32 start;               // inclusive CPU address, e.g. 0x80040000
//!     u32 end;                 // inclusive CPU address, e.g. 0x8007FFFB
//!     u32 mark_cs;             // 0xFADECAFE
//!     u32 mark_cp;             // 0xCAFEAFFE
//! }
//! ```
//!
//! CPU addresses map to file offsets by stripping the segment nibble
//! (`addr & 0x00FF_FFFF`): PFLASH is mapped at `0x8000_0000` (and mirror
//! `0xA000_0000`). `end` is INCLUSIVE, so the summed range is the file bytes
//! `[start_off, end_off + 1)`.
//!
//! ## The invariant (what the ECU checks)
//!
//! For every *calibration* block the ECU verifies:
//!
//! > `crc32_iso_hdlc(image[start_off ..= end_off]) == K_block`
//!
//! where `K_block` is a constant baked into the ECU firmware (NOT stored in the
//! image — searched for, never found). The block's **last dword**
//! (`[end_off-3 ..= end_off]`, little-endian) is the compensation word: a tuning
//! tool recomputes it so the whole-block CRC lands back on `K_block`. Because
//! CRC-32 is affine, the required last dword is *uniquely determined* by the rest
//! of the block and the target `K` (a 32×32 GF(2) solve), and it reproduces the
//! real stored value exactly.
//!
//! Recovered constants (empirically, identical across every dump of a family):
//!
//! | Variant         | block (file offsets)   | K (`crc32`) | dumps |
//! |-----------------|------------------------|-------------|-------|
//! | EDC17CP14 (HK)  | `0x040000..=0x07FFFB`  | `0xA18564EC`| diesel|
//! | EDC17CP14 (HK)  | `0x080000..=0x0FEEFB`  | `0xF497D557`| diesel|
//! | EDC17C08        | `0x100000..=0x11FFFB`  | `0x3092DCA9`|       |
//! | EDC17C08        | `0x120000..=0x177DFB`  | `0xBB1BE6EF`|       |
//! | EDC17CP11       | `0x020000..=0x0FFFFB`  | `0xD53B4047`|       |
//! | EDC17CP42       | `0x300000..=0x3FEFFB`  | `0x1C67AB6A`|       |
//! | EDC17CP14/CFGB  | `0x180000..=0x19FEFF`  | `0xD7A627C3`| 9 VAG |
//! | EDC17CP14/CFGB  | `0x1A0000..=0x1FFEFF`  | `0xE89C5066`| 9 VAG |
//! | EDC17CP14/VAG   | `0x180000..=0x19FEFB`  | `0x45A9AAA1`| 7 VAG |
//! | EDC17CP14/VAG   | `0x1A0000..=0x1FFFFB`  | `0x807FD220`| 7 VAG |
//! | ME17.9          | `0x000000..=0x007EFF`  | `0x6E23044F`| 108   |
//! | ME17.9          | `0x008000..=0x012CFF`  | `0x8F90D800`| 108   |
//! | ME17.9          | `0x014000..=0x017EFB`  | `0xBD799E6A`| 108   |
//! | ME17.9          | `0x018000..=0x01FEFB`  | `0xCFE21A25`| 108   |
//! | ME17.9          | `0x01FF00..=0x01FFDF`  | `0x7C23D22A`| 108   |
//! | ME17.9          | `0x020000..=0x03FEFF`  | `0xD7A627C3`| 108   |
//! | ME17.9          | `0x040000..=0x0FFEFF`  | `0xB952067B`| 108   |
//!
//! The first six rows are Hyundai/Kia diesel CP14/C08, Land Rover CP11/CP42.
//! The VAG rows are the EA189 2.0 TDI CR CP14 (2 MiB), whose calibration lives
//! at `0x180000`/`0x1A0000`; the ME17.9 rows are the Hyundai/Kia (+Lada/UAZ)
//! gasoline ECU (1.5 MiB), whose blocks live low (`0x000000..0x0FFEFF`). The
//! shared `K` values at different offsets (e.g. `0xD7A627C3`) are simply Bosch
//! reusing the same target constant; `known_const` keys on (start, end) so they
//! never collide.
//!
//! Validation: on 15 real stock/tuned EDC17 pairs the per-block CRC is identical
//! between stock and tuned (the tune changes thousands of calibration bytes yet
//! the block CRC stays on `K`), and re-forging the last dword of the *tuned*
//! block reproduces its real stored compensation word in **26/26** changed cal
//! blocks. See `FINDINGS.md`.
//!
//! ## What is NOT solved (honest scope)
//!
//! * Small **nested "map-descriptor" sub-blocks** (e.g. CP42 `0x3005A8..`) also
//!   carry a FADECAFE record but their CRC is NOT held invariant by a last-dword
//!   comp word; they use a different (unconfirmed) rule (neither a trailing
//!   CRC-32/Bosch-CRC/word-sum of the body nor a CRC stored elsewhere in the
//!   image — checked on all 15 pairs). They are left as `Unknown` here —
//!   surfaced, never written, not even by `correct_with_reference`;
//!   [`verify_with_reference`] accepts one only when it is byte-identical to
//!   the owner's reference image.
//! * (RESOLVED) The VAG Passat CC (CFGB) CP14 constants are now pinned — see the
//!   `EDC17CP14/CFGB` rows. They were recovered from the owner's own two stock
//!   cal reads (SW 1037396433 & 1037397843: the 512 KiB cal partition re-bases
//!   onto the full-image `0x180000`/`0x1A0000` blocks and its CRCs equal
//!   `0xD7A627C3` / `0xE89C5066`) and cross-checked against 7 independent VAG
//!   EA189 stock dumps (Passat/Tiguan/Golf/Scirocco). The sibling Audi layout
//!   (`EDC17CP14/VAG`) is pinned too.
//! * EDC17 OBD flashes can be RSA-signed (boot/program area). Those signatures
//!   are a separate, out-of-scope protection; the CALIBRATION CRCs above are what
//!   tuning requires and are flashed via boot/bench mode.
//!
//! This mirrors `crate::ChecksumAlgo`; drop-in as `edc17`.

#![allow(clippy::needless_range_loop)]

use crate::{BlockStatus, ChecksumAlgo, Fix};
use opentune_core::{Error, MemoryRegion, Result};

/// Reflected IEEE CRC-32 (ISO-HDLC / zlib / PNG): poly `0xEDB88320`,
/// `init = 0xFFFF_FFFF`, final XOR `0xFFFF_FFFF`, `refin = refout = true`.
///
/// This is the exact CRC EDC17 uses over its calibration blocks.
pub fn crc32(data: &[u8]) -> u32 {
    !crc32_update(0xFFFF_FFFF, data)
}

/// Run the (non-finalised) CRC-32 register over `data`, starting from `crc`.
fn crc32_update(mut crc: u32, data: &[u8]) -> u32 {
    for &b in data {
        crc ^= b as u32;
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    crc
}

/// The directory record marker pair, in file (little-endian) byte order.
const MARK_CS: [u8; 4] = [0xFE, 0xCA, 0xDE, 0xFA]; // 0xFADECAFE LE
const MARK_CP: [u8; 4] = [0xFE, 0xAF, 0xFE, 0xCA]; // 0xCAFEAFFE LE

/// One checksum-protected block parsed from the on-image directory, as file
/// offsets. `end` is INCLUSIVE. The compensation word is the last dword
/// (`[end-3 ..= end]`, little-endian).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DirBlock {
    /// First byte of the summed block (file offset).
    pub start: u32,
    /// Last byte of the summed block (file offset, INCLUSIVE).
    pub end: u32,
}

impl DirBlock {
    /// File offset of the 4-byte little-endian compensation (checksum) word.
    pub fn store_offset(self) -> u32 {
        self.end - 3
    }
    /// Half-open summed range `[start, end+1)`.
    pub fn range(self) -> (usize, usize) {
        (self.start as usize, self.end as usize + 1)
    }
}

/// A validated per-block target constant for one EDC17 family.
#[derive(Debug, Clone, Copy)]
pub struct KnownConst {
    /// Family label (for diagnostics).
    pub variant: &'static str,
    /// Block start file offset.
    pub start: u32,
    /// Block end file offset (inclusive).
    pub end: u32,
    /// The constant `crc32(image[start..=end])` must equal.
    pub k: u32,
}

/// The empirically recovered, cross-dump-validated calibration constants.
///
/// Every entry was confirmed invariant between stock and tuned on real dumps and
/// its last-dword compensation reproduced exactly (see module docs / `FINDINGS.md`).
pub const KNOWN_CONSTS: &[KnownConst] = &[
    KnownConst {
        variant: "EDC17CP14",
        start: 0x0004_0000,
        end: 0x0007_FFFB,
        k: 0xA185_64EC,
    },
    KnownConst {
        variant: "EDC17CP14",
        start: 0x0008_0000,
        end: 0x000F_EEFB,
        k: 0xF497_D557,
    },
    KnownConst {
        variant: "EDC17C08",
        start: 0x0010_0000,
        end: 0x0011_FFFB,
        k: 0x3092_DCA9,
    },
    KnownConst {
        variant: "EDC17C08",
        start: 0x0012_0000,
        end: 0x0017_7DFB,
        k: 0xBB1B_E6EF,
    },
    KnownConst {
        variant: "EDC17CP11",
        start: 0x0002_0000,
        end: 0x000F_FFFB,
        k: 0xD53B_4047,
    },
    KnownConst {
        variant: "EDC17CP42",
        start: 0x0030_0000,
        end: 0x003F_EFFB,
        k: 0x1C67_AB6A,
    },
    // --- VAG EA189 2.0 TDI CR EDC17CP14 (2 MiB, cal at 0x180000/0x1A0000) ----
    // Two directory layouts coexist, distinguished only by the block END the
    // firmware declares (`..FEFF` vs `..FEFB`); each holds a different constant.
    // Because `known_const` keys on the exact (start, end) bounds parsed from
    // the image's own directory, both can be registered with no ambiguity: the
    // owner's image matches whichever layout its firmware actually uses.
    //
    // Layout A — the owner's Passat CC (CFGB, 03L906022CL) family. Confirmed
    // against the owner's own two stock cal reads (SW 1037396433 & 1037397843,
    // block CRCs re-based from the 512 KiB cal partition) AND 7 library VW
    // stock dumps (Passat/Tiguan/Golf/Scirocco) = 9 independent dumps agreeing.
    KnownConst {
        variant: "EDC17CP14/CFGB",
        start: 0x0018_0000,
        end: 0x0019_FEFF,
        k: 0xD7A6_27C3,
    },
    KnownConst {
        variant: "EDC17CP14/CFGB",
        start: 0x001A_0000,
        end: 0x001F_FEFF,
        k: 0xE89C_5066,
    },
    // Layout B — the sibling VAG CP14 layout (Audi A4/Q5, incl. 170 hp).
    // Invariant across 7 library stock dumps; a real A4 (SW 1037396468)
    // stock/tuned pair changes both blocks yet both CRCs stay on K.
    KnownConst {
        variant: "EDC17CP14/VAG",
        start: 0x0018_0000,
        end: 0x0019_FEFB,
        k: 0x45A9_AAA1,
    },
    KnownConst {
        variant: "EDC17CP14/VAG",
        start: 0x001A_0000,
        end: 0x001F_FFFB,
        k: 0x807F_D220,
    },
    // --- Bosch ME17.9.x gasoline (Hyundai/Kia Gamma 1.4/1.6; also Lada/UAZ/
    // Chevrolet ME17.9.7), 1.5 MiB (0x178000) TC176x. SAME FADECAFE/CRC-to-
    // constant mechanism as EDC17 diesel, but its OWN block ranges (0x000000..
    // 0x0FFEFF). All seven top-level blocks are invariant across 108 stock
    // dumps (ME17.9.1x/21 + ME17.9.7); real stock/tuned "Startpower" pairs
    // change block 0x020000 and the re-forged comp word reproduces the stored
    // value exactly. Nested map-descriptor sub-blocks are skipped as usual.
    KnownConst {
        variant: "ME17.9",
        start: 0x0000_0000,
        end: 0x0000_7EFF,
        k: 0x6E23_044F,
    },
    KnownConst {
        variant: "ME17.9",
        start: 0x0000_8000,
        end: 0x0001_2CFF,
        k: 0x8F90_D800,
    },
    KnownConst {
        variant: "ME17.9",
        start: 0x0001_4000,
        end: 0x0001_7EFB,
        k: 0xBD79_9E6A,
    },
    KnownConst {
        variant: "ME17.9",
        start: 0x0001_8000,
        end: 0x0001_FEFB,
        k: 0xCFE2_1A25,
    },
    KnownConst {
        variant: "ME17.9",
        start: 0x0001_FF00,
        end: 0x0001_FFDF,
        k: 0x7C23_D22A,
    },
    KnownConst {
        variant: "ME17.9",
        start: 0x0002_0000,
        end: 0x0003_FEFF,
        k: 0xD7A6_27C3,
    },
    KnownConst {
        variant: "ME17.9",
        start: 0x0004_0000,
        end: 0x000F_FEFF,
        k: 0xB952_067B,
    },
];

/// Look up the validated constant for a block by its file-offset bounds.
pub fn known_const(start: u32, end: u32) -> Option<&'static KnownConst> {
    KNOWN_CONSTS
        .iter()
        .find(|c| c.start == start && c.end == end)
}

/// Map a directory CPU address to a file offset (strip the segment nibble).
fn addr_to_offset(addr: u32, len: usize) -> Option<u32> {
    let off = addr & 0x00FF_FFFF;
    if (off as usize) < len {
        Some(off)
    } else {
        None
    }
}

fn read_u32_le(image: &[u8], off: usize) -> Option<u32> {
    image
        .get(off..off + 4)
        .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

/// Parse the on-image checksum directory.
///
/// Scans for the `0xFADECAFE`/`0xCAFEAFFE` marker pair; the two little-endian u32
/// words immediately before it are `{start, end}` (inclusive CPU addresses).
/// Records are mapped to file offsets, kept only when sane (`start < end`,
/// `end < len`, `end+1` dword-aligned, span ≥ 8), and de-duplicated. Returned
/// sorted by `end` ascending.
pub fn parse_directory(image: &[u8]) -> Vec<DirBlock> {
    let len = image.len();
    let mut out: Vec<DirBlock> = Vec::new();
    if len < 16 {
        return out;
    }
    let mut i = 0usize;
    while i + 8 <= len {
        if image[i..i + 4] == MARK_CS && image[i + 4..i + 8] == MARK_CP && i >= 8 {
            if let (Some(sa), Some(ea)) = (read_u32_le(image, i - 8), read_u32_le(image, i - 4)) {
                if let (Some(start), Some(end)) = (addr_to_offset(sa, len), addr_to_offset(ea, len))
                {
                    let aligned = start % 4 == 0 && (end.wrapping_add(1)) % 4 == 0;
                    let valid = start < end && (end as usize) < len && (end - start) >= 8;
                    let blk = DirBlock { start, end };
                    if aligned && valid && !out.contains(&blk) {
                        out.push(blk);
                    }
                }
            }
        }
        i += 4; // records/markers are dword-aligned
    }
    out.sort_by_key(|b| (b.end, b.start));
    out
}

/// `true` when `b` lies inside another, larger directory block — one of the
/// small nested "map-descriptor" sub-blocks (e.g. CP42 `0x3005A8..`). Their
/// CRC is NOT held on a constant by a last-dword compensation word (real tunes
/// change it), so their rule is unknown: never forged, verified only as
/// byte-identical to a reference image.
pub fn is_nested(b: DirBlock, blocks: &[DirBlock]) -> bool {
    blocks
        .iter()
        .any(|o| *o != b && o.start <= b.start && b.end <= o.end)
}

/// On what basis [`verify_with_reference`] judged a block.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RefBasis {
    /// CRC checked against a validated library constant ([`KNOWN_CONSTS`]).
    LibraryConstant,
    /// CRC checked against `K = crc32(reference block)` — the firmware
    /// constant recovered from the owner's stock dump, exactly the model
    /// [`Edc17::correct_with_reference`] corrects to. Top-level blocks only.
    ReferenceConstant,
    /// The block's bytes are byte-identical to the reference image's, so
    /// whatever its (possibly unknown) rule is, it holds exactly as it did in
    /// the reference. Used for nested sub-blocks.
    UnchangedFromReference,
    /// Nested sub-block (unknown rule) whose bytes differ from the reference,
    /// or a block the reference does not have: it CANNOT be verified.
    Unverifiable,
}

/// One block judged by [`verify_with_reference`].
#[derive(Debug, Clone)]
pub struct RefBlockStatus {
    /// The plain status (`ok` is `false` for [`RefBasis::Unverifiable`]).
    pub status: BlockStatus,
    /// How it was judged.
    pub basis: RefBasis,
}

/// Verify every directory block of `image` with the help of a known-good
/// `reference` (the owner's own untouched stock read of the same ECU).
///
/// Plain [`Edc17::verify`] can only confirm blocks with a validated library
/// constant; every other block is reported not-ok, so no real EDC17 image ever
/// attests (each carries code or nested sub-blocks without a library
/// constant). With a reference, each block is judged honestly (see
/// [`RefBasis`]):
///
/// * library constant → `crc == K`;
/// * other top-level block present in the reference → `crc == crc32(ref)`
///   (the reference-constant model `correct_with_reference` writes);
/// * nested sub-block → ok only when byte-identical to the reference,
///   otherwise [`RefBasis::Unverifiable`] (never claimed ok).
///
/// The reference must be the same size and must itself verify on every
/// library-constant block; otherwise it is rejected (it is not a valid stock
/// read of this firmware).
pub fn verify_with_reference(image: &[u8], reference: &[u8]) -> Result<Vec<RefBlockStatus>> {
    if image.len() != reference.len() {
        return Err(Error::Config(format!(
            "EDC17: reference is {} bytes but the image is {} bytes",
            reference.len(),
            image.len()
        )));
    }
    let blocks = parse_directory(image);
    if blocks.is_empty() {
        return Err(Error::Config(
            "no EDC17 checksum directory (FADECAFE/CAFEAFFE) found".into(),
        ));
    }
    let ref_blocks = parse_directory(reference);
    for b in &ref_blocks {
        if let Some(kc) = known_const(b.start, b.end) {
            let (s, e) = b.range();
            if crc32(&reference[s..e]) != kc.k {
                return Err(Error::Config(format!(
                    "EDC17: the reference image fails its own {} block @0x{:06X}; \
                     it is not a valid stock read",
                    kc.variant, b.start
                )));
            }
        }
    }
    let mut out = Vec::with_capacity(blocks.len());
    for &b in &blocks {
        let (s, e) = b.range();
        let computed = crc32(&image[s..e]);
        let region = MemoryRegion::new(b.start, b.end - b.start + 1);
        let nested = is_nested(b, &blocks);
        let in_ref = ref_blocks.contains(&b);
        let unchanged = in_ref && image[s..e] == reference[s..e];
        let (name, stored, basis, ok) = if let Some(kc) = known_const(b.start, b.end) {
            (
                format!("{}@0x{:06X}", kc.variant, b.start),
                kc.k,
                RefBasis::LibraryConstant,
                computed == kc.k,
            )
        } else if !in_ref {
            (
                format!("edc17-unknown@0x{:06X}", b.start),
                0,
                RefBasis::Unverifiable,
                false,
            )
        } else if nested {
            let k = crc32(&reference[s..e]);
            let name = format!("edc17-nested@0x{:06X}", b.start);
            if unchanged {
                (name, k, RefBasis::UnchangedFromReference, true)
            } else {
                (name, k, RefBasis::Unverifiable, false)
            }
        } else {
            let k = crc32(&reference[s..e]);
            let basis = if unchanged {
                RefBasis::UnchangedFromReference
            } else {
                RefBasis::ReferenceConstant
            };
            (
                format!("edc17@0x{:06X} (K from reference)", b.start),
                k,
                basis,
                computed == k,
            )
        };
        out.push(RefBlockStatus {
            status: BlockStatus {
                name,
                region,
                stored: stored as u64,
                computed: computed as u64,
                ok,
            },
            basis,
        });
    }
    Ok(out)
}

/// Compute the trailing 4-byte compensation word that makes
/// `crc32(block) == target`, by an affine GF(2) solve over the free last dword.
///
/// `block` is the full block bytes (length multiple of 4, ≥ 4). The last 4 bytes
/// are treated as the free variable; the returned value is what they must hold.
/// This is exact (not a search) and reproduces the ECU's real stored word.
pub fn forge_last_dword(block: &[u8], target: u32) -> [u8; 4] {
    assert!(block.len() >= 4 && block.len().is_multiple_of(4));
    let fp = block.len() - 4;
    // The CRC register after the fixed prefix is computed once; each trial
    // value of the free dword only runs the last 4 bytes from there.
    let state = crc32_update(0xFFFF_FFFF, &block[..fp]);
    let eval = |x: u32| -> u32 { !crc32_update(state, &x.to_le_bytes()) };
    let f0 = eval(0);
    // Column i = effect of flipping input bit i of the free dword.
    let mut cols = [0u32; 32];
    for (i, col) in cols.iter_mut().enumerate() {
        *col = eval(1u32 << i) ^ f0;
    }
    let tgt = target ^ f0;
    // Solve sum_{i in X} cols[i] == tgt over GF(2). Augmented matrix: 32 rows
    // (output bits), 32 variables (input bits) + rhs.
    let mut rows = [[0u8; 33]; 32];
    for (r, row) in rows.iter_mut().enumerate() {
        for (j, col) in cols.iter().enumerate() {
            row[j] = ((col >> r) & 1) as u8;
        }
        row[32] = ((tgt >> r) & 1) as u8;
    }
    let mut pivot_of = [usize::MAX; 32];
    let mut r = 0usize;
    for c in 0..32 {
        if let Some(pr) = (r..32).find(|&rr| rows[rr][c] == 1) {
            rows.swap(r, pr);
            for rr in 0..32 {
                if rr != r && rows[rr][c] == 1 {
                    for k in 0..33 {
                        rows[rr][k] ^= rows[r][k];
                    }
                }
            }
            pivot_of[c] = r;
            r += 1;
        }
    }
    let mut x = 0u32;
    for c in 0..32 {
        let p = pivot_of[c];
        if p != usize::MAX && rows[p][32] == 1 {
            x |= 1u32 << c;
        }
    }
    x.to_le_bytes()
}

/// Bosch EDC17 (TriCore) calibration checksum scheme.
pub struct Edc17;

impl Edc17 {
    /// The validated per-block constants.
    pub fn constants(&self) -> &'static [KnownConst] {
        KNOWN_CONSTS
    }
}

impl ChecksumAlgo for Edc17 {
    fn id(&self) -> &str {
        "edc17"
    }

    fn verify(&self, image: &[u8]) -> Result<Vec<BlockStatus>> {
        let blocks = parse_directory(image);
        let mut out = Vec::new();
        for b in &blocks {
            let (s, e) = b.range();
            if e > image.len() {
                continue;
            }
            let computed = crc32(&image[s..e]) as u64;
            match known_const(b.start, b.end) {
                Some(kc) => out.push(BlockStatus {
                    name: format!("{}@0x{:06X}", kc.variant, b.start),
                    region: MemoryRegion::new(b.start, b.end - b.start + 1),
                    stored: kc.k as u64,
                    computed,
                    ok: computed == kc.k as u64,
                }),
                None => out.push(BlockStatus {
                    // Block present in the directory but with no validated
                    // constant (code block / nested descriptor). Surfaced,
                    // never confirmed — we do not know its target.
                    name: format!("edc17-unknown@0x{:06X}", b.start),
                    region: MemoryRegion::new(b.start, b.end - b.start + 1),
                    stored: 0,
                    computed,
                    ok: false,
                }),
            }
        }
        if out.is_empty() {
            return Err(Error::Config(
                "no EDC17 checksum directory (FADECAFE/CAFEAFFE) found".into(),
            ));
        }
        Ok(out)
    }

    fn correct(&self, image: &mut [u8]) -> Result<Vec<Fix>> {
        let blocks = parse_directory(image);
        // We only ever write the exact, forged compensation word of a block whose
        // target constant is VALIDATED. Unknown blocks are left untouched (never
        // guessed). If not a single known block is present, we cannot validate
        // anything and refuse rather than pretend.
        if !blocks.iter().any(|b| known_const(b.start, b.end).is_some()) {
            return Err(Error::Unsupported(
                "EDC17: no block with a validated target constant in this image; \
                 refusing to guess (see FINDINGS.md)"
                    .into(),
            ));
        }
        let mut fixes = Vec::new();
        for b in &blocks {
            let Some(kc) = known_const(b.start, b.end) else {
                continue;
            };
            let (s, e) = b.range();
            if e > image.len() {
                continue;
            }
            let store = b.store_offset() as usize;
            let old = read_u32_le(image, store)
                .ok_or_else(|| Error::Config("EDC17 store offset out of range".into()))?;
            let want = forge_last_dword(&image[s..e], kc.k);
            let want_u = u32::from_le_bytes(want);
            if old != want_u {
                image[store..store + 4].copy_from_slice(&want);
                fixes.push(Fix {
                    name: format!("{}@0x{:06X}", kc.variant, b.start),
                    offset: store as u32,
                    old: old as u64,
                    new: want_u as u64,
                });
            }
        }
        Ok(fixes)
    }

    /// Correct EDC17 blocks using the owner's own stock dump to recover each
    /// block's firmware constant `K = crc32(stock_block)` (valid because the
    /// ECU wrote self-consistent checksums). The tuned image's trailing
    /// compensation word is then forged to that same `K`. Only blocks that
    /// appear with identical bounds in **both** the target and the reference
    /// directory are touched; when a validated library constant also exists for
    /// a block, the reference must agree with it or that block is skipped — so a
    /// wrong/mismatched reference can never silently corrupt the image.
    ///
    /// Nested sub-blocks ([`is_nested`]) are never written: their CRC is not
    /// held invariant (real tunes change it), so forging them to the reference
    /// CRC would write a value the ECU does not expect.
    fn correct_with_reference(&self, image: &mut [u8], reference: &[u8]) -> Result<Vec<Fix>> {
        let blocks = parse_directory(image);
        let ref_blocks = parse_directory(reference);
        if blocks.is_empty() {
            return Err(Error::Config(
                "no EDC17 checksum directory (FADECAFE/CAFEAFFE) in the target image".into(),
            ));
        }
        let shared: Vec<DirBlock> = blocks
            .iter()
            .copied()
            .filter(|b| ref_blocks.contains(b))
            .collect();
        if shared.is_empty() {
            return Err(Error::Unsupported(
                "EDC17: the reference shares no checksum block with this image \
                 (different firmware?); refusing to guess"
                    .into(),
            ));
        }
        let mut fixes = Vec::new();
        for b in shared {
            let (s, e) = b.range();
            if e > image.len() || e > reference.len() {
                continue;
            }
            if known_const(b.start, b.end).is_none() && is_nested(b, &blocks) {
                continue;
            }
            // K recovered from the owner's valid stock dump = the firmware's
            // real per-block constant.
            let k = crc32(&reference[s..e]);
            // If we also have a validated library constant for this block, the
            // reference must match it; a mismatch means it isn't this firmware.
            if let Some(kc) = known_const(b.start, b.end) {
                if kc.k != k {
                    continue;
                }
            }
            let store = b.store_offset() as usize;
            let old = read_u32_le(image, store)
                .ok_or_else(|| Error::Config("EDC17 store offset out of range".into()))?;
            let want = forge_last_dword(&image[s..e], k);
            let want_u = u32::from_le_bytes(want);
            if old != want_u {
                image[store..store + 4].copy_from_slice(&want);
                fixes.push(Fix {
                    name: format!("edc17@0x{:06X} (K from reference)", b.start),
                    offset: store as u32,
                    old: old as u64,
                    new: want_u as u64,
                });
            }
        }
        Ok(fixes)
    }

    /// EDC17's [`correct`](Edc17::correct) is already a per-block, bad-only pass:
    /// it forges the compensation word only for blocks with a *validated* target
    /// constant, skips unknown blocks (never guessing them), and rewrites a block
    /// only when its stored word differs. So correcting "only the bad blocks" is
    /// the standard path; the guard that refuses an image with no validated block
    /// at all is preserved (anti-brick).
    fn correct_bad_blocks(&self, image: &mut [u8]) -> Result<Vec<Fix>> {
        self.correct(image)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crc32_known_vector() {
        // Reflected IEEE CRC-32 of "123456789" == 0xCBF43926.
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
    }

    #[test]
    fn forge_sets_crc_to_target_synthetic() {
        // A small block: header + a free trailing dword. Forging must drive the
        // whole-block CRC to an arbitrary target and be deterministic.
        let mut block = vec![0u8; 64];
        for (i, b) in block.iter_mut().enumerate() {
            *b = (i as u8).wrapping_mul(31).wrapping_add(7);
        }
        let target = 0xA185_64EC;
        let x = forge_last_dword(&block, target);
        let n = block.len();
        block[n - 4..].copy_from_slice(&x);
        assert_eq!(crc32(&block), target);
    }

    #[test]
    fn parse_and_roundtrip_synthetic_directory() {
        // Build a 0x2000-byte image with one directory record for block
        // [0x100, 0x1FF] (CPU 0x80000100..0x800001FF) at offset 0x40, register a
        // temporary constant, and prove verify/correct round-trip.
        let len = 0x2000usize;
        let mut img = vec![0u8; len];
        // record { start, end, FADECAFE, CAFEAFFE } @ 0x40
        img[0x40..0x44].copy_from_slice(&0x8000_0100u32.to_le_bytes());
        img[0x44..0x48].copy_from_slice(&0x8000_01FFu32.to_le_bytes());
        img[0x48..0x4C].copy_from_slice(&0xFADE_CAFEu32.to_le_bytes());
        img[0x4C..0x50].copy_from_slice(&0xCAFE_AFFEu32.to_le_bytes());
        for b in img[0x100..0x1FC].iter_mut() {
            *b = 0x5A;
        }
        let blocks = parse_directory(&img);
        assert_eq!(blocks.len(), 1);
        assert_eq!(
            blocks[0],
            DirBlock {
                start: 0x100,
                end: 0x1FF
            }
        );
        assert_eq!(blocks[0].store_offset(), 0x1FC);

        // Pick the block's current CRC as "the constant" and forge to it: the
        // forge path is what correct() uses. (verify() uses KNOWN_CONSTS, which
        // this synthetic block is deliberately not in — so it reports unknown.)
        let (s, e) = blocks[0].range();
        let k = crc32(&img[s..e]);
        let x = forge_last_dword(&img[s..e], k);
        img[0x1FC..0x200].copy_from_slice(&x);
        assert_eq!(crc32(&img[s..e]), k);

        // Not a known constant -> verify surfaces it as unknown/not-ok.
        let st = Edc17.verify(&img).unwrap();
        assert_eq!(st.len(), 1);
        assert!(!st[0].ok);
        // correct() refuses: no validated constant present.
        assert!(Edc17.correct(&mut img).is_err());
    }

    /// Build a 0x2000 image with one directory block [0x100,0x1FF] whose
    /// trailing dword is forged so the block CRC equals an arbitrary `k` — a
    /// self-consistent "stock" dump for a block that is NOT in KNOWN_CONSTS
    /// (exactly the owner's-CC case: a real VAG block with no shipped constant).
    fn synthetic_stock(k: u32) -> Vec<u8> {
        let mut img = vec![0u8; 0x2000];
        img[0x40..0x44].copy_from_slice(&0x8000_0100u32.to_le_bytes());
        img[0x44..0x48].copy_from_slice(&0x8000_01FFu32.to_le_bytes());
        img[0x48..0x4C].copy_from_slice(&0xFADE_CAFEu32.to_le_bytes());
        img[0x4C..0x50].copy_from_slice(&0xCAFE_AFFEu32.to_le_bytes());
        for b in img[0x100..0x1FC].iter_mut() {
            *b = 0x5A;
        }
        let (s, e) = (0x100usize, 0x200usize);
        let x = forge_last_dword(&img[s..e], k);
        img[0x1FC..0x200].copy_from_slice(&x);
        assert_eq!(crc32(&img[s..e]), k);
        img
    }

    #[test]
    fn correct_with_reference_bootstraps_unknown_constant() {
        // Stock: a block whose firmware constant K is NOT in KNOWN_CONSTS.
        let k = 0x1234_ABCDu32;
        let stock = synthetic_stock(k);
        // correct() alone must refuse — no validated constant for this block.
        assert!(Edc17.correct(&mut stock.clone()).is_err());

        // "Tune" it: change a calibration byte, which breaks the block CRC.
        let mut tuned = stock.clone();
        tuned[0x150] ^= 0x5A;
        let (s, e) = (0x100usize, 0x200usize);
        assert_ne!(crc32(&tuned[s..e]), k);

        // Bootstrap K from the owner's own stock dump and correct.
        let fixes = Edc17.correct_with_reference(&mut tuned, &stock).unwrap();
        assert_eq!(fixes.len(), 1);
        // Block CRC is now back to the firmware constant recovered from stock.
        assert_eq!(crc32(&tuned[s..e]), k);
        // Only the trailing compensation dword moved; the edited data byte stays.
        assert_eq!(tuned[0x150], stock[0x150] ^ 0x5A);
    }

    #[test]
    fn correct_with_reference_rejects_foreign_image() {
        // A reference whose directory shares no block with the target is refused.
        let target = synthetic_stock(0x1111_1111);
        let foreign = vec![0u8; 0x400]; // no directory at all
        assert!(Edc17
            .correct_with_reference(&mut target.clone(), &foreign)
            .is_err());
    }

    /// Write a directory record `{start, end, FADECAFE, CAFEAFFE}` at `at`
    /// for the file range `[start, end]` (inclusive).
    fn record(img: &mut [u8], at: usize, start: u32, end: u32) {
        img[at..at + 4].copy_from_slice(&(0x8000_0000 | start).to_le_bytes());
        img[at + 4..at + 8].copy_from_slice(&(0x8000_0000 | end).to_le_bytes());
        img[at + 8..at + 12].copy_from_slice(&0xFADE_CAFEu32.to_le_bytes());
        img[at + 12..at + 16].copy_from_slice(&0xCAFE_AFFEu32.to_le_bytes());
    }

    fn forge(img: &mut [u8], start: usize, end_incl: usize, k: u32) {
        let e = end_incl + 1;
        let x = forge_last_dword(&img[start..e], k);
        img[e - 4..e].copy_from_slice(&x);
    }

    /// Outer top-level block [0x100, 0x1FF] (K = 0x1234_ABCD, no library
    /// constant) with a nested sub-block [0x140, 0x17F] inside it, whose last
    /// dword is an opaque value (its rule is unknown).
    fn nested_stock() -> Vec<u8> {
        let mut img = vec![0u8; 0x2000];
        record(&mut img, 0x40, 0x100, 0x1FF);
        record(&mut img, 0x50, 0x140, 0x17F);
        for (i, b) in img[0x100..0x1FC].iter_mut().enumerate() {
            *b = (i as u8).wrapping_mul(13).wrapping_add(1);
        }
        forge(&mut img, 0x100, 0x1FF, 0x1234_ABCD);
        img
    }

    #[test]
    fn nested_blocks_are_detected() {
        let img = nested_stock();
        let blocks = parse_directory(&img);
        assert_eq!(blocks.len(), 2);
        let outer = DirBlock {
            start: 0x100,
            end: 0x1FF,
        };
        let inner = DirBlock {
            start: 0x140,
            end: 0x17F,
        };
        assert!(is_nested(inner, &blocks));
        assert!(!is_nested(outer, &blocks));
    }

    #[test]
    fn correct_with_reference_never_writes_a_nested_block() {
        let stock = nested_stock();
        // A tune that changes data inside the nested sub-block (and so the
        // outer block too).
        let mut tuned = stock.clone();
        tuned[0x150] ^= 0x77;
        let fixes = Edc17.correct_with_reference(&mut tuned, &stock).unwrap();
        // Only the outer block's compensation word was forged.
        assert_eq!(fixes.len(), 1);
        assert_eq!(fixes[0].offset, 0x1FC);
        assert_eq!(
            tuned[0x17C..0x180],
            stock[0x17C..0x180],
            "nested word untouched"
        );
        assert_eq!(crc32(&tuned[0x100..0x200]), 0x1234_ABCD);
    }

    #[test]
    fn verify_with_reference_judges_each_block_honestly() {
        let stock = nested_stock();
        // Plain verify can confirm nothing here (no library constant).
        assert!(Edc17.verify(&stock).unwrap().iter().all(|b| !b.ok));

        // The stock image against itself: everything unchanged -> ok.
        let v = verify_with_reference(&stock, &stock).unwrap();
        assert_eq!(v.len(), 2);
        assert!(v.iter().all(|b| b.status.ok));
        assert!(v
            .iter()
            .all(|b| b.basis == RefBasis::UnchangedFromReference));

        // A tune outside the nested block, corrected: the outer block holds the
        // reference constant, the nested block is byte-identical.
        let mut t = stock.clone();
        t[0x1A0] ^= 0x10;
        Edc17.correct_with_reference(&mut t, &stock).unwrap();
        let v = verify_with_reference(&t, &stock).unwrap();
        let outer = v.iter().find(|b| b.status.region.address == 0x100).unwrap();
        let inner = v.iter().find(|b| b.status.region.address == 0x140).unwrap();
        assert_eq!(outer.basis, RefBasis::ReferenceConstant);
        assert!(outer.status.ok);
        assert_eq!(inner.basis, RefBasis::UnchangedFromReference);
        assert!(inner.status.ok);

        // The same tune uncorrected: the outer block FAILS (a real mismatch).
        let mut u = stock.clone();
        u[0x1A0] ^= 0x10;
        let v = verify_with_reference(&u, &stock).unwrap();
        let outer = v.iter().find(|b| b.status.region.address == 0x100).unwrap();
        assert_eq!(outer.basis, RefBasis::ReferenceConstant);
        assert!(!outer.status.ok);

        // A tune inside the nested block: its rule is unknown, so even after
        // the outer block is corrected it is unverifiable, never ok.
        let mut n = stock.clone();
        n[0x150] ^= 0x77;
        Edc17.correct_with_reference(&mut n, &stock).unwrap();
        let v = verify_with_reference(&n, &stock).unwrap();
        let inner = v.iter().find(|b| b.status.region.address == 0x140).unwrap();
        assert_eq!(inner.basis, RefBasis::Unverifiable);
        assert!(!inner.status.ok);
        let outer = v.iter().find(|b| b.status.region.address == 0x100).unwrap();
        assert!(outer.status.ok);
    }

    #[test]
    fn verify_with_reference_uses_library_constants_and_rejects_bad_references() {
        // A CP14-shaped image: block [0x40000, 0x7FFFB] carries the validated
        // library constant.
        let mut stock = vec![0u8; 0x8_0000];
        record(&mut stock, 0x40, 0x4_0000, 0x7_FFFB);
        for (i, b) in stock[0x4_0000..0x7_FFF8].iter_mut().enumerate() {
            *b = (i as u8) ^ 0x3C;
        }
        forge(&mut stock, 0x4_0000, 0x7_FFFB, 0xA185_64EC);
        let v = verify_with_reference(&stock, &stock).unwrap();
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].basis, RefBasis::LibraryConstant);
        assert!(v[0].status.ok);

        // A reference that fails its own library block is not a valid stock read.
        let mut broken = stock.clone();
        broken[0x5_0000] ^= 1;
        assert!(verify_with_reference(&stock, &broken).is_err());
        // A different-size reference is rejected.
        assert!(verify_with_reference(&stock, &stock[..0x4_0000]).is_err());
        // A block the reference lacks is unverifiable.
        let other = vec![0u8; stock.len()];
        let v = verify_with_reference(&stock, &other).unwrap();
        assert!(v[0].status.ok, "library constant needs no reference");
        let v = verify_with_reference(&nested_stock(), &[0u8; 0x2000]).unwrap();
        assert!(v.iter().all(|b| b.basis == RefBasis::Unverifiable));
        assert!(v.iter().all(|b| !b.status.ok));
    }

    #[test]
    fn empty_image_has_no_directory() {
        assert!(parse_directory(&[0u8; 8]).is_empty());
        assert!(Edc17.verify(&[0u8; 8]).is_err());
    }

    // ---- Real-dump fixtures (private) -----------------------------------
    //
    // Enabled only when OPENTUNE_FIXTURES points at a dir holding the harvested
    // EDC17 pairs `edc17/<name>_ori.bin` / `_mod.bin`. CI has no access, so this
    // is #[ignore]d. Run with:
    //   OPENTUNE_FIXTURES=/path/to/opentune-fixtures \
    //     cargo test -p edc17-checksum -- --ignored --nocapture

    const FIXTURES: &[&str] = &[
        "cp14_ix35_505301",
        "cp14_ix35_510061",
        "cp14_ix35_514109",
        "cp14_ix35_516092",
        "cp14_santafe_504642",
        "cp14_santafe_509514",
        "cp14_sorento_503823",
        "cp14_sportage_508178",
        "c08_soul_398530",
        "c08_soul_501556",
        "c08_sportage_510091",
        "cp11_disco_503430",
        "cp11_rrsport_397145",
        "cp42_evoque_513068",
        "cp42_freelander_508786",
        // VAG EA189 CP14: Layout B (Audi A4) real stock/tuned pair, and Layout A
        // (CFGB/Passat CC family) represented by two independent VW stocks that
        // must each verify and self-correct against the same pinned constants.
        "cp14vag_a4_396468",
        "cp14cfgb_tiguan",
        // Hyundai/Kia ME17.9.x gasoline: real stock/"Startpower" tuned pairs;
        // the tune changes known block 0x020000 and re-forging reproduces it.
        "me1791_solaris14_qs7",
        "me1791_solaris16_qs6",
    ];

    fn load(dir: &str, name: &str, suf: &str) -> Option<Vec<u8>> {
        std::fs::read(format!("{dir}/edc17/{name}_{suf}.bin")).ok()
    }

    #[test]
    #[ignore = "needs private EDC17 fixtures via OPENTUNE_FIXTURES"]
    fn reference_edc17_dumps() {
        let dir = match std::env::var("OPENTUNE_FIXTURES") {
            Ok(d) => d,
            Err(_) => return,
        };
        let mut checked = 0;
        let mut cal_blocks = 0;
        for name in FIXTURES {
            let (Some(stock), Some(tuned)) = (load(&dir, name, "ori"), load(&dir, name, "mod"))
            else {
                continue;
            };
            // (1) Every KNOWN block verifies in BOTH stock and tuned.
            for img in [&stock, &tuned] {
                for st in Edc17.verify(img).unwrap() {
                    if st.name.starts_with("edc17-unknown") {
                        continue;
                    }
                    assert!(st.ok, "{name}: {} failed in a valid image", st.name);
                }
            }
            // (2) A valid stock image needs no correction (idempotent).
            assert!(
                Edc17.correct(&mut stock.clone()).unwrap().is_empty(),
                "{name}: valid stock should need no fixes"
            );
            // (3) For each known block that the tune CHANGED, re-deriving the
            //     compensation word of the TUNED block reproduces its real stored
            //     value exactly, and correcting a zeroed comp word restores it.
            for b in parse_directory(&tuned) {
                let Some(kc) = known_const(b.start, b.end) else {
                    continue;
                };
                let (s, e) = b.range();
                let changed = stock[s..e] != tuned[s..e];
                if !changed {
                    continue;
                }
                let stored = &tuned[b.store_offset() as usize..b.store_offset() as usize + 4];
                let forged = forge_last_dword(&tuned[s..e], kc.k);
                assert_eq!(
                    forged, stored,
                    "{name}: forged != stored for {}",
                    kc.variant
                );

                // Zero the comp word, correct, and the exact value comes back.
                let mut img = tuned.clone();
                let off = b.store_offset() as usize;
                img[off..off + 4].copy_from_slice(&[0, 0, 0, 0]);
                Edc17.correct(&mut img).unwrap();
                assert_eq!(&img[off..off + 4], stored, "{name}: re-derived comp word");
                cal_blocks += 1;
            }
            checked += 1;
        }
        assert!(checked >= 1, "no EDC17 fixtures under OPENTUNE_FIXTURES");
        assert!(cal_blocks >= 1, "no changed calibration blocks exercised");
        eprintln!("EDC17: validated {checked} dumps, {cal_blocks} changed cal blocks");
    }

    /// Pin the owner's Passat CC (CFGB, EDC17CP14) constants directly against
    /// the owner's OWN two stock reads. These are 512 KiB calibration-partition
    /// dumps (no on-image FADECAFE directory), i.e. the top 512 KiB of the 2 MiB
    /// flash re-based to 0: full-image block `0x180000..=0x19FEFF` lands at cal
    /// `0x000000..=0x01FEFF`, and `0x1A0000..=0x1FFEFF` at `0x020000..=0x07FEFF`.
    /// Their CRC-32 must equal the pinned `EDC17CP14/CFGB` constants — the fact
    /// recovered from the owner's own car. Files (uncommitted):
    /// `cfgb_passatcc_<sw>_cal.bin`.
    #[test]
    #[ignore = "needs private CFGB cal dumps via OPENTUNE_FIXTURES"]
    fn reference_cfgb_passatcc_cal() {
        let dir = match std::env::var("OPENTUNE_FIXTURES") {
            Ok(d) => d,
            Err(_) => return,
        };
        // (cal-rebased range, expected K) for the two CFGB/Layout-A blocks.
        let want: &[((usize, usize), u32)] = &[
            ((0x00_0000, 0x01_FEFF), 0xD7A6_27C3),
            ((0x02_0000, 0x07_FEFF), 0xE89C_5066),
        ];
        let mut checked = 0;
        for sw in ["396433", "397843"] {
            let p = format!("{dir}/edc17/cfgb_passatcc_{sw}_cal.bin");
            let Ok(cal) = std::fs::read(&p) else { continue };
            assert_eq!(cal.len(), 0x8_0000, "{sw}: expected a 512 KiB cal dump");
            for &((s, e), k) in want {
                assert_eq!(
                    crc32(&cal[s..=e]),
                    k,
                    "{sw}: CFGB cal block 0x{s:06X}..=0x{e:06X} CRC != pinned K"
                );
            }
            // The pinned constant must be exactly what `known_const` returns for
            // the corresponding FULL-image block bounds (0x180000 / 0x1A0000).
            assert_eq!(known_const(0x18_0000, 0x19_FEFF).unwrap().k, 0xD7A6_27C3);
            assert_eq!(known_const(0x1A_0000, 0x1F_FEFF).unwrap().k, 0xE89C_5066);
            checked += 1;
        }
        assert!(checked >= 1, "no CFGB cal dumps under OPENTUNE_FIXTURES");
        eprintln!("EDC17: CFGB (Passat CC) constants pinned on {checked} owner cal dumps");
    }
}
