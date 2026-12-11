//! The Subaru Denso ECU table checksums shipped as data
//! (`docs/checksum-descriptors/subaru-denso-ecu-tables.json`), cross-checked on
//! synthetic images against an independent port of the routine they were
//! read from (miikasyvanen/FastECU, GPL-3.0, `checksum_ecu_subaru_denso_sh7xxx`
//! and `checksum_ecu_subaru_denso_sh705x_diesel`).
//!
//! Synthetic only: no real ECU image is used or committed. The model below
//! follows the upstream loop (disabled marker, empty slots, address offset,
//! diesel substituted word, correct-all-on-any-mismatch), so agreement shows
//! the descriptors express that routine, not that the routine is right.
use opentune_checksum::datadef::{load_file, BlockDef, DataAlgo};
use opentune_checksum::ChecksumAlgo;
use std::path::Path;

const SENT: u32 = 0x5AA5_A55A;

/// `(id, image length, [(table offset, entries)], address offset, diesel word)`
/// as FastECU's `checksum_correction` dispatches them.
type Variant = (
    &'static str,
    usize,
    &'static [(usize, usize)],
    i64,
    Option<usize>,
);

const VARIANTS: &[Variant] = &[
    (
        "subaru-denso-sh7055-ecu",
        0x80000,
        &[(0x7FB80, 17)],
        0,
        None,
    ),
    (
        "subaru-denso-sh7058-ecu",
        0x100000,
        &[(0xFFB80, 17)],
        0,
        None,
    ),
    (
        "subaru-denso-sh72531-ecu",
        0x140000,
        &[(0x13F500, 17)],
        0,
        None,
    ),
    (
        "subaru-denso-1n83m-4m-ecu",
        3984 * 1024,
        &[(0x3E3E00, 17)],
        -0x8F9_C000,
        None,
    ),
    (
        "subaru-denso-sh7058-diesel-ecu",
        0x100000,
        &[(0xFFB80, 17)],
        0,
        Some(0xFFAFC),
    ),
    (
        "subaru-denso-sh7059-diesel-ecu",
        0x180000,
        &[(0x17FB80, 17)],
        0,
        Some(0x17FAFC),
    ),
    (
        "subaru-denso-sh72543-diesel-ecu",
        0x200000,
        &[(0x1FF800, 17), (0x1FF8E8, 2)],
        0,
        None,
    ),
];

fn descriptors() -> Vec<DataAlgo> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../docs/checksum-descriptors/subaru-denso-ecu-tables.json");
    load_file(&path).expect("Denso descriptors load")
}

fn be32(b: &[u8], at: usize) -> u32 {
    u32::from_be_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}

fn put32(b: &mut [u8], at: usize, v: u32) {
    b[at..at + 4].copy_from_slice(&v.to_be_bytes());
}

/// Deterministic pseudo-random bytes.
fn noise(len: usize, seed: u32) -> Vec<u8> {
    let mut s = seed.wrapping_mul(2_654_435_761) | 1;
    (0..len)
        .map(|_| {
            s ^= s << 13;
            s ^= s >> 17;
            s ^= s << 5;
            (s >> 24) as u8
        })
        .collect()
}

/// Port of FastECU's Denso table routine (one table): returns whether every
/// entry was OK and, if not, rewrites every entry's stored value from the
/// values computed on the unmodified image, as upstream does.
fn model(rom: &mut [u8], start: usize, count: usize, offset: i64, sub: Option<usize>) -> bool {
    let mut offset = offset;
    let mut ok = true;
    let mut out = Vec::new();
    for i in 0..count {
        let at = start + 12 * i;
        let (lo, hi, diff) = (be32(rom, at), be32(rom, at + 4), be32(rom, at + 8));
        if lo == 0 && hi == 0 {
            offset = 0;
        }
        let lo_o = (lo as i64 + offset) as u32;
        let hi_o = (hi as i64 + offset) as u32;
        if i == 0 && lo_o == 0 && hi_o == 0 && diff == SENT {
            return true; // "ROM has all checksums disabled"
        }
        let mut sum = 0u32;
        if lo_o != 0 && hi_o != 0 && diff != SENT {
            let mut j = lo_o as usize;
            while j < hi_o as usize {
                let w = if Some(j) == sub {
                    0xFFFF_FFFF
                } else {
                    be32(rom, j)
                };
                sum = sum.wrapping_add(w);
                j += 4;
            }
        }
        let check = SENT.wrapping_sub(sum);
        ok &= diff == check;
        out.push((at + 8, check));
    }
    if !ok {
        for (f, v) in out {
            put32(rom, f, v);
        }
    }
    ok
}

/// Run the model over every table of a variant, in order.
fn model_all(rom: &mut [u8], v: &Variant) -> bool {
    let mut ok = true;
    for (k, &(start, count)) in v.2.iter().enumerate() {
        // The diesel word applies to the first (main) table only.
        let sub = if k == 0 { v.4 } else { None };
        ok &= model(rom, start, count, v.3, sub);
    }
    ok
}

/// A synthetic image: noise, six enabled entries tiling the flash from 0x100
/// up to the main table, one entry disabled by the marker, the rest empty slots; a
/// second table gets one entry above both tables. Then made valid by the
/// model, so the stock image is consistent by upstream's own rule.
fn stock(v: &Variant, seed: u32) -> Vec<u8> {
    let mut rom = noise(v.1, seed);
    let base = (-v.3) as u32;
    for (k, &(start, count)) in v.2.iter().enumerate() {
        for i in 0..count {
            put32(&mut rom, start + 12 * i, 0);
            put32(&mut rom, start + 12 * i + 4, 0);
            put32(&mut rom, start + 12 * i + 8, SENT);
        }
        let ranges: Vec<(usize, usize)> = if k == 0 {
            // Up to the table itself, so the diesel word just below it is covered.
            let (lo, hi) = (0x100usize, start & !3);
            let step = ((hi - lo) / 6) & !3;
            (0..6)
                .map(|i| (lo + i * step, if i == 5 { hi } else { lo + (i + 1) * step }))
                .collect()
        } else {
            let end = v.2[0].0.max(start) + 12 * 17 + 0x40;
            vec![(end & !3, v.1)]
        };
        for (i, &(s, e)) in ranges.iter().enumerate() {
            put32(&mut rom, start + 12 * i, s as u32 + base);
            put32(&mut rom, start + 12 * i + 4, e as u32 + base);
            put32(&mut rom, start + 12 * i + 8, 0);
        }
        if k == 0 {
            // A disabled entry with real addresses.
            let i = ranges.len();
            put32(&mut rom, start + 12 * i, 0x100 + base);
            put32(&mut rom, start + 12 * i + 4, 0x200 + base);
        }
    }
    assert!(
        !model_all(&mut rom, v),
        "the model corrects the fresh image"
    );
    assert!(model_all(&mut rom.clone(), v), "and then accepts it");
    rom
}

fn algo<'a>(all: &'a [DataAlgo], id: &str) -> &'a DataAlgo {
    all.iter()
        .find(|a| a.id == id)
        .unwrap_or_else(|| panic!("descriptor {id}"))
}

#[test]
fn descriptors_match_the_fastecu_dispatch() {
    let all = descriptors();
    assert_eq!(all.len(), VARIANTS.len(), "one descriptor per variant");
    for v in VARIANTS {
        let a = algo(&all, v.0);
        assert_eq!(a.image_len, Some(v.1), "{}", v.0);
        assert_eq!(a.provenance.license, "GPL-3.0-only");
        assert!(a.provenance.commit.is_some() && a.provenance.file.is_some());
        assert!(
            a.needs_reference(),
            "{}: synthetic-tested => reference-gated",
            v.0
        );
        let tables: Vec<(usize, usize, u64)> = a
            .blocks
            .iter()
            .map(|b| match b {
                BlockDef::Table(t) => (t.table.offset, t.table.count, t.table.address_base),
                BlockDef::Fixed(_) => panic!("{}: fixed block", v.0),
            })
            .collect();
        let want: Vec<(usize, usize, u64)> =
            v.2.iter().map(|&(o, c)| (o, c, (-v.3) as u64)).collect();
        assert_eq!(tables, want, "{}", v.0);
        let subs: Vec<usize> = a
            .blocks
            .iter()
            .flat_map(|b| match b {
                BlockDef::Table(t) => t.substitute.iter().map(|s| s.0).collect::<Vec<_>>(),
                BlockDef::Fixed(_) => Vec::new(),
            })
            .collect();
        assert_eq!(subs, v.4.into_iter().collect::<Vec<_>>(), "{}", v.0);
    }
}

#[test]
fn synthetic_images_round_trip_against_the_upstream_model() {
    let all = descriptors();
    for (n, v) in VARIANTS.iter().enumerate() {
        let a = algo(&all, v.0);
        let stock = stock(v, n as u32 + 1);

        // The model-valid stock image verifies, entry by entry.
        let blocks = a.verify(&stock).unwrap();
        let enabled = if v.2.len() == 2 { 7 } else { 6 };
        assert_eq!(blocks.len(), enabled, "{}: disabled/empty skipped", v.0);
        assert!(blocks.iter().all(|b| b.ok), "{}", v.0);
        assert!(a.correct(&mut stock.clone()).unwrap().is_empty());

        // A tune inside entry 2's range, and one near the image end (inside
        // the second table's range where there is one).
        let mut tuned = stock.clone();
        let mid = (be32(&stock, v.2[0].0 + 24) as i64 + v.3) as usize + 0x40;
        tuned[mid] ^= 0xA5;
        tuned[v.1 - 3] ^= 0x3C;
        let before = tuned.clone();
        assert!(a.verify(&tuned).unwrap().iter().any(|b| !b.ok));

        // Standalone correction refuses; the stock reference corrects.
        assert!(a.correct(&mut tuned).is_err(), "{}", v.0);
        assert_eq!(tuned, before);
        let fixes = a.correct_with_reference(&mut tuned, &stock).unwrap();
        assert!(!fixes.is_empty());
        assert!(a.verify(&tuned).unwrap().iter().all(|b| b.ok));

        // Byte for byte what the upstream routine writes.
        let mut by_model = before.clone();
        assert!(!model_all(&mut by_model, v));
        assert_eq!(tuned, by_model, "{}: same corrected bytes", v.0);
        assert!(model_all(&mut tuned.clone(), v));

        // Wrong image size: refused before anything is read.
        assert!(a.verify(&stock[..v.1 - 4]).is_err());
    }
}

#[test]
fn diesel_substituted_word_is_not_protected() {
    let all = descriptors();
    for v in VARIANTS.iter().filter(|v| v.4.is_some()) {
        let a = algo(&all, v.0);
        let mut img = stock(v, 99);
        let w = v.4.unwrap();
        img[w] ^= 0xFF;
        img[w + 3] ^= 0x01;
        assert!(a.verify(&img).unwrap().iter().all(|b| b.ok), "{}", v.0);
        assert!(model_all(&mut img.clone(), v), "{}: upstream agrees", v.0);
        img[w + 4] ^= 0x01;
        assert!(a.verify(&img).unwrap().iter().any(|b| !b.ok), "{}", v.0);
    }
}

#[test]
fn tables_the_rules_cannot_read_are_refused_not_guessed() {
    let all = descriptors();
    let v = &VARIANTS[1]; // SH7058
    let a = algo(&all, v.0);
    let t = v.2[0].0;
    let stock = stock(v, 7);
    let refused = |f: &dyn Fn(&mut Vec<u8>)| {
        let mut img = stock.clone();
        f(&mut img);
        let mut w = img.clone();
        let r = a.verify(&img).is_err() && a.correct_with_reference(&mut w, &stock).is_err();
        assert_eq!(w, img, "nothing written");
        r
    };
    // An entry covering the table itself (its own stored fields).
    assert!(refused(&|i| put32(i, t + 4, (t + 0x20) as u32)));
    // An enabled entry after an empty slot (upstream would re-base or skip).
    assert!(refused(&|i| {
        put32(i, t + 12 * 10, 0x1000);
        put32(i, t + 12 * 10 + 4, 0x2000);
        put32(i, t + 12 * 10 + 8, 0);
    }));
    // A range starting at offset 0, which upstream silently leaves unsummed.
    assert!(refused(&|i| put32(i, t, 0)));
    // An empty slot whose stored value upstream would rewrite.
    assert!(refused(&|i| put32(i, t + 12 * 16 + 8, 0x1234_5678)));
    // A range running past the image.
    assert!(refused(&|i| put32(i, t + 12 * 5 + 4, 0x10_0004)));
}
