# Data-defined checksum algorithms

Most checksum families OpenTune knows are compiled Rust (`opentune checksum
algos` lists them). Many real schemes, though, are a parametrised CRC or a word
sum over fixed ranges, or over ranges listed in a checksum table inside the
image. Those can be described in a **JSON descriptor** and loaded at run time,
without a code change. A loaded descriptor runs through the
same `ChecksumAlgo` verify / fix / attest path as a compiled algorithm.

The engine is `opentune_checksum::datadef`. The examples in
[`checksum-descriptors/`](checksum-descriptors/) are parsed by the doc-drift
test, which also checks that every keyword of the format is documented here.

### Relation to the built-in data-driven engine (CHK-10)

OpenTune has two ways to define a checksum by data. They cover different
layouts and do not replace each other:

| | Built-in data-driven engine (CHK-10) | Descriptor files (this page) |
|---|---|---|
| Module | `opentune_checksum::datadriven` | `opentune_checksum::datadef` |
| Layout | a self-describing in-image descriptor `{stored CRC, N, N × (start, end)}` found at documented header addresses (the EGS/MS4x walk) | fixed ranges, skip regions and balance words, or a fixed-position checksum table |
| Primitives | CRC-16/ARC (seeded), CRC-32 Bosch | any Rocksoft-model CRC-8/16/32, word sums (1/2/4-byte words, complements) |
| Where configs live | compiled in (`crates/opentune-checksum/data/chk10/`), listed by `opentune checksum algos` | loaded at run time with `--algo file:PATH[#ID]`, never listed, never named by an ECU definition |
| Reference | [checksums-chk10.md](checksums-chk10.md) | this page |

A descriptor may not reuse any built-in id, including the data-driven ones,
so `get` resolves exactly as before.

## Using a descriptor

Wherever the CLI takes a checksum algorithm id, pass `file:PATH` instead, or
`file:PATH#ID` when the file holds several descriptors:

```sh
opentune checksum verify --algo file:docs/checksum-descriptors/example-crc16-xmodem-trailer.json image.bin
opentune checksum fix    --algo file:my-tcu.json#my-tcu-cal edited.bin   # standalone descriptors only
opentune checksum fix    --algo file:my-tcu.json#my-tcu-cal --reference stock.bin edited.bin   # verify-only, writes nothing
opentune checksum attest --algo file:my-tcu.json image.bin --out att.json
```

From Rust, use `datadef::load_file`, `load_one`, `parse_json` or
`resolve_spec`. Each yields a `DataAlgo`, which implements `ChecksumAlgo`.

### Attestations bind the descriptor

`checksum attest --algo file:PATH` names the algorithm in the attestation only
by its spec, and a file at that path can change. The attestation therefore also
records `descriptor_sha256`: the SHA-256 of the descriptor file's text, taken
from the exact bytes that were parsed. Attestations made with a compiled
algorithm carry no such field, and older attestations without it still load.

`checksum recheck` re-checks a stored attestation:

```sh
opentune checksum recheck --attestation att.json image.bin
opentune checksum recheck --attestation att.json --algo file:moved/my-tcu.json image.bin
```

It exits non-zero, naming the reason, when:

- the image is not the attested bytes;
- the descriptor's SHA-256 is not the recorded one (any edit counts, even one
  that leaves the checksum result unchanged), or the algorithm is no longer
  data-defined;
- the algorithm is data-defined but the attestation records no digest;
- the stored attestation, or verifying again now, is not satisfied.

`--algo` overrides the spec the attestation names (for a descriptor that
moved; the digest must still match), and `--reference` passes the reference
image the attestation was made with. From Rust: `opentune_attest::recheck`.

The ECU-definition `checksum` field still takes only built-in ids.
Descriptor ids may not reuse a built-in id, so `get` keeps resolving the
compiled algorithms unchanged.

## Safety rules

A descriptor is a fixed-offset layout with no self-describing header. A match
therefore cannot prove that an image belongs to the family, and the engine is
conservative:

- **Recognition.** Every result is *consistent-only* and never "supported".
- **`correct`.**
  - When every block already validates, it writes nothing.
  - On a mismatch it refuses, unless the descriptor says `"correction": "standalone"`.
  - The loader accepts `standalone` only with `validation` `real-image-tested` or better.
- **No reference correction.** `--reference` is verify-only: it reports the
  image against your stock read and never writes. A validating reference
  proves the layout, but not that the image is the same ECU and software, so
  a reference could otherwise "correct" an unrelated or even blank image. A
  `with-reference` descriptor (the default) therefore never corrects an
  edited image.
- **`example` descriptors** are placeholder data. They verify, but they never
  write anything.
- **Table blocks** read their ranges from the image, so they are checked on
  every image. The image is refused (nothing is verified or written) when:
  - an entry's range covers a stored field of its own table, or the field of a
    block listed after the table;
  - an enabled entry follows an empty slot (empty slots must be trailing);
  - an enabled entry's range starts at image offset 0 (ambiguous with an
    empty slot), is empty or reversed, lies below `address_base`, runs past
    the image, or is not a whole number of sum words;
  - an empty slot's stored value is not the `disabled` marker (when one is
    declared);
  - a `substitute` word inside an entry's range is off that range's word grid.

  A reference-gated correction also needs the reference's table to describe
  the same layout (every entry's range and field) as the image's.
- **Layouts the loader rejects**, because correcting them would be ambiguous:
  - a `stored` field inside its own covered bytes (add a `skip`);
  - a `balance` word that is not a whole, aligned word inside the coverage;
  - two blocks that write the same bytes;
  - a block whose written field lies inside an *earlier* block's coverage.
    Correcting it would break the earlier block, so list the inner block first.
    Blocks are corrected in the order listed; a table's entries in table order;
  - a block that writes into a table's start or end address fields;
  - a `substitute` word that some block writes.
- **Arithmetic.** Complements are exact arithmetic on the whole accumulator.
  There is no byte-wise negation with a dropped carry, so old-source carry
  bugs cannot be expressed.
- **Provenance is mandatory.** Name a public, licence-compatible source, or
  your own black-box analysis. The clean-room rules in
  [DEVELOPMENT.md](DEVELOPMENT.md) §6 apply to descriptors exactly as they
  apply to code.

## Format

The file holds one descriptor object, or an array of them with unique ids.

A number can be written as a JSON integer or as a string: hex (`"0x7FFF0"`) or
decimal, with `_` allowed as a separator. Offsets and lengths must fit in
32 bits. Ranges are `[start, end)`: the end is exclusive. Unknown keys are
rejected.

### Top level

| Key | Meaning |
|---|---|
| `schema` | `opentune-checksum-descriptor/2`. Descriptors with `opentune-checksum-descriptor/1` still load, but may not use `table` or `substitute`. |
| `id` | 1–64 characters: lowercase letters, digits and `-`. Must not be a built-in id. |
| `name` | Short human name. |
| `family` | Grouping, e.g. a manufacturer or controller family. |
| `notes` | Optional free text: aliases, caveats. |
| `validation` | Evidence level: `example`, `implemented`, `synthetic-tested`, `real-image-tested`, `bench-tested` or `vehicle-tested` (the vocabulary of DEVELOPMENT.md §7). |
| `correction` | `with-reference` (the default: never corrected, a stock read only verifies) or `standalone`; see the safety rules. |
| `image_len` | Optional. The exact image length the layout applies to. Any other length is refused. |
| `provenance` | Required object: `source` and `license`, plus optional `file` and `commit`. |
| `blocks` | One or more protected blocks, corrected in this order. |

### Block

| Key | Meaning |
|---|---|
| `name` | Unique block name, shown in reports. |
| `ranges` | `[[start, end], …]` covered byte ranges. They must not overlap, and they are processed in the order listed (which matters for CRCs). |
| `skip` | Optional `[[start, end], …]` regions removed from the coverage. Each lies inside one range. |
| `algorithm` | The primitive; see below. |
| `stored` | Object with `offset` and `endian`. The result is stored here. The field width is the result width. |
| `balance` | Object with `offset` and `target`. The plain word sum of the coverage must equal `target`, and the covered word at `offset` is adjusted to make it so. |
| `table` | Instead of `ranges`, `skip`, `stored` and `balance`: read the ranges from a checksum table in the image; see below. Schema `/2`. |
| `substitute` | Optional `[{"offset": …, "value": …}, …]`, `sum` only, schema `/2`. The word at `offset` is read as `value` whatever the image holds there, so it is not protected (a word the ECU or flasher rewrites). It must be a whole word on the coverage's word grid. |

Give exactly one of `stored`, `balance` or `table`.

### Table block

A `table` object describes `count` entries of `stride` bytes starting at image
offset `offset`. Each entry holds a start address, an end address and the
stored result for the range between them. Every enabled entry becomes one
stored block, reported as `NAME[i]`.

| Key | Meaning |
|---|---|
| `offset` | Image offset of entry 0. |
| `count` | Number of entries (1–4096). |
| `stride` | Bytes from one entry to the next. |
| `start` | Object with `offset` (inside the entry), `width` (1, 2 or 4 bytes) and `endian`: the range's start address. |
| `end` | The same for the end address. The end is exclusive unless `end_inclusive` is true. |
| `end_inclusive` | Optional, default false: the end address is the last covered byte. |
| `stored` | Object with `offset` (inside the entry) and `endian`. Width = the result width. |
| `address_base` | Optional, default 0. Subtracted from every start/end address to get an image offset (for tables that hold CPU addresses). |
| `disabled` | Optional. A stored value that marks an entry as disabled: it is not checked or written. |

An entry whose start and end are both 0 is an **empty slot** and is skipped.
The start, end and stored fields must fit inside the stride without
overlapping. The table's position is fixed, so its stored fields take part in
the load-time rules above; its ranges are checked per image.

### Algorithm: `crc`

This follows the Rocksoft / RevEng parameter model. Catalogue entries can be
copied verbatim.

| Key | Meaning |
|---|---|
| `kind` | `crc` |
| `width` | 8, 16 or 32. |
| `poly` | The normal (unreflected) polynomial, e.g. `0x1021`. |
| `init` | The initial register value, unreflected, as RevEng lists it. |
| `refin` / `refout` | Reflect the input bytes / the final register. |
| `xorout` | The final XOR. |

Some common parameter sets:

- CRC-16/XMODEM: `0x1021`, init `0`, false/false, xorout `0`.
- CRC-16/ARC: `0x8005`, init `0`, true/true, xorout `0`.
- CRC-16/MCRF4XX: `0x1021`, init `0xFFFF`, true/true, xorout `0`.
- CRC-32/ISO-HDLC (zlib): `0x04C11DB7`, init `0xFFFFFFFF`, true/true, xorout `0xFFFFFFFF`.
- JAMCRC: the same as CRC-32/ISO-HDLC with xorout `0`.

### Algorithm: `sum`

| Key | Meaning |
|---|---|
| `kind` | `sum` |
| `word` | Word size in bytes: 1, 2 or 4. Every covered segment must be a whole number of words. |
| `endian` | `big` or `little`. Required when `word` > 1. |
| `bits` | Accumulator width: 8, 16 or 32, and at least the word width. Defaults to the word width. |
| `init` | Initial accumulator value. Defaults to 0. A fixed adjustment such as "sum − 0xFFFA" folds in here. |
| `result` | `plain` (the default), `ones-complement` (`!sum`) or `twos-complement` (`−sum`). |

A `balance` needs a `plain` sum whose `bits` equal the word width.

## Examples

- [`example-crc16-xmodem-trailer`](checksum-descriptors/example-crc16-xmodem-trailer.json):
  a CRC trailer with `stored`.
- [`example-sum16-balance`](checksum-descriptors/example-word-sums.json):
  a balance word over two ranges.
- [`example-sum16-complement-header`](checksum-descriptors/example-word-sums.json):
  a complemented little-endian sum with a skipped header that holds the stored field.

`example-word-sums.json` holds two descriptors, so select one with `#ID`.

## Subaru Denso ECU checksum tables

[`subaru-denso-ecu-tables.json`](checksum-descriptors/subaru-denso-ecu-tables.json)
expresses the Denso ECU table checksums that
[FastECU](https://github.com/miikasyvanen/FastECU) corrects. Each table entry
is 12 bytes: big-endian start address, end address (exclusive) and stored
value. The stored value is 0x5AA5A55A minus the wrapping 32-bit sum of the
big-endian words in the range; the descriptors write that as `init`
0xA55A5AA6 with a `twos-complement` result. A stored value of 0x5AA5A55A marks
an entry as disabled.

Evidence level: **`synthetic-tested`**, not validated on any real image, so
these descriptors never correct an image (`with-reference`): your own untouched
stock read can only verify one with `--reference`.
`crates/opentune-checksum/tests/denso_tables.rs` builds synthetic images and
round-trips verify and fix against an independent port of the upstream routine,
byte for byte.

| Descriptor | Image | Table(s) | FastECU flash methods |
|---|---|---|---|
| `subaru-denso-sh7055-ecu` | 512 KiB | 0x7FB80 × 17 | `sub_ecu_denso_sh7055_*` |
| `subaru-denso-sh7058-ecu` | 1 MiB | 0xFFB80 × 17 | `sub_ecu_denso_sh7058*` (petrol), `sub_tcu_denso_sh7058_can` |
| `subaru-denso-sh72531-ecu` | 1.25 MiB | 0x13F500 × 17 | `sub_ecu_denso_sh72531_can` |
| `subaru-denso-1n83m-4m-ecu` | 3984 KiB | 0x3E3E00 × 17, `address_base` 0x8F9C000 | `sub_ecu_denso_1n83m_4m_can` |
| `subaru-denso-sh7058-diesel-ecu` | 1 MiB | 0xFFB80 × 17, `substitute` 0xFFAFC = 0xFFFFFFFF | `sub_ecu_denso_sh7058_can_diesel`, `sub_ecu_denso_sh7058s_diesel_densocan` |
| `subaru-denso-sh7059-diesel-ecu` | 1.5 MiB | 0x17FB80 × 17, `substitute` 0x17FAFC = 0xFFFFFFFF | `sub_ecu_denso_sh7059_can_diesel`, `sub_ecu_denso_sh7059_diesel_densocan` |
| `subaru-denso-sh72543-diesel-ecu` | 2 MiB | 0x1FF800 × 17, then 0x1FF8E8 × 2 | `sub_ecu_denso_sh72543_can_diesel` |

Provenance (in every descriptor): miikasyvanen/FastECU at commit
`03a0df91243f7677b3bd3434a2cc8b19063422f0`, GPL-3.0 (GPLv3, no "or later"
statement). Algorithm: `modules/checksum/checksum_ecu_subaru_denso_sh7xxx.cpp`
and `checksum_ecu_subaru_denso_sh705x_diesel.cpp`. Table offsets and image
sizes: `file_actions.cpp` (`checksum_correction`) and `kernelmemorymodels.h`
(`flashdevices`). Only the documented behaviour was transcribed. No ROM data,
keys or calibration content was used.

Where the descriptors differ from the upstream routine, they refuse instead:

- **Empty slots.** Upstream stops adding its address offset after an all-zero
  entry, and treats an entry whose start or end resolves to 0 as unsummed. If
  such an entry's stored value is not 0x5AA5A55A, upstream rewrites it to
  0x5AA5A55A, which disables it. The descriptors require empty slots to be
  trailing and to hold 0x5AA5A55A, and refuse a range that starts at offset 0.
- **Self-covering tables.** Upstream computes every entry before writing any
  of them. An entry whose range covers another entry's stored field would make
  that order matter, so the descriptors refuse it.

Not expressed:

- **`sub_ecu_denso_1n83m_1_5m_can`.** Its table at 0x183E00 lies past
  FastECU's own image size for that MCU (`N83M_1_5MB`, 1488 KiB = 0x174000).
  FastECU checks that size before it computes anything, so the upstream values
  contradict each other. The variant is left out until a source resolves it.
- **Denso TCU SH7055.** This is not a table checksum; it is the built-in
  `subaru-tcu-sh7055`. The Hitachi and M32R units are out of scope here.

The crate's `tests/datadef_xval.rs` expresses three compiled algorithms as
descriptors: `subaru-tcu-sh7055`, `subaru-tcu-mh8104` and `dq250-02e`. The
test proves that each descriptor reproduces the compiled algorithm's verify
result and corrected bytes exactly. The compiled algorithms remain the
shipped implementations.

## Not (yet) expressible

Some layouts need the compiled engines:

- **Self-describing tables beyond the `table` block.** A `table` block covers
  a fixed-position array of start/end/stored entries. Directories that need
  parsing still need the compiled engines: EDC16/17 directories and DQ381
  headers. The Mercedes EGS / MS4x descriptor walk is the built-in
  data-driven engine's job (see the table above), not a descriptor file's.
- **Layouts found by searching the image**: Haldex length fields, Simos
  headers.
- **Firmware-specific constants**: EDC17.
- **Interdependent sums with an ambiguous field**: Subaru M32R.

