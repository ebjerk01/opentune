//! **Data-defined checksum algorithms**: parametrised CRC and word-sum
//! families loaded from JSON descriptors instead of compiled in.
//!
//! A descriptor names an algorithm (id, family, provenance, validation state)
//! and lists its protected *blocks*. A **fixed** block covers a set of byte
//! ranges (minus optional skip regions), runs one parametrised primitive over
//! them and keeps its result in one of two ways:
//!
//! * **`stored`** — the result is written at a fixed offset outside the covered
//!   bytes (a CRC trailer, a complemented word sum);
//! * **`balance`** — the covered word sum must equal a fixed `target`, and one
//!   covered word (the balance word) is chosen so that it does.
//!
//! A **table** block (schema `/2`) reads its ranges from a checksum table in
//! the image: `count` entries of `stride` bytes at a fixed offset, each holding
//! a start address, an end address and the stored result for that range (the
//! shape of the Subaru Denso ECU checksum tables). Each entry becomes one
//! stored block at run time; empty and disabled entries are skipped, and any
//! entry the rules below cannot interpret unambiguously refuses the image.
//!
//! The primitives are:
//!
//! * **`crc`** — the Rocksoft/RevEng parameter model: `width` (8, 16 or 32),
//!   `poly`, `init`, `refin`, `refout`, `xorout`. `init` is the unreflected
//!   register value, exactly as the RevEng catalogue lists it, so catalogue
//!   entries can be copied verbatim (CRC-16/XMODEM, CRC-16/ARC, CRC-32/ISO-HDLC…).
//! * **`sum`** — wrapping sum of `word`-byte words (1, 2 or 4) read with
//!   `endian`, into a `bits`-wide accumulator (8, 16 or 32; default
//!   `word · 8`), starting from `init`, then `result`: `plain`,
//!   `ones-complement` (`!sum`) or `twos-complement` (`-sum`). Both complements
//!   are exact arithmetic on the full accumulator; there is no byte-wise
//!   negation with a dropped carry (the bug [`crate::subaru_tcu`] documents in
//!   an upstream M32R routine is deliberately not reproducible here).
//!
//! The format, every keyword, worked examples and the safety rules are
//! documented in `docs/CHECKSUM-DESCRIPTORS.md`; the example descriptors there
//! are parsed by a doc-drift test.
//!
//! # Same verify/fix path as the built-ins
//!
//! A loaded descriptor is a [`DataAlgo`], which implements [`ChecksumAlgo`]:
//! [`crate::report`], [`crate::correct_bad_only`], [`crate::report_detailed`],
//! attestation and the CLI `checksum verify/fix/attest` all run it exactly as
//! they run a compiled algorithm. Descriptor ids may not shadow a built-in id
//! ([`crate::get`] keeps resolving built-ins unchanged).
//!
//! # Anti-brick stance
//!
//! A descriptor is a fixed-offset layout with no self-describing header, so a
//! data-defined match can never prove the image belongs to the family:
//!
//! * every result is [`Recognition::Consistent`](crate::Recognition) (the
//!   default [`ChecksumAlgo::verify_report`]), never "supported";
//! * [`correct`](ChecksumAlgo::correct) writes nothing when every block already
//!   validates. On a mismatch it refuses unless the descriptor declares
//!   `"correction": "standalone"`, which the loader only accepts for a
//!   `real-image-tested` (or better) descriptor;
//! * [`correct_with_reference`](ChecksumAlgo::correct_with_reference) corrects
//!   only when the reference is a same-length image on which **every** block
//!   validates (that proves the layout for this firmware);
//! * an `example` descriptor never writes, with or without a reference;
//! * the loader rejects layouts whose correction would be ambiguous: a stored
//!   field inside its own covered bytes, a balance word outside them, two
//!   blocks writing the same bytes, or a block whose written field lies inside
//!   an *earlier* block's coverage (correcting it afterwards would break the
//!   earlier block — order such blocks so the inner one comes first). A table's
//!   ranges are only known per image, so the same rule is re-checked on every
//!   image, and an entry whose range covers a field of its own table or of a
//!   later block refuses that image;
//! * a table must read the same layout (every entry's range and field) from the
//!   image and from the reference before a reference-gated correction writes.
//!
//! A loaded descriptor records the SHA-256 of the descriptor text it came from
//! ([`DataAlgo::descriptor_sha256`]); `opentune-attest` binds it into the
//! checksum attestation so a re-check notices a changed descriptor.
use crate::{BlockStatus, ChecksumAlgo, Fix};
use opentune_core::{Error, MemoryRegion, Result};
use serde::Deserialize;
use std::path::Path;

/// The current descriptor `schema` (adds `table` blocks and `substitute`).
pub const SCHEMA: &str = "opentune-checksum-descriptor/2";

/// The first descriptor schema: still loaded, without the `/2` features.
pub const SCHEMA_V1: &str = "opentune-checksum-descriptor/1";

/// Every JSON key and keyword the descriptor format accepts. Kept in step with
/// the parser by a unit test and with `docs/CHECKSUM-DESCRIPTORS.md` by the
/// doc-drift test.
pub const SCHEMA_KEYWORDS: &[&str] = &[
    // top level
    "schema",
    "id",
    "name",
    "family",
    "notes",
    "validation",
    "correction",
    "image_len",
    "provenance",
    "blocks",
    // provenance
    "source",
    "file",
    "commit",
    "license",
    // block
    "ranges",
    "skip",
    "algorithm",
    "stored",
    "balance",
    // algorithm
    "kind",
    "crc",
    "sum",
    "width",
    "poly",
    "init",
    "refin",
    "refout",
    "xorout",
    "word",
    "endian",
    "bits",
    "result",
    "plain",
    "ones-complement",
    "twos-complement",
    "big",
    "little",
    // stored / balance
    "offset",
    "target",
    // table blocks and substitutions (schema /2)
    "table",
    "count",
    "stride",
    "start",
    "end",
    "end_inclusive",
    "address_base",
    "disabled",
    "substitute",
    "value",
    // validation / correction values
    "example",
    "implemented",
    "synthetic-tested",
    "real-image-tested",
    "bench-tested",
    "vehicle-tested",
    "with-reference",
    "standalone",
];

/// Most blocks / ranges a descriptor may declare (a sanity bound on untrusted input).
const MAX_ITEMS: usize = 4096;

// ---------------------------------------------------------------------------
// Public descriptor model
// ---------------------------------------------------------------------------

/// The validation state a descriptor claims (the vocabulary of
/// `docs/DEVELOPMENT.md` §7), in increasing order of evidence.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Validation {
    /// Placeholder data, a worked example only: never corrects anything.
    Example,
    Implemented,
    SyntheticTested,
    RealImageTested,
    BenchTested,
    VehicleTested,
}

/// How a mismatching image may be corrected.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Correction {
    /// Only against a same-length reference image on which every block validates.
    #[default]
    WithReference,
    /// Also standalone (requires `real-image-tested` or better).
    Standalone,
}

/// Where an algorithm's facts came from. Required: an algorithm without a
/// recorded public, licence-compatible source is not accepted.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Provenance {
    /// Repository URL, document or "own black-box analysis of …".
    pub source: String,
    /// File inside the source, when there is one.
    #[serde(default)]
    pub file: Option<String>,
    /// Commit / revision the facts were read at.
    #[serde(default)]
    pub commit: Option<String>,
    /// SPDX licence of the source (or a statement for original work).
    pub license: String,
}

/// Byte order of a word or stored field.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Endian {
    Big,
    Little,
}

/// Final transform of a word sum.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SumResult {
    #[default]
    Plain,
    OnesComplement,
    TwosComplement,
}

/// A parametrised primitive.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Primitive {
    /// Rocksoft-model CRC.
    Crc {
        width: u8,
        poly: u64,
        init: u64,
        refin: bool,
        refout: bool,
        xorout: u64,
    },
    /// Wrapping word sum.
    Sum {
        word: u8,
        endian: Endian,
        bits: u8,
        init: u64,
        result: SumResult,
    },
}

impl Primitive {
    /// Result width in bits.
    pub fn bits(&self) -> u8 {
        match *self {
            Primitive::Crc { width, .. } => width,
            Primitive::Sum { bits, .. } => bits,
        }
    }

    fn mask(&self) -> u64 {
        mask(self.bits())
    }

    /// Run the primitive over `segments` of `image`, in order.
    pub fn compute(&self, image: &[u8], segments: &[(usize, usize)]) -> u64 {
        self.compute_with(image, segments, &[])
    }

    /// [`compute`](Self::compute), reading each `(offset, value)` in
    /// `substitute` as `value` instead of the image's word at that offset (word
    /// sums only; the loader rejects a substitution on a CRC).
    pub fn compute_with(
        &self,
        image: &[u8],
        segments: &[(usize, usize)],
        substitute: &[(usize, u64)],
    ) -> u64 {
        match *self {
            Primitive::Crc {
                width,
                poly,
                init,
                refin,
                refout,
                xorout,
            } => {
                let mut crc = Crc::new(width, poly, init, refin);
                for &(s, e) in segments {
                    crc.update(&image[s..e]);
                }
                crc.finish(refout, xorout)
            }
            Primitive::Sum {
                word,
                endian,
                bits,
                init,
                result,
            } => {
                let m = mask(bits);
                let w = word as usize;
                let mut acc = init & m;
                for &(s, e) in segments {
                    for (k, bytes) in image[s..e].chunks_exact(w).enumerate() {
                        let at = s + k * w;
                        let v = substitute
                            .iter()
                            .find(|&&(o, _)| o == at)
                            .map_or_else(|| read_uint(bytes, endian), |&(_, v)| v);
                        acc = acc.wrapping_add(v) & m;
                    }
                }
                match result {
                    SumResult::Plain => acc,
                    SumResult::OnesComplement => !acc & m,
                    SumResult::TwosComplement => acc.wrapping_neg() & m,
                }
            }
        }
    }
}

/// How a block keeps its result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Keep {
    /// Stored at `offset` with `endian`, width = the primitive's result width.
    Stored { offset: usize, endian: Endian },
    /// The covered sum must equal `target`; the word at `offset` balances it.
    Balance { offset: usize, target: u64 },
}

/// One protected block with fixed coverage: a `ranges` block of a descriptor,
/// or one entry of a [`TableBlock`] resolved against an image.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Block {
    pub name: String,
    /// Covered byte segments `[start, end)`, in processing order (ranges minus skips).
    pub segments: Vec<(usize, usize)>,
    pub primitive: Primitive,
    pub keep: Keep,
    /// Words read as a fixed value instead of the image's bytes: `(offset, value)`.
    pub substitute: Vec<(usize, u64)>,
}

/// A start or end address field inside a table entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AddrField {
    /// Byte offset inside the entry.
    pub at: usize,
    /// 1, 2 or 4 bytes.
    pub width: u8,
    pub endian: Endian,
}

impl AddrField {
    fn read(&self, image: &[u8], entry: usize) -> u64 {
        let s = entry + self.at;
        read_uint(&image[s..s + self.width as usize], self.endian)
    }
}

/// The checksum table a [`TableBlock`] reads its ranges from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Table {
    /// Image offset of entry 0.
    pub offset: usize,
    /// Number of entries.
    pub count: usize,
    /// Bytes from one entry to the next.
    pub stride: usize,
    pub start: AddrField,
    pub end: AddrField,
    /// The end address is the last covered byte rather than one past it.
    pub end_inclusive: bool,
    /// Offset of the stored result inside the entry (width = the result width).
    pub stored_at: usize,
    pub stored_endian: Endian,
    /// Subtracted from every start/end address to get an image offset.
    pub address_base: u64,
    /// A stored value that marks an entry as disabled (not checked).
    pub disabled: Option<u64>,
}

impl Table {
    fn entry(&self, i: usize) -> usize {
        self.offset + i * self.stride
    }

    /// One past the table's last byte.
    fn extent(&self) -> usize {
        self.entry(self.count)
    }
}

/// A block whose ranges come from a checksum table in the image.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TableBlock {
    pub name: String,
    pub table: Table,
    pub primitive: Primitive,
    pub substitute: Vec<(usize, u64)>,
}

impl TableBlock {
    fn stored_len(&self) -> usize {
        self.primitive.bits() as usize / 8
    }

    /// The stored-result field of every entry (the bytes correction writes).
    fn fields(&self) -> Vec<(usize, usize)> {
        (0..self.table.count)
            .map(|i| {
                let s = self.table.entry(i) + self.table.stored_at;
                (s, s + self.stored_len())
            })
            .collect()
    }

    /// The start/end address fields of every entry (never written).
    fn address_fields(&self) -> Vec<(usize, usize)> {
        let t = &self.table;
        (0..t.count)
            .flat_map(|i| {
                [t.start, t.end].map(|f| {
                    let s = t.entry(i) + f.at;
                    (s, s + f.width as usize)
                })
            })
            .collect()
    }

    /// Resolve the table on `image` (already checked to hold the whole table)
    /// into one stored [`Block`] per enabled entry. `Err` names the entry that
    /// cannot be interpreted unambiguously.
    fn entries(&self, image: &[u8]) -> std::result::Result<Vec<Block>, String> {
        let t = &self.table;
        let n = self.stored_len();
        let mut out = Vec::new();
        let mut empty_seen = false;
        for i in 0..t.count {
            let base = t.entry(i);
            let (raw_s, raw_e) = (t.start.read(image, base), t.end.read(image, base));
            let field = base + t.stored_at;
            let stored = read_uint(&image[field..field + n], t.stored_endian);
            let at = |msg: String| format!("table `{}` entry {i}: {msg}", self.name);
            if raw_s == 0 && raw_e == 0 {
                if let Some(d) = t.disabled {
                    if stored != d {
                        return Err(at(format!(
                            "an empty slot (start = end = 0) whose stored value {stored:#X} is \
                             not the disabled marker {d:#X}"
                        )));
                    }
                }
                empty_seen = true;
                continue;
            }
            if t.disabled == Some(stored) {
                continue;
            }
            if empty_seen {
                return Err(at(
                    "an enabled entry after an empty slot (empty slots must be \
                     trailing)"
                        .into(),
                ));
            }
            let (Some(s), Some(e)) = (
                raw_s.checked_sub(t.address_base),
                raw_e.checked_sub(t.address_base),
            ) else {
                return Err(at(format!(
                    "address {raw_s:#X}..{raw_e:#X} lies below address_base {:#X}",
                    t.address_base
                )));
            };
            let e = e + t.end_inclusive as u64;
            if s == 0 {
                return Err(at(
                    "the range starts at image offset 0, which an empty slot also reads as; \
                     ambiguous"
                        .into(),
                ));
            }
            if s >= e {
                return Err(at(format!("empty or reversed range {s:#X}..{e:#X}")));
            }
            if e > image.len() as u64 {
                return Err(at(format!(
                    "range {s:#X}..{e:#X} runs past the image end {:#X}",
                    image.len()
                )));
            }
            let (s, e) = (s as usize, e as usize);
            if let Primitive::Sum { word, .. } = self.primitive {
                let w = word as usize;
                if (e - s) % w != 0 {
                    return Err(at(format!(
                        "range {s:#X}..{e:#X} is not a whole number of {w}-byte words"
                    )));
                }
                if let Some(&(o, _)) = self
                    .substitute
                    .iter()
                    .find(|&&(o, _)| o < e && s < o + w && (o < s || (o - s) % w != 0))
                {
                    return Err(at(format!(
                        "substitute word {o:#X} is not on the {w}-byte word grid of range \
                         {s:#X}..{e:#X}"
                    )));
                }
            }
            out.push(Block {
                name: format!("{}[{i}]", self.name),
                segments: vec![(s, e)],
                primitive: self.primitive,
                keep: Keep::Stored {
                    offset: field,
                    endian: t.stored_endian,
                },
                substitute: self.substitute.clone(),
            });
        }
        Ok(out)
    }
}

/// One block as a descriptor declares it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BlockDef {
    /// Fixed `ranges`.
    Fixed(Block),
    /// Ranges read from a checksum table in the image.
    Table(TableBlock),
}

impl BlockDef {
    pub fn name(&self) -> &str {
        match self {
            BlockDef::Fixed(b) => &b.name,
            BlockDef::Table(t) => &t.name,
        }
    }

    /// The bytes correction may write.
    fn written(&self) -> Vec<(usize, usize)> {
        match self {
            BlockDef::Fixed(b) => vec![b.field()],
            BlockDef::Table(t) => t.fields(),
        }
    }

    /// Bytes correction must never change: a table's address fields.
    fn structure(&self) -> Vec<(usize, usize)> {
        match self {
            BlockDef::Fixed(_) => Vec::new(),
            BlockDef::Table(t) => t.address_fields(),
        }
    }

    /// Whether the coverage (known at load time) includes any byte of `f`.
    /// A table's coverage is only known per image, so it answers `false` and
    /// the rule is re-checked in [`DataAlgo::resolve`].
    fn static_covers(&self, f: (usize, usize)) -> bool {
        match self {
            BlockDef::Fixed(b) => b.covers(f),
            BlockDef::Table(_) => false,
        }
    }

    fn extent(&self) -> usize {
        match self {
            BlockDef::Fixed(b) => b.extent(),
            BlockDef::Table(t) => t.table.extent(),
        }
    }

    fn substitute(&self) -> &[(usize, u64)] {
        match self {
            BlockDef::Fixed(b) => &b.substitute,
            BlockDef::Table(t) => &t.substitute,
        }
    }
}

fn overlaps(a: (usize, usize), b: (usize, usize)) -> bool {
    a.0 < b.1 && b.0 < a.1
}

impl Block {
    /// The bytes this block writes when corrected.
    pub fn field(&self) -> (usize, usize) {
        let len = match (&self.keep, &self.primitive) {
            (Keep::Balance { .. }, Primitive::Sum { word, .. }) => *word as usize,
            _ => self.primitive.bits() as usize / 8,
        };
        let off = match self.keep {
            Keep::Stored { offset, .. } | Keep::Balance { offset, .. } => offset,
        };
        (off, off + len)
    }

    /// One past the last byte the block reads or writes.
    fn extent(&self) -> usize {
        self.segments
            .iter()
            .map(|&(_, e)| e)
            .chain(std::iter::once(self.field().1))
            .max()
            .unwrap_or(0)
    }

    fn covers(&self, (fs, fe): (usize, usize)) -> bool {
        self.segments.iter().any(|&(s, e)| fs < e && s < fe)
    }

    /// `(stored, computed, ok)` on `image` (which must be at least `extent` long).
    fn eval(&self, image: &[u8]) -> (u64, u64, bool) {
        match (&self.keep, &self.primitive) {
            (Keep::Stored { offset, endian }, p) => {
                let n = p.bits() as usize / 8;
                let stored = read_uint(&image[*offset..offset + n], *endian);
                let computed = p.compute_with(image, &self.segments, &self.substitute);
                (stored, computed, stored == computed)
            }
            (Keep::Balance { offset, target }, p) => {
                let Primitive::Sum { word, endian, .. } = *p else {
                    unreachable!("loader rejects a CRC balance")
                };
                let m = p.mask();
                let bal = read_uint(&image[*offset..offset + word as usize], endian);
                let sum = p.compute_with(image, &self.segments, &self.substitute);
                let required = bal.wrapping_add(target.wrapping_sub(sum)) & m;
                (bal, required, sum == *target)
            }
        }
    }

    fn write(&self, image: &mut [u8], value: u64) {
        let (s, e) = self.field();
        let endian = match (&self.keep, &self.primitive) {
            (Keep::Stored { endian, .. }, _) => *endian,
            (_, Primitive::Sum { endian, .. }) => *endian,
            _ => unreachable!("loader rejects a CRC balance"),
        };
        write_uint(&mut image[s..e], value, endian);
    }

    fn span(&self) -> MemoryRegion {
        let s = self.segments.first().map_or(0, |x| x.0);
        let e = self.segments.iter().map(|x| x.1).max().unwrap_or(s);
        MemoryRegion::new(s as u32, (e - s) as u32)
    }
}

/// A checksum algorithm loaded from a JSON descriptor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DataAlgo {
    pub id: String,
    pub name: String,
    pub family: String,
    pub notes: String,
    pub validation: Validation,
    pub correction: Correction,
    /// The exact image length the layout applies to, when declared.
    pub image_len: Option<usize>,
    pub provenance: Provenance,
    pub blocks: Vec<BlockDef>,
    /// SHA-256 (lower-case hex) of the descriptor text this algorithm was
    /// parsed from: the whole file for [`load_file`], `text` for
    /// [`parse_json`] / [`DataAlgo::from_json`].
    pub descriptor_sha256: String,
}

/// One block resolved against an image: the index of the [`BlockDef`] it came
/// from and its fixed coverage.
pub type Resolved = Vec<(usize, Block)>;

impl DataAlgo {
    /// Parse one descriptor object.
    pub fn from_json(text: &str) -> Result<Self> {
        let raw: RawDescriptor = serde_json::from_str(text).map_err(cfg_err)?;
        raw.build(digest(text))
    }

    /// Whether correcting an edited image needs a validating reference.
    pub fn needs_reference(&self) -> bool {
        self.correction == Correction::WithReference
    }

    /// One past the last byte any block's fixed part touches.
    fn extent(&self) -> usize {
        self.blocks.iter().map(BlockDef::extent).max().unwrap_or(0)
    }

    fn refuse(&self, msg: impl std::fmt::Display) -> Error {
        Error::Unsupported(format!("{}: {msg}; refusing", self.id))
    }

    fn check_len(&self, image: &[u8]) -> Result<()> {
        if let Some(n) = self.image_len {
            if image.len() != n {
                return Err(Error::Unsupported(format!(
                    "{}: image is {:#X} bytes but the descriptor applies only to {n:#X}-byte \
                     images; refusing to guess",
                    self.id,
                    image.len()
                )));
            }
        }
        if image.len() < self.extent() {
            return Err(Error::Unsupported(format!(
                "{}: image is {:#X} bytes, too short for the descriptor (needs {:#X})",
                self.id,
                image.len(),
                self.extent()
            )));
        }
        Ok(())
    }

    /// Every block with its coverage on `image`, in correction order: fixed
    /// blocks as declared, table blocks as one block per enabled entry. Refuses
    /// an image whose table cannot be read unambiguously, or on which a table
    /// entry covers a field that is written after it (its own table's, or a
    /// later block's): correcting that would break the entry again.
    pub fn resolve(&self, image: &[u8]) -> Result<Resolved> {
        self.check_len(image)?;
        let mut out: Resolved = Vec::new();
        for (i, def) in self.blocks.iter().enumerate() {
            match def {
                BlockDef::Fixed(b) => out.push((i, b.clone())),
                BlockDef::Table(t) => {
                    for b in t.entries(image).map_err(|m| self.refuse(m))? {
                        out.push((i, b));
                    }
                }
            }
        }
        let is_table = |i: usize| matches!(self.blocks[i], BlockDef::Table(_));
        for (oa, a) in &out {
            for (ob, b) in &out {
                // Two fixed blocks were already checked when loading.
                if !is_table(*oa) && !is_table(*ob) {
                    continue;
                }
                if ob >= oa && a.covers(b.field()) {
                    return Err(self.refuse(format!(
                        "on this image `{}` covers the field of `{}`, which is written after \
                         it (or at the same time); the correction would be ambiguous",
                        a.name, b.name
                    )));
                }
            }
        }
        Ok(out)
    }

    fn all_ok(blocks: &Resolved, image: &[u8]) -> bool {
        blocks.iter().all(|(_, b)| b.eval(image).2)
    }

    /// Correct every mismatching block in order (no gating: callers gate it).
    fn fix(blocks: &Resolved, image: &mut [u8]) -> Vec<Fix> {
        let mut fixes = Vec::new();
        for (_, b) in blocks {
            let (old, new, ok) = b.eval(image);
            if !ok {
                b.write(image, new);
                fixes.push(Fix {
                    name: b.name.clone(),
                    offset: b.field().0 as u32,
                    old,
                    new,
                });
            }
        }
        fixes
    }

    /// Resolve and correct every mismatching block, ungated (tests build valid
    /// images with it).
    #[cfg(test)]
    fn fix_all(&self, image: &mut [u8]) -> Result<Vec<Fix>> {
        let blocks = self.resolve(image)?;
        Ok(Self::fix(&blocks, image))
    }

    fn refuse_example(&self) -> Result<()> {
        if self.validation == Validation::Example {
            return Err(Error::Unsupported(format!(
                "{}: an `example` descriptor is placeholder data and never writes",
                self.id
            )));
        }
        Ok(())
    }
}

/// One resolved block's origin, coverage and written field.
type LayoutEntry<'a> = (usize, &'a [(usize, usize)], (usize, usize));

/// Coverage and written field of every resolved block, to compare layouts.
fn layout(blocks: &Resolved) -> Vec<LayoutEntry<'_>> {
    blocks
        .iter()
        .map(|(o, b)| (*o, b.segments.as_slice(), b.field()))
        .collect()
}

impl ChecksumAlgo for DataAlgo {
    fn id(&self) -> &str {
        &self.id
    }

    fn verify(&self, image: &[u8]) -> Result<Vec<BlockStatus>> {
        Ok(self
            .resolve(image)?
            .iter()
            .map(|(_, b)| {
                let (stored, computed, ok) = b.eval(image);
                BlockStatus {
                    name: b.name.clone(),
                    region: b.span(),
                    stored,
                    computed,
                    ok,
                }
            })
            .collect())
    }

    fn correct(&self, image: &mut [u8]) -> Result<Vec<Fix>> {
        let blocks = self.resolve(image)?;
        if Self::all_ok(&blocks, image) {
            return Ok(Vec::new());
        }
        self.refuse_example()?;
        if self.correction != Correction::Standalone {
            return Err(Error::Unsupported(format!(
                "{}: checksum does not match and no reference was given. A data-defined \
                 fixed-offset layout cannot tell an edited image from a different firmware, \
                 so nothing is written. Correct against your own untouched stock image \
                 (correct with a reference)",
                self.id
            )));
        }
        Ok(Self::fix(&blocks, image))
    }

    fn correct_with_reference(&self, image: &mut [u8], reference: &[u8]) -> Result<Vec<Fix>> {
        let blocks = self.resolve(image)?;
        if Self::all_ok(&blocks, image) {
            return Ok(Vec::new());
        }
        self.refuse_example()?;
        let proven = reference.len() == image.len()
            && self
                .resolve(reference)
                .is_ok_and(|r| Self::all_ok(&r, reference) && layout(&r) == layout(&blocks));
        if !proven {
            return Err(Error::Unsupported(format!(
                "{}: the reference is not a same-length image on which every block \
                 validates with the same layout (table ranges) as this image; it cannot \
                 prove the layout, refusing to correct",
                self.id
            )));
        }
        Ok(Self::fix(&blocks, image))
    }

    fn descriptor_sha256(&self) -> Option<String> {
        Some(self.descriptor_sha256.clone())
    }
}

fn digest(text: &str) -> String {
    opentune_core::hash::sha256_hex(text.as_bytes())
}

// ---------------------------------------------------------------------------
// Loading
// ---------------------------------------------------------------------------

/// Parse descriptor text: one descriptor object or an array of them. Ids must
/// be unique and must not shadow a built-in algorithm.
pub fn parse_json(text: &str) -> Result<Vec<DataAlgo>> {
    let value: serde_json::Value = serde_json::from_str(text).map_err(cfg_err)?;
    let items = match value {
        serde_json::Value::Array(v) => v,
        v => vec![v],
    };
    if items.is_empty() || items.len() > MAX_ITEMS {
        return Err(Error::Config("descriptor file holds no descriptors".into()));
    }
    let sha = digest(text);
    let mut out: Vec<DataAlgo> = Vec::with_capacity(items.len());
    for item in items {
        let raw: RawDescriptor = serde_json::from_value(item).map_err(cfg_err)?;
        let algo = raw.build(sha.clone())?;
        if out.iter().any(|a| a.id == algo.id) {
            return Err(Error::Config(format!(
                "duplicate descriptor id `{}`",
                algo.id
            )));
        }
        out.push(algo);
    }
    Ok(out)
}

/// Read and parse a descriptor file (see [`parse_json`]).
pub fn load_file(path: &Path) -> Result<Vec<DataAlgo>> {
    let text = std::fs::read_to_string(path)
        .map_err(|e| Error::Config(format!("read {}: {e}", path.display())))?;
    parse_json(&text).map_err(|e| Error::Config(format!("{}: {e}", path.display())))
}

/// Load the one descriptor a file selects: `id` picks it from a multi-descriptor
/// file; without `id` the file must hold exactly one.
pub fn load_one(path: &Path, id: Option<&str>) -> Result<DataAlgo> {
    let mut all = load_file(path)?;
    match id {
        Some(id) => all.into_iter().find(|a| a.id == id).ok_or_else(|| {
            Error::Config(format!("{}: no descriptor with id `{id}`", path.display()))
        }),
        None if all.len() == 1 => Ok(all.remove(0)),
        None => Err(Error::Config(format!(
            "{} holds {} descriptors; select one with `#ID` ({})",
            path.display(),
            all.len(),
            all.iter()
                .map(|a| a.id.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        ))),
    }
}

/// Resolve a CLI-style spec `file:PATH` or `file:PATH#ID` to its descriptor.
/// Returns `None` when `spec` does not start with `file:`.
pub fn resolve_spec(spec: &str) -> Option<Result<DataAlgo>> {
    let rest = spec.strip_prefix("file:")?;
    let (path, id) = match rest.rsplit_once('#') {
        Some((p, id)) if !id.is_empty() => (p, Some(id)),
        _ => (rest, None),
    };
    Some(load_one(Path::new(path), id))
}

// ---------------------------------------------------------------------------
// Raw (serde) form and validation
// ---------------------------------------------------------------------------

/// A number written as a JSON integer or a string (`"0x7FFF0"`, `"1024"`,
/// underscores allowed).
#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
enum Num {
    Int(u64),
    Str(String),
}

impl Num {
    fn get(&self, what: &str) -> Result<u64> {
        match self {
            Num::Int(v) => Ok(*v),
            Num::Str(s) => {
                let t: String = s.trim().chars().filter(|&c| c != '_').collect();
                let parsed = match t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")) {
                    Some(hex) => u64::from_str_radix(hex, 16),
                    None => t.parse::<u64>(),
                };
                parsed.map_err(|_| Error::Config(format!("{what}: `{s}` is not a number")))
            }
        }
    }

    /// A byte offset / length (must fit a 32-bit address).
    fn offset(&self, what: &str) -> Result<usize> {
        let v = self.get(what)?;
        if v > u32::MAX as u64 {
            return Err(Error::Config(format!("{what}: {v:#X} exceeds 32 bits")));
        }
        Ok(v as usize)
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawDescriptor {
    schema: String,
    id: String,
    name: String,
    family: String,
    #[serde(default)]
    notes: String,
    validation: Validation,
    #[serde(default)]
    correction: Correction,
    #[serde(default)]
    image_len: Option<Num>,
    provenance: Provenance,
    blocks: Vec<RawBlock>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawBlock {
    name: String,
    #[serde(default)]
    ranges: Vec<[Num; 2]>,
    #[serde(default)]
    skip: Vec<[Num; 2]>,
    #[serde(default)]
    table: Option<RawTable>,
    algorithm: RawAlgorithm,
    #[serde(default)]
    stored: Option<RawStored>,
    #[serde(default)]
    balance: Option<RawBalance>,
    #[serde(default)]
    substitute: Vec<RawSubstitute>,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case", deny_unknown_fields)]
enum RawAlgorithm {
    Crc {
        width: u8,
        poly: Num,
        init: Num,
        refin: bool,
        refout: bool,
        xorout: Num,
    },
    Sum {
        word: u8,
        #[serde(default)]
        endian: Option<Endian>,
        #[serde(default)]
        bits: Option<u8>,
        #[serde(default)]
        init: Option<Num>,
        #[serde(default)]
        result: SumResult,
    },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawStored {
    offset: Num,
    endian: Endian,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawBalance {
    offset: Num,
    target: Num,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawTable {
    offset: Num,
    count: Num,
    stride: Num,
    start: RawAddr,
    end: RawAddr,
    #[serde(default)]
    end_inclusive: bool,
    stored: RawStored,
    #[serde(default)]
    address_base: Option<Num>,
    #[serde(default)]
    disabled: Option<Num>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawAddr {
    offset: Num,
    width: u8,
    endian: Endian,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawSubstitute {
    offset: Num,
    value: Num,
}

fn cfg_err(e: serde_json::Error) -> Error {
    Error::Config(format!("checksum descriptor: {e}"))
}

fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
        && !id.starts_with('-')
}

impl RawDescriptor {
    fn build(self, descriptor_sha256: String) -> Result<DataAlgo> {
        let id = self.id;
        let bad = |msg: String| Error::Config(format!("descriptor `{id}`: {msg}"));
        let v2 = self.schema == SCHEMA;
        if !v2 && self.schema != SCHEMA_V1 {
            return Err(bad(format!(
                "schema is `{}`, expected `{SCHEMA}` (or `{SCHEMA_V1}`)",
                self.schema
            )));
        }
        if !valid_id(&id) {
            return Err(bad(
                "id must be 1-64 chars of lowercase ASCII letters, digits and `-`".into(),
            ));
        }
        if crate::get(&id).is_some() {
            return Err(bad(
                "id is a built-in algorithm id; a descriptor may not shadow it".into(),
            ));
        }
        if self.name.trim().is_empty() || self.family.trim().is_empty() {
            return Err(bad("name and family must not be empty".into()));
        }
        if self.provenance.source.trim().is_empty() || self.provenance.license.trim().is_empty() {
            return Err(bad(
                "provenance.source and provenance.license are required".into()
            ));
        }
        if self.correction == Correction::Standalone
            && self.validation < Validation::RealImageTested
        {
            return Err(bad(
                "`standalone` correction requires validation `real-image-tested` or better".into(),
            ));
        }
        if self.blocks.is_empty() || self.blocks.len() > MAX_ITEMS {
            return Err(bad("blocks must list 1..=4096 blocks".into()));
        }
        let image_len = match &self.image_len {
            Some(n) => Some(n.offset("image_len").map_err(|e| bad(e.to_string()))?),
            None => None,
        };

        let mut blocks: Vec<BlockDef> = Vec::with_capacity(self.blocks.len());
        for rb in self.blocks {
            if !v2 && (rb.table.is_some() || !rb.substitute.is_empty()) {
                return Err(bad(format!(
                    "block `{}`: `table` and `substitute` need schema `{SCHEMA}`",
                    rb.name
                )));
            }
            let b = rb.build().map_err(|e| bad(e.to_string()))?;
            if blocks.iter().any(|o| o.name() == b.name()) {
                return Err(bad(format!("duplicate block name `{}`", b.name())));
            }
            let (written, structure) = (b.written(), b.structure());
            let hits = |a: &[(usize, usize)], c: &[(usize, usize)]| {
                a.iter().any(|&x| c.iter().any(|&y| overlaps(x, y)))
            };
            for earlier in &blocks {
                if hits(&written, &earlier.written()) {
                    return Err(bad(format!(
                        "blocks `{}` and `{}` write overlapping bytes",
                        earlier.name(),
                        b.name()
                    )));
                }
                if written.iter().any(|&f| earlier.static_covers(f)) {
                    return Err(bad(format!(
                        "block `{}` writes inside the coverage of the earlier block `{}`; \
                         list `{}` first so its field is settled before `{}` is computed",
                        b.name(),
                        earlier.name(),
                        b.name(),
                        earlier.name()
                    )));
                }
                if hits(&written, &earlier.structure()) || hits(&earlier.written(), &structure) {
                    return Err(bad(format!(
                        "blocks `{}` and `{}`: one writes into the other's checksum-table \
                         addresses",
                        earlier.name(),
                        b.name()
                    )));
                }
            }
            if let Some(n) = image_len {
                if b.extent() > n {
                    return Err(bad(format!(
                        "block `{}` reaches {:#X}, past image_len {n:#X}",
                        b.name(),
                        b.extent()
                    )));
                }
            }
            blocks.push(b);
        }
        // A substituted word is read as a constant; it must not be one that
        // correction writes (the written value would be ignored).
        for b in &blocks {
            let w = match b {
                BlockDef::Fixed(x) => x.primitive,
                BlockDef::Table(t) => t.primitive,
            };
            let Primitive::Sum { word, .. } = w else {
                continue;
            };
            for &(o, _) in b.substitute() {
                let f = (o, o + word as usize);
                if blocks
                    .iter()
                    .any(|x| x.written().iter().any(|&g| overlaps(f, g)))
                {
                    return Err(bad(format!(
                        "block `{}`: substitute word {o:#X} is a field that correction writes",
                        b.name()
                    )));
                }
            }
        }

        Ok(DataAlgo {
            id,
            name: self.name,
            family: self.family,
            notes: self.notes,
            validation: self.validation,
            correction: self.correction,
            image_len,
            provenance: self.provenance,
            blocks,
            descriptor_sha256,
        })
    }
}

fn build_primitive(alg: RawAlgorithm) -> Result<Primitive> {
    Ok(match alg {
        RawAlgorithm::Crc {
            width,
            poly,
            init,
            refin,
            refout,
            xorout,
        } => {
            if ![8, 16, 32].contains(&width) {
                return Err(Error::Config("crc width must be 8, 16 or 32".into()));
            }
            let m = mask(width);
            let get = |n: &Num, what: &str| -> Result<u64> {
                let v = n.get(what)?;
                if v & !m != 0 {
                    return Err(Error::Config(format!(
                        "{what} {v:#X} is wider than {width} bits"
                    )));
                }
                Ok(v)
            };
            let poly = get(&poly, "poly")?;
            if poly & 1 == 0 {
                return Err(Error::Config(
                    "poly must be the normal (unreflected) form with bit 0 set".into(),
                ));
            }
            Primitive::Crc {
                width,
                poly,
                init: get(&init, "init")?,
                refin,
                refout,
                xorout: get(&xorout, "xorout")?,
            }
        }
        RawAlgorithm::Sum {
            word,
            endian,
            bits,
            init,
            result,
        } => {
            if ![1, 2, 4].contains(&word) {
                return Err(Error::Config("sum word must be 1, 2 or 4 bytes".into()));
            }
            let endian = match (word, endian) {
                (_, Some(e)) => e,
                (1, None) => Endian::Big,
                _ => {
                    return Err(Error::Config(
                        "a multi-byte sum word needs an endian".into(),
                    ))
                }
            };
            let bits = bits.unwrap_or(word * 8);
            if ![8, 16, 32].contains(&bits) || bits < word * 8 {
                return Err(Error::Config(
                    "sum bits must be 8, 16 or 32 and at least the word width".into(),
                ));
            }
            let init = match init {
                Some(n) => n.get("init")?,
                None => 0,
            };
            if init & !mask(bits) != 0 {
                return Err(Error::Config(format!(
                    "init {init:#X} is wider than {bits} bits"
                )));
            }
            Primitive::Sum {
                word,
                endian,
                bits,
                init,
                result,
            }
        }
    })
}

fn build_table(t: RawTable, primitive: &Primitive) -> Result<Table> {
    let offset = t.offset.offset("table.offset")?;
    let count = t.count.offset("table.count")?;
    let stride = t.stride.offset("table.stride")?;
    if count == 0 || count > MAX_ITEMS {
        return Err(Error::Config("table.count must be 1..=4096".into()));
    }
    if stride == 0 {
        return Err(Error::Config("table.stride must not be 0".into()));
    }
    let addr = |a: RawAddr, what: &str| -> Result<AddrField> {
        if ![1, 2, 4].contains(&a.width) {
            return Err(Error::Config(format!("{what}.width must be 1, 2 or 4")));
        }
        Ok(AddrField {
            at: a.offset.offset(&format!("{what}.offset"))?,
            width: a.width,
            endian: a.endian,
        })
    };
    let start = addr(t.start, "table.start")?;
    let end = addr(t.end, "table.end")?;
    let stored_at = t.stored.offset.offset("table.stored.offset")?;
    let n = primitive.bits() as usize / 8;
    let fields = [
        ("start", start.at, start.width as usize),
        ("end", end.at, end.width as usize),
        ("stored", stored_at, n),
    ];
    for (i, &(what, at, w)) in fields.iter().enumerate() {
        if at + w > stride {
            return Err(Error::Config(format!(
                "table.{what} ({w} bytes at {at:#X}) does not fit the {stride}-byte stride"
            )));
        }
        for &(other, oat, ow) in &fields[i + 1..] {
            if overlaps((at, at + w), (oat, oat + ow)) {
                return Err(Error::Config(format!(
                    "table.{what} and table.{other} overlap inside an entry"
                )));
            }
        }
    }
    let fits = count
        .checked_mul(stride)
        .and_then(|x| x.checked_add(offset))
        .is_some_and(|x| x <= u32::MAX as usize);
    if !fits {
        return Err(Error::Config("the table runs past 32-bit addresses".into()));
    }
    let address_base = match t.address_base {
        Some(n) => n.offset("table.address_base")? as u64,
        None => 0,
    };
    let disabled = match t.disabled {
        Some(n) => {
            let v = n.get("table.disabled")?;
            if v & !primitive.mask() != 0 {
                return Err(Error::Config(format!(
                    "table.disabled {v:#X} is wider than the {}-bit result",
                    primitive.bits()
                )));
            }
            Some(v)
        }
        None => None,
    };
    Ok(Table {
        offset,
        count,
        stride,
        start,
        end,
        end_inclusive: t.end_inclusive,
        stored_at,
        stored_endian: t.stored.endian,
        address_base,
        disabled,
    })
}

impl RawBlock {
    fn build(self) -> Result<BlockDef> {
        let name = self.name;
        let bad = |msg: String| Error::Config(format!("block `{name}`: {msg}"));
        if name.trim().is_empty() {
            return Err(Error::Config("a block has an empty name".into()));
        }
        let primitive = build_primitive(self.algorithm).map_err(|e| bad(e.to_string()))?;

        if self.substitute.len() > MAX_ITEMS {
            return Err(bad("substitute lists more than 4096 words".into()));
        }
        let mut substitute: Vec<(usize, u64)> = Vec::with_capacity(self.substitute.len());
        if !self.substitute.is_empty() {
            let Primitive::Sum { word, .. } = primitive else {
                return Err(bad("`substitute` needs a `sum` algorithm".into()));
            };
            for s in &self.substitute {
                let o = s
                    .offset
                    .offset("substitute.offset")
                    .map_err(|e| bad(e.to_string()))?;
                let v = s
                    .value
                    .get("substitute.value")
                    .map_err(|e| bad(e.to_string()))?;
                if v & !mask(word * 8) != 0 {
                    return Err(bad(format!(
                        "substitute value {v:#X} is wider than the {word}-byte word"
                    )));
                }
                if substitute
                    .iter()
                    .any(|&(p, _)| overlaps((p, p + word as usize), (o, o + word as usize)))
                {
                    return Err(bad(format!("substitute words overlap at {o:#X}")));
                }
                substitute.push((o, v));
            }
        }

        if let Some(t) = self.table {
            if !self.ranges.is_empty()
                || !self.skip.is_empty()
                || self.stored.is_some()
                || self.balance.is_some()
            {
                return Err(bad(
                    "a `table` block takes no `ranges`, `skip`, `stored` or `balance`: the \
                     table supplies them"
                        .into(),
                ));
            }
            let table = build_table(t, &primitive).map_err(|e| bad(e.to_string()))?;
            return Ok(BlockDef::Table(TableBlock {
                name,
                table,
                primitive,
                substitute,
            }));
        }

        if self.ranges.is_empty() || self.ranges.len() > MAX_ITEMS || self.skip.len() > MAX_ITEMS {
            return Err(bad("ranges must list 1..=4096 ranges".into()));
        }
        let pairs = |list: &[[Num; 2]], what: &str| -> Result<Vec<(usize, usize)>> {
            list.iter()
                .map(|[s, e]| {
                    let (s, e) = (s.offset(what)?, e.offset(what)?);
                    if s >= e {
                        return Err(Error::Config(format!(
                            "{what} [{s:#X}, {e:#X}) is empty (end is exclusive)"
                        )));
                    }
                    Ok((s, e))
                })
                .collect()
        };
        let ranges = pairs(&self.ranges, "ranges").map_err(|e| bad(e.to_string()))?;
        let skips = pairs(&self.skip, "skip").map_err(|e| bad(e.to_string()))?;
        for (i, a) in ranges.iter().enumerate() {
            for b in &ranges[i + 1..] {
                if overlaps(*a, *b) {
                    return Err(bad("ranges overlap".into()));
                }
            }
        }
        for s in &skips {
            if !ranges.iter().any(|r| s.0 >= r.0 && s.1 <= r.1) {
                return Err(bad(format!(
                    "skip [{:#X}, {:#X}) does not lie inside one range",
                    s.0, s.1
                )));
            }
        }
        // ranges minus skips, keeping the declared range order.
        let mut segments = Vec::new();
        for &(rs, re) in &ranges {
            let mut inner: Vec<_> = skips
                .iter()
                .copied()
                .filter(|&(s, e)| s >= rs && e <= re)
                .collect();
            inner.sort_unstable();
            let mut cur = rs;
            for (s, e) in inner {
                if s < cur {
                    return Err(bad("skip regions overlap".into()));
                }
                if s > cur {
                    segments.push((cur, s));
                }
                cur = e;
            }
            if cur < re {
                segments.push((cur, re));
            }
        }
        if segments.is_empty() {
            return Err(bad("the skips remove every covered byte".into()));
        }
        if let Primitive::Sum { word, .. } = primitive {
            let w = word as usize;
            for &(s, e) in &segments {
                if (e - s) % w != 0 {
                    return Err(bad(format!(
                        "covered segment [{s:#X}, {e:#X}) is not a whole number of \
                         {word}-byte words"
                    )));
                }
            }
            for &(o, _) in &substitute {
                let on_grid = segments
                    .iter()
                    .any(|&(s, e)| o >= s && o + w <= e && (o - s) % w == 0);
                if !on_grid {
                    return Err(bad(format!(
                        "substitute word {o:#X} is not a whole word inside the covered bytes"
                    )));
                }
            }
        }

        let keep = match (self.stored, self.balance) {
            (Some(st), None) => Keep::Stored {
                offset: st
                    .offset
                    .offset("stored.offset")
                    .map_err(|e| bad(e.to_string()))?,
                endian: st.endian,
            },
            (None, Some(bal)) => {
                let offset = bal
                    .offset
                    .offset("balance.offset")
                    .map_err(|e| bad(e.to_string()))?;
                let target = bal
                    .target
                    .get("balance.target")
                    .map_err(|e| bad(e.to_string()))?;
                let Primitive::Sum {
                    word, bits, result, ..
                } = primitive
                else {
                    return Err(bad("a balance word needs a `sum` algorithm".into()));
                };
                if result != SumResult::Plain || bits != word * 8 {
                    return Err(bad(
                        "a balance word needs a plain sum whose bits equal the word width".into(),
                    ));
                }
                if target & !mask(bits) != 0 {
                    return Err(bad(format!(
                        "balance.target {target:#X} is wider than {bits} bits"
                    )));
                }
                let w = word as usize;
                let on_grid = segments
                    .iter()
                    .any(|&(s, e)| offset >= s && offset + w <= e && (offset - s) % w == 0);
                if !on_grid {
                    return Err(bad(format!(
                        "balance.offset {offset:#X} is not a whole word inside the covered bytes"
                    )));
                }
                Keep::Balance { offset, target }
            }
            _ => {
                return Err(bad(
                    "exactly one of `stored` or `balance` must be given (or a `table`)".into(),
                ))
            }
        };

        let block = Block {
            name: name.clone(),
            segments,
            primitive,
            keep,
            substitute,
        };
        if matches!(block.keep, Keep::Stored { .. }) && block.covers(block.field()) {
            return Err(bad(
                "the stored field lies inside its own covered bytes; add a `skip` for it".into(),
            ));
        }
        Ok(BlockDef::Fixed(block))
    }
}

// ---------------------------------------------------------------------------
// Primitives
// ---------------------------------------------------------------------------

fn mask(bits: u8) -> u64 {
    if bits >= 64 {
        u64::MAX
    } else {
        (1u64 << bits) - 1
    }
}

fn read_uint(bytes: &[u8], endian: Endian) -> u64 {
    let it = bytes.iter().map(|&b| b as u64);
    match endian {
        Endian::Big => it.fold(0, |acc, b| (acc << 8) | b),
        Endian::Little => it.rev().fold(0, |acc, b| (acc << 8) | b),
    }
}

fn write_uint(out: &mut [u8], value: u64, endian: Endian) {
    let n = out.len();
    for (i, slot) in out.iter_mut().enumerate() {
        let shift = match endian {
            Endian::Big => 8 * (n - 1 - i),
            Endian::Little => 8 * i,
        };
        *slot = (value >> shift) as u8;
    }
}

fn reflect(v: u64, bits: u8) -> u64 {
    v.reverse_bits() >> (64 - bits as u32)
}

/// Table-driven, MSB-first Rocksoft-model CRC (width 8..=32).
struct Crc {
    width: u8,
    refin: bool,
    reg: u64,
    table: [u64; 256],
}

impl Crc {
    fn new(width: u8, poly: u64, init: u64, refin: bool) -> Self {
        let m = mask(width);
        let top = 1u64 << (width - 1);
        let mut table = [0u64; 256];
        for (i, slot) in table.iter_mut().enumerate() {
            let mut r = (i as u64) << (width - 8);
            for _ in 0..8 {
                r = if r & top != 0 {
                    ((r << 1) ^ poly) & m
                } else {
                    (r << 1) & m
                };
            }
            *slot = r;
        }
        Crc {
            width,
            refin,
            reg: init & m,
            table,
        }
    }

    fn update(&mut self, data: &[u8]) {
        let m = mask(self.width);
        let sh = self.width - 8;
        for &b in data {
            let b = if self.refin { b.reverse_bits() } else { b };
            let idx = (((self.reg >> sh) as u8) ^ b) as usize;
            self.reg = ((self.reg << 8) & m) ^ self.table[idx];
        }
    }

    fn finish(&self, refout: bool, xorout: u64) -> u64 {
        let r = if refout {
            reflect(self.reg, self.width)
        } else {
            self.reg
        };
        (r ^ xorout) & mask(self.width)
    }
}

/// Compute a Rocksoft-model CRC directly (exposed for tests and tools).
pub fn crc(
    data: &[u8],
    width: u8,
    poly: u64,
    init: u64,
    refin: bool,
    refout: bool,
    xorout: u64,
) -> u64 {
    assert!([8, 16, 32].contains(&width), "width must be 8, 16 or 32");
    let mut c = Crc::new(width, poly, init, refin);
    c.update(data);
    c.finish(refout, xorout)
}

#[cfg(test)]
mod tests {
    use super::*;

    const CHECK: &[u8] = b"123456789";

    /// `(name, width, poly, init, refin, refout, xorout, check)`.
    type Case = (&'static str, u8, u64, u64, bool, bool, u64, u64);

    /// RevEng catalogue check values pin the CRC engine for every parameter
    /// combination (refin/refout on and off, non-zero init and xorout).
    #[test]
    fn crc_engine_matches_reveng_catalogue() {
        let cases: &[Case] = &[
            ("CRC-8/SMBUS", 8, 0x07, 0x00, false, false, 0x00, 0xF4),
            ("CRC-8/MAXIM-DOW", 8, 0x31, 0x00, true, true, 0x00, 0xA1),
            ("CRC-16/XMODEM", 16, 0x1021, 0, false, false, 0, 0x31C3),
            (
                "CRC-16/IBM-3740",
                16,
                0x1021,
                0xFFFF,
                false,
                false,
                0,
                0x29B1,
            ),
            ("CRC-16/ARC", 16, 0x8005, 0, true, true, 0, 0xBB3D),
            ("CRC-16/MCRF4XX", 16, 0x1021, 0xFFFF, true, true, 0, 0x6F91),
            (
                "CRC-16/IBM-SDLC",
                16,
                0x1021,
                0xFFFF,
                true,
                true,
                0xFFFF,
                0x906E,
            ),
            ("CRC-16/MODBUS", 16, 0x8005, 0xFFFF, true, true, 0, 0x4B37),
            (
                "CRC-32/ISO-HDLC",
                32,
                0x04C1_1DB7,
                0xFFFF_FFFF,
                true,
                true,
                0xFFFF_FFFF,
                0xCBF4_3926,
            ),
            (
                "CRC-32/JAMCRC",
                32,
                0x04C1_1DB7,
                0xFFFF_FFFF,
                true,
                true,
                0,
                0x340B_C6D9,
            ),
            (
                "CRC-32/MPEG-2",
                32,
                0x04C1_1DB7,
                0xFFFF_FFFF,
                false,
                false,
                0,
                0x0376_E6E7,
            ),
            (
                "CRC-32/BZIP2",
                32,
                0x04C1_1DB7,
                0xFFFF_FFFF,
                false,
                false,
                0xFFFF_FFFF,
                0xFC89_1918,
            ),
        ];
        for &(name, w, poly, init, ri, ro, xo, check) in cases {
            assert_eq!(crc(CHECK, w, poly, init, ri, ro, xo), check, "{name}");
        }
        // Cross-check against the crate's own validated CRC implementations.
        assert_eq!(
            crc(CHECK, 32, 0x04C1_1DB7, 0, false, false, 0),
            crate::crc32_bosch(CHECK) as u64
        );
        let data: Vec<u8> = (0..1000u32).map(|i| (i * 7 + 3) as u8).collect();
        assert_eq!(
            crc(&data, 32, 0x04C1_1DB7, 0xFFFF_FFFF, true, true, 0xFFFF_FFFF),
            crate::crc32(&data) as u64
        );
        assert_eq!(
            crc(&data, 16, 0x1021, 0xFFFF, true, true, 0),
            crate::dsg::crc16_mcrf4xx(&data) as u64
        );
    }

    #[test]
    fn sum_primitive_widths_endians_and_complements() {
        let img = [0x01, 0x02, 0xFF, 0xFF, 0x00, 0x03];
        let seg = [(0usize, 6usize)];
        let s = |word, endian, bits, init, result| {
            Primitive::Sum {
                word,
                endian,
                bits,
                init,
                result,
            }
            .compute(&img, &seg)
        };
        use Endian::*;
        use SumResult::*;
        // BE16: 0x0102 + 0xFFFF + 0x0003 = 0x10104 -> 0x0104
        assert_eq!(s(2, Big, 16, 0, Plain), 0x0104);
        // LE16: 0x0201 + 0xFFFF + 0x0300 = 0x10500 -> 0x0500
        assert_eq!(s(2, Little, 16, 0, Plain), 0x0500);
        // Bytes into 16 bits: 1+2+255+255+0+3 = 516
        assert_eq!(s(1, Big, 16, 0, Plain), 516);
        // Bytes into 8 bits wrap: 516 & 0xFF
        assert_eq!(s(1, Big, 8, 0, Plain), 516 & 0xFF);
        // Complements are exact on the accumulator.
        assert_eq!(s(2, Big, 16, 0, OnesComplement), 0xFFFF - 0x0104);
        assert_eq!(s(2, Big, 16, 0, TwosComplement), 0x1_0000 - 0x0104);
        // Two's complement of a sum with a zero low byte keeps its carry
        // (no byte-wise negation; cf. the M32R note in crate::subaru_tcu).
        assert_eq!(s(2, Little, 16, 0, TwosComplement), 0x1_0000 - 0x0500);
        // init is added first.
        assert_eq!(s(2, Big, 16, 0xFF00, Plain), (0x0104 + 0xFF00) & 0xFFFF);
        // BE32 over the first 4 bytes.
        let p = Primitive::Sum {
            word: 4,
            endian: Big,
            bits: 32,
            init: 0,
            result: Plain,
        };
        assert_eq!(p.compute(&img, &[(0, 4)]), 0x0102_FFFF);
    }

    fn desc(blocks: &str, extra: &str) -> String {
        format!(
            r#"{{"schema":"{SCHEMA}","id":"t-algo","name":"Test","family":"test",
               "validation":"synthetic-tested","provenance":{{"source":"unit test","license":"GPL-3.0-or-later"}},
               {extra} "blocks":[{blocks}]}}"#
        )
    }

    const CRC_BLOCK: &str = r#"{"name":"crc","ranges":[["0x0","0x40"]],"skip":[["0x10","0x12"]],
        "algorithm":{"kind":"crc","width":16,"poly":"0x1021","init":"0","refin":false,"refout":false,"xorout":"0"},
        "stored":{"offset":"0x10","endian":"big"}}"#;
    const BAL_BLOCK: &str = r#"{"name":"bal","ranges":[["0x40","0x80"]],
        "algorithm":{"kind":"sum","word":2,"endian":"little"},
        "balance":{"offset":"0x7E","target":"0x5AA5"}}"#;

    fn pattern(n: usize) -> Vec<u8> {
        (0..n).map(|i| (i as u8).wrapping_mul(31) ^ 0x5C).collect()
    }

    #[test]
    fn stored_and_balance_roundtrip_with_reference() {
        let algo = DataAlgo::from_json(&desc(&format!("{CRC_BLOCK},{BAL_BLOCK}"), "")).unwrap();
        assert!(algo.needs_reference());
        let mut stock = pattern(0x80);
        // Build a valid stock image with the engine itself (gate-free helper).
        algo.fix_all(&mut stock).unwrap();
        assert!(algo.verify(&stock).unwrap().iter().all(|b| b.ok));
        // CRC really skips its own field and covers the rest.
        let mut covered = stock[..0x10].to_vec();
        covered.extend_from_slice(&stock[0x12..0x40]);
        let c = crc(&covered, 16, 0x1021, 0, false, false, 0);
        assert_eq!(u16::from_be_bytes([stock[0x10], stock[0x11]]) as u64, c);
        // The balance makes the LE16 word sum hit the target.
        let sum = stock[0x40..0x80].chunks(2).fold(0u16, |a, w| {
            a.wrapping_add(u16::from_le_bytes([w[0], w[1]]))
        });
        assert_eq!(sum, 0x5AA5);

        // Edit both blocks: standalone correct refuses and writes nothing.
        let mut edited = stock.clone();
        edited[0x05] ^= 0xFF;
        edited[0x50] ^= 0x11;
        let before = edited.clone();
        assert!(matches!(
            algo.correct(&mut edited),
            Err(Error::Unsupported(_))
        ));
        assert_eq!(edited, before);
        // A non-validating or wrong-length reference is refused.
        assert!(algo.correct_with_reference(&mut edited, &before).is_err());
        assert!(algo
            .correct_with_reference(&mut edited, &stock[..0x40])
            .is_err());
        assert_eq!(edited, before);
        // The validating stock image corrects it; only the two fields move.
        let fixes = algo.correct_with_reference(&mut edited, &stock).unwrap();
        assert_eq!(fixes.len(), 2);
        assert_eq!((fixes[0].name.as_str(), fixes[0].offset), ("crc", 0x10));
        assert_eq!((fixes[1].name.as_str(), fixes[1].offset), ("bal", 0x7E));
        assert!(algo.verify(&edited).unwrap().iter().all(|b| b.ok));
        for (i, (a, b)) in edited.iter().zip(before.iter()).enumerate() {
            if !(0x10..0x12).contains(&i) && !(0x7E..0x80).contains(&i) {
                assert_eq!(a, b, "byte {i:#X} must be untouched");
            }
        }
        // Idempotent, and the generic layer agrees.
        assert!(algo.correct(&mut edited).unwrap().is_empty());
        assert!(crate::correct_bad_only(&algo, &mut edited)
            .unwrap()
            .is_empty());
        let reports =
            crate::report_detailed(&algo, &edited, crate::Representation::RawFullImage).unwrap();
        assert!(reports.iter().all(|r| r.status.ok && !r.is_supported()));
    }

    #[test]
    fn standalone_needs_real_image_validation_and_then_corrects() {
        let synth = desc(CRC_BLOCK, r#""correction":"standalone","#);
        assert!(DataAlgo::from_json(&synth).is_err());
        let real = synth.replace("synthetic-tested", "real-image-tested");
        let algo = DataAlgo::from_json(&real).unwrap();
        assert!(!algo.needs_reference());
        let mut img = pattern(0x40);
        let fixes = algo.correct(&mut img).unwrap();
        assert_eq!(fixes.len(), 1);
        assert!(algo.verify(&img).unwrap()[0].ok);
    }

    #[test]
    fn example_descriptors_never_write() {
        let ex = desc(CRC_BLOCK, "").replace("synthetic-tested", "example");
        let algo = DataAlgo::from_json(&ex).unwrap();
        let mut stock = pattern(0x40);
        algo.fix_all(&mut stock).unwrap();
        let mut edited = stock.clone();
        edited[0] ^= 1;
        assert!(algo.correct(&mut edited).is_err());
        assert!(algo.correct_with_reference(&mut edited, &stock).is_err());
        assert_eq!(edited[0], stock[0] ^ 1);
        // ... but they verify.
        assert!(algo.verify(&stock).unwrap()[0].ok);
    }

    #[test]
    fn image_len_and_short_images_are_refused() {
        let algo = DataAlgo::from_json(&desc(CRC_BLOCK, r#""image_len":"0x40","#)).unwrap();
        assert!(algo.verify(&pattern(0x41)).is_err());
        assert!(algo.verify(&pattern(0x3F)).is_err());
        assert!(algo.verify(&pattern(0x40)).is_ok());
        let free = DataAlgo::from_json(&desc(CRC_BLOCK, "")).unwrap();
        assert!(free.verify(&pattern(0x3F)).is_err());
        assert!(free.verify(&pattern(0x100)).is_ok());
        // image_len shorter than the layout is a load error.
        assert!(DataAlgo::from_json(&desc(CRC_BLOCK, r#""image_len":"0x20","#)).is_err());
    }

    #[test]
    fn loader_rejects_ambiguous_or_malformed_layouts() {
        let bad = |blocks: &str, extra: &str| DataAlgo::from_json(&desc(blocks, extra)).is_err();
        // stored field inside its own coverage (no skip)
        assert!(bad(
            &CRC_BLOCK.replace(r#""skip":[["0x10","0x12"]],"#, ""),
            ""
        ));
        // balance word outside the coverage / misaligned / on a CRC / complemented sum
        assert!(bad(&BAL_BLOCK.replace("0x7E", "0x80"), ""));
        assert!(bad(&BAL_BLOCK.replace("0x7E", "0x7D"), ""));
        assert!(bad(
            &BAL_BLOCK.replace(
                r#""kind":"sum","word":2,"endian":"little""#,
                r#""kind":"sum","word":2,"endian":"little","result":"ones-complement""#
            ),
            ""
        ));
        assert!(bad(
            &BAL_BLOCK.replace(
                r#""kind":"sum","word":2,"endian":"little""#,
                r#""kind":"crc","width":16,"poly":"0x1021","init":"0","refin":false,"refout":false,"xorout":"0""#
            ),
            ""
        ));
        // a later block writing inside an earlier block's coverage
        let late = BAL_BLOCK.replace(r#""name":"bal""#, r#""name":"late""#);
        let cover_all = CRC_BLOCK.replace(r#"["0x0","0x40"]"#, r#"["0x0","0x80"]"#);
        assert!(bad(&format!("{cover_all},{late}"), ""));
        // ... is fine the other way round (inner block first)
        assert!(!bad(&format!("{late},{cover_all}"), ""));
        // two blocks writing the same bytes / duplicate names
        assert!(bad(&format!("{CRC_BLOCK},{CRC_BLOCK}"), ""));
        // unknown keys, wrong schema, built-in id, bad numbers, empty ranges
        assert!(bad(&CRC_BLOCK.replace(r#""name""#, r#""nmae""#), ""));
        assert!(DataAlgo::from_json(&desc(CRC_BLOCK, "").replace(SCHEMA, "other/1")).is_err());
        assert!(DataAlgo::from_json(&desc(CRC_BLOCK, "").replace("t-algo", "edc16")).is_err());
        assert!(DataAlgo::from_json(&desc(CRC_BLOCK, "").replace("t-algo", "Bad Id")).is_err());
        assert!(bad(&CRC_BLOCK.replace(r#""0x40""#, r#""0xZZ""#), ""));
        assert!(bad(&CRC_BLOCK.replace(r#""0x40""#, r#""0x0""#), ""));
        assert!(bad(
            &CRC_BLOCK.replace(r#""width":16"#, r#""width":12"#),
            ""
        ));
        assert!(bad(&CRC_BLOCK.replace(r#""0x1021""#, r#""0x10210""#), ""));
        // provenance is mandatory
        assert!(DataAlgo::from_json(
            &desc(CRC_BLOCK, "").replace(r#""license":"GPL-3.0-or-later""#, r#""license":"""#)
        )
        .is_err());
        // odd segment length for a 16-bit sum
        assert!(bad(&BAL_BLOCK.replace("0x80", "0x81"), ""));
    }

    #[test]
    fn parse_json_accepts_arrays_and_selects_by_id() {
        let one = desc(CRC_BLOCK, "");
        let two = one.replace("t-algo", "t-algo-2");
        let both = format!("[{one},{two}]");
        let algos = parse_json(&both).unwrap();
        assert_eq!(algos.len(), 2);
        assert!(parse_json(&format!("[{one},{one}]")).is_err());
        assert!(parse_json("[]").is_err());

        let dir = std::env::temp_dir().join(format!("ot-datadef-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("algos.json");
        std::fs::write(&path, &both).unwrap();
        assert!(load_one(&path, None).is_err(), "two descriptors need #ID");
        assert_eq!(load_one(&path, Some("t-algo-2")).unwrap().id, "t-algo-2");
        let spec = format!("file:{}#t-algo", path.display());
        assert_eq!(resolve_spec(&spec).unwrap().unwrap().id, "t-algo");
        assert!(resolve_spec("edc16").is_none());
        assert!(resolve_spec("file:/nonexistent/x.json").unwrap().is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// `SCHEMA_KEYWORDS` lists exactly the keys and keyword values used by a
    /// maximal descriptor the parser accepts, so the doc-drift test checks the
    /// real format.
    #[test]
    fn schema_keywords_match_a_maximal_descriptor() {
        let maximal = format!(
            r#"{{"schema":"{SCHEMA}","id":"t-max","name":"Max","family":"test","notes":"n",
            "validation":"real-image-tested","correction":"standalone","image_len":"0x100",
            "provenance":{{"source":"s","file":"f","commit":"c","license":"l"}},
            "blocks":[
              {{"name":"a","ranges":[["0x0","0x40"]],"skip":[["0x10","0x12"]],
                "algorithm":{{"kind":"crc","width":16,"poly":"0x1021","init":"0","refin":false,"refout":false,"xorout":"0"}},
                "stored":{{"offset":"0x10","endian":"big"}}}},
              {{"name":"b","ranges":[["0x40","0x80"]],
                "algorithm":{{"kind":"sum","word":2,"endian":"little","bits":16,"init":"0","result":"plain"}},
                "balance":{{"offset":"0x7E","target":"0x5AA5"}}}},
              {{"name":"c","ranges":[["0x80","0xC0"]],
                "algorithm":{{"kind":"sum","word":1,"bits":32,"result":"ones-complement"}},
                "stored":{{"offset":"0xC0","endian":"little"}}}},
              {{"name":"d","ranges":[["0xC4","0xE0"]],
                "algorithm":{{"kind":"sum","word":4,"endian":"big","result":"twos-complement"}},
                "stored":{{"offset":"0xE0","endian":"big"}},
                "substitute":[{{"offset":"0xC8","value":"0xFFFFFFFF"}}]}},
              {{"name":"e","table":{{"offset":"0xE4","count":2,"stride":12,
                  "start":{{"offset":0,"width":4,"endian":"big"}},
                  "end":{{"offset":4,"width":4,"endian":"little"}},
                  "end_inclusive":true,
                  "stored":{{"offset":8,"endian":"big"}},
                  "address_base":"0x0","disabled":"0x5AA5A55A"}},
                "algorithm":{{"kind":"sum","word":4,"endian":"big"}},
                "substitute":[{{"offset":"0x20","value":"0x0"}}]}}
            ]}}"#
        );
        DataAlgo::from_json(&maximal).unwrap();
        let v: serde_json::Value = serde_json::from_str(&maximal).unwrap();
        let mut seen = std::collections::BTreeSet::new();
        fn walk(v: &serde_json::Value, seen: &mut std::collections::BTreeSet<String>) {
            match v {
                serde_json::Value::Object(m) => {
                    for (k, x) in m {
                        seen.insert(k.clone());
                        walk(x, seen);
                    }
                }
                serde_json::Value::Array(a) => a.iter().for_each(|x| walk(x, seen)),
                serde_json::Value::String(s) if !s.starts_with("0x") && s.len() > 1 => {
                    seen.insert(s.clone());
                }
                _ => {}
            }
        }
        walk(&v, &mut seen);
        // Free-text values in the maximal descriptor are not keywords.
        for free in [SCHEMA, "t-max", "Max", "test", "a", "b", "c", "d"] {
            seen.remove(free);
        }
        // Validation states not used above are still keywords.
        for extra in [
            "example",
            "implemented",
            "synthetic-tested",
            "bench-tested",
            "vehicle-tested",
            "with-reference",
        ] {
            seen.insert(extra.to_string());
            let alt = maximal
                .replace(r#""correction":"standalone","#, "")
                .replace("real-image-tested", extra);
            if extra != "with-reference" {
                DataAlgo::from_json(&alt).unwrap_or_else(|e| panic!("{extra}: {e}"));
            }
        }
        let listed: std::collections::BTreeSet<String> =
            SCHEMA_KEYWORDS.iter().map(|s| s.to_string()).collect();
        assert_eq!(seen, listed);
    }

    // ---- table blocks (schema /2) ----------------------------------------

    /// Stored = 0x5AA5A55A − (BE32 word sum), as sum + twos-complement.
    const DENSO_SUM: &str = r#"{"kind":"sum","word":4,"endian":"big","bits":32,"init":"0xA55A5AA6","result":"twos-complement"}"#;
    const SENT: u32 = 0x5AA5_A55A;

    fn table_block(name: &str, offset: &str, extra: &str) -> String {
        format!(
            r#"{{"name":"{name}","table":{{"offset":"{offset}","count":4,"stride":12,
                "start":{{"offset":0,"width":4,"endian":"big"}},
                "end":{{"offset":4,"width":4,"endian":"big"}},
                "stored":{{"offset":8,"endian":"big"}},
                "disabled":"0x5AA5A55A"{extra}}},
              "algorithm":{DENSO_SUM}}}"#
        )
    }

    fn put(img: &mut [u8], table: usize, i: usize, s: u32, e: u32, stored: u32) {
        let b = table + 12 * i;
        img[b..b + 4].copy_from_slice(&s.to_be_bytes());
        img[b + 4..b + 8].copy_from_slice(&e.to_be_bytes());
        img[b + 8..b + 12].copy_from_slice(&stored.to_be_bytes());
    }

    fn be32_sum(img: &[u8], s: usize, e: usize) -> u32 {
        img[s..e].chunks(4).fold(0u32, |a, w| {
            a.wrapping_add(u32::from_be_bytes([w[0], w[1], w[2], w[3]]))
        })
    }

    fn be32(img: &[u8], at: usize) -> u32 {
        u32::from_be_bytes([img[at], img[at + 1], img[at + 2], img[at + 3]])
    }

    /// Two enabled entries, one disabled by its stored marker, one empty slot.
    fn table_image() -> Vec<u8> {
        let mut img = pattern(0x400);
        put(&mut img, 0x300, 0, 0x10, 0x100, 0);
        put(&mut img, 0x300, 1, 0x100, 0x200, 0);
        put(&mut img, 0x300, 2, 0x200, 0x2F0, SENT);
        put(&mut img, 0x300, 3, 0, 0, SENT);
        img
    }

    #[test]
    fn table_entries_roundtrip_with_reference() {
        let algo = DataAlgo::from_json(&desc(&table_block("t", "0x300", ""), "")).unwrap();
        let mut stock = table_image();
        assert_eq!(algo.fix_all(&mut stock).unwrap().len(), 2);
        let v = algo.verify(&stock).unwrap();
        let names: Vec<_> = v.iter().map(|b| b.name.as_str()).collect();
        assert_eq!(
            names,
            ["t[0]", "t[1]"],
            "disabled and empty entries are skipped"
        );
        assert!(v.iter().all(|b| b.ok));
        assert_eq!(v[1].region, MemoryRegion::new(0x100, 0x100));
        for (i, (s, e)) in [(0x10, 0x100), (0x100, 0x200)].into_iter().enumerate() {
            let stored = be32(&stock, 0x300 + 12 * i + 8);
            assert_eq!(stored, SENT.wrapping_sub(be32_sum(&stock, s, e)));
        }

        let mut edited = stock.clone();
        edited[0x150] ^= 0x5A;
        let before = edited.clone();
        assert!(algo.correct(&mut edited).is_err());
        assert_eq!(edited, before);
        let fixes = algo.correct_with_reference(&mut edited, &stock).unwrap();
        assert_eq!(fixes.len(), 1);
        assert_eq!((fixes[0].name.as_str(), fixes[0].offset), ("t[1]", 0x314));
        assert!(algo.verify(&edited).unwrap().iter().all(|b| b.ok));
        for (i, (a, b)) in edited.iter().zip(&before).enumerate() {
            if !(0x314..0x318).contains(&i) {
                assert_eq!(a, b, "byte {i:#X} must be untouched");
            }
        }
        assert!(algo.correct(&mut edited).unwrap().is_empty());

        // A validating reference whose table describes other ranges (another
        // firmware) does not prove this image's layout.
        let mut other = table_image();
        put(&mut other, 0x300, 1, 0x100, 0x1F0, 0);
        algo.fix_all(&mut other).unwrap();
        assert!(algo.verify(&other).unwrap().iter().all(|b| b.ok));
        let mut e2 = before.clone();
        assert!(algo.correct_with_reference(&mut e2, &other).is_err());
        assert_eq!(e2, before);
    }

    #[test]
    fn table_refuses_images_it_cannot_read_unambiguously() {
        let algo = DataAlgo::from_json(&desc(&table_block("t", "0x300", ""), "")).unwrap();
        let with = |f: &dyn Fn(&mut Vec<u8>)| {
            let mut img = table_image();
            f(&mut img);
            img
        };
        let refused = |img: &[u8]| {
            let mut w = img.to_vec();
            let r = matches!(algo.verify(img), Err(Error::Unsupported(_)))
                && algo.correct_with_reference(&mut w, img).is_err();
            assert_eq!(w, img, "a refused image is never written");
            r
        };
        assert!(!refused(&with(&|_| {})));
        // an entry covering its own table's stored fields
        assert!(refused(&with(&|i| put(i, 0x300, 1, 0x100, 0x320, 0))));
        // an enabled entry after an empty slot
        assert!(refused(&with(&|i| {
            put(i, 0x300, 2, 0, 0, SENT);
            put(i, 0x300, 3, 0x10, 0x20, 0)
        })));
        // a range starting at image offset 0 (ambiguous with an empty slot)
        assert!(refused(&with(&|i| put(i, 0x300, 0, 0, 0x100, 0))));
        // reversed, past the end, not whole words
        assert!(refused(&with(&|i| put(i, 0x300, 0, 0x100, 0x10, 0))));
        assert!(refused(&with(&|i| put(i, 0x300, 0, 0x10, 0x500, 0))));
        assert!(refused(&with(&|i| put(i, 0x300, 0, 0x10, 0x102, 0))));
        // an empty slot whose stored value is not the disabled marker
        assert!(refused(&with(&|i| put(i, 0x300, 3, 0, 0, 0x1234))));
        // the table itself must fit the image
        assert!(algo.verify(&pattern(0x320)).is_err());
    }

    #[test]
    fn table_and_fixed_block_order_rules() {
        const CRC_ALL: &str = r#"{"name":"crc","ranges":[["0x0","0x3FE"]],
            "algorithm":{"kind":"crc","width":16,"poly":"0x1021","init":"0","refin":false,"refout":false,"xorout":"0"},
            "stored":{"offset":"0x3FE","endian":"big"}}"#;
        let table = table_block("t", "0x300", "");
        // A whole-image CRC over the table, listed after it: fine.
        let algo = DataAlgo::from_json(&desc(&format!("{table},{CRC_ALL}"), "")).unwrap();
        let mut stock = table_image();
        algo.fix_all(&mut stock).unwrap();
        assert!(algo.verify(&stock).unwrap().iter().all(|b| b.ok));
        let mut edited = stock.clone();
        edited[0x20] ^= 1;
        let fixes = algo.correct_with_reference(&mut edited, &stock).unwrap();
        let names: Vec<_> = fixes.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(names, ["t[0]", "crc"]);
        assert!(algo.verify(&edited).unwrap().iter().all(|b| b.ok));
        // ... but not before it: the table's fields lie in its coverage.
        assert!(DataAlgo::from_json(&desc(&format!("{CRC_ALL},{table}"), "")).is_err());

        // A fixed block whose field a table entry covers must come first.
        const INNER: &str = r#"{"name":"inner","ranges":[["0x380","0x390"]],
            "algorithm":{"kind":"sum","word":2,"endian":"big"},
            "stored":{"offset":"0x1F0","endian":"big"}}"#;
        let first = DataAlgo::from_json(&desc(&format!("{INNER},{table}"), "")).unwrap();
        let mut img = table_image();
        first.fix_all(&mut img).unwrap();
        assert!(first.verify(&img).unwrap().iter().all(|b| b.ok));
        let after = DataAlgo::from_json(&desc(&format!("{table},{INNER}"), "")).unwrap();
        assert!(matches!(
            after.verify(&table_image()),
            Err(Error::Unsupported(_))
        ));

        // A block writing into the table's address fields is rejected.
        let into = INNER.replace("0x1F0", "0x304");
        assert!(DataAlgo::from_json(&desc(&format!("{into},{table}"), "")).is_err());
        assert!(DataAlgo::from_json(&desc(&format!("{table},{into}"), "")).is_err());
        // Two tables writing the same fields, a table with ranges, bad layouts.
        assert!(DataAlgo::from_json(&desc(
            &format!("{table},{}", table_block("u", "0x300", "")),
            ""
        ))
        .is_err());
        let bad = |b: String| DataAlgo::from_json(&desc(&b, "")).is_err();
        assert!(bad(table.replace(
            r#""table":"#,
            r#""ranges":[["0x0","0x10"]],"table":"#
        )));
        assert!(bad(table.replace(r#""stride":12"#, r#""stride":10"#)));
        assert!(bad(table.replace(r#""count":4"#, r#""count":0"#)));
        assert!(bad(
            table.replace(r#""end":{"offset":4"#, r#""end":{"offset":2"#)
        ));
        assert!(bad(
            table.replace(r#""offset":0,"width":4"#, r#""offset":0,"width":3"#)
        ));
        assert!(bad(table.replace("0x5AA5A55A", "0x15AA5A55A")));
    }

    #[test]
    fn schema_v1_still_loads_but_has_no_tables() {
        let v1 = desc(CRC_BLOCK, "").replace(SCHEMA, SCHEMA_V1);
        assert!(DataAlgo::from_json(&v1).is_ok());
        let t = desc(&table_block("t", "0x300", ""), "").replace(SCHEMA, SCHEMA_V1);
        let err = DataAlgo::from_json(&t).unwrap_err().to_string();
        assert!(err.contains(SCHEMA), "{err}");
        let sub = desc(
            &BAL_BLOCK.replace(
                r#""balance""#,
                r#""substitute":[{"offset":"0x40","value":"0x0"}],"balance""#,
            ),
            "",
        );
        assert!(DataAlgo::from_json(&sub).is_ok());
        assert!(DataAlgo::from_json(&sub.replace(SCHEMA, SCHEMA_V1)).is_err());
    }

    #[test]
    fn substituted_words_read_as_their_constant() {
        let block = r#"{"name":"s","ranges":[["0x0","0x20"]],
            "algorithm":{"kind":"sum","word":4,"endian":"big","result":"ones-complement"},
            "stored":{"offset":"0x20","endian":"big"},
            "substitute":[{"offset":"0x8","value":"0xFFFFFFFF"}]}"#;
        let algo = DataAlgo::from_json(&desc(block, "")).unwrap();
        let mut img = pattern(0x40);
        algo.fix_all(&mut img).unwrap();
        let mut words = img[..0x20].to_vec();
        words[8..12].copy_from_slice(&[0xFF; 4]);
        assert_eq!(be32(&img, 0x20), !be32_sum(&words, 0, 0x20));
        // The substituted word is not protected; its neighbours are.
        let mut x = img.clone();
        x[0x9] ^= 0x33;
        assert!(algo.verify(&x).unwrap()[0].ok);
        x[0x4] ^= 0x33;
        assert!(!algo.verify(&x).unwrap()[0].ok);
        // Off the word grid, outside the coverage, on a CRC, on a written field.
        let bad = |b: String| DataAlgo::from_json(&desc(&b, "")).is_err();
        assert!(bad(block.replace(r#""offset":"0x8""#, r#""offset":"0x9""#)));
        assert!(bad(block.replace(r#""offset":"0x8""#, r#""offset":"0x30""#)));
        assert!(bad(CRC_BLOCK.replace(
            r#""stored""#,
            r#""substitute":[{"offset":"0x0","value":"0x0"}],"stored""#
        )));
        let table_sub = table_block("t", "0x300", "").replace(
            r#""algorithm""#,
            r#""substitute":[{"offset":"0x308","value":"0x0"}],"algorithm""#,
        );
        assert!(bad(table_sub));

        // In a table block the substitution applies to whichever entry covers it.
        let t = table_block("t", "0x300", "").replace(
            r#""algorithm""#,
            r#""substitute":[{"offset":"0x40","value":"0xFFFFFFFF"}],"algorithm""#,
        );
        let algo = DataAlgo::from_json(&desc(&t, "")).unwrap();
        let mut stock = table_image();
        algo.fix_all(&mut stock).unwrap();
        let mut y = stock.clone();
        y[0x41] ^= 0x77;
        assert!(algo.verify(&y).unwrap().iter().all(|b| b.ok));
        // An entry whose word grid misses the substituted offset is refused.
        let mut z = table_image();
        put(&mut z, 0x300, 0, 0x12, 0x102, 0);
        assert!(algo.verify(&z).is_err());
    }

    #[test]
    fn address_base_and_inclusive_end() {
        let algo = DataAlgo::from_json(&desc(
            &table_block(
                "t",
                "0x300",
                r#","address_base":"0x8000","end_inclusive":true"#,
            ),
            "",
        ))
        .unwrap();
        let mut img = table_image();
        put(&mut img, 0x300, 0, 0x8010, 0x80FF, 0);
        put(&mut img, 0x300, 1, 0x8100, 0x81FF, 0);
        algo.fix_all(&mut img).unwrap();
        let v = algo.verify(&img).unwrap();
        assert_eq!(v[0].region, MemoryRegion::new(0x10, 0xF0));
        assert_eq!(
            be32(&img, 0x308),
            SENT.wrapping_sub(be32_sum(&img, 0x10, 0x100))
        );
        // An address below the base is refused.
        put(&mut img, 0x300, 1, 0x100, 0x1FF, 0);
        assert!(algo.verify(&img).is_err());
    }

    #[test]
    fn descriptors_record_the_digest_of_their_text() {
        let text = desc(CRC_BLOCK, "");
        let algo = DataAlgo::from_json(&text).unwrap();
        let want = opentune_core::hash::sha256_hex(text.as_bytes());
        assert_eq!(algo.descriptor_sha256, want);
        assert_eq!(ChecksumAlgo::descriptor_sha256(&algo), Some(want));
        // Every descriptor of a file carries the digest of the whole file.
        let both = format!("[{text},{}]", text.replace("t-algo", "t-algo-2"));
        let all = parse_json(&both).unwrap();
        let file_sha = opentune_core::hash::sha256_hex(both.as_bytes());
        assert!(all.iter().all(|a| a.descriptor_sha256 == file_sha));
        // Any change to the text changes it.
        let other = DataAlgo::from_json(&text.replace("\"Test\"", "\"Test2\"")).unwrap();
        assert_ne!(other.descriptor_sha256, algo.descriptor_sha256);
        // Compiled algorithms have none.
        assert_eq!(crate::get("edc16").unwrap().descriptor_sha256(), None);
    }
}
