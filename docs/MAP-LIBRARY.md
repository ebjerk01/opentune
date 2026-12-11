# Calibration map library

This document records the real calibration maps OpenTune ships, how each address
was sourced, how confident we are in it, and how to add maps for other ECUs.
Sections:

- [Bosch EDC16U34](#bosch-edc16u34-vag-19-tdi-pd) — VAG 1.9 TDI PD (`ecudefs/bosch-edc16u34.json`)
- [Bosch EDC15C6](#bosch-edc15c6-mercedes-cdi) — Mercedes CDI (`ecudefs/bosch-edc15c6.json`)
- [Simos PCR2.1](#continentalsiemens-simos-pcr21-vag-16-tdi-cr) — VAG 1.6 TDI CR (`ecudefs/siemens-pcr21.json`)
- [Bosch EDC17CP14](#bosch-edc17cp14-vag-20-tdi-cr--no-maps-shipped) — no maps shipped (why)
- [VAG DSG TCUs (DQ250 02E)](#vag-dsg-tcus-dq250-02e) — shift schedules and the drive-off table (`ecudefs/temic-dq250-02e.json`, `temic-dq250-02e-tricore.json`); family overview in [`DSG.md`](DSG.md)
- [Reproducing / validating](#reproducing--validating), [Adding maps for another ECU](#adding-maps-for-another-ecu)

Imported community definitions (openly licensed XDFs, evidence `implemented`:
not checked against an own read) are documented separately: BMW MS41/MS42 and
six MS43 software variants in [`BMW-MS4X-IMPORT.md`](BMW-MS4X-IMPORT.md), BMW
MSS52 and Suzuki Liana 33920-68J in
[`COMMUNITY-XDF-IMPORTS.md`](COMMUNITY-XDF-IMPORTS.md), with the licence survey
of the other public definition repos.

All facts here come from **public** material and from reference stock/tuned ECU
reads — no proprietary A2L/DAMOS content, no commercial map packs, no VINs. The
dumps themselves are private and never committed.

## Confidence levels

Every map's `notes` starts with a `CONFIDENCE:` tag and its source:

| Tag | Meaning |
|---|---|
| **HIGH** | Diff-confirmed on a stock/tune pair **of the target software** and cross-checked against an in-image header / known LSB. |
| **MEDIUM-HIGH** | Diff-confirmed on a **sibling** software of the same project/family (identical header dimensions, input ids and axis breakpoints), then located in the target software by that structure. |
| **MEDIUM** | Structure only (in-image header, sane axes and range), or diff-confirmed location with an *inferred* role / unconfirmed scaling. |
| LOW | Not shipped. |

Where only the location is certain, the notes say so separately ("HIGH on
location/shape, MEDIUM on role"). Where the physical LSB is not confirmed, the
cells are shipped **raw** (`factor` 1, unit `raw (...)`) rather than with a
guessed scale — edit those by ratio, not by absolute value.

The common method for every ECU:

1. `opentune findmaps stock.bin tuned.bin` (or a byte diff) lists the regions a
   tune changed.
2. The table containing each region is identified from the in-image structure
   (header with dimensions and axis tables, or the row stride of the data).
3. Axes are decoded and checked for strict monotonicity and a plausible physical
   range; cell scaling uses the family's known LSBs where they exist.
4. Roles are assigned from axis quantities + data shape, and labelled as
   inferred where they are.
5. The fixture-gated test `crates/opentune-core/tests/fleet_maps_fixtures.rs`
   asserts every changed region of each reference tune falls inside a defined map
   and that every map decodes on the stock read without errors.

---

## Bosch EDC16U34 (VAG 1.9 TDI PD)

Target: software `1037382088` (project P447, `03G906021…`), read as a **2 MiB**
full-flash image; map addresses are byte offsets into that read. Inputs:

| Read | Role |
|---|---|
| `stock.bin` / `tuned_uncorrected.bin` | target stock + a fuel/torque-limit tune (checksums not re-fixed) |
| SW `1037381814` and `1037389289` (also P447) ori/mod pairs | sibling software: full stage-1 tunes (driver's wish, conversion, boost, duration) |

Layout: every table carries an inline header, big-endian u16:

```
[rows:u16][cols:u16][Y-axis: rows × u16][X-axis: cols × u16][data: rows*cols]
```

The target tune changed exactly two regions (`0x1D172F..0x1D17C8`,
`0x1D30BD..0x1D325C`); both lie inside shipped maps. The sibling tunes changed
tables whose header dimensions and axis breakpoints are identical to tables in
the target read, which is how those were located.

### Torque-based structure and units

EDC16 PD runs a torque structure: driver's wish → torque limiter → torque-to-IQ
conversion → smoke limiter. The units follow from the reads themselves:

- the conversion map's torque axis spans 0..336 Nm at 0.1 Nm/LSB and its cells
  0..72.4 mg/stroke at 0.01 mg/LSB;
- read at 0.1 Nm the torque limiter peaks at 316 Nm, which converts to ~56 mg at
  3000 rpm — just under the 59 mg smoke limit; read at 0.01 mg it would cap fuel
  at 31.6 mg, far below the smoke limit;
- one driver's-wish member holds −2.0 Nm drag-torque cells, impossible for a
  fuel quantity.

So driver's wish and torque limiter are **Nm (0.1 Nm/LSB, signed)**; the smoke
limiter and conversion output are **mg/stroke (0.01)**.

### Maps

| Map | Data addr | Shape | Axes (Y × X) | Unit | Confidence |
|---|---|---|---|---|---|
| Smoke limiter (IQ vs air mass) | `0x1D30BC` | 16×13 | rpm × air mass | mg/stroke | **HIGH** |
| Torque limiter | `0x1D172A` | 4×20 | atm. pressure × rpm | Nm | **HIGH** (unit MEDIUM-HIGH) |
| Driver's wish 1..7 | `0x1C23A4` + 0x156·k | 16×8 | rpm × pedal % | Nm | MEDIUM-HIGH |
| Driver's wish 8 (rpm to 6000) | `0x1C2CFE` | 16×8 | rpm × pedal % | Nm | MEDIUM-HIGH |
| Torque → IQ conversion | `0x1D3FE2` | 15×16 | rpm × torque | mg/stroke | MEDIUM-HIGH |
| Boost pressure target 1, 2 | `0x1E4744`, `0x1E48BC` | 16×10 | rpm × IQ | hPa | MEDIUM-HIGH |
| Boost pressure limiter | `0x1E4A2A` | 11×10 | rpm × atm. pressure | hPa | MEDIUM-HIGH |
| Injection duration 1..4 | `0x1DF1AA` … `0x1DF930` | 19×15 | rpm × IQ | raw (crank angle) | MEDIUM-HIGH (scale LOW) |

Corrections to earlier releases:

- **Torque limiter** was shipped as "injection quantity — driver demand" in
  mg/stroke at `0x1D172E`, 4 bytes late. The header puts data at `0x1D172A`; only
  there do the `0 / 550 / 551` rpm breakpoints and the 0 at 5100 rpm line up (the
  old offset produced the "fuel cut at the top three breakpoints" artefact). The
  Y axis `600/700/890/930` is atmospheric pressure in hPa.
- The 16×8 family at `0x1C2370…` was shipped as an "IQ vs air mass" limiter. Its
  X axis (`100…10000`) is accelerator pedal at 0.01 %, and the sibling tunes
  raised the full-pedal columns of every member: these are the **driver's wish**
  maps.
- The duration cells are signed and grow ~8× from 0.5 to 60 mg at every rpm
  (negative only at minimal quantity / high rpm), the shape of a
  quantity-to-duration map rather than start of injection. Bosch commonly uses
  3/128° per LSB, but that is not confirmed for this software, so they ship raw.

Not shipped: **start of injection** (several 10×10 / 12×10 candidates near
`0x1DFB6A`, untouched by every available tune), the 15×13 rpm×IQ air-mass
setpoint the sibling tunes changed (EGR-related, out of scope), and **rail
pressure** — the PD engine has unit injectors, no common rail.

---

## Bosch EDC15C6 (Mercedes CDI)

Target: software `1037351686` (`0281010826`), read as a **1 MiB** image. Inputs:
the target's stock/tuned pair plus three sibling MB EDC15C6 pairs
(`1037351637`, `1037351736`, `1037351737`).

Layout (C167, little-endian u16): each table is preceded by one descriptor per
axis, `[input-id:u16][count:u16][breakpoints…]`, Y first, then X, then the
row-major data. The id word names the input quantity and is consistent across
software (`0xC694` engine speed, `0xC646` boost pressure, `0xCA00` rail pressure,
`0xC8CA` pedal, `0xD084`/`0xD092`/`0xD094`/`0xD1F2` injection-quantity inputs).
`1037351686` and `1037351637` share the same layout at identical addresses.

The read holds the calibration **four times** (at +0, +0xC000, +0x18000 and
+0xE0000); the tune changed every copy identically. Maps point at the first copy;
apply the same edit to all four. The 4-byte words ending each copy
(`0x1BFFC…`) are checksums, not maps.

| Map | Data addr | Shape | Axes (Y × X) | Unit | Confidence |
|---|---|---|---|---|---|
| Smoke limiter (IQ vs boost) | `0x1645A` | 16×16 | rpm × boost hPa | mg/stroke | **HIGH** |
| Boost pressure target | `0x155B8` | 12×12 | rpm × IQ | hPa | MEDIUM-HIGH (sibling `351637` tune, same address) |
| Driver's wish | `0x16FB0` | 8×8 | rpm × pedal % | mg/stroke | MEDIUM (structure only) |
| Start of injection, main | `0x121FE` | 12×12 | rpm × IQ | raw signed | HIGH location, MEDIUM role |
| Injector energizing time 1..6 | `0x12978`, `0x12C48`, `0x1A2D0`, `0x1A5A0`, `0x1A870`, `0x1AB40` | 16×20 | rail pressure (bar) × IQ | raw (likely µs) | HIGH location, MEDIUM role |

Not shipped: rail-pressure target, torque limiter and rpm limiter — no available
tune touched them and the candidate tables cannot be named from structure alone.
The `checksum` field of this definition is owned by separate checksum work.

---

## Continental/Siemens Simos PCR2.1 (VAG 1.6 TDI CR)

Target: software `CASM2K30` (`03L906023A`), read as **2 MiB** (populated area
`0x180000..0x1FFFFF`). Input: one stock/tuned pair of that software. The tune
changed 47 regions, all inside the 47 shipped tables.

Layout: Simos stores the table data **without** an inline header; axes live
separately as count-prefixed breakpoint arrays (around `0x1A2000..0x1A6FFF`) and
the table-to-axis binding is in code. Dimensions were derived from the row stride
of the data and the 0x280-byte spacing of same-shaped tables. Consequently:

- **no axes** are shipped;
- cells are **raw little-endian u16** (no scaling is confirmed);
- roles are **inferred** from shape and stated as such in every name.

| Group | First data addr | Count × shape | Inferred role | Confidence |
|---|---|---|---|---|
| A | `0x1BF318` (+0x280·k) | 12 × 20×16 | boost pressure target (floor = ambient, ~2.4× peak) | MEDIUM |
| B | `0x1C1898` (+0x280·k) | 6 × 20×16 | boost pressure, second family (limit-like plateaus) | MEDIUM |
| C | `0x1CCC5C` (+0x360·k) | 2 × 23×18 | injector energizing time (falls with pressure, rises with quantity) | MEDIUM |
| D | `0x1D6398` (+0x280·k) | 27 × 20×16 | driver's wish (0 at column 0, rising per row; one per gear/mode) | MEDIUM |

Other PCR2.1 software uses **different offsets**: software `CASM2L95`
(`03L906023S`/`…MK`) keeps several of these tables byte-identical (e.g. group C
at `0x1CD254`, D8/D9 at `0x1D8030`/`0x1D82B0`) but most move. Locate tables by
content in your own read before any write. Rail pressure and start of injection
were not touched by the available tune and are not shipped.

---

## Bosch EDC17CP14 (VAG 2.0 TDI CR) — no maps shipped

The only EDC17CP14 reference reads available are Hyundai/Kia software (ix35,
Santa Fe, Sorento, Sportage). No VAG CP14 read — stock or tuned — was available,
and EDC17 map addresses are software-specific, so even structure-only maps
cannot be located for VAG software. Rather than ship addresses from a different
manufacturer's calibration in a family definition, `bosch-edc17cp14.json` still
ships no maps. Adding them needs a VAG CP14 stock read (ideally with a
tune of it) — then follow the method below.

---

## VAG DSG TCUs (DQ250 02E)

No stock/tuned pair of any DSG software was available, so no map here is
diff-confirmed against a tune and none is HIGH. Inputs: nine real 02E reads —
seven PowerPC-generation 0x68000-byte reads (five software versions) and two
TriCore-generation `02E300013N` reads (two datasets of one software). A second
library search (2026-11-18, see [`DSG.md`](DSG.md#families)) found no further
02E, DQ200 or DL382 dump and no tuned file. See [`DSG.md`](DSG.md) for layouts
and the checksum.

The main evidence is the **sibling-calibration diff**: three datasets of one
PowerPC code build — an A3 2.0 TDI (`02E300041N`), a TT 2.0 TFSI (`02E300046K`)
and a Golf GTI 2.0 TFSI (`02E300042M`). A table whose values follow the
engine (diesel vs petrol speed band, idle speed) differs in all three; the two
TFSI calibrations agreeing where the TDI differs points at engine-type data.

### Shift schedules

Both generations store their shift-speed schedules the same way, without an
inline header: per group, five consecutive **upshift** blocks followed by five
**downshift** blocks, each block **4 rows × 12 columns of u16** (0x60 bytes).
Every row rises monotonically from a flat low plateau to a flat high plateau,
and the values sit in the engine-speed band of the drivetrain the calibration
was built for. Evidence for the role, per definition:

- **PowerPC (`temic-dq250-02e`, big-endian)**: two datasets of the same code
  build — an A3 2.0 TDI and a TT 2.0 TFSI calibration — differ inside every
  shipped block, and nowhere in the code sectors; the TDI data tops out at
  4400, the TFSI data at 6220–6500, as diesel and petrol upshift speeds would.
  The first downshift block starts near standstill (70–450).
- **TriCore (`temic-dq250-02e-tricore`, little-endian)**: the same block shape
  and plateau pattern (upshifts to 6600–6700, downshifts from 150), located by
  structure only; the two available datasets do not differ inside these blocks.

What is inferred and therefore labelled so: that block *k* is the *k→k+1*
upshift (or *k+1→k* downshift), which group serves which driving programme, and
the unit (engine speed). The axes — 12 columns, probably accelerator pedal, and
4 rows — are not located, so the cells ship **raw** (factor 1, no axes). Edit by
ratio and keep every downshift below its upshift.

| Definition | Group | Upshift 1-2..5-6 | Downshift 2-1..6-5 | Confidence |
|---|---|---|---|---|
| `temic-dq250-02e` | A | `0x605DE` + 0x60·k | `0x607BE` + 0x60·k | MEDIUM |
| `temic-dq250-02e` | B | `0x6370A` + 0x60·k | `0x638EA` + 0x60·k | MEDIUM |
| `temic-dq250-02e` | C | `0x6630A` + 0x60·k | `0x664EA` + 0x60·k | MEDIUM |
| `temic-dq250-02e-tricore` | 1 | `0x1D34` + 0x60·k | `0x1F14` + 0x60·k | MEDIUM |
| `temic-dq250-02e-tricore` | 2 | `0x20F4` + 0x60·k | `0x22D4` + 0x60·k | MEDIUM |

Addresses are software-specific. The `temic-dq250-02e` addresses are for the
code build shared by `02E300041N`, `02E300046K` and `02E300042M` (tags
`v0690801`/`v0690807`); `02E300042F`/`042G` (`v0690918`/`v0690920`) hold group A
**0x15A6 bytes later** (`0x61B84` / `0x61D64`, checked by a fixture test), and
the `02E300011BL` R32 software holds a group at `0x61CCC` / `0x61EAC`. Locate the
tables by content in your own read before any write.

### Drive-off engine speed (inferred)

One 12 × 8 u16 table with its 8-point axis stored directly in front, found in
**every** 02E read of every build (five PowerPC builds and the TriCore build):

- the axis starts at 0 and ends at 1000 (1100 on `02E300046K`);
- the 12 rows are four identical groups of the same three curves;
- every row starts in the idle-speed band of the engine the calibration was
  built for — A3 2.0 TDI 930, TT 2.0 TFSI 800, Golf GTI 2.0 TFSI 900, Golf VI
  GTI/R 950, 3.2 VR6 770–800 — and rises monotonically to a plateau well below
  that engine's shift speeds (TDI 1600–1800, TFSI 1600–3200, VR6 1600–2800);
- the three datasets of the `02E300041N` code build all differ inside it.

An engine speed that starts at idle and rises with a 0..1000 input is the shape
of a drive-off target (the engine speed the TCU holds by slipping the clutch
while pulling away) over accelerator pedal. That role, the pedal axis (raw,
plausibly 0.1 %) and the meaning of the row index are **inferred**; nothing
here is confirmed by a tune, so the map is MEDIUM and ships raw. Raising it
raises the slip energy the clutch absorbs at every pull-away.

| Definition / software | Axis | Data | Confidence |
|---|---|---|---|
| `temic-dq250-02e` (`02E300041N` / `046K` / `042M` build) | `0x61628` | `0x61638` | MEDIUM |
| same table in `02E300042F` / `042G` (not in the def) | `0x6315C` | `0x6316C` | — |
| same table in `02E300011BL` R32 (not in the def) | `0x63664` | `0x63674` | — |
| same table in `02E300011C` TT 3.2 (not in the def) | `0x63644` | `0x63654` | — |
| `temic-dq250-02e-tricore` (`02E300013N`, little-endian) | `0x594` | `0x5A4` | MEDIUM |

The fixture test checks the shape on every read at these addresses and the
three-way sibling difference (diesel row starts above both petrol rows and tops
out below them).

### Not shipped

Torque limits per gear / input-torque limiter, clutch pressure and
torque-transfer characteristics, clutch adaptation, shift time, kick-down and
temperature protection: no table could be tied to any of these roles with
evidence. What was tried, so the next attempt does not repeat it:

- the single-file map finder (`opentune findmaps <read> --no-byte-layouts`)
  lists ~90 candidates in the CAL, but its count-header and axis-pair hits
  there are coincidental runs — the 02E CAL has no inline map headers, its
  tables are fixed-size blocks;
- a three-way word classification of the sibling datasets (TDI-only
  differences vs both-TFSI differences) and a search for the publicly reported
  02E software torque cap (360 Nm, per
  [Puma Power Tuning's DSG page](https://sites.google.com/view/pumapowertuning/dsg);
  also 350/3600 etc.) gave
  no table whose values follow engine torque — the TFSI (280 Nm) and TDI
  (320 Nm) calibrations do not order that way anywhere convincing;
- candidate structures remain unnamed: a temperature-like axis
  `-30, -20, -10, 0, 60, 130, 135, 140` at `0x603C0`, four engine-speed-indexed
  8-point curves at `0x63E52..0x63ED0` whose breakpoints follow the engine's
  speed band, 5 × 5 blocks with 400..4650 axes near `0x64A9A`, and families of
  16-point rising curves at `0x61B70..0x62470` that are identical across
  datasets (computed, kinematic-looking).

A stock/tuned pair of one 02E software would settle them
(`opentune findmaps stock.bin tuned.bin`).

---

## Relocating maps to sibling software

The addresses above are valid for one software each. For a sibling software of
the same family (tables moved, calibration different), relocate the definition
from the read it was built for onto your read:

```sh
opentune ecudefs relocate --def siemens-pcr21 --source casm2k30.bin \
    --image my_casm2l95.bin -o my-pcr21.json [--min-confidence 0.6] [--evidence]
```

Each map is located by a content signature taken from the source read
(`opentune_definitions::mapfind::relocate`): stored axes and an inline dimension header
**must** be byte-identical; cell values may differ (scored by identical cells
and shape correlation); unique byte windows around the map that moved by the
same shift ("bracketed") and neighbouring maps with the same shift add
evidence. Ambiguous (two candidates within 0.1), low-confidence and
already-claimed locations are **refused**; two maps that are byte-identical in
the source are placed only by position. The derived definition keeps only the
relocated maps; every map's notes carry the shift, a confidence score, the
evidence and an honesty label never above the source map's.

Measured on the fixture reads (`crates/opentune-definitions/tests/mapfind_relocate_fixtures.rs`,
default settings; precision/recall against the documented offsets):

| Source def / read | Target read | Placed | Precision | Recall |
|---|---|---|---|---|
| PCR2.1 CASM2K30 | CASM2L95, owner's read (1 byte short at the start) | 47/47 | 1.00 | 1.00 (47/47) |
| PCR2.1 CASM2K30 | CASM2L95, second dataset | 33/47 | 1.00 | 0.70 |
| DQ250 `02E300041N` | `02E300042F` / `042G` (group A +0x15A6, drive-off) | 21/31 each | 1.00 | 1.00 (11/11) |
| DQ250 `02E300041N` | `02E300046K` / `042M` (same build, other engine) | 8 / 17 of 31 | 1.00 | 0.26 / 0.55 |
| DQ250 `02E300041N` | R32 / `02E300011C` | 1/31 each | 1.00 | 0.09 / 1.00 |
| EDC16U34 `1037382088` | P447 `1037381814` / `389289` | 3 / 2 of 18 | no ground truth | — |

The PCR2.1 truth is one constant shift per table family (A/B +0x7D8, C +0x5F8,
D +0xB18 on the full read), pinned by byte-identical tables at both ends of
each family. On EDC16 most refusals are real differences (torque limiter,
boost limiter and duration tables have changed axes in the siblings) or genuine
ambiguity (the driver's-wish family exists twice); the relocated conversion map
is one the sibling tunes changed. On `02E300042F`/`G` the content also places
group B (immediately in front of group A); those placements have no external
ground truth.

## Reproducing / validating

```bash
opentune findmaps stock.bin tuned.bin --gap 32 --min-len 2
opentune compare --ecudefs ecudefs --def <id> stock.bin tuned.bin
opentune ecudefs validate ecudefs/<id>.json --image stock.bin --warnings
cargo test -p opentune-core --test ecudef_parse
OPENTUNE_FIXTURES=/path/to/fixtures \
  cargo test -p opentune-core --test fleet_maps_fixtures -- --ignored
OPENTUNE_FIXTURES=/path/to/fixtures \
  cargo test -p opentune-core --test dsg_fixtures -- --ignored
```

A map decodes "sensibly" when its stored axes are monotonic and its cells land in
the expected physical band (IQ in mg/stroke, boost in hPa, etc.).

## Adding maps for another ECU

1. **Find the structure.** `opentune findmaps <stock> <tuned>` locates the
   regions a known tune changed; a byte diff plus a header scan gives exact
   dimensions. Prefer a public TunerPro **XDF** or ASAM **A2L** when one exists
   *and its licence allows it* — it gives address, rows/cols, axis and scaling
   directly.
2. **Read the header.** Bosch EDC16/EDC17: `[rows][cols][Y][X][data]`,
   big-endian. Bosch EDC15 (C167): `[id][n][Y…][id][m][X…][data]`,
   little-endian. Simos PCR: no header — use row stride and table spacing.
3. **Pick the scaling.** Use the family's known LSBs (Bosch IQ `0.01 mg/stroke`,
   air mass `0.1 mg/stroke`, rpm `1.0`, pedal `0.01 %`, torque `0.1 Nm` on
   torque-based EDC16). Unknown LSB → ship raw and say so.
4. **Add the entry** to `maps` in `ecudefs/<ecu>.json` (and the Android copy in
   `android/app/src/main/assets/ecudefs/`, which a drift guard keeps identical):
   `address`, `data_type` + `endian`, `rows` × `cols`, `scaling` + `unit`,
   axes, and `notes` with the **confidence** and **source**.
5. **Validate** with the commands above and add the tune pair to
   `fleet_maps_fixtures.rs` if you have one.

See `docs/MAP-DEFS.md` for the full `MapDef` schema and its relationship to A2L,
XDF and DBC.
