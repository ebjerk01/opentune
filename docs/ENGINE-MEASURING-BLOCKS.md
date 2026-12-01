# Engine measuring-block label definitions (`enginedefs/`)

A VAG EDC16-era engine is read over KWP2000 on a VW TP2.0 channel (see
`opentune obd engine`, `opentune_core::protocol::engine_tp20`). A measuring block
(`0x21 <group>`) returns up to eight `(formula, a, b)` cells that the shared
`vagmeas` formula table scales to a number + unit — but with **no names**: the
ECU never reports what a cell *is*. `enginedefs/*.json` is the data-driven home
for those names.

This is the engine counterpart of the drivetrain controller definition's
`live[]` `kwp_measuring_block` entries (`ctrldefs/*.json`, used by
`opentune dsg groups`). It is kept **separate from the ECU definition**
(`ecudefs/*.json`) on purpose: an ecudef's flash maps are hardware-verified
against real reads (`evidence: real-image-tested`), whereas a measuring-block
profile is community/documented and only cross-checked against a capture, so it
carries its own, lower, provenance tier instead of diluting the ecudef's.

## Format

```json
{
  "id": "vag-edc16-bkc",
  "name": "VAG EDC16U34 1.9 TDI PD (BKC) measuring blocks",
  "tier": "community/documented, capture-cross-checked (not hardware-verified)",
  "notes": "...",
  "provenance": { "sources": ["..."], "license": "GPL-3.0-or-later", "evidence": "implemented" },
  "part_numbers": ["03G906021PL", "03G906016", "03G906"],
  "cells": [
    { "group": 1, "cell": 0, "name": "Engine speed", "unit": "rpm" },
    { "group": 1, "cell": 1, "name": "Injected fuel quantity", "unit": "mg/stroke", "notes": "..." }
  ]
}
```

- `cell` is **0-based**. The value/unit come from the `vagmeas` formula table;
  `unit` here is only a documented hint (shown in parentheses next to the
  decoded value). It is empty for a status/flag/bit field or when the unit is
  unverified.
- `part_numbers` are matched like ecudef `identify.part_numbers`
  (case/space-insensitive prefix/substring; keys shorter than 6 chars ignored).
  The most specific match wins.
- **Unknown cells are omitted**, never guessed from a neighbour: an unlabeled
  cell reads `unlabeled`.

`opentune obd engine --enginedefs enginedefs` loads the directory, matches the
profile against the engine's reported part number, and prints the label next to
each decoded cell (and in `--json`, as `label`/`label_unit` plus the top-level
`measuring_block_profile`/`profile_tier`).

## Shipped profile: `vag-edc16-bkc`

Bosch EDC16U34 of the 66 kW 1.9 TDI PD (BKC), best-supported profile
`03G-906-016-BKC` (software family of `03G906021PL`). Labels **restate** the
documented quantities and units (no proprietary label text copied) from the
Ross-Tech BKC numbered profile (© Ross-Tech, LLC), owner VCDS BKC/BXE logs and
VW SSP 209, and are cross-checked against a real 2026-12-01 on-car Golf idle
capture. Covered: groups 001-013, 015-018, 020-023 and 025 (partial). Left
unlabeled (documented as unknown): groups 014/019/024 entirely, plus cells
007.2, 016.2-3 and 025.2-4. Honesty nuances kept: 001.2 is injected quantity
(not timing); 004.2 is requested injection timing (°BTDC); 010.2 is barometric
pressure (gauge boost = charge − baro); 013.1-4 are signed per-cylinder fuel
corrections; 008/020 torque is N·m; 023 keeps its quantity but no unit (no
automatic ×1000).

## Companion logger definition

`enginedefs/vag-edc16-bkc.logger.json` is a RomRaider-style OpenTune logger
definition (`log --def`) exposing the labelled channels as named live
parameters. Addressing is `unknown` because the generic `log` engine has no
KWP-`0x21` measuring-block transport — these channels are actually read with
`obd engine`; the logger is the named/unit-bearing interop view of them.
