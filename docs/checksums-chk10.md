# CHK-10: data-driven descriptor-CRC configs

Reference for the data-driven checksum loader
(`crates/opentune-checksum/src/datadriven.rs`). It lets a **descriptor-CRC**
family be defined by a JSON config instead of a hand-written Rust engine, and
wires the resulting id into `opentune_checksum::get` / `algorithms()` like any
other algorithm.

This is the loader the `AlgoInfo` / `algorithms()` "plugins as data"
*description* catalogue anticipated. It is **additive**: the hardcoded engines
(`egs`, `ms4x`, `tcu`, …) are unchanged, and a data-driven id runs alongside
them.

## What a descriptor-CRC family is

The engine generalises the walk the `egs` and `ms4x` engines already perform.
An image carries, at a fixed **header** address, a descriptor:

```text
{ stored CRC, range count N, N x (start address, end address) }
```

The checksum is a CRC over the image bytes in the N ranges, concatenated. Each
descriptor sits in a flash gap that its own ranges exclude, so rewriting a
stored CRC never changes a covered byte.

## Config format

A config is one JSON object. Numeric fields accept a JSON integer **or** a
string in hex (`"0x90124"`, `_` separators allowed) or decimal — firmware
addresses read best in hex.

| key | meaning |
|-----|---------|
| `id` | canonical id passed to `get` and named in an ECU def |
| `name`, `family`, `notes` | catalogue metadata (as `AlgoInfo`) |
| `needs-reference` | `true` when the seed is not known standalone (correction then requires a reference); default `false` |
| `algorithm` | `"crc16-arc"` (reflected CRC-16/ARC, poly `0x8005`, seeded) or `"crc32-bosch"` (forward CRC-32, poly `0x04C11DB7`, init 0; seed unused) |
| `seed` | default per-section CRC-16 init (overridable per module); default 0 |
| `endianness` | `"little"` (default) or `"big"`, for every descriptor field |
| `layouts` | candidate `{ base, size }` pairs; file offset = CPU address − `base`, and the image length must equal exactly one layout's `size` |
| `descriptor` | the byte layout (below) |
| `modules` | each `{ name, headers: […], seed? }`; `headers` are the documented header address(es), exactly one of which must validate |

The `descriptor` object:

| key | meaning |
|-----|---------|
| `stored-crc` | field holding the stored CRC |
| `range-count` | field holding N |
| `range-table-offset` | bytes from the header to the first range entry |
| `range-entry-stride` | bytes between range entries |
| `range-start`, `range-end` | address fields **relative to the range entry** |
| `inclusive-end` | end address is the last covered byte (default `true`) or one-past-the-end (`false`) |
| `address-bits` | if non-zero, every address must fit in this many bits (EGS = 24, the `LL HH SS 00` encoding); otherwise rejected |
| `terminator` | if present, a 4-byte word equal to this must follow the N-th range |
| `self-exclusion` | reject a descriptor any of whose ranges cover the descriptor itself |
| `min-ranges`, `max-ranges` | bounds on N |

A **field** (`stored-crc`, `range-count`, `range-start`, `range-end`) is
`{ offset, width, shift?, mask? }`: read `width` bytes at `offset` under the
config endianness, then `(value >> shift) & mask`. A packed word like EGS's
`(N<<16)|crc` is expressed with two fields over the same 4 bytes
(`stored-crc` mask `0xFFFF` shift 0, `range-count` mask `0xFFFF` shift 16); a
separate-`u16` layout like MS4x's uses two non-overlapping fields.

## Recognition, correction, anti-brick

The data-driven engine honours the same rules as the hardcoded ones:

- A layout is **accepted** only when every module has exactly one structurally
  valid descriptor, every range is in-bounds, strictly ascending and
  non-overlapping, the terminator (if configured) is present, and no module's
  range covers any module's descriptor. If no layout — or more than one — is
  accepted, the image is **refused** (`verify` empty, `correct` errors). There
  is no scanning for descriptors elsewhere.
- `Recognition::Recognised` is reported only when a module's stored CRC already
  matches (proving base + seed for this image); otherwise
  `Recognition::Consistent`. A merely arithmetic match is never surfaced as
  supported.
- `correct` is **match-first**: it writes only when a module already matches,
  and then only the stored-CRC field bits of stale modules (N is never
  touched). A `needs-reference` config refuses standalone and corrects only via
  `correct_with_reference` against a fully-verifying stock read with the same
  layout and descriptors.

## Provenance and licensing (GPL-3.0)

Shipped configs live in `crates/opentune-checksum/data/chk10/` and are embedded
at build time (`include_str!`), so there is **no runtime filesystem
dependency**. Only parameters already validated in this repository, or from
public standards, may be shipped — never invented ECU parameters, and never
GPL-incompatible constant tables.

The shipped configs are:

| id | reproduces | status |
|----|-----------|--------|
| `egs52-dd` | the `egs52` engine (`crate::egs`, seed `0x7878`) | clean-room, validated there on the owner's own images; the data-driven engine reproduces it bit-for-bit (asserted in `datadriven.rs` tests) |
| `egs53-dd` | the `egs53` engine (`crate::egs`, seed `0xFFFF`) | as above |

These are **parallel** ids that prove the mechanism against already-validated
parameters; the hardcoded `egs52` / `egs53` remain the primary engines and are
unchanged. A family whose seed is not yet known standalone must set
`needs-reference` so it behaves exactly as the hardcoded engines do — never
guessing.
