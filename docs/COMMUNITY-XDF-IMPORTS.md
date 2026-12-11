# Community XDF imports (MIT-licensed)

This note records ECU definitions imported from openly licensed community
TunerPro XDFs other than ms4x-net (for those, see
[`BMW-MS4X-IMPORT.md`](BMW-MS4X-IMPORT.md)): where each came from, what was and
was not imported, and the licence check behind it. The same rules apply as for
every definition ([`CONTRIBUTING-ECUDEFS.md`](CONTRIBUTING-ECUDEFS.md)).

## Imports

| ecudef | Upstream repo | Commit | File | Licence | Maps |
|---|---|---|---|---|---|
| `bmw-mss52` | https://github.com/kmalinich/MSS52-XDF | `a04c0d24fe638263b223759c46d1da2cdfb1e314` | `mss52.xdf` | MIT (`LICENSE`) | 145 |
| `suzuki-liana-68j` | https://github.com/zelenecul/liana-33920-68j-ecu-mapping-reverse | `69b7c6ae49350f8b10473f877b5f277ea5b1abab` | `Suzuki_Liana_33920-68J.xdf` | MIT (`LICENSE`) | 598 |

Method, per file (XDFs kept in a scratch directory **outside** this repo, never
committed):

```
opentune import-xdf <file.xdf> --into ecudefs/<id>.json
```

Then every map's `notes` was given the mandatory `CONFIDENCE: MEDIUM (source:
repo@commit file, licence; software, base)` prefix, the upstream text kept
after it. Only the **definitions** were taken; no ROM image is in either
import. Both carry `evidence: implemented`: they are real community
definitions, not placeholders, but no address has been checked against an own
read. Protocol and bus fields are placeholders; checksums are out of scope
(`checksum: null`).

### BMW Siemens MSS52 (S62, E39 M5)

- 32 KiB calibration image, base `0x0`; upstream names software D409 (ZB
  7837951, tune 7837952) and D444 (ZB 7837963, tune 7837964). Those four
  numbers are the identify keys.
- Upstream describes the XDF as incomplete and work in progress, built from
  forum posts, other community XDFs and the author's own binary analysis.
- Not imported: bit flags and byte patches (the importer refuses both by
  design, among them an EWS/immobiliser disable and the DTC deletes), and the
  `Alpha-N, MAF values 8-bit [TESTING]` table, whose upstream note is a MAF
  DTC-delete recipe.
- The upstream file carries a `&#001;` character reference, which XML 1.0
  forbids; the XDF importer now replaces such references with U+FFFD instead of
  refusing the whole file.

### Suzuki Liana 33920-68J (Denso)

- Full 512 KiB image, base `0x0`; built on 68JC, upstream calls 68JA/68JB/68JD
  assumed compatible. Identify keys: the `33920-68J` part family (with and
  without the hyphen).
- Upstream map descriptions are Russian, stored by TunerPro as Windows-1251
  bytes; they are re-decoded so the notes read as Cyrillic, not mojibake.
- Not imported: the `ODB Error Codes` / `ODB Error Masks` tables (DTC
  suppression, out of scope), and every constant, which covers the upstream
  `IMMO` patch constants (immobiliser bypass, out of scope).

## Licence survey of the other public definition repos

Checked 2026-11-27 (each repo's `LICENSE` file and the licence GitHub reports).
Repos without a licence are all rights reserved: nothing was imported from
them. They need the authors' permission (a licence) first.

| Repo | Content | Status |
|---|---|---|
| RomRaider/SubaruDefs | Subaru ECU/TCU defs (RomRaider + EcuFlash XML) | no licence: needs permission |
| P2GR/MSS54-XDFs | BMW MSS54 / MSS54HP XDFs | no licence (also ships ROM images): needs permission |
| dmacpro91/BMW-XDFs | BMW B58/N55/S55/N54/S63 XDFs | no licence: needs permission |
| bahnz/BMW-6HPxx-XDF, kmalinich/BMW-6HPxx-XDF | ZF 6HP TCU XDF | no licence: needs permission |
| amiriello/DQ250Defs | VAG DQ250 DSG XDFs | no licence: needs permission |
| BoredTruckOwner/LS_Based_Engine_Repository | GM LS PCM XDFs | no licence: needs permission |
| Snoman002/Engine-Tune-Repository-TunerPro-EFIlive-TunerCat | mixed-maker XDF collection | no licence: needs permission |
| christoph2/pyA2L `examples/` | OEM A2L files (EDC16U34, EDC17CP46, …) | repo GPL-2.0, but the A2L files are OEM/DAMOS data: not a source |
| mgflasher-team/mgflasher-map-packs | BMW A2L/XDF map packs (Apache-2.0) | a commercial tool's map packs: needs a project decision |
| FastECU, RomRaider/RomRaider, TheFlashBold/tune-editor | tools (GPL) | no map definitions to import |

## Upstream licence notices

Both MIT imports are redistributed under their upstream MIT licence, whose
notice must accompany the data. Each definition's `provenance.sources` names the
copyright holder; the licence text (identical for both, apart from the
copyright line) is:

```text
Copyright (c) 2019 Ken Malinich
Copyright (c) 2026 zelenecul

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```
