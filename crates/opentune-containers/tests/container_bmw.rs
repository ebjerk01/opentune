//! BMW PSdZData SWE pairs, end to end through the public API.
//!
//! Every fixture is SYNTHETIC and built here: made-up identifiers, versions,
//! addresses and payloads. No BMW file (and nothing derived from one) is used.
//! The descriptor shape follows the public examples cited in
//! docs/BMW-CONTAINERS.md.

use opentune_checksum::{crc16_arc, crc32};
use opentune_containers::container::bmw::{
    self, is_ustar, CompressionStatus, ProcessClass, SegmentCheck, SweLayout, SweName,
};
use opentune_containers::container::nrv2b::compress_nrv2b_8;
use opentune_containers::container::{
    detect, flatten, unpack, Compression, ContainerKind, InputFormat, Keys, SegmentSource,
};
use std::io::Write;

fn payload(n: usize, seed: u32) -> Vec<u8> {
    (0..n as u32)
        .map(|i| {
            if (i / 64) % 3 == 0 {
                0xFF
            } else {
                (i.wrapping_mul(seed) >> 7) as u8
            }
        })
        .collect()
}

fn gzip(data: &[u8]) -> Vec<u8> {
    let mut e = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    e.write_all(data).unwrap();
    e.finish().unwrap()
}

struct Fixture {
    xml: String,
    bin: Vec<u8>,
    plain: [Vec<u8>; 3],
}

/// `.bin` = [stored 0x40 bytes][NRV2B segment][padding][stored segment]; the
/// XML has a default namespace, the Ident / SignatureTable / Checksum groups and
/// one segment written with `0x` prefixes.
fn fixture() -> Fixture {
    let header = payload(0x40, 2654435761);
    let code = payload(0x3000, 40503);
    let tail = payload(0x200, 69069);
    let nrv = compress_nrv2b_8(&code);
    assert!(nrv.len() < code.len(), "synthetic payload should compress");

    let mut bin = header.clone();
    let nrv_start = bin.len();
    bin.extend(&nrv);
    let nrv_end = bin.len() - 1;
    bin.extend([0u8; 7]); // gap the descriptor does not reference
    let tail_start = bin.len();
    bin.extend(&tail);
    let tail_end = bin.len() - 1;

    let xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<BINARY-HEADER xmlns="urn:example:synthetic" xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance">
 <BINARY-FLASHBLOCK>
  <SHORT-NAME>swfl_0000beef</SHORT-NAME>
  <SDGS>
   <SDG><SDG-CAPTION><SHORT-NAME>Ident</SHORT-NAME></SDG-CAPTION>
    <SD SI="ProcessClass">swfl</SD><SD SI="Identifier">0000beef</SD><SD SI="Version">001_002_003</SD></SDG>
   <SDG><SDG-CAPTION><SHORT-NAME>SignatureTable</SHORT-NAME></SDG-CAPTION>
    <SD SI="SignatureStatus">SIGNED</SD><SD SI="SignatureKeyLength">2048</SD>
    <SD SI="SignatureHashMode">SHA256</SD><SD SI="SignatureMode">rsa</SD></SDG>
   <SDG><SDG-CAPTION><SHORT-NAME>Checksum</SHORT-NAME></SDG-CAPTION>
    <SD SI="Mode">CRC16</SD><SD SI="Value">1234</SD></SDG>
  </SDGS>
  <FLASH-SEGMENTS>
   <FLASH-SEGMENT COMPRESSION-STATUS="UNCOMPRESSED">
    <SOURCE-START-ADDRESS>0000000</SOURCE-START-ADDRESS>
    <SOURCE-END-ADDRESS>000003F</SOURCE-END-ADDRESS>
    <TARGET-START-ADDRESS>0800000</TARGET-START-ADDRESS>
    <TARGET-END-ADDRESS>080003F</TARGET-END-ADDRESS>
   </FLASH-SEGMENT>
   <FLASH-SEGMENT COMPRESSION-STATUS="COMPRESSED">
    <SHORT-NAME>code</SHORT-NAME>
    <SOURCE-START-ADDRESS>{nrv_start:07X}</SOURCE-START-ADDRESS>
    <SOURCE-END-ADDRESS>{nrv_end:07X}</SOURCE-END-ADDRESS>
    <TARGET-START-ADDRESS>0800100</TARGET-START-ADDRESS>
    <TARGET-END-ADDRESS>08030FF</TARGET-END-ADDRESS>
   </FLASH-SEGMENT>
   <FLASH-SEGMENT>
    <SOURCE-START-ADDRESS>0x{tail_start:X}</SOURCE-START-ADDRESS>
    <SOURCE-END-ADDRESS>0x{tail_end:X}</SOURCE-END-ADDRESS>
    <TARGET-START-ADDRESS>0x0810000</TARGET-START-ADDRESS>
    <TARGET-END-ADDRESS>0x08101FF</TARGET-END-ADDRESS>
   </FLASH-SEGMENT>
  </FLASH-SEGMENTS>
 </BINARY-FLASHBLOCK>
</BINARY-HEADER>
"#
    );
    Fixture {
        xml,
        bin,
        plain: [header, code, tail],
    }
}

#[test]
fn decodes_a_synthetic_pair() {
    let f = fixture();
    assert_eq!(detect(f.xml.as_bytes()), InputFormat::BmwSweXml);
    // The bare descriptor is not decodable on its own.
    assert!(unpack(f.xml.as_bytes(), &Keys::default()).is_err());

    let swe = bmw::unpack_pair(&f.xml, &f.bin).unwrap();
    let d = &swe.descriptor;
    assert_eq!(d.short_name.as_deref(), Some("swfl_0000beef"));
    assert_eq!(
        d.ident(),
        Some((Some("swfl"), Some("0000beef"), Some("001_002_003")))
    );
    assert_eq!(d.segments.len(), 3);
    assert_eq!(d.segments[1].status, CompressionStatus::Compressed);
    // Absent attribute = uncompressed.
    assert_eq!(d.segments[2].status, CompressionStatus::Uncompressed);
    assert!(swe.notes.iter().any(|n| n.contains("signature NOT")));
    assert!(swe.notes.iter().any(|n| n.contains("CRC16 = 1234")));

    let s = &swe.segments;
    assert_eq!(s[0].address, Some(0x0800000));
    assert_eq!(s[1].id, "seg01_code");
    assert_eq!(s[1].compression, Compression::Nrv2b);
    assert_eq!(s[1].source, SegmentSource::BmwSwe);
    for (seg, want) in s.iter().zip(&f.plain) {
        assert!(seg.decoded, "{}: {:?}", seg.id, seg.note);
        assert_eq!(&seg.data, want);
    }

    let u = swe.into_unpacked();
    assert_eq!(u.kind, ContainerKind::BmwSwe);
    let img = flatten(&u.segments, 0xFF).unwrap();
    assert_eq!(img.base, 0x0800000);
    assert_eq!(img.data.len(), 0x10200);
    assert_eq!(&img.data[..0x40], &f.plain[0][..]);
    assert!(img.data[0x40..0x100].iter().all(|&b| b == 0xFF));
    assert_eq!(&img.data[0x100..0x3100], &f.plain[1][..]);
    assert_eq!(&img.data[0x10000..], &f.plain[2][..]);
}

#[test]
fn gzip_segments_and_length_mismatch_are_reported() {
    let plain = payload(0x800, 1103515245);
    let gz = gzip(&plain);
    let xml = |target_end: u32| {
        format!(
            r#"<BINARY-FLASHBLOCK><FLASH-SEGMENTS>
            <FLASH-SEGMENT COMPRESSION-STATUS="COMPRESSED">
              <LONG-NAME>part.img</LONG-NAME>
              <SOURCE-START-ADDRESS>0</SOURCE-START-ADDRESS>
              <SOURCE-END-ADDRESS>{:X}</SOURCE-END-ADDRESS>
              <TARGET-START-ADDRESS>0</TARGET-START-ADDRESS>
              <TARGET-END-ADDRESS>{target_end:X}</TARGET-END-ADDRESS>
              <COMPRESSION-METHOD>gz</COMPRESSION-METHOD>
            </FLASH-SEGMENT></FLASH-SEGMENTS></BINARY-FLASHBLOCK>"#,
            gz.len() - 1
        )
    };
    // Target range == decoded length: flash-ready.
    let ok = bmw::unpack_pair(&xml(0x7FF), &gz).unwrap();
    assert!(ok.segments[0].decoded);
    assert_eq!(ok.segments[0].compression, Compression::Gzip);
    assert_eq!(ok.segments[0].id, "seg00_part.img");
    assert_eq!(ok.segments[0].data, plain);

    // Target range == compressed length (one public example has this): the data
    // decodes, but placement is ambiguous, so it is not flash-ready and no flat
    // image is built.
    let amb = bmw::unpack_pair(&xml(gz.len() as u32 - 1), &gz).unwrap();
    assert!(!amb.segments[0].decoded);
    assert_eq!(amb.segments[0].data, plain);
    assert!(amb.segments[0]
        .note
        .as_deref()
        .unwrap()
        .contains("ambiguous"));
    assert!(flatten(&amb.segments, 0xFF).is_err());
}

#[test]
fn refuses_what_is_not_understood() {
    let bin = vec![0xAAu8; 0x20];
    let seg = |attr: &str, extra: &str, src_end: &str| {
        format!(
            r#"<FLASH-SEGMENT {attr}><SOURCE-START-ADDRESS>0</SOURCE-START-ADDRESS>
            <SOURCE-END-ADDRESS>{src_end}</SOURCE-END-ADDRESS>
            <TARGET-START-ADDRESS>100</TARGET-START-ADDRESS>
            <TARGET-END-ADDRESS>10F</TARGET-END-ADDRESS>{extra}</FLASH-SEGMENT>"#
        )
    };
    let xml = format!(
        "<BINARY-FLASHBLOCK><FLASH-SEGMENTS>{}{}{}{}{}</FLASH-SEGMENTS></BINARY-FLASHBLOCK>",
        seg(r#"COMPRESSION-STATUS="ENCRYPTED""#, "", "F"),
        seg(
            r#"COMPRESSION-STATUS="COMPRESSED""#,
            "<COMPRESSION-METHOD>lzma</COMPRESSION-METHOD>",
            "F"
        ),
        // NRV2B that is not a valid stream.
        seg(r#"COMPRESSION-STATUS="COMPRESSED""#, "", "F"),
        // Source range beyond the .bin.
        seg("", "", "40"),
        // Stored, but source (0x11) and target (0x10) lengths differ.
        seg("", "", "10"),
    );
    let swe = bmw::unpack_pair(&xml, &bin).unwrap();
    assert_eq!(swe.segments.len(), 5);
    for s in &swe.segments {
        assert!(!s.decoded, "{} should be refused", s.id);
        assert!(s.note.is_some());
    }
    assert!(swe.segments[0]
        .note
        .as_deref()
        .unwrap()
        .contains("ENCRYPTED"));
    // Every segment targets 0x100..0x10F, so overlaps are reported.
    assert!(swe.notes.iter().any(|n| n.contains("overlap")));

    // Malformed descriptors are errors, not partial results.
    assert!(bmw::unpack_pair("<BINARY-FLASHBLOCK/>", &bin).is_err());
    assert!(bmw::unpack_pair("<a><FLASH-SEGMENT/></a>", &bin).is_err());
    assert!(bmw::unpack_pair("not xml", &bin).is_err());
    let descending = "<a><FLASH-SEGMENT><SOURCE-START-ADDRESS>5</SOURCE-START-ADDRESS>\
        <SOURCE-END-ADDRESS>1</SOURCE-END-ADDRESS><TARGET-START-ADDRESS>0</TARGET-START-ADDRESS>\
        <TARGET-END-ADDRESS>4</TARGET-END-ADDRESS></FLASH-SEGMENT></a>";
    assert!(bmw::unpack_pair(descending, &bin).is_err());
}

#[test]
fn file_names() {
    let n = SweName::parse("btld_0000abcd.xml.010_000_002").unwrap();
    assert_eq!(n.class, ProcessClass::Btld);
    assert_eq!(n.sibling("bin"), "btld_0000abcd.bin.010_000_002");
    assert_eq!(
        SweName::parse("cafd_00001234.caf.003_001_000")
            .unwrap()
            .class,
        ProcessClass::Cafd
    );
}

// ---------------------------------------------------------------------------
// Checksum verification (verify-only) and the newer ustar file-container.
// All fixtures synthetic; CRC check values pin the algorithms in the checksum
// crate's own tests (CRC-16/ARC 0xBB3D, CRC-32/ISO-HDLC 0xCBF43926).
// ---------------------------------------------------------------------------

fn bz2(data: &[u8]) -> Vec<u8> {
    let mut e = bzip2::write::BzEncoder::new(Vec::new(), bzip2::Compression::default());
    e.write_all(data).unwrap();
    e.finish().unwrap()
}

/// Build a minimal, valid POSIX ustar archive from `(name, stored-bytes)` members.
fn ustar_archive(members: &[(&str, &[u8])]) -> Vec<u8> {
    let mut out = Vec::new();
    for (name, data) in members {
        let mut h = [0u8; 512];
        let nb = name.as_bytes();
        h[..nb.len()].copy_from_slice(nb);
        h[100..107].copy_from_slice(b"0000644"); // mode
        let size = format!("{:011o}", data.len());
        h[124..135].copy_from_slice(size.as_bytes());
        h[135] = b' ';
        h[156] = b'0'; // regular file
        h[257..263].copy_from_slice(b"ustar\0");
        h[263..265].copy_from_slice(b"00");
        // Header checksum (our reader ignores it; set for realism).
        for b in &mut h[148..156] {
            *b = b' ';
        }
        let sum: u32 = h.iter().map(|&b| b as u32).sum();
        h[148..154].copy_from_slice(format!("{sum:06o}").as_bytes());
        h[154] = 0;
        h[155] = b' ';
        out.extend_from_slice(&h);
        out.extend_from_slice(data);
        let pad = (512 - data.len() % 512) % 512;
        out.extend(std::iter::repeat_n(0, pad));
    }
    out.extend(std::iter::repeat_n(0, 1024)); // two zero blocks
    out
}

#[test]
fn verifies_classic_checksums() {
    let h = payload(0x20, 11); // seg0: uncompressed, no CHECKSUM -> Absent
    let plain1 = payload(0x100, 22); // seg1: gz, CHECKSUM over stored gz bytes -> Ok
    let s2 = payload(0x10, 33); // seg2: uncompressed, wrong CHECKSUM -> Mismatch
    let sig = payload(0x10, 44); // seg3: signature -> Unverifiable
    let gz1 = gzip(&plain1);

    let mut bin = Vec::new();
    let s0_start = bin.len();
    bin.extend(&h);
    let s0_end = bin.len() - 1;
    let s1_start = bin.len();
    bin.extend(&gz1);
    let s1_end = bin.len() - 1;
    let s2_start = bin.len();
    bin.extend(&s2);
    let s2_end = bin.len() - 1;
    let s3_start = bin.len();
    bin.extend(&sig);
    let s3_end = bin.len() - 1;

    let ck1 = crc16_arc(&gz1);
    let ck2_real = crc16_arc(&s2);
    let ck2_wrong = ck2_real.wrapping_add(1);
    let ck3 = crc16_arc(&sig); // correct value, but a signature segment is never enforced

    let mut unpacked = Vec::new();
    unpacked.extend(&h);
    unpacked.extend(&plain1);
    unpacked.extend(&s2);
    unpacked.extend(&sig);
    let whole = crc32(&unpacked);

    let xml = format!(
        r#"<BINARY-FLASHBLOCK>
  <SDGS><SDG><SDG-CAPTION><SHORT-NAME>Checksum</SHORT-NAME></SDG-CAPTION>
    <SD SI="Mode">CRC32</SD><SD SI="Value">{whole:08X}</SD></SDG></SDGS>
  <FLASH-SEGMENTS>
   <FLASH-SEGMENT COMPRESSION-STATUS="UNCOMPRESSED">
    <SOURCE-START-ADDRESS>{s0_start:X}</SOURCE-START-ADDRESS><SOURCE-END-ADDRESS>{s0_end:X}</SOURCE-END-ADDRESS>
    <TARGET-START-ADDRESS>0</TARGET-START-ADDRESS><TARGET-END-ADDRESS>{t0:X}</TARGET-END-ADDRESS></FLASH-SEGMENT>
   <FLASH-SEGMENT COMPRESSION-STATUS="COMPRESSED"><COMPRESSION-METHOD>gz</COMPRESSION-METHOD>
    <SOURCE-START-ADDRESS>{s1_start:X}</SOURCE-START-ADDRESS><SOURCE-END-ADDRESS>{s1_end:X}</SOURCE-END-ADDRESS>
    <TARGET-START-ADDRESS>1000</TARGET-START-ADDRESS><TARGET-END-ADDRESS>{t1:X}</TARGET-END-ADDRESS>
    <CHECKSUM>{ck1:04X}</CHECKSUM></FLASH-SEGMENT>
   <FLASH-SEGMENT COMPRESSION-STATUS="UNCOMPRESSED">
    <SOURCE-START-ADDRESS>{s2_start:X}</SOURCE-START-ADDRESS><SOURCE-END-ADDRESS>{s2_end:X}</SOURCE-END-ADDRESS>
    <TARGET-START-ADDRESS>2000</TARGET-START-ADDRESS><TARGET-END-ADDRESS>{t2:X}</TARGET-END-ADDRESS>
    <CHECKSUM>{ck2_wrong:04X}</CHECKSUM></FLASH-SEGMENT>
   <FLASH-SEGMENT COMPRESSION-STATUS="UNCOMPRESSED"><LONG-NAME>signature</LONG-NAME>
    <SOURCE-START-ADDRESS>{s3_start:X}</SOURCE-START-ADDRESS><SOURCE-END-ADDRESS>{s3_end:X}</SOURCE-END-ADDRESS>
    <TARGET-START-ADDRESS>3000</TARGET-START-ADDRESS><TARGET-END-ADDRESS>{t3:X}</TARGET-END-ADDRESS>
    <CHECKSUM>{ck3:04X}</CHECKSUM></FLASH-SEGMENT>
  </FLASH-SEGMENTS></BINARY-FLASHBLOCK>"#,
        t0 = h.len() - 1,
        t1 = 0x1000 + plain1.len() - 1,
        t2 = 0x2000 + s2.len() - 1,
        t3 = 0x3000 + sig.len() - 1,
    );

    let swe = bmw::unpack_pair(&xml, &bin).unwrap();
    assert_eq!(swe.layout, SweLayout::Classic);
    let v = swe.verify(&bin);
    assert_eq!(v.segments[0], SegmentCheck::Absent);
    assert_eq!(v.segments[1], SegmentCheck::Ok);
    assert_eq!(
        v.segments[2],
        SegmentCheck::Mismatch {
            stored: u32::from(ck2_wrong),
            computed: u32::from(ck2_real),
        }
    );
    assert_eq!(v.segments[3], SegmentCheck::Unverifiable);
    assert_eq!(v.whole, SegmentCheck::Ok);
}

#[test]
fn decodes_and_verifies_file_container() {
    let p0 = payload(0x400, 101);
    let p1a = payload(0x300, 202);
    let p1b = payload(0x180, 203); // second bzip2 stream -> MULTI-STREAM member
    let p2 = payload(0x80, 204);
    let sig = payload(0x40, 205);

    let m0 = gzip(&p0);
    let mut m1 = bz2(&p1a);
    m1.extend(bz2(&p1b)); // concatenated bzip2 streams
    let m2 = p2.clone(); // stored (no compression suffix)
    let msig = sig.clone();

    let archive = ustar_archive(&[
        ("fw0.gz", &m0),
        ("fw1.bz2", &m1),
        ("fw2", &m2),
        ("signature.bin", &msig),
    ]);
    assert!(is_ustar(&archive));

    let ck0 = crc32(&m0);
    let ck1 = crc32(&m1);
    let ck2_real = crc32(&m2);
    let ck2_wrong = ck2_real.wrapping_add(1);
    let cksig = crc32(&msig); // correct, but signature -> Unverifiable

    let mut p1 = p1a.clone();
    p1.extend(&p1b);
    let mut unpacked = Vec::new();
    unpacked.extend(&p0);
    unpacked.extend(&p1);
    unpacked.extend(&p2);
    unpacked.extend(&sig);
    let whole = crc16_arc(&unpacked);

    let seg = |idx: usize, stored_len: usize, long: &str, ck: String| {
        format!(
            r#"<FLASH-SEGMENT><LONG-NAME>{long}</LONG-NAME>
    <SOURCE-START-ADDRESS>0</SOURCE-START-ADDRESS><SOURCE-END-ADDRESS>0</SOURCE-END-ADDRESS>
    <TARGET-START-ADDRESS>{idx:X}</TARGET-START-ADDRESS><TARGET-END-ADDRESS>{end:X}</TARGET-END-ADDRESS>
    <CHECKSUM>{ck}</CHECKSUM></FLASH-SEGMENT>"#,
            end = idx + stored_len - 1,
        )
    };
    let xml = format!(
        r#"<BINARY-FLASHBLOCK>
  <SDGS><SDG><SDG-CAPTION><SHORT-NAME>Checksum</SHORT-NAME></SDG-CAPTION>
    <SD SI="Mode">CRC16</SD><SD SI="Value">{whole:04X}</SD></SDG></SDGS>
  <FLASH-SEGMENTS>{}{}{}{}</FLASH-SEGMENTS></BINARY-FLASHBLOCK>"#,
        seg(0, m0.len(), "fw0", format!("{ck0:08X}")),
        seg(1, m1.len(), "fw1", format!("{ck1:08X}")),
        seg(2, m2.len(), "fw2", format!("{ck2_wrong:08X}")),
        seg(3, msig.len(), "signature.bin", format!("{cksig:08X}")),
    );

    let swe = bmw::unpack_pair(&xml, &archive).unwrap();
    assert_eq!(swe.layout, SweLayout::FileContainer);
    assert_eq!(swe.segments[0].data, p0);
    assert_eq!(swe.segments[0].compression, Compression::Gzip);
    assert_eq!(swe.segments[1].data, p1); // multi-stream bz2 fully decoded
    assert_eq!(swe.segments[1].compression, Compression::Bzip2);
    assert_eq!(swe.segments[2].data, p2);
    assert!(swe.segments.iter().all(|s| s.decoded), "all members decode");

    let v = swe.verify(&archive);
    assert_eq!(v.segments[0], SegmentCheck::Ok);
    assert_eq!(v.segments[1], SegmentCheck::Ok);
    assert_eq!(
        v.segments[2],
        SegmentCheck::Mismatch {
            stored: ck2_wrong,
            computed: ck2_real,
        }
    );
    assert_eq!(v.segments[3], SegmentCheck::Unverifiable);
    assert_eq!(v.whole, SegmentCheck::Ok);
}

#[test]
fn rejects_malformed_ustar() {
    // A size field that runs past the archive end (here: over the per-member cap)
    // is refused with an archive error, not a panic.
    let mut archive = ustar_archive(&[("fw0", &payload(0x100, 7))]);
    archive[124..136].copy_from_slice(b"77777777777 ");
    let xml = r#"<BINARY-FLASHBLOCK><FLASH-SEGMENTS><FLASH-SEGMENT>
      <SOURCE-START-ADDRESS>0</SOURCE-START-ADDRESS><SOURCE-END-ADDRESS>0</SOURCE-END-ADDRESS>
      <TARGET-START-ADDRESS>0</TARGET-START-ADDRESS><TARGET-END-ADDRESS>0</TARGET-END-ADDRESS>
      </FLASH-SEGMENT></FLASH-SEGMENTS></BINARY-FLASHBLOCK>"#;
    assert!(bmw::unpack_pair(xml, &archive).is_err());
}
