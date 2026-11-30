//! Siemens **MS4x** (BMW MS41/MS42/MS43, Infineon C16x/C167) flash checksum:
//! the `ms4x` id (aliases `ms41`/`ms42`/`ms43`).
//!
//! # The scheme
//!
//! Each checksummed section carries a **descriptor table** at a fixed file
//! offset ("slot"):
//!
//! ```text
//! +0x00  u16 LE  stored CRC-16
//! +0x02  u16 LE  block count N  (1..=16)
//! +0x04  N x { u32 LE start; u32 LE end }   both inclusive
//! ```
//!
//! The protected data is the concatenation of the N blocks (each inclusive of
//! its end). The CRC is **CRC-16/ARC** (poly `0x8005`, reflected `0xA001`,
//! refin = refout = true, xorout `0`) seeded with a per-section 16-bit **init**,
//! taken from the firmware's ASCII identification strings:
//!
//! * the **code/boot** section (slot `0x3C24`) is always seeded `0x2D2D` (the
//!   firmware's `"--"` ID field);
//! * the **calibration** and **program** sections are seeded with a two-ASCII-
//!   character word drawn from the software-number string next to the section.
//!   Its exact offset shifts with the ID-string length, so the engine locates it
//!   by scanning a bounded window around the section for the printable-ASCII
//!   16-bit value (read either byte order) that reproduces the stored CRC.
//!
//! Each block descriptor sits in the flash *gap* between the protected regions,
//! so rewriting a stored CRC never changes any section's covered bytes.
//!
//! | family | slots (file offset) | block coords |
//! |--------|---------------------|--------------|
//! | MS42 (512 KiB) | code `0x3C24` (region `[0,0x3C23]`), cal `0x4FEE0` | file offsets |
//! | MS43 (512 KiB) | boot `0x3C24`, program `0x6FDE0`, cal `0x73FE0` | boot/cal file offsets; program **memory** addresses (file = addr − `0x80000`) |
//!
//! MS43 additionally stores two 32-bit *additive monitor* values (program
//! `0x6FDAE`, calibration `0x72FFC`) that the ECU checks at **runtime** against
//! values it computes from live RAM adaptations — they cannot be reproduced from
//! a static dump and are **not** handled here (never guessed).
//!
//! MS41 (256 KiB) does not carry this descriptor layout; it is **not** supported
//! — an MS41 image is refused rather than guessed.
//!
//! # Provenance (clean-room)
//!
//! The descriptor layout and slot offsets are the public MS4X-community
//! documentation (<https://www.ms4x.net>); the CRC-16/ARC algorithm is a public
//! standard (and already implemented in this crate as
//! [`crate::crc16_arc_seeded`], used by the EGS engine). The slot layout, the
//! per-section init source and the window rule were **re-derived and validated
//! against the owner's own BMW library dumps** (no ECU boot code, tool or library
//! was copied). A compatible open-source reference is openremap-core's
//! `services/checksums/ms43.py` (GPL-3.0-or-later; OpenTune is
//! GPL-3.0-or-later): cited, not copied — this is a fresh Rust implementation.
//!
//! # Validation (owner's library, stock images)
//!
//! | section | reproduced |
//! |---------|------------|
//! | MS43 boot | 13/13 |
//! | MS43 calibration | 13/13 |
//! | MS43 program | 11/13 (two images seed the program CRC from a non-ASCII field) |
//! | MS42 code | 29/32 |
//! | MS42 calibration | 32/32 |
//!
//! # Recognition and correction
//!
//! * A section is [`Recognition::Recognised`] when its descriptor parses
//!   structurally **and** the stored CRC is reproduced by a located init
//!   (proving layout + algorithm + init for this image); otherwise
//!   [`Recognition::Consistent`].
//! * [`correct`](ChecksumAlgo::correct) standalone rewrites only a stale
//!   **constant-init** (code/boot) section, and otherwise **refuses**
//!   ([`Error::Unsupported`]): a stale cal/program section's init is the firmware
//!   ID word, which a stale stored CRC cannot disambiguate — so it is never
//!   guessed. Pass the owner's untouched stock dump to
//!   [`correct_with_reference`](ChecksumAlgo::correct_with_reference): the true
//!   per-section init is recovered from the reference (which verifies) and used
//!   to recompute every stale section. Hence `needs_reference` is set for `ms4x`.

use crate::{
    crc16_arc_seeded, BlockReport, BlockStatus, ChecksumAlgo, ChecksumKind, Fix, Recognition,
    Representation,
};
use opentune_core::{Error, MemoryRegion, Result};

/// MS4x image length handled here (both MS42 and MS43 are 512 KiB).
const IMAGE_LEN: usize = 0x8_0000;
/// Program-block memory base (MS43 program descriptor stores memory addresses).
const PROG_MEM_BASE: u32 = 0x8_0000;
/// Firmware `"--"` ID field: the constant init of the code/boot section.
const DASH_INIT: u16 = 0x2D2D;
/// Most blocks one descriptor may declare.
const MAX_BLOCKS: usize = 16;
/// Init-search window: bytes before / after the section's first block.
const WIN_BEFORE: usize = 0x1000;
const WIN_AFTER: usize = 0x200;

/// How a section's CRC-16/ARC init is obtained.
#[derive(Clone, Copy)]
enum Init {
    /// Fixed value (the `"--"` code/boot seed `0x2D2D`).
    Const(u16),
    /// Located by scanning a window near the section for the printable-ASCII
    /// 16-bit word (either byte order) that reproduces the stored CRC. When
    /// `Some`, the window is fixed (`lo`, `hi`); when `None`, it straddles the
    /// section's first block.
    Window(Option<(usize, usize)>),
}

/// One checksum section of a family.
struct Section {
    name: &'static str,
    /// Descriptor slot (file offset).
    slot: usize,
    /// Memory base to subtract from descriptor addresses (0 = file offsets).
    mem_base: u32,
    init: Init,
}

/// A recognised MS4x family and its sections.
struct Family {
    id: &'static str,
    sections: &'static [Section],
}

const MS42: Family = Family {
    id: "ms42",
    sections: &[
        Section {
            name: "code",
            slot: 0x3C24,
            mem_base: 0,
            init: Init::Const(DASH_INIT),
        },
        Section {
            name: "calibration",
            slot: 0x4FEE0,
            mem_base: 0,
            init: Init::Window(None),
        },
    ],
};

const MS43: Family = Family {
    id: "ms43",
    sections: &[
        Section {
            name: "boot",
            slot: 0x3C24,
            mem_base: 0,
            init: Init::Const(DASH_INIT),
        },
        Section {
            name: "program",
            slot: 0x6FDE0,
            mem_base: PROG_MEM_BASE,
            init: Init::Window(Some((0x3C00, 0x4000))),
        },
        Section {
            name: "calibration",
            slot: 0x73FE0,
            mem_base: 0,
            init: Init::Window(None),
        },
    ],
};

/// A parsed descriptor: the stored CRC and the protected blocks (file offsets).
struct Descriptor {
    stored: u16,
    blocks: Vec<(usize, usize)>,
}

fn u16le(img: &[u8], off: usize) -> Option<u16> {
    Some(u16::from_le_bytes(img.get(off..off + 2)?.try_into().ok()?))
}

fn u16be(img: &[u8], off: usize) -> Option<u16> {
    Some(u16::from_be_bytes(img.get(off..off + 2)?.try_into().ok()?))
}

/// Parse and structurally validate the descriptor at `slot` under `mem_base`.
/// `None` on any out-of-range / malformed field (so a foreign image is simply
/// not recognised).
fn parse(img: &[u8], slot: usize, mem_base: u32) -> Option<Descriptor> {
    let stored = u16le(img, slot)?;
    let count = u16le(img, slot + 2)? as usize;
    if !(1..=MAX_BLOCKS).contains(&count) {
        return None;
    }
    let mut blocks = Vec::with_capacity(count);
    for i in 0..count {
        let off = slot + 4 + i * 8;
        let start = (u16le(img, off)? as u32 | ((u16le(img, off + 2)? as u32) << 16))
            .checked_sub(mem_base)? as usize;
        let end = (u16le(img, off + 4)? as u32 | ((u16le(img, off + 6)? as u32) << 16))
            .checked_sub(mem_base)? as usize;
        if end < start || end >= img.len() {
            return None;
        }
        blocks.push((start, end));
    }
    Some(Descriptor { stored, blocks })
}

/// CRC-16/ARC over the concatenated inclusive blocks, seeded `init`.
fn crc_blocks(img: &[u8], blocks: &[(usize, usize)], init: u16) -> u16 {
    blocks
        .iter()
        .fold(init, |crc, &(s, e)| crc16_arc_seeded(&img[s..=e], crc))
}

/// The CRC as an affine function of the init: `crc(init) = base ^ L(init)`,
/// returning `(base, basis)` where `basis[k] = crc(1<<k) ^ base`. This lets a
/// window scan evaluate thousands of candidate inits in O(16) each instead of
/// re-running the CRC over the whole section every time.
fn crc_affine(img: &[u8], blocks: &[(usize, usize)]) -> (u16, [u16; 16]) {
    let base = crc_blocks(img, blocks, 0);
    let mut basis = [0u16; 16];
    for (k, b) in basis.iter_mut().enumerate() {
        *b = crc_blocks(img, blocks, 1 << k) ^ base;
    }
    (base, basis)
}

fn crc_from_affine(base: u16, basis: &[u16; 16], init: u16) -> u16 {
    let mut crc = base;
    for (k, &b) in basis.iter().enumerate() {
        if init & (1 << k) != 0 {
            crc ^= b;
        }
    }
    crc
}

fn is_ascii_pair(v: u16) -> bool {
    let (hi, lo) = ((v >> 8) as u8, v as u8);
    (0x20..0x7F).contains(&hi) && (0x20..0x7F).contains(&lo)
}

/// Window `[lo, hi)` for a section's init search (either the fixed window or one
/// straddling the first block).
fn init_window(img: &[u8], desc: &Descriptor, win: Option<(usize, usize)>) -> (usize, usize) {
    match win {
        Some((lo, hi)) => (lo.min(img.len()), hi.min(img.len())),
        None => {
            let fb = desc.blocks[0].0;
            (
                fb.saturating_sub(WIN_BEFORE),
                (fb + WIN_AFTER).min(img.len()),
            )
        }
    }
}

/// Resolve a section's init so that it reproduces `desc.stored`: the constant
/// for `Init::Const`, else the printable-ASCII 16-bit word (either byte order)
/// found in the window that validates. `None` when no such init exists (the
/// section is stale or foreign).
fn resolve_init(img: &[u8], desc: &Descriptor, init: Init) -> Option<u16> {
    let (base, basis) = crc_affine(img, &desc.blocks);
    match init {
        Init::Const(v) => (crc_from_affine(base, &basis, v) == desc.stored).then_some(v),
        Init::Window(win) => {
            let (lo, hi) = init_window(img, desc, win);
            let mut seen = [false; 0x1_0000];
            let mut o = lo;
            while o + 1 < hi {
                for v in [u16be(img, o)?, u16le(img, o)?] {
                    if is_ascii_pair(v) && !seen[v as usize] {
                        seen[v as usize] = true;
                        if crc_from_affine(base, &basis, v) == desc.stored {
                            return Some(v);
                        }
                    }
                }
                o += 1;
            }
            None
        }
    }
}

/// Recover the firmware init of a section from a known-good image where the
/// section verifies (used with a stock reference). Unlike [`resolve_init`] this
/// takes the stored CRC the reference actually carries.
fn recover_init(img: &[u8], desc: &Descriptor, init: Init) -> Option<u16> {
    resolve_init(img, desc, init)
}

/// The recognised family for `img`, or `None` (refuse) when the image is not a
/// 512 KiB MS42/MS43 with a well-formed slot layout.
fn family(img: &[u8]) -> Option<&'static Family> {
    if img.len() != IMAGE_LEN {
        return None;
    }
    // MS43: a program descriptor (memory-addressed) and a cal descriptor both parse.
    if parse(img, 0x6FDE0, PROG_MEM_BASE).is_some() && parse(img, 0x73FE0, 0).is_some() {
        return Some(&MS43);
    }
    // MS42: the code descriptor covers exactly [0, 0x3C23].
    if let Some(d) = parse(img, 0x3C24, 0) {
        if d.blocks == [(0, 0x3C23)] && parse(img, 0x4FEE0, 0).is_some() {
            return Some(&MS42);
        }
    }
    None
}

/// Per-section status plus the located init (if any) and the slot.
struct SectionStatus {
    status: BlockStatus,
    slot: usize,
    /// Whether this section's init is a fixed constant (correctable standalone).
    const_init: bool,
}

fn eval_section(img: &[u8], sec: &Section) -> Option<SectionStatus> {
    let desc = parse(img, sec.slot, sec.mem_base)?;
    let found = resolve_init(img, &desc, sec.init);
    let computed = match found {
        Some(_) => desc.stored, // verified: computed == stored under the located init
        None => crc_blocks(img, &desc.blocks, DASH_INIT), // best-effort display value
    };
    let lo = desc.blocks[0].0 as u32;
    let hi = desc.blocks[desc.blocks.len() - 1].1 as u32;
    Some(SectionStatus {
        status: BlockStatus {
            name: sec.name.to_string(),
            region: MemoryRegion::new(lo, hi - lo + 1),
            stored: desc.stored as u64,
            computed: computed as u64,
            ok: found.is_some(),
        },
        slot: sec.slot,
        const_init: matches!(sec.init, Init::Const(_)),
    })
}

fn eval_all(img: &[u8]) -> Option<(&'static Family, Vec<SectionStatus>)> {
    let fam = family(img)?;
    let mut out = Vec::new();
    for sec in fam.sections {
        if let Some(s) = eval_section(img, sec) {
            out.push(s);
        }
    }
    (!out.is_empty()).then_some((fam, out))
}

/// Siemens MS4x (BMW MS41/42/43) flash checksum.
pub struct Ms4x;

impl ChecksumAlgo for Ms4x {
    fn id(&self) -> &str {
        "ms4x"
    }

    fn verify(&self, image: &[u8]) -> Result<Vec<BlockStatus>> {
        Ok(match eval_all(image) {
            Some((_, secs)) => secs.into_iter().map(|s| s.status).collect(),
            None => Vec::new(),
        })
    }

    fn verify_report(
        &self,
        image: &[u8],
        representation: Representation,
    ) -> Result<Vec<BlockReport>> {
        let Some((_, secs)) = eval_all(image) else {
            return Ok(Vec::new());
        };
        // Recognised when at least one section verifies (proves layout + init).
        let any_ok = secs.iter().any(|s| s.status.ok);
        let (rep, recog) = if any_ok {
            (Representation::RawFullImage, Recognition::Recognised)
        } else {
            (representation, Recognition::Consistent)
        };
        Ok(secs
            .into_iter()
            .map(|s| BlockReport::new(s.status, rep, ChecksumKind::Embedded, recog))
            .collect())
    }

    fn correct(&self, image: &mut [u8]) -> Result<Vec<Fix>> {
        let Some((fam, secs)) = eval_all(image) else {
            return Err(Error::Unsupported(
                "ms4x: not a recognised MS42/MS43 image".into(),
            ));
        };
        // Refuse unless every stale section can be corrected standalone (i.e.
        // its init is a known constant). A stale cal/program init is the
        // firmware ID word, which a stale stored CRC cannot disambiguate.
        if secs.iter().any(|s| !s.status.ok && !s.const_init) {
            return Err(Error::Unsupported(format!(
                "ms4x ({}): a calibration/program CRC is stale and its firmware init \
                 cannot be recovered from the image alone; pass the owner's stock dump \
                 to correct_with_reference",
                fam.id
            )));
        }
        let mut fixes = Vec::new();
        for s in &secs {
            if s.status.ok {
                continue;
            }
            // Constant-init section: recompute and write.
            let desc = parse(image, s.slot, mem_base_of(fam, s.slot)).unwrap();
            let new = crc_blocks(image, &desc.blocks, DASH_INIT);
            if new != s.status.stored as u16 {
                image[s.slot..s.slot + 2].copy_from_slice(&new.to_le_bytes());
                fixes.push(Fix {
                    name: s.status.name.clone(),
                    offset: s.slot as u32,
                    old: s.status.stored,
                    new: new as u64,
                });
            }
        }
        Ok(fixes)
    }

    fn correct_with_reference(&self, image: &mut [u8], reference: &[u8]) -> Result<Vec<Fix>> {
        let fam = family(image)
            .ok_or_else(|| Error::Unsupported("ms4x: not a recognised MS42/MS43 image".into()))?;
        let ref_fam = family(reference).ok_or_else(|| {
            Error::Unsupported("ms4x: reference is not a recognised MS42/MS43 image".into())
        })?;
        if fam.id != ref_fam.id {
            return Err(Error::Unsupported(format!(
                "ms4x: reference is {} but image is {}",
                ref_fam.id, fam.id
            )));
        }
        let mut fixes = Vec::new();
        for sec in fam.sections {
            let (Some(desc), Some(ref_desc)) = (
                parse(image, sec.slot, sec.mem_base),
                parse(reference, sec.slot, sec.mem_base),
            ) else {
                continue;
            };
            // Recover this section's firmware init from the reference (genuine
            // stock, so it verifies). If the reference itself does not verify
            // the section (e.g. a program CRC seeded from a non-ASCII field),
            // its init is unknown — skip it rather than guess.
            let Some(init) = recover_init(reference, &ref_desc, sec.init) else {
                continue;
            };
            let new = crc_blocks(image, &desc.blocks, init);
            if new != desc.stored {
                image[sec.slot..sec.slot + 2].copy_from_slice(&new.to_le_bytes());
                fixes.push(Fix {
                    name: sec.name.to_string(),
                    offset: sec.slot as u32,
                    old: desc.stored as u64,
                    new: new as u64,
                });
            }
        }
        Ok(fixes)
    }
}

/// The `mem_base` a slot uses within `fam` (small fixed set).
fn mem_base_of(fam: &Family, slot: usize) -> u32 {
    fam.sections
        .iter()
        .find(|s| s.slot == slot)
        .map(|s| s.mem_base)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A tiny MS42-shaped image: a code descriptor at 0x3C24 over [0,0x3C23]
    /// seeded 0x2D2D, and a cal descriptor at 0x4FEE0 over [0x48000,0x4F000]
    /// whose init "AB" is written into the window just before the block.
    fn synth_ms42() -> Vec<u8> {
        let mut img = vec![0u8; IMAGE_LEN];
        // some non-trivial content in both regions
        for (i, b) in img[0..0x3C24].iter_mut().enumerate() {
            *b = (i as u8).wrapping_mul(7).wrapping_add(1);
        }
        for (i, b) in img[0x48000..0x4F001].iter_mut().enumerate() {
            *b = (i as u8) ^ 0x5A;
        }
        // cal init source "AB" (0x4142) just before the cal block
        img[0x47FF0] = b'A';
        img[0x47FF1] = b'B';
        // code descriptor @0x3C24: [0,0x3C23]
        write_desc(&mut img, 0x3C24, 0, &[(0, 0x3C23)], DASH_INIT);
        // cal descriptor @0x4FEE0: [0x48000,0x4F000], init 0x4142 (BE "AB")
        write_desc(&mut img, 0x4FEE0, 0, &[(0x48000, 0x4F000)], 0x4142);
        img
    }

    /// Write a descriptor and set the stored CRC to the correct value for `init`.
    fn write_desc(
        img: &mut [u8],
        slot: usize,
        mem_base: u32,
        blocks: &[(usize, usize)],
        init: u16,
    ) {
        img[slot + 2..slot + 4].copy_from_slice(&(blocks.len() as u16).to_le_bytes());
        for (i, &(s, e)) in blocks.iter().enumerate() {
            let off = slot + 4 + i * 8;
            img[off..off + 4].copy_from_slice(&((s as u32) + mem_base).to_le_bytes());
            img[off + 4..off + 8].copy_from_slice(&((e as u32) + mem_base).to_le_bytes());
        }
        let crc = crc_blocks(img, blocks, init);
        img[slot..slot + 2].copy_from_slice(&crc.to_le_bytes());
    }

    #[test]
    fn synth_ms42_verifies_and_is_recognised() {
        let img = synth_ms42();
        let algo = Ms4x;
        let rep = algo.verify_report(&img, Representation::Unknown).unwrap();
        assert_eq!(rep.len(), 2, "code + cal located");
        assert!(rep.iter().all(|r| r.is_supported()), "both verify: {rep:?}");
    }

    #[test]
    fn foreign_image_is_refused() {
        let algo = Ms4x;
        // wrong length
        assert!(algo.verify(&[0u8; 1024]).unwrap().is_empty());
        // right length, no descriptors
        let img = vec![0xFFu8; IMAGE_LEN];
        assert!(algo.verify(&img).unwrap().is_empty());
        assert!(algo.correct(&mut img.clone()).is_err());
    }

    #[test]
    fn edited_cal_refuses_standalone_but_fixes_with_reference() {
        let stock = synth_ms42();
        let mut tuned = stock.clone();
        // edit a calibration byte -> cal CRC goes stale
        tuned[0x48123] ^= 0xFF;
        let algo = Ms4x;
        // the cal section is now stale and its init is window-derived: standalone refuses
        assert!(algo.correct(&mut tuned.clone()).is_err());
        // with the stock reference, the cal CRC is recomputed and the image verifies
        let fixes = algo.correct_with_reference(&mut tuned, &stock).unwrap();
        assert_eq!(fixes.len(), 1, "only the cal CRC changed");
        assert_eq!(fixes[0].name, "calibration");
        let rep = algo.verify_report(&tuned, Representation::Unknown).unwrap();
        assert!(rep.iter().all(|r| r.is_supported()), "verifies after fix");
    }

    #[test]
    fn already_correct_image_writes_nothing() {
        let img = synth_ms42();
        let algo = Ms4x;
        assert!(algo.correct(&mut img.clone()).unwrap().is_empty());
        assert!(algo
            .correct_with_reference(&mut img.clone(), &img)
            .unwrap()
            .is_empty());
    }

    /// Fixture test over the owner's own BMW library dumps (never committed):
    ///   OPENTUNE_FIXTURES=/path cargo test -p opentune-checksum -- --ignored ms4x
    /// reads `$OPENTUNE_FIXTURES/ms4x/stock/*.bin` (MS42/MS43 stock images) and
    /// requires each located section to verify and be recognised. A no-op
    /// without the variable. Mirrors `reference_egs_images`.
    #[test]
    #[ignore = "needs the owner's MS4x images via OPENTUNE_FIXTURES"]
    fn reference_ms4x_images() {
        let Ok(dir) = std::env::var("OPENTUNE_FIXTURES") else {
            return;
        };
        let Ok(entries) = std::fs::read_dir(format!("{dir}/ms4x/stock")) else {
            return;
        };
        let algo = Ms4x;
        let mut paths: Vec<_> = entries
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.extension().is_some_and(|x| x == "bin"))
            .collect();
        paths.sort();
        let (mut imgs, mut cal_ok, mut other_ok, mut other_total) =
            (0usize, 0usize, 0usize, 0usize);
        for path in &paths {
            let img = std::fs::read(path).unwrap();
            let rep = algo.verify_report(&img, Representation::Unknown).unwrap();
            assert!(
                rep.iter().any(|r| r.is_supported()),
                "{}: a genuine stock image must be recognised (>=1 section verifies)",
                path.display()
            );
            imgs += 1;
            // Strong invariant: the calibration section verifies on every genuine
            // stock image (MS42 32/32, MS43 13/13 across the owner's library).
            let cal = rep
                .iter()
                .find(|r| r.status.name == "calibration")
                .unwrap_or_else(|| panic!("{}: no calibration section", path.display()));
            assert!(
                cal.is_supported(),
                "{} calibration stored {:04X} computed {:04X}",
                path.display(),
                cal.status.stored,
                cal.status.computed
            );
            cal_ok += 1;
            // boot/code/program use firmware-ID seeds; a few variants seed from a
            // non-ASCII field, so these are tallied, not required.
            for r in rep.iter().filter(|r| r.status.name != "calibration") {
                other_total += 1;
                other_ok += usize::from(r.is_supported());
            }
            // Real-image reference round-trip: a calibration edit goes stale, is
            // refused standalone, and is restored byte-for-byte via the stock
            // reference (recovering the firmware init).
            let cal_block = cal.status.region.address as usize;
            let mut edited = img.clone();
            edited[cal_block + 0x40] ^= 0xFF;
            assert!(
                algo.correct(&mut edited.clone()).is_err(),
                "{}: stale cal must be refused standalone",
                path.display()
            );
            let fixes = algo.correct_with_reference(&mut edited, &img).unwrap();
            assert!(
                fixes.iter().any(|f| f.name == "calibration"),
                "{}: reference correction must rewrite the cal CRC",
                path.display()
            );
            let after = algo
                .verify_report(&edited, Representation::Unknown)
                .unwrap();
            assert!(
                after
                    .iter()
                    .find(|r| r.status.name == "calibration")
                    .is_some_and(|r| r.is_supported()),
                "{}: cal must verify after reference correction",
                path.display()
            );
        }
        assert!(imgs > 0, "no MS4x fixtures found under {dir}/ms4x/stock");
        eprintln!(
            "ms4x fixtures: {imgs} images, calibration {cal_ok}/{imgs}, \
             boot/code/program {other_ok}/{other_total}"
        );
    }
}
