# Mercedes diesel map definitions — authoring reference

> **Status: authoring reference, not a shipped map definition.** OpenTune has
> **no** Mercedes W211 (EDC16C2) flash dump. This document is the reference that
> lets a Mercedes diesel map definition be *built the moment an owner dump
> arrives*. It does **not** contain verified OpenTune map addresses for the
> W211 / EDC16C2 — none have been invented. Where public third-party offset
> catalogs exist they are recorded explicitly as **UNVERIFIED hypotheses**
> (see [§6](#6-public-candidate-offsets--unverified-hypotheses)); they are not
> OpenTune-verified and must not be shipped or used for a read/write until they
> are validated against a real owner dump.
>
> **No verified Mercedes map ships until it is validated on an owner dump.**

Related reading: [`MAP-DEFS.md`](MAP-DEFS.md) (the `MapDef` schema and the
`findmaps` workflow), [`MAP-LIBRARY.md`](MAP-LIBRARY.md) (the general
locate-from-a-stock/tuned-diff method), [`ECU-DEFS.md`](ECU-DEFS.md) and
[`CONTRIBUTING-ECUDEFS.md`](CONTRIBUTING-ECUDEFS.md) (how to author a def and
its honesty/confidence rules), [`BOSCH-CHECKSUM.md`](BOSCH-CHECKSUM.md) and
[`IDENTIFICATION.md`](IDENTIFICATION.md).

---

## 1. Which ECU is in which car

| Chassis | Engines | ECU | Injection | Status in OpenTune |
|---|---|---|---|---|
| **W210** (E-class, 1999–2002) | OM611 (E200/E220 CDI), OM612 (E270 CDI), OM613 (E320 CDI) | **Bosch EDC15C6** (Siemens C167 core) | **Common rail** (CDI, Bosch CP1 pump) | `ecudefs/bosch-edc15c6.json` — **real, diff-derived maps already shipped** (evidence `real-image-tested`), checksum `edc15c6` |
| early W210 / W202 | early OM611/612 | **Bosch EDC15C0/C5** | Common rail (CR1) | `ecudefs/bosch-edc15c0-mercedes-ident.json` — identification profile (separate from C6 on purpose) |
| **W211** (E-class, 2002–2006, "CDI 3") | OM646.961 (E200/E220 CDI), OM647.961 (E270 CDI), OM648.961 (E320 CDI 3.2 I6) | **Bosch EDC16C2** (Freescale MPC56x core) | **Common rail** (CR3) | `ecudefs/bosch-edc16c2-mercedes-ident.json` — **identification only, no maps** (this is the gap this document is written against) |

> **Correction to a common misconception.** Mercedes **CDI = Common-rail Diesel
> Injection**. OM611/612/613 (W210) and OM646/647/648 (W211) are **all common
> rail**. They are *not* VW/Audi-style PD / pump-injector ("Pumpe-Düse") units,
> and the EDC15C6 is the **common-rail** EDC15 variant, not the PD variant
> (VW PD used EDC15P/P+). OpenTune's own `bosch-edc15c6.json` confirms this: its
> diff-derived maps are indexed by **rail pressure (119–1350 bar)** and
> **boost pressure**, which only exist on a common-rail engine. Do **not**
> author Mercedes defs around PD / BIP (begin-of-injection) solenoid structures;
> those belong to a different engine family. This document therefore describes
> the **Bosch EDC-CR** map families for both ECUs.

Hardware (for bench access, not addresses — see
`bosch-edc16c2-mercedes-ident.json` provenance):

- **EDC16C2 (W211):** Freescale/NXP MPC56x PowerPC core; external program flash
  AMD/Spansion AM29BL802CB (512 K × 16 ≈ 1 MiB); ST 95160 or 95320 serial
  EEPROM. Mercedes sub-labels CR3.11 / CR3.12 / CR3.23. Diagnostics KWP2000
  (ISO 14230) on the CDI3 K-line; later production moved to CAN. Full read is
  bench/boot-mode (MPC5xx BDM); the OBD/K-line calibration read reaches roughly
  the last ~512 KB cal region, like the VAG EDC16 pattern.
- **EDC15C6 (W210):** Siemens C167 core; ~1 MiB external flash. K-line KWP2000,
  five-baud init at address 0x12. The calibration is **mirrored four times** in
  the 1 MiB read (copies at +0xC000, +0x18000, +0xE0000) — any edit must be
  applied to every copy (see the shipped def's notes).

---

## 2. The Bosch EDC-CR tuning-map families

These are the **generic, publicly-documented Bosch EDC16/EDC15-CR map families**
and their standard A2L-style label names. The names are public naming
conventions seen across the EDC16/17 family (and the CR variants of EDC15);
they are **not** proprietary A2L/DAMOS content and carry **no addresses**. Use
them as the names and shapes to look for in a dump.

### Driver-wish → torque → injected-quantity → limits flow

A diesel's fuelling is a pipeline. A tune raises a request near the top and then
has to raise every downstream *limiter* so the request is actually delivered:

```
 pedal% , rpm
     │
     ▼  driver-wish map  (pedal × rpm → requested torque, Nm)
 requested torque
     │   ├── torque limiter  (rpm × ambient/baro pressure → max torque, Nm)   [engine protection]
     ▼
 torque→IQ conversion  (torque → injected quantity, mg/stroke)
     │
     ▼  requested injected quantity (mg/stroke)
     │   ├── smoke / IQ limiter   (rpm × boost pressure  OR  air-mass × rpm → max mg/stroke)
     │   └── full-load limiter    (rpm → max mg/stroke)
     ▼
 commanded injected quantity
     ├──► rail-pressure target   (rpm × IQ → rail bar)   and  rail-pressure limit (max bar)
     ├──► injection timing (SOI) (rpm × IQ → crank °)
     └──► injector energising time / quantity characteristic
              (rail pressure × IQ → µs, i.e. how long to open the injector
               to deliver that quantity at that rail pressure)
     │
     ▼  (plus the air path)
 boost / charge-pressure target  (rpm × IQ → hPa)  →  VNT / wastegate duty
 EGR air-mass setpoint           (rpm × IQ → mg/stroke air)
```

### The families, with axes, units, typical dimensions and label names

| Map family | Generic Bosch A2L label(s) | Input axes (x × y) | Cell unit | Typical dims | Notes |
|---|---|---|---|---|---|
| Driver wish / pedal map | *(driver-wish / pedal→torque)* | pedal % × rpm | Nm (or mg) | 16×16, 12×16 | Top of the request pipeline |
| Torque limiter (protection) | `EngPrt_trqLimP_MAP`, `CoEng_trqLimAP_MAP` | rpm × baro/ambient pressure | Nm | EDC16 ~4×24, EDC17 ~16×8 | Ceiling on torque |
| Torque → injected quantity | `CnvSet_trq2qRgn1_MAP` | torque (load) → IQ | mg/stroke | curve (varies) | Converts the request to fuel |
| Rail-pressure target (base) | `Rail_pSetPointBase1_MAP` | rpm × IQ | bar | 16×16, 12×16 | Base rail setpoint |
| Rail-pressure limit (max) | `Rail_pSetPointMax_MAP` | rpm × IQ | bar | 16×16, 12×16 | Ceiling on rail |
| Injection duration (energising time) | `InjVlv_tiET_MAP` | rpm × IQ | µs | 16×16, 12×16 | Time-domain duration |
| Injector characteristic (quantity ↔ energising time) | *(injector map, qty/duration vs rail)* | **rail pressure × IQ** | µs | 16×20, 16×16 | CR-specific: longer at low rail / high qty. `edc15c6.json` ships six of these |
| Start-of-injection / main timing | *(SOI / main-injection timing)* | rpm × IQ | crank ° | 16×16, 12×16 | Advance to burn added fuel |
| Smoke / IQ limiter (boost-indexed) | *(smoke / air-mass limiter)* | **rpm × boost pressure** | mg/stroke | 16×16 | Classic Mercedes/EDC15 smoke limiter; `edc15c6.json` ships this |
| Smoke / IQ limiter (air-mass indexed) | *(smoke / air-mass limiter)* | air-mass × rpm | mg/stroke | 16×16 | EDC16/17 variant |
| Boost / charge-pressure target | *(charge-pressure setpoint)* | rpm × IQ | hPa | 16×16, 12×12 | Drives VNT/wastegate; `edc15c6.json` ships this |

> **Axis-kind note for `findmaps`.** The single-image finder classifies axes by
> their raw values (`AxisKind`): `RpmLike`, `PressureLike`, `PercentLike`,
> `LoadLike` (injected quantity / air-mass / generic load), `TemperatureLike`.
> Several of these families share the rpm × IQ (`RpmLike` × `LoadLike`) shape and
> **cannot be told apart by shape alone** — the finder will offer them all as
> candidates. That is honest and expected; confirm the role from the cell
> behaviour (e.g. rail target rises with load; SOI goes slightly negative at low
> load; the injector characteristic falls with rail pressure).

---

## 3. The EDC15C6 worked example (W210) — already in the tree

`ecudefs/bosch-edc15c6.json` is the **worked example** for this whole document:
a real, owner-dump, diff-derived Mercedes CR def. Read it before authoring the
W211 def — the W211 maps have the same roles, just different addresses and a
different inline-header format.

Its stored layout is the **Bosch EDC15 (C167, little-endian) inline header**:

```
[input-id u16][n u16][Y axis: n values][input-id u16][m u16][X axis: m values][data: n*m]
```

The `input-id` word names the axis input quantity (e.g. `0xC694` = engine speed,
`0xD1F2`/`0xD084`/`0xD092` = injection quantity, `0xCA00` = rail pressure). Maps
it ships (all with `CONFIDENCE:` labels and per-variant-confirm warnings):

- injection-quantity limiter (smoke limiter) vs boost pressure — rpm × boost hPa
- boost-pressure target — rpm × IQ → hPa
- driver's wish (pedal map) — rpm × pedal %
- start of injection (main) — rpm × IQ, signed crank angle (raw)
- six injector energising-time tables — rail pressure × IQ → energising time (raw)

That map set is exactly the EDC-CR family of [§2](#2-the-bosch-edc-cr-tuning-map-families).

---

## 4. Building the W211 EDC16C2 def when a dump arrives

The identification scaffold already exists:
`ecudefs/bosch-edc16c2-mercedes-ident.json` (part/software numbers, protocol,
hardware facts, `checksum: null`). The missing piece is the `maps` array. Steps:

1. **Confirm identity + checksum first.** `opentune identify` should hit the
   ident def by Bosch order number / Mercedes part / CR3 software number. The
   EDC16 checksum verifier is currently validated on BMW EDC16C35 + Kia
   EDC16C39 only, so Mercedes CR3 coverage is **UNVERIFIED** (the ident def
   leaves `checksum: null` deliberately). Run the existing `edc16` verifier
   against the owner dump *offline* and confirm it round-trips before trusting
   it; only then wire `checksum: "edc16"` into a real def.

2. **Locate candidate maps in the single image:**

   ```bash
   opentune findmaps W211-OM648.bin --out cands.json
   ```

   `findmaps` (the `opentune-definitions::mapfind` module) scans for Bosch count
   headers and axis pairs, classifies each axis (`AxisKind`), scores the surface
   smoothness, and — via the **diesel signature library**
   (`crates/opentune-definitions/src/mapfind/diesel.rs`) — tags each candidate
   with the generic Bosch label(s) whose axis roles + shape it matches. Every
   such label is printed as a **HEURISTIC candidate, never a verified address**.
   The library covers all the [§2](#2-the-bosch-edc-cr-tuning-map-families)
   shapes, including the three CR shapes central to Mercedes diesels
   (rpm × boost smoke limiter, rpm × IQ boost target, rail-pressure × IQ
   injector characteristic — see [§5](#5-mapfind-coverage)).

3. **Prefer a stock/tuned diff when you have one:**

   ```bash
   opentune findmaps stock.bin tuned.bin
   ```

   A pair pins the regions a known tune actually changed — the strongest
   evidence, as used to derive the EDC15C6 maps.

4. **Write the maps** into a copy of the ident def (or a new
   `bosch-edc16c2-mercedes.json`), following [`MAP-DEFS.md`](MAP-DEFS.md) and the
   honesty rules in [`CONTRIBUTING-ECUDEFS.md`](CONTRIBUTING-ECUDEFS.md): every
   map needs a `CONFIDENCE:` label and a "confirm per software variant" note,
   addresses are per-software, and the `provenance.evidence` state must not claim
   more than was done (`real-image-tested` once decoded on your own dump).

5. **Validate:** `opentune ecudefs validate ecudefs/<file>.json --image stock.bin`
   checks every map/axis lands in the image and that stored axes are monotonic.

---

## 5. mapfind coverage

The diesel signature library already covered the generic EDC16/17 CR families
(torque limiter, driver-wish, torque→IQ, rail base/max, injection duration, SOI,
air-mass smoke limiter). To cover the Mercedes-relevant CR shapes that the real
EDC15C6 dump exhibits but the table did not yet name, **three generic, public CR
shapes were added** (they are shapes/labels only — no Mercedes addresses):

- **Boost / charge-pressure target** — `rpm × IQ → hPa`. Matches the
  `boost pressure target` map shipped in `edc15c6.json`.
- **Smoke / IQ limiter, boost-pressure indexed** — `rpm × boost pressure →
  mg/stroke`. The classic Mercedes/EDC15 smoke limiter (indexed by charge-air
  pressure rather than air mass); matches the `injection quantity limiter`
  shipped in `edc15c6.json`.
- **Injector energising-time / quantity characteristic** — `rail pressure × IQ
  → µs`. A CR-specific shape (`PressureLike × LoadLike`) not previously in the
  table; matches the six injector energising-time tables in `edc15c6.json`.

These remain **heuristic candidate labels**, never verified addresses, exactly
like every other entry. No Mercedes-specific address, software number or offset
was added to the signature library.

---

## 6. Public candidate offsets — UNVERIFIED hypotheses

> **These are NOT OpenTune-verified addresses. Do NOT ship them, read from them
> or write to them.** They are recorded only as leads to *check against* a real
> owner dump, after which a proper diff-derived def is authored from scratch.

A public third-party web catalog (antonconstructiongroup.com) lists candidate
offsets for a Mercedes **OM648** (EDC16C2) file. The catalog is of **unknown /
unlicensed provenance**, so its values are treated as **hypotheses only** and
must **not** be copied verbatim into any GPL definition. Recorded here purely so
a future owner-dump session knows where to *look first*:

| Role (per the public catalog) | Candidate offset (UNVERIFIED) |
|---|---|
| Smoke / IQ limiter | `0x0D1014` |
| Nm → injected-quantity (torque→IQ) | `0x0D1736` |
| Start of injection (SOI) | `0x0D7104` |

**Copyright / provenance flag:** the above offsets originate from a third-party
catalog with no stated licence. They are **not** OpenTune work product, are
**not** verified, and are included only as an investigative starting point.
Before any of them enters a definition it must be (a) independently located and
confirmed in a legitimately-obtained owner dump via `findmaps` + cell-behaviour
analysis, and (b) re-documented from that owner-dump evidence — never cited as
an authority in the shipped def. See `ROADMAP`/memory for the standing rule:
**no importable GPL Mercedes XDF/A2L/DAMOS exists; OpenTune authors its own from
owner dumps.**

---

## 7. Summary of what is and is not verified

- **Verified / shipped:** W210 EDC15C6 (OM611/612/613 CDI) maps —
  `ecudefs/bosch-edc15c6.json`, diff-derived from owner reads, checksum
  `edc15c6`. W211 EDC16C2 **identification** —
  `ecudefs/bosch-edc16c2-mercedes-ident.json`.
- **Not verified / not shipped:** any W211 EDC16C2 **map address**; the EDC16
  checksum on Mercedes CR3 (left `null` on purpose); the §6 public catalog
  offsets. No address-bearing EDC16C2 map definition has been fabricated.
- **This document** is the authoring reference + `findmaps` coverage that turns
  an owner EDC16C2 dump into a real def the day it arrives.
