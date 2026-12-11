//! Cross-validation of the data-defined engine (`datadef`) against compiled
//! algorithms: a JSON descriptor expressing the same layout must give the same
//! per-block verify result and write the same bytes when correcting. The
//! built-ins stay the shipped implementations; these descriptors exist only
//! here, to prove that a descriptor reproduces a validated algorithm exactly.
use opentune_checksum::datadef::{parse_json, DataAlgo};
use opentune_checksum::{dsg, get, BlockStatus, ChecksumAlgo};
use serde_json::json;

const SCHEMA: &str = opentune_checksum::datadef::SCHEMA;

fn descriptor(
    id: &str,
    validation: &str,
    correction: &str,
    image_len: usize,
    blocks: serde_json::Value,
) -> DataAlgo {
    let v = json!({
        "schema": SCHEMA,
        "id": id,
        "name": id,
        "family": "xval",
        "validation": validation,
        "correction": correction,
        "image_len": format!("{image_len:#X}"),
        "provenance": {"source": "OpenTune cross-validation test", "license": "GPL-3.0-or-later"},
        "blocks": blocks,
    });
    let mut algos = parse_json(&v.to_string()).unwrap_or_else(|e| panic!("{id}: {e}"));
    algos.remove(0)
}

fn hex(v: usize) -> String {
    format!("{v:#X}")
}

/// Deterministic pseudo-random bytes.
fn noise(len: usize, seed: u32) -> Vec<u8> {
    let mut s = seed.wrapping_mul(2_654_435_761).wrapping_add(1);
    (0..len)
        .map(|_| {
            s = s.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            (s >> 16) as u8
        })
        .collect()
}

fn same_status(a: &[BlockStatus], b: &[BlockStatus]) {
    assert_eq!(a.len(), b.len(), "block count");
    for (x, y) in a.iter().zip(b) {
        assert_eq!(x.name, y.name);
        assert_eq!(
            (x.region.address, x.region.length),
            (y.region.address, y.region.length),
            "{}",
            x.name
        );
        assert_eq!(
            (x.stored, x.computed, x.ok),
            (y.stored, y.computed, y.ok),
            "{}",
            x.name
        );
    }
}

/// Verify agrees on `imgs`; correcting `edited` against `stock` writes the
/// same bytes and reports the same fixes.
fn agree_with_reference(native: &dyn ChecksumAlgo, data: &DataAlgo, stock: &[u8], edited: &[u8]) {
    for img in [stock, edited] {
        same_status(&native.verify(img).unwrap(), &data.verify(img).unwrap());
    }
    let (mut a, mut b) = (edited.to_vec(), edited.to_vec());
    let fa = native.correct_with_reference(&mut a, stock).unwrap();
    let fb = data.correct_with_reference(&mut b, stock).unwrap();
    assert!(!fa.is_empty());
    assert_eq!(a, b, "corrected bytes differ");
    assert_eq!(
        fa.iter()
            .map(|f| (f.name.clone(), f.offset, f.old, f.new))
            .collect::<Vec<_>>(),
        fb.iter()
            .map(|f| (f.name.clone(), f.offset, f.old, f.new))
            .collect::<Vec<_>>()
    );
    assert!(data.verify(&b).unwrap().iter().all(|s| s.ok));
    // Both refuse to correct the edited image standalone, writing nothing.
    let (mut a, mut b) = (edited.to_vec(), edited.to_vec());
    assert!(native.correct(&mut a).is_err());
    assert!(data.correct(&mut b).is_err());
    assert_eq!(a, edited);
    assert_eq!(b, edited);
}

/// Make `img` validate for a single-balance-block algorithm using the native
/// verify's `computed` (the required balance) and return it.
fn balanced(native: &dyn ChecksumAlgo, mut img: Vec<u8>, off: usize, width: usize) -> Vec<u8> {
    let need = native.verify(&img).unwrap()[0].computed;
    let bytes = need.to_be_bytes();
    img[off..off + width].copy_from_slice(&bytes[8 - width..]);
    assert!(native.verify(&img).unwrap()[0].ok);
    img
}

#[test]
fn subaru_sh7055_descriptor_matches_native() {
    const LEN: usize = 0x8_0000;
    // The twelve FastECU regions, chained in bytes (see crate::subaru_tcu).
    let ranges = [
        (0x1000, 0x2000),
        (0x3000, 0x3074),
        (0x3080, 0x7_FAFC),
        (0x7_FB80, 0x8_0000),
    ];
    let data = descriptor(
        "xval-sh7055",
        "synthetic-tested",
        "with-reference",
        LEN,
        json!([{
            "name": "sh7055-sum16",
            "ranges": ranges.iter().map(|&(s, e)| [hex(s), hex(e)]).collect::<Vec<_>>(),
            "algorithm": {"kind": "sum", "word": 2, "endian": "big"},
            "balance": {"offset": "0x7FFF4", "target": "0x5AA5"},
        }]),
    );
    let native = get("subaru-tcu-sh7055").unwrap();
    for seed in 0..3 {
        let raw = noise(LEN, seed);
        same_status(&native.verify(&raw).unwrap(), &data.verify(&raw).unwrap());
        let stock = balanced(&*native, raw, 0x7_FFF4, 2);
        let mut edited = stock.clone();
        edited[0x4_1234] ^= 0x5A;
        // An edit inside a gap changes nothing for either.
        let mut gap = stock.clone();
        gap[0x2800] ^= 0xFF;
        same_status(&native.verify(&gap).unwrap(), &data.verify(&gap).unwrap());
        assert!(data.verify(&gap).unwrap()[0].ok);
        agree_with_reference(&*native, &data, &stock, &edited);
    }
}

#[test]
fn subaru_mh8104_descriptor_matches_native() {
    const LEN: usize = 0x8_0000;
    // FastECU's fixed adjustments (- 0xFFFF - 5 * 0xFFFF_FFFF) fold into the
    // sum's initial value: -(0xFFFA) mod 2^32.
    let init = 0u32.wrapping_sub(0xFFFA);
    assert_eq!(init, 0xFFFF_0006);
    let data = descriptor(
        "xval-mh8104",
        "synthetic-tested",
        "with-reference",
        LEN,
        json!([{
            "name": "mh8104-sum32",
            "ranges": [["0x8000", "0x80000"]],
            "algorithm": {"kind": "sum", "word": 4, "endian": "big", "init": format!("{init:#X}")},
            "balance": {"offset": "0x81FC", "target": "0x5AA45AAB"},
        }]),
    );
    let native = get("subaru-tcu-mh8104").unwrap();
    for seed in 10..13 {
        let raw = noise(LEN, seed);
        same_status(&native.verify(&raw).unwrap(), &data.verify(&raw).unwrap());
        let stock = balanced(&*native, raw, 0x81FC, 4);
        let mut edited = stock.clone();
        edited[0x7_0001] = edited[0x7_0001].wrapping_add(1);
        agree_with_reference(&*native, &data, &stock, &edited);
    }
    // All-zero image: the balance must be the raw target 0x5AA5_5AA5.
    let zero = vec![0u8; LEN];
    assert_eq!(data.verify(&zero).unwrap()[0].computed, 0x5AA5_5AA5);
}

/// DQ250 02E: thirteen CRC-16/MCRF4XX sector words, a real-image-tested
/// built-in, expressed as data (standalone correction allowed at that level).
#[test]
fn dq250_02e_descriptor_matches_native() {
    let len = dsg::DQ250_02E_IMAGE_LEN;
    let sector = dsg::DQ250_02E_SECTOR;
    let cal = dsg::DQ250_02E_CAL_BASE;
    let crc = json!({"kind": "crc", "width": 16, "poly": "0x1021", "init": "0xFFFF",
                     "refin": true, "refout": true, "xorout": "0"});
    let mut blocks = Vec::new();
    for i in 0..12 {
        blocks.push(json!({
            "name": format!("dq250-02e-S{i:02}"),
            "ranges": [[hex(i * sector), hex((i + 1) * sector)]],
            "algorithm": crc,
            "stored": {"offset": hex(cal + 0x7FE2 + 2 * i), "endian": "big"},
        }));
    }
    blocks.push(json!({
        "name": "dq250-02e-CAL",
        "ranges": [[hex(cal), hex(cal + 0x7FE0)]],
        "algorithm": crc,
        "stored": {"offset": hex(cal + 0x7FFA), "endian": "big"},
    }));
    let data = descriptor(
        "xval-dq250-02e",
        "real-image-tested",
        "standalone",
        len,
        serde_json::Value::Array(blocks),
    );
    let native = get("dq250-02e").unwrap();

    // A synthetic image with the 02E footer framing and a valid table.
    let mut img = noise(len, 99);
    img[cal + 0x7FC0..cal + 0x7FE0].fill(b'_');
    img[cal + 0x7FC4..cal + 0x7FC4 + 12].copy_from_slice(b"getriebe_DSG");
    img[cal + 0x7FE0..cal + 0x7FE2].fill(0);
    img[cal + 0x7FFC..cal + 0x8000].copy_from_slice(&[0, 0, 0xFF, 0xFF]);
    for i in 0..12 {
        let c = dsg::crc16_mcrf4xx(&img[i * sector..(i + 1) * sector]);
        img[cal + 0x7FE2 + 2 * i..cal + 0x7FE4 + 2 * i].copy_from_slice(&c.to_be_bytes());
    }
    let c = dsg::crc16_mcrf4xx(&img[cal..cal + 0x7FE0]);
    img[cal + 0x7FFA..cal + 0x7FFC].copy_from_slice(&c.to_be_bytes());
    assert!(native.verify(&img).unwrap().iter().all(|s| s.ok));
    same_status(&native.verify(&img).unwrap(), &data.verify(&img).unwrap());

    // A calibration edit plus one code-sector edit: both correct identically.
    let mut edited = img.clone();
    edited[cal + 0x100] ^= 0x42;
    edited[3 * sector + 7] ^= 0x01;
    same_status(
        &native.verify(&edited).unwrap(),
        &data.verify(&edited).unwrap(),
    );
    let (mut a, mut b) = (edited.clone(), edited.clone());
    let fa = native.correct(&mut a).unwrap();
    let fb = data.correct(&mut b).unwrap();
    assert_eq!(fa.len(), 2);
    assert_eq!(a, b);
    assert_eq!(
        fa.iter().map(|f| (f.offset, f.new)).collect::<Vec<_>>(),
        fb.iter().map(|f| (f.offset, f.new)).collect::<Vec<_>>()
    );
}

/// A descriptor may never take over a built-in id: `get` keeps resolving the
/// compiled algorithm and the loader refuses the clash.
#[test]
fn descriptors_cannot_shadow_builtins() {
    for info in opentune_checksum::algorithms() {
        let v = json!({
            "schema": SCHEMA, "id": info.id, "name": "x", "family": "x",
            "validation": "synthetic-tested",
            "provenance": {"source": "t", "license": "t"},
            "blocks": [{"name": "b", "ranges": [["0", "4"]],
                        "algorithm": {"kind": "sum", "word": 1},
                        "stored": {"offset": "4", "endian": "big"}}],
        });
        assert!(parse_json(&v.to_string()).is_err(), "{} shadowed", info.id);
    }
}
