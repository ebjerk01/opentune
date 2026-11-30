//! CHK-10: a generic, **data-driven** descriptor-CRC engine.
//!
//! [`DataDrivenCrc`] is one [`ChecksumAlgo`] whose behaviour is supplied by a
//! [`DataDrivenConfig`] (deserialised from JSON) instead of hand-written Rust.
//! It generalises the descriptor walk that the hardcoded [`crate::egs`] and
//! [`crate::ms4x`] engines perform: an image carries, at a fixed header address,
//! a **descriptor** of `{ stored CRC, range count N, N x (start, end) }`, and the
//! checksum is a CRC over the concatenated ranges (each descriptor sits in a
//! flash gap, so rewriting a stored CRC never changes any covered byte).
//!
//! The config parameterises every axis that differs between families:
//!
//! * **algorithm** — `crc16-arc` (reflected CRC-16/ARC, poly `0x8005`) seeded
//!   with a per-section init, or `crc32-bosch` (forward CRC-32, init 0). Both
//!   reuse the crate's already-validated primitives ([`crate::crc16_arc_seeded`],
//!   [`crate::crc32_bosch`]); no new CRC maths is introduced here.
//! * **descriptor layout** — the byte offset / width / bit-shift / mask of the
//!   stored-CRC and range-count fields (so a packed `(N<<16)|crc` word like
//!   EGS's, or two separate `u16`s like MS4x's, are both expressible), the range
//!   table offset and entry stride, the start/end field placement, endianness,
//!   inclusive-vs-exclusive end, an optional address-bit width (EGS's 24-bit
//!   `LL HH SS 00`), an optional terminator word, and descriptor self-exclusion.
//! * **layouts** — candidate `{ base, size }` pairs (file offset = CPU address −
//!   base); the image size must equal exactly one layout's `size`.
//! * **modules** — each with a name, its documented header address(es) and an
//!   optional per-module seed override (default: the config's top-level seed).
//!
//! # Anti-brick / recognition rules (identical to the hardcoded engines)
//!
//! * A layout is **accepted** only when every module has exactly one
//!   structurally valid descriptor at a documented header, every range is in
//!   range, strictly ascending and non-overlapping, the terminator (if any) is
//!   present, and no module's range covers any module's descriptor. If no
//!   layout — or more than one — is accepted, the image is **refused**
//!   ([`verify`](ChecksumAlgo::verify) returns empty; `correct` errors).
//! * [`Recognition::Recognised`] is reported only when the layout is accepted
//!   **and** at least one module's stored CRC already matches (proving base +
//!   seed for this image); otherwise [`Recognition::Consistent`] — a merely
//!   arithmetic match is never surfaced as supported.
//! * [`correct`](ChecksumAlgo::correct) is **match-first**: it writes only when a
//!   module already matches, and then only the stored-CRC field bits of stale
//!   modules (the range count is never touched). Otherwise it refuses. A
//!   config that sets `needs-reference` (its seed is not known standalone) is
//!   corrected only through
//!   [`correct_with_reference`](ChecksumAlgo::correct_with_reference) against a
//!   fully-verifying stock read with the same layout and descriptors.
//!
//! # Provenance
//!
//! This module ships **no** new ECU parameters. The configs under
//! `crates/opentune-checksum/data/chk10/` re-express families already validated
//! and pinned in this repository (`egs52` / `egs53`, see [`crate::egs`]); they
//! reproduce the hardcoded engines bit-for-bit (asserted by the tests here).
//! See `docs/checksums-chk10.md` for the config format.

use crate::{
    AlgoInfo, BlockReport, BlockStatus, ChecksumAlgo, ChecksumKind, Fix, Recognition,
    Representation,
};
use opentune_core::{Error, MemoryRegion, Result};
use serde::{de, Deserialize, Deserializer};
use std::fmt;
use std::sync::OnceLock;

// ---------------------------------------------------------------------------
// Config schema (serde / JSON)
// ---------------------------------------------------------------------------

/// A number that deserialises from a JSON integer **or** a string in hex
/// (`"0x90124"`, underscores allowed) or decimal. Firmware addresses are far
/// more readable in hex, which JSON has no native form for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Num(pub u64);

impl<'de> Deserialize<'de> for Num {
    fn deserialize<D>(d: D) -> std::result::Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        struct V;
        impl de::Visitor<'_> for V {
            type Value = Num;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("an unsigned integer or a hex/decimal string")
            }
            fn visit_u64<E>(self, v: u64) -> std::result::Result<Num, E> {
                Ok(Num(v))
            }
            fn visit_i64<E>(self, v: i64) -> std::result::Result<Num, E>
            where
                E: de::Error,
            {
                u64::try_from(v)
                    .map(Num)
                    .map_err(|_| E::custom("negative number"))
            }
            fn visit_str<E>(self, s: &str) -> std::result::Result<Num, E>
            where
                E: de::Error,
            {
                let t = s.trim();
                let parsed = match t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")) {
                    Some(hex) => u64::from_str_radix(&hex.replace('_', ""), 16),
                    None => t.replace('_', "").parse::<u64>(),
                };
                parsed
                    .map(Num)
                    .map_err(|_| E::custom(format!("invalid number {s:?}")))
            }
        }
        d.deserialize_any(V)
    }
}

fn mask_all() -> Num {
    Num(u64::MAX)
}
fn default_true() -> bool {
    true
}
fn default_endian() -> Endian {
    Endian::Little
}

/// CRC primitive selector.
#[derive(Debug, Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum CrcKind {
    /// Reflected CRC-16/ARC (poly `0x8005`), seeded per section.
    Crc16Arc,
    /// Forward Bosch/VAG CRC-32 (poly `0x04C11DB7`, init 0); the seed is unused.
    Crc32Bosch,
}

/// Byte order for multi-byte descriptor fields.
#[derive(Debug, Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Endian {
    Little,
    Big,
}

/// One integer field inside a descriptor: `width` bytes read at `offset` (under
/// the config endianness), then `(value >> shift) & mask`.
#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct FieldCfg {
    offset: Num,
    width: Num,
    #[serde(default)]
    shift: Num,
    #[serde(default = "mask_all")]
    mask: Num,
}

/// The descriptor byte layout, shared by every module of a config.
#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct DescriptorCfg {
    /// Stored CRC field (relative to the header address).
    stored_crc: FieldCfg,
    /// Range-count N field (relative to the header address).
    range_count: FieldCfg,
    /// Byte offset from the header to the first range entry.
    range_table_offset: Num,
    /// Byte stride between range entries.
    range_entry_stride: Num,
    /// Start-address field, relative to the range entry.
    range_start: FieldCfg,
    /// End-address field, relative to the range entry.
    range_end: FieldCfg,
    /// Whether the end address is inclusive (default) or one-past-the-end.
    #[serde(default = "default_true")]
    inclusive_end: bool,
    /// If non-zero, every address must fit in this many bits (EGS = 24: the
    /// `LL HH SS 00` encoding); an address with higher bits set is rejected.
    #[serde(default)]
    address_bits: Num,
    /// If present, a 4-byte word equal to this value must follow the N-th range.
    #[serde(default)]
    terminator: Option<Num>,
    /// Reject a descriptor any of whose ranges cover the descriptor itself.
    #[serde(default)]
    self_exclusion: bool,
    min_ranges: Num,
    max_ranges: Num,
}

impl DescriptorCfg {
    /// Inclusive last-byte address of a raw end field.
    fn inc_end(&self, e: u64) -> u64 {
        if self.inclusive_end {
            e
        } else {
            e.saturating_sub(1)
        }
    }

    /// One past the whole descriptor (header .. after terminator), CPU address.
    fn desc_end(&self, header: u64, count: u64) -> u64 {
        let term = if self.terminator.is_some() { 4 } else { 0 };
        header + self.range_table_offset.0 + self.range_entry_stride.0 * count + term
    }
}

/// A candidate image layout: file offset = CPU address − `base`; the image must
/// be exactly `size` bytes.
#[derive(Debug, Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct LayoutCfg {
    base: Num,
    size: Num,
}

/// One checksummed module and the header address(es) it may live at.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModuleCfg {
    name: String,
    headers: Vec<Num>,
    /// Per-module seed override (default: the config's top-level `seed`).
    #[serde(default)]
    seed: Option<Num>,
}

/// A complete data-driven checksum definition.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct DataDrivenConfig {
    /// Canonical id (as passed to [`crate::get`]).
    pub id: String,
    /// Short human name.
    pub name: String,
    /// Family grouping.
    pub family: String,
    /// One-line description / caveats.
    pub notes: String,
    /// Whether standalone correction is impossible (the seed is firmware-
    /// specific and must come from a reference).
    #[serde(default)]
    pub needs_reference: bool,
    /// CRC primitive.
    pub algorithm: CrcKind,
    /// Default per-section seed/init (overridable per module).
    #[serde(default)]
    pub seed: Num,
    /// Byte order of descriptor fields.
    #[serde(default = "default_endian")]
    pub endianness: Endian,
    /// Candidate image layouts.
    pub layouts: Vec<LayoutCfg>,
    /// Descriptor byte layout.
    pub descriptor: DescriptorCfg,
    /// Checksummed modules.
    pub modules: Vec<ModuleCfg>,
}

/// Parse a config from JSON text. Public so tests (and tooling) can build an
/// engine from an arbitrary descriptor definition.
pub fn parse_config(json: &str) -> serde_json::Result<DataDrivenConfig> {
    serde_json::from_str(json)
}

// ---------------------------------------------------------------------------
// Byte helpers
// ---------------------------------------------------------------------------

fn read_uint(img: &[u8], off: usize, width: usize, endian: Endian) -> Option<u64> {
    if width == 0 || width > 8 {
        return None;
    }
    let bytes = img.get(off..off.checked_add(width)?)?;
    let mut v = 0u64;
    match endian {
        Endian::Little => {
            for (i, &b) in bytes.iter().enumerate() {
                v |= (b as u64) << (8 * i);
            }
        }
        Endian::Big => {
            for &b in bytes {
                v = (v << 8) | b as u64;
            }
        }
    }
    Some(v)
}

fn write_uint(img: &mut [u8], off: usize, width: usize, endian: Endian, val: u64) {
    for i in 0..width {
        let shift = match endian {
            Endian::Little => 8 * i,
            Endian::Big => 8 * (width - 1 - i),
        };
        img[off + i] = (val >> shift) as u8;
    }
}

fn read_field(img: &[u8], base_off: usize, f: &FieldCfg, endian: Endian) -> Option<u64> {
    let raw = read_uint(
        img,
        base_off + f.offset.0 as usize,
        f.width.0 as usize,
        endian,
    )?;
    Some((raw >> f.shift.0) & f.mask.0)
}

// ---------------------------------------------------------------------------
// Descriptor parsing / location
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
struct Desc {
    module: String,
    header: u64,
    count: u64,
    stored: u64,
    /// Raw (start, end) addresses as stored (end per `inclusive_end`).
    ranges: Vec<(u64, u64)>,
}

impl Desc {
    /// Whether any range touches `[lo, hi)` (CPU addresses, inclusive ends).
    fn covers_any(&self, cfg: &DescriptorCfg, lo: u64, hi: u64) -> bool {
        self.ranges
            .iter()
            .any(|&(s, e)| s < hi && lo <= cfg.inc_end(e))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Located {
    layout: LayoutCfg,
    modules: Vec<Desc>,
}

impl Located {
    fn off(&self, cpu: u64) -> usize {
        (cpu - self.layout.base.0) as usize
    }
}

/// Parse and structurally validate the descriptor at CPU `header` under
/// `layout`. `None` on any violation (so a foreign image is simply not
/// recognised — never guessed).
fn parse_desc(
    cfg: &DataDrivenConfig,
    img: &[u8],
    layout: LayoutCfg,
    module: &str,
    header: u64,
) -> Option<Desc> {
    let d = &cfg.descriptor;
    let endian = cfg.endianness;
    let base = layout.base.0;
    let hoff = header.checked_sub(base)? as usize;

    let stored = read_field(img, hoff, &d.stored_crc, endian)?;
    let count = read_field(img, hoff, &d.range_count, endian)?;
    if count < d.min_ranges.0 || count > d.max_ranges.0 {
        return None;
    }
    let n = count as usize;
    let table = hoff.checked_add(d.range_table_offset.0 as usize)?;
    let stride = d.range_entry_stride.0 as usize;
    let addr_bits = d.address_bits.0;

    let mut ranges: Vec<(u64, u64)> = Vec::with_capacity(n);
    for i in 0..n {
        let entry = table.checked_add(i.checked_mul(stride)?)?;
        let s = read_field(img, entry, &d.range_start, endian)?;
        let e = read_field(img, entry, &d.range_end, endian)?;
        // Address-width constraint (e.g. EGS's 24-bit LL HH SS 00).
        if addr_bits != 0 && addr_bits < 64 && ((s >> addr_bits) != 0 || (e >> addr_bits) != 0) {
            return None;
        }
        if s > e || s < base {
            return None;
        }
        let soff = s.checked_sub(base)? as usize;
        // The last covered byte must be inside the image.
        let end_idx = if d.inclusive_end {
            e.checked_sub(base)? as usize + 1
        } else {
            e.checked_sub(base)? as usize
        };
        if end_idx > img.len() || end_idx <= soff {
            return None;
        }
        // Strictly ascending, non-overlapping (compare inclusive ends).
        if matches!(ranges.last(), Some(&(_, prev_e)) if s <= d.inc_end(prev_e)) {
            return None;
        }
        ranges.push((s, e));
    }
    // Optional terminator word right after the N-th range.
    if let Some(term) = d.terminator {
        let toff = table.checked_add(n.checked_mul(stride)?)?;
        if read_uint(img, toff, 4, endian)? != term.0 {
            return None;
        }
    }
    let desc = Desc {
        module: module.to_string(),
        header,
        count,
        stored,
        ranges,
    };
    // Self-exclusion: no range may cover the descriptor itself.
    if d.self_exclusion && desc.covers_any(d, header, d.desc_end(header, count)) {
        return None;
    }
    Some(desc)
}

/// The single accepted layout for `img`, or `None` (refuse) when no candidate
/// layout — or more than one — validates structurally.
fn locate(cfg: &DataDrivenConfig, img: &[u8]) -> Option<Located> {
    let d = &cfg.descriptor;
    let mut found: Vec<Located> = Vec::new();
    'layout: for &layout in cfg
        .layouts
        .iter()
        .filter(|l| l.size.0 as usize == img.len())
    {
        let mut modules = Vec::with_capacity(cfg.modules.len());
        for m in &cfg.modules {
            let mut hits = m
                .headers
                .iter()
                .filter_map(|h| parse_desc(cfg, img, layout, &m.name, h.0));
            match (hits.next(), hits.next()) {
                (Some(desc), None) => modules.push(desc),
                _ => continue 'layout, // none, or ambiguous
            }
        }
        // No module's ranges may cover any module's descriptor.
        for desc in &modules {
            if modules
                .iter()
                .any(|o| o.covers_any(d, desc.header, d.desc_end(desc.header, desc.count)))
            {
                continue 'layout;
            }
        }
        found.push(Located { layout, modules });
    }
    if found.len() == 1 {
        found.pop()
    } else {
        None
    }
}

/// Effective seed for a module (its override, else the config default).
fn module_seed(cfg: &DataDrivenConfig, module: &str) -> u64 {
    cfg.modules
        .iter()
        .find(|m| m.name == module)
        .and_then(|m| m.seed)
        .unwrap_or(cfg.seed)
        .0
}

/// CRC over a module's concatenated ranges.
fn compute(cfg: &DataDrivenConfig, loc: &Located, img: &[u8], desc: &Desc) -> u64 {
    let d = &cfg.descriptor;
    let mut data: Vec<u8> = Vec::new();
    for &(s, e) in &desc.ranges {
        let so = loc.off(s);
        let eo = if d.inclusive_end {
            loc.off(e) + 1
        } else {
            loc.off(e)
        };
        data.extend_from_slice(&img[so..eo]);
    }
    match cfg.algorithm {
        CrcKind::Crc16Arc => {
            crate::crc16_arc_seeded(&data, module_seed(cfg, &desc.module) as u16) as u64
        }
        CrcKind::Crc32Bosch => crate::crc32_bosch(&data) as u64,
    }
}

fn status(cfg: &DataDrivenConfig, loc: &Located, img: &[u8], desc: &Desc) -> BlockStatus {
    let d = &cfg.descriptor;
    let computed = compute(cfg, loc, img, desc);
    let lo = loc.off(desc.ranges[0].0) as u32;
    let last = desc.ranges[desc.ranges.len() - 1].1;
    let hi = loc.off(d.inc_end(last)) as u32;
    BlockStatus {
        name: format!("{}-{}", cfg.id, desc.module),
        region: MemoryRegion::new(lo, hi - lo + 1),
        stored: desc.stored,
        computed,
        ok: computed == desc.stored,
    }
}

fn not_recognised(cfg: &DataDrivenConfig) -> Error {
    Error::Unsupported(format!(
        "{}: no configured layout validates structurally (image size, descriptor \
         addresses, range table, terminator or self-exclusion); refusing to guess",
        cfg.id
    ))
}

/// Write the stored-CRC field of every stale module (count untouched).
fn rewrite(cfg: &DataDrivenConfig, loc: &Located, img: &mut [u8]) -> Vec<Fix> {
    let f = &cfg.descriptor.stored_crc;
    let endian = cfg.endianness;
    let width = f.width.0 as usize;
    // Plan first, so the shared borrow of `img` for compute ends before writes.
    let plan: Vec<(String, u64, usize, u64)> = loc
        .modules
        .iter()
        .filter_map(|desc| {
            let computed = compute(cfg, loc, img, desc) & f.mask.0;
            (computed != desc.stored).then(|| {
                let at = loc.off(desc.header) + f.offset.0 as usize;
                (desc.module.clone(), desc.stored, at, computed)
            })
        })
        .collect();
    let mut fixes = Vec::new();
    for (module, old, at, computed) in plan {
        let cur = read_uint(img, at, width, endian).unwrap_or(0);
        let m = f.mask.0 << f.shift.0;
        let newv = (cur & !m) | ((computed & f.mask.0) << f.shift.0);
        write_uint(img, at, width, endian, newv);
        fixes.push(Fix {
            name: format!("{}-{}", cfg.id, module),
            offset: at as u32,
            old,
            new: computed,
        });
    }
    fixes
}

fn correct_standalone(cfg: &DataDrivenConfig, img: &mut [u8]) -> Result<Vec<Fix>> {
    let loc = locate(cfg, img).ok_or_else(|| not_recognised(cfg))?;
    if cfg.needs_reference {
        return Err(Error::Unsupported(format!(
            "{}: this family's seed is firmware-specific and not known standalone; \
             correct against your own untouched stock read (correct_with_reference)",
            cfg.id
        )));
    }
    let any_match = loc
        .modules
        .iter()
        .any(|desc| compute(cfg, &loc, img, desc) == desc.stored);
    if !any_match {
        return Err(Error::Unsupported(format!(
            "{}: no module's stored CRC matches, so base and seed are unproven on this \
             image; refusing to write (correct against your own untouched stock read)",
            cfg.id
        )));
    }
    Ok(rewrite(cfg, &loc, img))
}

fn correct_reference(cfg: &DataDrivenConfig, img: &mut [u8], reference: &[u8]) -> Result<Vec<Fix>> {
    let loc = locate(cfg, img).ok_or_else(|| not_recognised(cfg))?;
    let Some(rloc) = locate(cfg, reference) else {
        return Err(Error::Unsupported(format!(
            "{}: the reference does not validate structurally; refusing",
            cfg.id
        )));
    };
    let same = rloc.layout == loc.layout
        && rloc.modules.len() == loc.modules.len()
        && rloc
            .modules
            .iter()
            .zip(&loc.modules)
            .all(|(r, d)| r.module == d.module && r.header == d.header && r.ranges == d.ranges);
    if !same {
        return Err(Error::Unsupported(format!(
            "{}: the reference has a different layout or descriptors than the image; refusing",
            cfg.id
        )));
    }
    if let Some(r) = rloc
        .modules
        .iter()
        .find(|r| compute(cfg, &rloc, reference, r) != r.stored)
    {
        return Err(Error::Unsupported(format!(
            "{}: reference module {} does not verify, so it cannot prove base and seed; refusing",
            cfg.id, r.module
        )));
    }
    Ok(rewrite(cfg, &loc, img))
}

// ---------------------------------------------------------------------------
// The algorithm
// ---------------------------------------------------------------------------

/// A [`ChecksumAlgo`] whose behaviour is defined entirely by a
/// [`DataDrivenConfig`]. Construct one with [`get`] (shipped configs) or
/// directly from a borrowed config via [`DataDrivenCrc::new`].
pub struct DataDrivenCrc<'a> {
    cfg: &'a DataDrivenConfig,
}

impl<'a> DataDrivenCrc<'a> {
    /// Build an engine from a borrowed config.
    pub fn new(cfg: &'a DataDrivenConfig) -> Self {
        Self { cfg }
    }
}

impl ChecksumAlgo for DataDrivenCrc<'_> {
    fn id(&self) -> &str {
        &self.cfg.id
    }

    fn verify(&self, image: &[u8]) -> Result<Vec<BlockStatus>> {
        Ok(match locate(self.cfg, image) {
            Some(loc) => loc
                .modules
                .iter()
                .map(|d| status(self.cfg, &loc, image, d))
                .collect(),
            None => Vec::new(),
        })
    }

    fn verify_report(
        &self,
        image: &[u8],
        representation: Representation,
    ) -> Result<Vec<BlockReport>> {
        let Some(loc) = locate(self.cfg, image) else {
            return Ok(Vec::new());
        };
        let blocks: Vec<BlockStatus> = loc
            .modules
            .iter()
            .map(|d| status(self.cfg, &loc, image, d))
            .collect();
        // Recognised only when a module already matches (proves base + seed).
        let (rep, recog) = if blocks.iter().any(|b| b.ok) {
            (Representation::RawFullImage, Recognition::Recognised)
        } else {
            (representation, Recognition::Consistent)
        };
        Ok(blocks
            .into_iter()
            .map(|b| BlockReport::new(b, rep, ChecksumKind::Embedded, recog))
            .collect())
    }

    fn correct(&self, image: &mut [u8]) -> Result<Vec<Fix>> {
        correct_standalone(self.cfg, image)
    }

    fn correct_with_reference(&self, image: &mut [u8], reference: &[u8]) -> Result<Vec<Fix>> {
        correct_reference(self.cfg, image, reference)
    }
}

// ---------------------------------------------------------------------------
// Shipped config registry
// ---------------------------------------------------------------------------

/// The configs shipped in this crate, embedded at build time (no runtime FS
/// dependency). Each re-expresses a family already validated in this repo.
const SHIPPED_JSON: &[&str] = &[
    include_str!("../data/chk10/egs52-dd.json"),
    include_str!("../data/chk10/egs53-dd.json"),
];

static CONFIGS: OnceLock<Vec<DataDrivenConfig>> = OnceLock::new();

/// Parse (once) and return the shipped configs, kept alive for the program's
/// lifetime so their strings can back `&'static` [`AlgoInfo`] entries.
fn configs() -> &'static [DataDrivenConfig] {
    CONFIGS.get_or_init(|| {
        SHIPPED_JSON
            .iter()
            .map(|json| {
                parse_config(json).expect("a shipped chk10 config must parse (checked by tests)")
            })
            .collect()
    })
}

/// Resolve a data-driven engine by id, or `None` if no shipped config matches.
pub fn get(id: &str) -> Option<DataDrivenCrc<'static>> {
    configs()
        .iter()
        .find(|c| c.id == id)
        .map(DataDrivenCrc::new)
}

/// Catalogue entries for every shipped data-driven config, for
/// [`crate::algorithms`].
pub fn infos() -> Vec<AlgoInfo> {
    configs()
        .iter()
        .map(|c| AlgoInfo {
            id: c.id.as_str(),
            name: c.name.as_str(),
            family: c.family.as_str(),
            needs_reference: c.needs_reference,
            notes: c.notes.as_str(),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::egs;

    // ---- Shipped configs -------------------------------------------------

    #[test]
    fn shipped_configs_parse_and_are_distinct() {
        let cs = configs();
        assert_eq!(cs.len(), SHIPPED_JSON.len());
        for c in cs {
            assert!(!c.id.is_empty() && !c.modules.is_empty() && !c.layouts.is_empty());
            assert!(get(&c.id).is_some());
        }
        assert!(get("not-a-config").is_none());
    }

    // ---- EGS synthetic image builders (mirror crates/.../egs.rs tests) ----

    const EGS52_A: &[(u64, u64)] = &[
        (0x9_0010, 0x9_00D7),
        (0x9_0228, 0x9_FFFF),
        (0xA_0000, 0xA_FFFF),
        (0xD_0000, 0xD_FFFF),
        (0xE_0000, 0xE_FFFF),
        (0xF_0000, 0xF_FFFF),
    ];
    const EGS52_B: &[(u64, u64)] = &[(0xB_00B4, 0xB_FFFF), (0xC_0000, 0xC_FFFF)];
    const EGS52_SEED: u16 = 0x7878;

    fn noise(len: usize) -> Vec<u8> {
        let mut x: u32 = 0x1234_5678;
        (0..len)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 17;
                x ^= x << 5;
                x as u8
            })
            .collect()
    }

    /// Write a descriptor (placeholder CRC, given N) at CPU `hdr`, base 0, in
    /// the EGS layout: `(N<<16)` word, LE u32 inclusive ranges, 0xFFFFFFFF term.
    fn put_desc(img: &mut [u8], hdr: u64, ranges: &[(u64, u64)]) {
        let off = hdr as usize;
        let n = ranges.len() as u32;
        img[off..off + 4].copy_from_slice(&(n << 16).to_le_bytes());
        for (i, &(s, e)) in ranges.iter().enumerate() {
            let at = off + 4 + 8 * i;
            img[at..at + 4].copy_from_slice(&(s as u32).to_le_bytes());
            img[at + 4..at + 8].copy_from_slice(&(e as u32).to_le_bytes());
        }
        let t = off + 4 + 8 * ranges.len();
        img[t..t + 4].copy_from_slice(&0xFFFF_FFFFu32.to_le_bytes());
    }

    fn seal(img: &mut [u8], seed: u16, mods: &[(u64, &[(u64, u64)])]) {
        for &(hdr, ranges) in mods {
            let mut stream = Vec::new();
            for &(s, e) in ranges {
                stream.extend_from_slice(&img[s as usize..=e as usize]);
            }
            let crc = crate::crc16_arc_seeded(&stream, seed);
            let off = hdr as usize;
            img[off..off + 2].copy_from_slice(&crc.to_le_bytes());
        }
    }

    fn egs52_image() -> Vec<u8> {
        let mut img = noise(0x10_0000);
        put_desc(&mut img, 0x9_0124, EGS52_A);
        put_desc(&mut img, 0xB_0080, EGS52_B);
        seal(
            &mut img,
            EGS52_SEED,
            &[(0x9_0124, EGS52_A), (0xB_0080, EGS52_B)],
        );
        img
    }

    fn same_status(a: &BlockStatus, b: &BlockStatus) {
        assert_eq!(a.region, b.region, "region");
        assert_eq!((a.stored, a.computed, a.ok), (b.stored, b.computed, b.ok));
    }

    // ---- Proof: the data-driven engine reproduces the hardcoded one ------

    #[test]
    fn egs52_dd_matches_hardcoded_on_verify() {
        let img = egs52_image();
        let dd = get("egs52-dd").expect("egs52-dd ships");

        let a = egs::Egs52.verify(&img).unwrap();
        let b = dd.verify(&img).unwrap();
        assert_eq!(a.len(), 2);
        assert_eq!(b.len(), 2);
        for (x, y) in a.iter().zip(&b) {
            same_status(x, y);
            assert!(x.ok, "all modules valid in a sealed image");
        }
        // Recognised + RawFullImage, exactly like the hardcoded engine.
        let rep = dd.verify_report(&img, Representation::Unknown).unwrap();
        assert!(rep
            .iter()
            .all(|r| r.is_supported() && r.representation == Representation::RawFullImage));
    }

    #[test]
    fn egs52_dd_correct_is_byte_identical_to_hardcoded() {
        let good = egs52_image();
        let mut via_hard = good.clone();
        let mut via_dd = good.clone();
        via_hard[0xD_1234] ^= 0x5A; // edit module A data
        via_dd[0xD_1234] ^= 0x5A;

        let fh = egs::Egs52.correct(&mut via_hard).unwrap();
        let fd = get("egs52-dd").unwrap().correct(&mut via_dd).unwrap();
        assert_eq!(fh.len(), 1);
        assert_eq!(fd.len(), 1);
        // Same stored-CRC bytes written at the same header offset.
        assert_eq!(fh[0].offset, fd[0].offset);
        assert_eq!((fh[0].old, fh[0].new), (fd[0].old, fd[0].new));
        assert_eq!(via_hard, via_dd, "corrected images are byte-identical");
        assert!(get("egs52-dd")
            .unwrap()
            .verify(&via_dd)
            .unwrap()
            .iter()
            .all(|b| b.ok));
    }

    #[test]
    fn egs52_dd_flash_data_only_layout_and_refusals() {
        let img = egs52_image();
        let dd = get("egs52-dd").unwrap();

        // The 0x90000-based flash-data-only read is also accepted.
        let data = img[0x9_0000..].to_vec();
        let st = dd.verify(&data).unwrap();
        assert_eq!(st.len(), 2);
        assert!(st.iter().all(|b| b.ok));
        assert_eq!(st[0].region.address, 0x10);

        // Wrong size is refused (nothing written).
        assert!(dd.verify(&img[..0xF_FFFF]).unwrap().is_empty());
        let mut grown = img.clone();
        grown.push(0xFF);
        assert!(dd.verify(&grown).unwrap().is_empty());

        // Missing terminator / byte-3-set address are structural refusals.
        let mut bad = img.clone();
        bad[0x9_0124 + 4 + 8 * 6] = 0x00; // clobber terminator
        assert!(dd.verify(&bad).unwrap().is_empty());
        let mut bad = img.clone();
        bad[0x9_0124 + 4 + 3] = 0x01; // address byte 3 non-zero
        assert!(dd.verify(&bad).unwrap().is_empty());
    }

    #[test]
    fn egs52_dd_match_first_refuses_when_all_stale() {
        let mut img = egs52_image();
        img[0xD_1234] ^= 1; // module A data
        img[0xB_5000] ^= 1; // module B data
        let dd = get("egs52-dd").unwrap();
        let rep = dd.verify_report(&img, Representation::Unknown).unwrap();
        assert!(rep
            .iter()
            .all(|r| r.recognition == Recognition::Consistent && !r.status.ok));
        let before = img.clone();
        assert!(matches!(dd.correct(&mut img), Err(Error::Unsupported(_))));
        assert_eq!(img, before, "nothing written");
    }

    // ---- Synthetic made-up descriptors exercising the generic engine -----

    /// A made-up family: a two-`u16` header `[crc][count]` (no packed word, no
    /// terminator, no self-exclusion), CRC-16/ARC seed 0x1234, one module.
    const SYNTH16: &str = r#"{
        "id": "synthetic16-dd",
        "name": "Synthetic u16-header CRC-16 descriptor",
        "family": "synthetic",
        "notes": "test-only made-up descriptor",
        "algorithm": "crc16-arc",
        "seed": "0x1234",
        "endianness": "little",
        "layouts": [ { "base": 0, "size": 256 } ],
        "descriptor": {
            "stored-crc":  { "offset": 0, "width": 2 },
            "range-count": { "offset": 2, "width": 2 },
            "range-table-offset": 4,
            "range-entry-stride": 8,
            "range-start": { "offset": 0, "width": 4 },
            "range-end":   { "offset": 4, "width": 4 },
            "inclusive-end": true,
            "min-ranges": 1,
            "max-ranges": 8
        },
        "modules": [
            { "name": "M", "headers": [ "0x10" ] },
            { "name": "N", "headers": [ "0x30" ] }
        ]
    }"#;

    /// Build the 256-byte synthetic image with one descriptor at 0x10 covering
    /// 0x20..=0x3F, then seal its CRC.
    fn synth_image_u16() -> Vec<u8> {
        let mut img = noise(256);
        // Two u16-header descriptors [crc][count=1] + one u32 inclusive range
        // (so match-first has a proving module). M @0x10 covers 0x80..=0x9F,
        // N @0x30 covers 0xA0..=0xBF.
        img[0x12..0x14].copy_from_slice(&1u16.to_le_bytes());
        img[0x14..0x18].copy_from_slice(&0x80u32.to_le_bytes());
        img[0x18..0x1C].copy_from_slice(&0x9Fu32.to_le_bytes());
        img[0x32..0x34].copy_from_slice(&1u16.to_le_bytes());
        img[0x34..0x38].copy_from_slice(&0xA0u32.to_le_bytes());
        img[0x38..0x3C].copy_from_slice(&0xBFu32.to_le_bytes());
        let m = crate::crc16_arc_seeded(&img[0x80..=0x9F], 0x1234);
        let n = crate::crc16_arc_seeded(&img[0xA0..=0xBF], 0x1234);
        img[0x10..0x12].copy_from_slice(&m.to_le_bytes());
        img[0x30..0x32].copy_from_slice(&n.to_le_bytes());
        img
    }

    #[test]
    fn synthetic_u16_verifies_and_corrects() {
        let cfg = parse_config(SYNTH16).unwrap();
        let algo = DataDrivenCrc::new(&cfg);
        let mut img = synth_image_u16();

        let st = algo.verify(&img).unwrap();
        assert_eq!(st.len(), 2);
        assert_eq!(st[0].name, "synthetic16-dd-M");
        assert_eq!(st[0].region, MemoryRegion::new(0x80, 0x20));
        assert!(st.iter().all(|b| b.ok), "sealed synthetic image verifies");

        // Corrupt module M's data: it goes stale while N still proves the
        // layout, so match-first correct() fixes only M.
        img[0x88] ^= 0xFF;
        let st = algo.verify(&img).unwrap();
        assert!(!st[0].ok && st[1].ok);
        let fixes = algo.correct(&mut img).unwrap();
        assert_eq!(fixes.len(), 1);
        assert_eq!(fixes[0].offset, 0x10, "stored CRC is the two bytes at 0x10");
        assert!(algo.verify(&img).unwrap().iter().all(|b| b.ok));
        assert!(algo.correct(&mut img).unwrap().is_empty(), "idempotent");
    }

    /// The same descriptor shape with a 4-byte stored CRC and the crc32-bosch
    /// primitive — proves the algorithm-kind switch is data, not code.
    const SYNTH32: &str = r#"{
        "id": "synthetic32-dd",
        "name": "Synthetic CRC-32 descriptor",
        "family": "synthetic",
        "notes": "test-only made-up descriptor (crc32-bosch)",
        "algorithm": "crc32-bosch",
        "endianness": "little",
        "layouts": [ { "base": 0, "size": 256 } ],
        "descriptor": {
            "stored-crc":  { "offset": 0, "width": 4 },
            "range-count": { "offset": 4, "width": 4 },
            "range-table-offset": 8,
            "range-entry-stride": 8,
            "range-start": { "offset": 0, "width": 4 },
            "range-end":   { "offset": 4, "width": 4 },
            "inclusive-end": true,
            "min-ranges": 1,
            "max-ranges": 8
        },
        "modules": [
            { "name": "M", "headers": [ "0x10" ] },
            { "name": "N", "headers": [ "0x30" ] }
        ]
    }"#;

    fn synth_image_u32() -> Vec<u8> {
        let mut img = noise(256);
        // Two u32-header descriptors (crc,count,range; range-table-offset 8),
        // M @0x10 over 0x80..=0x9F and N @0x30 over 0xA0..=0xBF, crc32-bosch.
        img[0x14..0x18].copy_from_slice(&1u32.to_le_bytes());
        img[0x18..0x1C].copy_from_slice(&0x80u32.to_le_bytes());
        img[0x1C..0x20].copy_from_slice(&0x9Fu32.to_le_bytes());
        img[0x34..0x38].copy_from_slice(&1u32.to_le_bytes());
        img[0x38..0x3C].copy_from_slice(&0xA0u32.to_le_bytes());
        img[0x3C..0x40].copy_from_slice(&0xBFu32.to_le_bytes());
        let m = crate::crc32_bosch(&img[0x80..=0x9F]);
        let n = crate::crc32_bosch(&img[0xA0..=0xBF]);
        img[0x10..0x14].copy_from_slice(&m.to_le_bytes());
        img[0x30..0x34].copy_from_slice(&n.to_le_bytes());
        img
    }

    #[test]
    fn synthetic_u32_crc32_bosch_verifies_and_corrects() {
        let cfg = parse_config(SYNTH32).unwrap();
        let algo = DataDrivenCrc::new(&cfg);
        let mut img = synth_image_u32();

        let st = algo.verify(&img).unwrap();
        assert_eq!(st.len(), 2);
        assert_eq!(st[0].region, MemoryRegion::new(0x80, 0x20));
        assert!(st.iter().all(|b| b.ok));

        img[0x88] ^= 0xA5; // corrupt M; N stays valid to prove the layout
        let st = algo.verify(&img).unwrap();
        assert!(!st[0].ok && st[1].ok);
        let fixes = algo.correct(&mut img).unwrap();
        assert_eq!(fixes.len(), 1);
        assert_eq!(fixes[0].offset, 0x10);
        assert!(algo.verify(&img).unwrap().iter().all(|b| b.ok));
    }

    #[test]
    fn needs_reference_config_refuses_standalone_correct() {
        // A config flagged needs-reference refuses standalone correction even
        // when a module matches, and corrects against a verifying reference.
        let json = SYNTH16.replace(
            "\"algorithm\": \"crc16-arc\",",
            "\"algorithm\": \"crc16-arc\",\n        \"needs-reference\": true,",
        );
        let cfg = parse_config(&json).unwrap();
        let algo = DataDrivenCrc::new(&cfg);
        let stock = synth_image_u16();
        let mut tuned = stock.clone();
        tuned[0x88] ^= 0x11; // corrupt module M's data

        assert!(matches!(
            algo.correct(&mut tuned),
            Err(Error::Unsupported(_))
        ));
        let fixes = algo.correct_with_reference(&mut tuned, &stock).unwrap();
        assert_eq!(fixes.len(), 1);
        assert!(algo.verify(&tuned).unwrap().iter().all(|b| b.ok));
    }
}
