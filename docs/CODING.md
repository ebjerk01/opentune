# Module coding

The `opentune-diag` coding engine (the `coding` module) reads a module's configuration bytes over UDS
(DIDs) or KWP2000 (local identifiers, see [KWP2000 addressing](#kwp2000-addressing)),
decodes them with a **coding-label set** (a `CodingDef`: named bit fields with
options), previews an edit as a byte and parameter diff, and writes it back
safely: it re-reads the module first (that read is the backup), merges only the
bytes you changed, writes the changed blocks and reads them back to verify.
Label sets are data: they ship in definition packs (`coding/*.json`, see
[DEFINITION-PACKS.md](DEFINITION-PACKS.md)) or come from a file you load.

This page covers the brand label sets and formats: what ships, where each fact
comes from, what was tested, and what is missing.

## Field convention

A parameter is `byte`, `bit`, `len` inside one block (a DID or a KWP2000 local
identifier). Bit 0 is the
least-significant bit of `byte`; wider fields continue into higher bits and
higher bytes. Label tables usually give a byte and a **mask**: a mask such as
`0x30` is `bit = 4, len = 2`, and option values are the field value *after*
shifting (`0x20` masked = option `2`). `opentune_diag::coding::mask_field` does that
conversion; a mask with a hole (`0x05`) is not one field and is refused.

## What ships, by brand

| Brand | Shipped | Source of the labels | Evidence |
|---|---|---|---|
| VAG | Pack [`vag-mib2-coding`](../packs/vag-mib2-coding/): the long coding of the **MIB2 High** infotainment unit (module 5F), 118 parameters over bytes 0-24, DID `0x0600` | [jilleb/mib2-toolbox](https://github.com/jilleb/mib2-toolbox) `Toolbox/GEM/mqb-coding.esd` @ `a8e2f08` (**MIT**, (c) 2019 Chillout); DID `0x0600` "VW Coding Value" from [bri3d/VW_Flash](https://github.com/bri3d/VW_Flash) `lib/constants.py` @ `293f46d` (BSD-2-Clause) | `synthetic-tested` |
| VAG | Pack [`vag-mqb-gateway-coding`](../packs/vag-mqb-gateway-coding/): the **drive-profile participant bits** of the MQB data-bus gateway (module 19) long coding, 32 flags over bytes 9-12, DID `0x0600`; the rest of the gateway coding is unnamed | [jilleb/MQB-FPA](https://github.com/jilleb/MQB-FPA) `fpa_dataset.bt` @ `7a302c0` (**GPL-3.0**); DID as above | `synthetic-tested` |
| VAG, other modules | nothing | no openly licensed byte/bit table found (see below) | — |
| Ford As-Built | **format only**: line parser, checksum, `.ab` reader, block ↔ DID mapping (`opentune_diag::coding::asbuilt`, `opentune coding asbuilt`) — **no labels** | format: [carp3/AsBuilt-Browser](https://github.com/carp3/AsBuilt-Browser) @ `bbcff56` (**MIT**) and [consp/apim-asbuilt-decode](https://github.com/consp/apim-asbuilt-decode) @ `32ac874` (**GPL-3.0**) | `synthetic-tested` |
| Ultimate-NAG52 (open TCU) | Pack [`ultimate-nag52`](../packs/ultimate-nag52/): the configuration record ("SCN") of the open-source Ultimate-NAG52 TCU for Mercedes 722.6 gearboxes, 19 parameters over KWP2000 local identifier `0xFE` (28 bytes), the first KWP2000 coding pack | [rnd-ash/ultimate-nag52-fw](https://github.com/rnd-ash/ultimate-nag52-fw) @ `02562b9` and [rnd-ash/ultimate-nag52-config-app](https://github.com/rnd-ash/ultimate-nag52-config-app) @ `3869aa3` (both **GPL-3.0**) | `synthetic-tested` |
| Ford/Volvo/JLR CCF / CCC | **importer only** for a parameter descriptor *you* supply (`opentune_diag::coding::ccf`, `opentune coding import-ccf`) — **no descriptor ships** | structure as read by [5555l/ccf_parser](https://github.com/5555l/ccf_parser) @ `479ac82` (**GPL-3.0**) | `synthetic-tested` |

The [`vcar-demo`](../packs/vcar-demo/) pack also has coding sets, for the
virtual car only ([VIRTUAL-CAR.md](VIRTUAL-CAR.md)).

### VAG: MIB2 High long coding (`vag-mib2-coding`)

The MIB2 Toolbox's "Coding" engineering-menu screen edits the unit's long
coding through persistence keys `0x5018BBMM`, where `BB / 4` is the coding byte
and `MM` the mask. Each screen entry became one parameter, with its label and
option list unchanged (a few labels are German, e.g. "AM sperre"); the two
entries both labelled "SDS" are named "SDS (byte 22)" and "SDS (byte 24)".
Every parameter's `source` names its key. The MIT notice is in
[`packs/vag-mib2-coding/LICENSE-MIT.txt`](../packs/vag-mib2-coding/LICENSE-MIT.txt).

Verified: the table converts without overlap or gaps in the masks; every
option and both states of every flag encode and decode back to themselves and
change nothing else; read / decode / edit / write / read-back round trips run
over `opentune-udssim` and over the `vcar` virtual car, and through the CLI's
`mock` store — all with **invented** coding bytes.

**Not verified (assumptions):**

- that the bytes the toolbox edits through persistence are, in the same order,
  the data of UDS DID `0x0600` (the toolbox says the screen changes "the long
  coding of module 5F"; no open source shows the UDS read);
- that writing needs no SecurityAccess (`requires_security: false`): no open
  source states it. A module that wants a login answers `0x33` and nothing is
  written;
- that every MIB2 software train uses all 25 bytes the same way.

### VAG: MQB gateway drive-profile bits (`vag-mqb-gateway-coding`)

MQB-FPA documents the gateway's driving-profile (Fahrprofilauswahl, FPA)
dataset. Each FPA control names the system it steers by its position in the
gateway long coding: `getLongCodingByteName` in `fpa_dataset.bt` maps control
`0x01`..`0x20` to "Byte 12, bit 0" .. "Byte 09, bit 7" (AGA, ESP, engine,
gearbox, AWD, DCC, steering, ACC, ambient light, ...). Those 32 positions
became 32 on/off parameters with the upstream labels; the five that MQB-FPA
marks uncertain (`AV`, `MO_BZS`, `SchaltDR`, `Stages DCC` and the
freewheeling default) say so in their note. Every other gateway coding byte is
left unnamed, and an edit never touches it. MQB-FPA is GPL-3.0, the same
family as OpenTune's licence, so no separate notice ships.

Verified: 32 bits, all of bytes 9-12, no overlap; each bit toggles alone and
leaves bytes 0-8 and 13+ unchanged; a read / decode / edit / write / read-back
round trip runs over `opentune-udssim`, with **invented** coding bytes.

**Not verified (assumptions):** that MQB-FPA's byte numbering (VAG
long-coding style, byte 0 first) is the order of the DID `0x0600` data; what a
set bit does beyond listing the system as a drive-profile participant (the
gateway dataset decides the profiles); that writing needs no SecurityAccess;
which gateway part numbers use the layout (MQB-FPA names `3Q0 907 530 Q` and
later).

Never run against a real unit. Keep the backup the write report prints.

### Ultimate-NAG52 TCU configuration (`ultimate-nag52`)

[Ultimate-NAG52](https://github.com/rnd-ash/ultimate-nag52-fw) is open hardware
and GPL-3.0 firmware that replaces the Mercedes EGS on 722.6 (NAG52) gearboxes.
Its configuration record (`struct TCM_CORE_CONFIG`, which the firmware calls the
"SCN") is KWP2000 local identifier `0xFE`: `21 FE` reads it, `3B FE <28 bytes>`
writes it. This is the project's own record, not an OEM EGS coding.

Where each fact comes from (both repositories ship the plain GNU GPL v3 text
with no version restriction, checked 2026-11-27):

| Fact | Source |
|---|---|
| Field order, types, packed little-endian layout (28 bytes) | `ultimate-nag52-fw` `src/nvs/eeprom_config.h` @ `02562b9` |
| Local identifier `0xFE` | `src/diag/diag_data.h` (`RLI_TCM_CONFIG`) |
| `21 FE` → `61 FE <record>`, `3B FE` → `7B FE`; `3B` accepted only in sessions `0x85` / `0x89` / `0x92` / `0x93` | `src/diag/kwp2000.cpp` |
| Session values, CAN ids `0x7E1` (tester) / `0x7E9` (TCU) | `src/diag/kwp2000_defines.h` |
| Write refused in D / R / +/- (NRC `0x22`), and for a bad profile, engine type or 4MATIC ratio (NRC `0x12`) | `src/diag/diag_data.cpp` `set_tcm_config` |
| The write goes to flash; the running copy (what `21 FE` returns) changes only at the next start | `src/nvs/eeprom_config.cpp` `save_core_config`, `diag_data.cpp` `get_tcm_config` |
| Option labels, units and the x1000 / x10 scalings | `ultimate-nag52-config-app` `config_app/src/ui/configuration/cfg_structs.rs`, `mod.rs` @ `3869aa3` |

What OpenTune does differently from the project's config app: it writes in the
extended session `0x92` (the app uses the programming session `0x85`, which
coding never enters), and it does **not** reset the TCU afterwards (the app
sends `11 01`). Because the TCU keeps running on the old record until it
restarts, a write ends **pending restart**: switch the ignition off and on and
read the coding again to verify. Byte 0 (the deprecated `is_large_nag`, which
the config app reuses as a "TCC Zener" flag) and the eFuse record (`0xFD`,
one-time board fuses) are left out on purpose.

Verified: the layout decodes the firmware's own default record field by field;
every option encodes alone; read / edit / write / read-back runs over the
`opentune-udssim` KWP2000 extension and the native Coding panel's simulated bus
(confirmation, vault backup, `10 92` before `3B FE`). **Not verified:** never
run against a real TCU. A firmware with another record length is refused, but
one with a different layout of the same length would not be noticed.

### Ford As-Built

An As-Built line is `MMM-BB-LL DDDD DDDD DDCC`: module request id, block, line,
up to five data bytes and a checksum byte. The checksum is the low byte of
`MM_hi + MM_lo + BB + LL + data bytes` (both sources compute the same sum;
AsBuilt Browser's test vector `726-02-01 1E1E 0000 00` → `6C` is a unit
test). Block `n` is UDS DID `0xDE00 + n - 1`, its data being the block's lines
concatenated five bytes at a time (apim-asbuilt-decode: "Block 1 (7D0-01 or
DE00)"). A Ford `.ab` file is XML: `<DATA LABEL="MMM-BB-LL">` records with
`<CODE>` words under `AS_BUILT_DATA`; only those records are read (the VIN and
part numbers are ignored).

- `opentune coding asbuilt <file>` checks every line's checksum (`.ab` or text
  lines; `;`/`#` comment lines are skipped) and exits non-zero on a bad one,
  naming the expected byte.
- `--module 726 --store-out store.json` also writes that module's blocks as a
  `mock` coding store, so a coding definition you wrote can decode a saved file
  offline: `opentune coding decode --def my-bcm.json --driver mock --store store.json`.
- In code, `asbuilt::to_coding` / `from_coding` convert between lines and the
  engine's blocks, and `asbuilt::line_offset(line, byte)` places a field given
  in As-Built notation (line, byte within the line, mask).

Open points: the two public tools disagree on how `BB`/`LL` of 10 and above are
written (apim-asbuilt-decode writes hex, AsBuilt Browser reads decimal); OpenTune
reads hex, and a checksum mismatch on such a line may be that, so it is
reported, never "fixed". The DID mapping and `.ab` reading are tested on
synthetic data only; no Ford module has been read.

### CCF / CCC parameter descriptors

The car configuration of EUCD-era Ford, Volvo and JLR modules is one byte
string; a parameter table says which bytes and bits mean what. No such table is
openly licensed, so OpenTune ships none. `opentune coding import-ccf
<descriptor.xml> --did <DID> --out def.json` turns a table you have into a
coding definition. The expected structure (the one ccf_parser reads):

```xml
<block name="CCF">
  <group start="5" stop="5">
    <title><tm>Group title</tm></title>
    <parameter id="005_005" name="P_NAME" mask="0x30" type="ENUM">
      <parameter_title><tm>Readable title</tm></parameter_title>
      <select>
        <option value="0x00" name="OPT_A"><tm>Option A</tm></option>
        <option value="0x10" name="OPT_B"><tm>Option B</tm></option>
      </select>
    </parameter>
  </group>
</block>
```

`id` is the start and end byte; `mask` applies to those bytes read as one
big-endian number; option values are masked, unshifted. `--block` picks the
`<block name>` (default `CCF`). Parameters the engine cannot express are listed
with the reason and left out: `ASCII` text, masks with holes, fields that cross
a byte of the big-endian number, and option values outside the mask. Where the
configuration lives on the bus is platform-specific and in no open source, so
`--did` is yours to give; byte offsets are taken from the start of that DID's
data. The output file is never overwritten.

A file named `ccc_descr.xml` was asked about for this work; no public copy or
description of it was found, so the importer follows ccf_parser's structure. A
descriptor in another structure is rejected with the block names it did find.

## KWP2000 addressing

A definition addresses KWP2000 (ISO 14230-3) modules with

```json
"addressing": {
  "kind": "kwp_local_id",
  "local_ids": [254],
  "session": 146,
  "lengths": [28],
  "applies_after_restart": true
}
```

- `local_ids`: one block per local identifier, read with
  `readDataByLocalIdentifier` (`21 <id>`; the response must echo the id) and
  written whole with `writeDataByLocalIdentifier` (`3B <id> <record>`; the
  `7B <id>` echo is required).
- `session`: the diagnostic session a write needs. The engine does not send
  it. The native Coding panel starts it (and SecurityAccess when a seed/key id
  is entered, default level `03`) through the KWP adaptation path's
  `kwp::establish`, inside the same confirm → pre-read → vault backup →
  `mutate` pipeline as a UDS write. `0x85` (programming) is refused.
- `lengths` (optional): the record length per block. A read of any other
  length is refused, so a module running another record layout is never
  decoded or written with this one.
- `applies_after_restart` (optional): the module stores a record but runs on
  the old one until it restarts. A read-back that still equals the backup is
  then `pending restart` (not verified) instead of a verify failure.

The engine runs over whatever transport the caller opened (ISO-TP on CAN, VW
TP2.0, K-line). The native panel addresses the definition's `req_id` /
`resp_id` (ISO-TP) or the app target. The `opentune coding write` CLI does
not start a KWP2000 session: it writes in the module's current session (a
module that needs a session answers with a negative response and nothing is
written). Reads work everywhere.

## Sources checked and not used

| Source | Why not |
|---|---|
| consp/apim-asbuilt-decode **labels** (`src/statics.py`, GPL-3.0) | Its README says the labels were "collected from code (extracting debug information from the QNX applications)" and from forum sheets: reverse-engineered OEM data plus unlicensed tables. Only its *format* code is used. |
| jakka351/FG-Falcon (CC-BY-SA-4.0) | The repository also redistributes FORScan spreadsheets and OEM firmware; its as-built notes cannot be separated from those. |
| jakka351/ABS-Config-ELM327 | No licence. |
| Korni22/VAG-Coding (GPL-3.0) | Two adaptation-channel notes copied from a forum; no long-coding table. |
| Cyanlabs As-Built database, Ross-Tech wiki, FORScan forum, motor-talk, OBDeleven / Carista hubs, Scribd/Google-Sheets coding lists | No open licence (all rights reserved). Cross-check only; nothing copied. |
| jilleb/mib1-toolbox `mqbcoding.esd` (MIT) | MIB1 High adaptation screens (car-function list, bus assignment) through unit-internal persistence keys; no long-coding table and no UDS identifier for them. Checked 2026-11-27. |
| jilleb/mib2-toolbox `mqb-vehicleConfig.esd` (MIT) | Vehicle-configuration bits in a persistence key with no public UDS identifier; `mqb-coding.esd` @ `af244e7` has the same 117 keys as the shipped pack. Checked 2026-11-27. |
| lepotane/VAG-ABS-Coding-Calculator (MIT) | ABS/ESP byte meanings taken from a Ross-Tech forum thread, plus scraped vehicle codings with VIN-derived bytes. Checked 2026-11-27. |
| Leproide/Bosch-MK60EC1-long-coding-builder (GPL-3.0) | Tables credited to an unlicensed Drive2 article; the MK60EC1 is KWP2000 over TP2.0 (the engine speaks UDS DIDs) and its coding carries VIN-derived and mirror-checksum bytes. Checked 2026-11-27. |
| phnahes/vw_mk60ec1_abs_decoder, phnahes/vw_ebc460_abs_decoder, mrfixpl/audi-rmc-coding-adaptation-datasets, Mr-MIBonk/vwcoding | No licence. |
| Leproide/Golf-MK7-VCDS-OBD11-coding, Mr-MIBonk/M.I.B. | GPL-2.0-only: learn-only (and tweak lists, not byte tables). |
| shamair28/OpenCAFDMap (MIT), SaxMachine/fdl-scout (GPL-3.0) | BMW FDL names keyed by CAFD; OpenCAFDMap's names come largely from BMW psdzdata, fdl-scout's from forums and BimmerCode. BMW FDL coding is also not a byte/bit-on-a-DID model. Checked 2026-11-27. |
| rnd-ash/ultimate-nag52-fw (GPL-3.0) | The open TCU's own configuration record (`TCM_CORE_CONFIG`, KWP2000 local identifier `0xFE`): openly licensed. Now used: the coding engine has KWP2000 local-identifier addressing, and the [`ultimate-nag52`](../packs/ultimate-nag52/) pack ships this record (see above). Not an OEM EGS coding. Checked 2026-11-27. |
| VCDS label files, ODIS data, FORScan files, OBDeleven/Carista content | Excluded by policy, never read. |

## Adding a label set

A label set needs a source whose licence allows redistribution in this GPL-3.0
repository (MIT, BSD, GPL-compatible, CC-BY, CC0, or your own captures of your
own module), recorded per pack (`sources`) and per parameter (`source`). Mark
evidence honestly (`synthetic-tested` until it has coded a real module) and add
a round trip under `crates/opentune-diag/tests/coding_label_sets.rs`. A wrong label
can disable a function in a car; a smaller, sourced set is better than a larger
guessed one.
