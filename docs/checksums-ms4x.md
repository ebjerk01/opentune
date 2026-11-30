# Siemens MS4x flash checksum (BMW MS41 / MS42 / MS43)

Reference for the `ms4x` checksum engine (`crates/opentune-checksum/src/ms4x.rs`).
The Siemens MS4x DME (BMW M52/M52TU/M54 era, Infineon C16x/C167) is **not** a
Bosch unit, so it is documented here rather than in
[`BOSCH-CHECKSUM.md`](BOSCH-CHECKSUM.md); only the CRC primitive is shared.

## Provenance (clean-room)

The descriptor layout and slot offsets are public MS4X-community documentation
(<https://www.ms4x.net>); CRC-16/ARC is a public standard already implemented in
this crate (`crc16_arc_seeded`, used by the Mercedes EGS engine). The slot
layout, the per-section init source and the window rule were **re-derived and
validated against the owner's own BMW library dumps** (own-capture clean-room);
no ECU boot code, tool or library was copied. A license-compatible open-source
reference is openremap-core `services/checksums/ms43.py` (GPL-3.0-or-later) —
cited, not copied.

## Descriptor

Each checksummed section carries a descriptor table at a fixed file offset
("slot"), sitting in the flash gap between protected regions:

```text
+0x00  u16 LE  stored CRC-16
+0x02  u16 LE  block count N  (1..=16)
+0x04  N x { u32 LE start; u32 LE end }   both inclusive
```

The protected data is the N blocks concatenated (each inclusive of its end). The
CRC is **CRC-16/ARC** (poly `0x8005`, reflected `0xA001`, refin = refout = true,
xorout `0`) seeded with a per-section 16-bit **init** taken from the firmware's
ASCII identification strings.

| family | image | slots (file offset) | block coordinates |
|--------|-------|---------------------|-------------------|
| MS42 | 512 KiB | code `0x3C24` (region `[0,0x3C23]`), cal `0x4FEE0` | file offsets |
| MS43 | 512 KiB | boot `0x3C24`, program `0x6FDE0`, cal `0x73FE0` | boot/cal file offsets; **program = memory addresses**, file = addr − `0x80000` |

## The per-section init

* The **code/boot** section (slot `0x3C24`) is always seeded `0x2D2D` — the
  firmware's `"--"` ID field.
* The **calibration** and **program** sections are seeded with a two-ASCII-
  character word from the software-number string next to the section (e.g. the
  cal-id tail digits). Its offset shifts with the ID-string length and its byte
  order differs between families, so the engine locates it by scanning a bounded
  window around the section for the printable-ASCII 16-bit value (read either
  byte order) that reproduces the stored CRC. The CRC is expressed as an affine
  function of the init so the scan costs O(16) per candidate.

## Not handled (refused, never guessed)

* **MS41** (256 KiB) does not carry this descriptor layout — an MS41 image is
  refused.
* MS43's two 32-bit **additive monitor** sums (program `0x6FDAE`, calibration
  `0x72FFC`) are **runtime** checks the ECU computes from live RAM adaptations;
  they cannot be reproduced from a static dump and are not written.

## Recognition and correction

* A section is *Recognised* when its descriptor parses and the stored CRC is
  reproduced by a located init; recognition of the image needs at least one
  section to verify (match-first, as in EGS/EDC15).
* `correct` standalone rewrites only a stale **constant-init** (code/boot)
  section and otherwise **refuses**: a stale cal/program init is the firmware ID
  word, which a stale stored CRC cannot disambiguate. Pass the owner's untouched
  stock dump to `correct_with_reference` — the true per-section init is recovered
  from the reference (which verifies) and used to recompute every stale section.
  Hence `ms4x` is flagged `needs_reference`.

## Validation (owner's library, stock images)

| section | reproduced |
|---------|------------|
| MS43 boot | 13/13 |
| MS43 calibration | 13/13 |
| MS43 program | 11/13 (two images seed from a non-ASCII field) |
| MS42 code | 29/32 |
| MS42 calibration | 32/32 |

The fixture test `reference_ms4x_images` re-checks the corpus when
`OPENTUNE_FIXTURES` is set (dumps are never committed); it asserts every stock
image is recognised and its calibration section verifies (45/45 across the
owner's MS42+MS43 library).
