# Checksum leads: CHK-11 (Subaru / Volvo-Aisin TCUs) and CHK-12 (Simos "counter-XOR")

Research notes from 2026-11-27, read-only. They record:

- which public sources exist for the remaining checksum leads;
- each source's licence;
- whether the clean-room rules ([DEVELOPMENT.md](../DEVELOPMENT.md) §6) allow an
  implementation.

No algorithm in this note was implemented without a usable public source.

## Summary

| Lead | Public source | Licence | Usable? | Outcome |
|---|---|---|---|---|
| Subaru Hitachi M32R TCU | miikasyvanen/FastECU `modules/checksum/checksum_tcu_subaru_hitachi_m32r_can.cpp` | GPL-3.0 | yes | Already in `main` as the compiled `subaru-tcu-m32r` (synthetic-tested, consistent-only). It needs two dependent sums and has the upstream zero-low-byte ambiguity, so it is not expressible as a data descriptor. |
| Subaru Denso SH7055 TCU | FastECU `checksum_tcu_subaru_denso_sh7055.cpp` | GPL-3.0 | yes | Already in `main` (`subaru-tcu-sh7055`). An equivalent checksum descriptor reproduces it byte for byte (`crates/opentune-checksum/tests/datadef_xval.rs`). |
| Subaru MH8104 CVT TCU | FastECU `checksum_tcu_mitsu_mh8104_can.cpp` | GPL-3.0 | yes | Already in `main` (`subaru-tcu-mh8104`). An equivalent descriptor reproduces it; the fixed adjustments fold into the sum's `init`, which is `0xFFFF0006`. |
| Volvo P2 TF80-SC (Aisin) TCU | prometey1982/VolvoTools commit `e5d3a04`, `Common/src/ChecksumHelper.cpp` `checkOrUpdateTF80P2` | **none** | **no** | Blocked. See below. |
| Volvo/Aisin AW55-50SN TCU | none found | — | no | Blocked. No source exists. |
| Simos "counter-XOR" | bri3d/VW_Flash `lib/crypto/simos_xor.py` | BSD-2-Clause | already used | It is not a checksum; see below. It is already implemented as `opentune_containers::container::crypto::simos_counter_xor`. |

## CHK-11: Subaru TCUs

All three FastECU TCU routines are already ported (see the provenance block in
`crates/opentune-checksum/src/subaru_tcu.rs`).

The checksum descriptor engine (`datadef`) expresses SH7055 and MH8104 exactly. The
cross-validation test keeps those descriptors as proof of equivalence and does
not ship them as a second implementation. M32R stays compiled-only.

The carry bug the roadmap warns about is the upstream byte-wise negation
`(0xFF-b3, 0xFF-b2, 0xFF-b1, 0x100-b0)`. That form drops a carry when
`b0 == 0`. The descriptor format cannot express it: `twos-complement` is an
exact `-sum` on the full accumulator.

Other Subaru routines exist in FastECU (GPL-3.0) and were not in this lead's
scope:

- `checksum_ecu_subaru_denso_sh7xxx.cpp`
- `checksum_ecu_subaru_denso_sh705x_diesel.cpp`
- `checksum_ecu_subaru_hitachi_sh7058.cpp`
- `checksum_ecu_subaru_hitachi_sh72543r.cpp`
- `checksum_ecu_subaru_hitachi_m32r_{can,kline}.cpp`

The Denso ECU routine walks a 12-byte `{start, end, stored}` table whose
location the *definition* supplies. Each entry is a big-endian 32-bit word sum
with `stored = 0x5AA5A55A − sum`, and an all-zero entry means "disabled". The
descriptor format's `table` block expresses it; see "Subaru Denso ECU checksum
tables" in [CHECKSUM-DESCRIPTORS.md](../CHECKSUM-DESCRIPTORS.md).

## CHK-11: Volvo P2 TF80-SC and AW55-50SN

**VolvoTools** (`https://github.com/prometey1982/VolvoTools`; HEAD `e725176`,
TF80 support added in `e5d3a04`, 2026-10-13):

- **Licence.** The repository has no LICENSE file, and the GitHub API reports
  `license: null`. Without a licence the code is all rights reserved, so it is
  not licence-compatible with GPL-3.0.
- **Provenance taint.** The README says the tool was "initially written … for
  Hilton's Tuning Studio. HTS was decompiled and rewritten in C++". The TF80
  routine's comments also cite TCM firmware disassembly addresses. Both
  conflict with "no code or tables derived from decompiling proprietary
  software".
- **What it claims, at the level the roadmap already records.** A descriptor
  table at `0x7FFF0` points to per-block descriptors, and each block is checked
  with a CRC-16/XMODEM variant.

  Nothing from this routine was implemented. The descriptor format also cannot
  express it yet, because it is a self-describing table.

AW55-50SN:

- VolvoTools has a reader (`Flasher/src/D2ReaderAW55.cpp`) but no checksum
  routine.
- No other public source was found. Searches covered GitHub (rlinewiz/OpenMoose:
  no licence and ME7 only; jasongainor/volvo-p2-pinout: CC0 but a pinout only;
  an AW55 rebuild repository: mechanical only), SwedeSpeed and ecuedit forum
  threads (questions only, no algorithm), and commercial tools (OBDSTAR,
  PCMflash, Magic Motorsport: proprietary).
- These searches were limited. GitHub code search could not be run
  authenticated, and the SwedeSpeed thread body sits behind a bot wall.

The clean way forward for both TCUs is **own black-box analysis** of the
owner's stock TF80/AW55 reads. This is how EGS52/53 were solved (CHK-09):

1. Locate candidate tables and stored words in the data.
2. Run a CRC parameter search (e.g. RevEng) over the candidate ranges.
3. Cross-validate across several reads.

The result can then be written as a checksum descriptor (a `table` block, if
TF80's table fits its fixed-position form) with `provenance.source` set to that analysis.
The analysis must not consult VolvoTools.

## CHK-12: the Simos "counter-XOR"

**Finding: no checksum is called "counter-XOR". The term names a transport
cipher.**

- The ticket title "ECM3 64-bit / Simos counter-XOR absorb" comes from the
  ROADMAP line "Concrete VAG algos to compare/**absorb**: CRC32-VW, ECM3 64-bit
  summation, Simos counter-XOR". There, "absorb" means *adopt into OpenTune*.
  It is not part of an algorithm name.
- "Counter-XOR" is the Simos 8 / Simos 10 flash-payload obfuscation applied
  before UDS TransferData: `out[i] = in[i] XOR (i mod 256)`.
  - The counter starts at 0 at offset 0 of each block and wraps at 256.
  - It works byte-wise, with no seed, key or stored value.
  - It is self-inverse.
  - It protects nothing and produces no checksum.
- **Public sources:**
  - bri3d/VW_Flash `lib/crypto/simos_xor.py` (BSD-2-Clause; added in
    `b751dc9b`, 2022-01-27; used by `lib/modules/simos8.py` and
    `simos10.py`). Its comment says the routine was located in the ECU firmware
    `03F906070AK`, which is the same ECU-firmware-analysis provenance as the
    rest of VW_Flash that OpenTune already relies on. The scheme can also be
    recovered from ciphertext alone: XOR against known zero/`0xFF` padding
    exposes the keystream.
  - dspl1236/simos-suite (MIT, HEAD `f6c3f4e7`) has `flasher/checksum_simos.py`
    `xor_encrypt`. It is an AI-assisted port of VW_Flash with no independent
    provenance, and its DFI byte for the scheme is self-contradictory.
- **OpenTune status:** this is already implemented as
  `crates/opentune-containers/src/container/crypto.rs` `simos_counter_xor`
  (credited in `crates/opentune-containers/src/container/THIRD_PARTY.md`).
- No public source was found for any *checksum or runtime monitor* that
  combines XOR with a counter in Simos 8/10/12/16/18 calibrations. The Simos
  CAL integrity checks are the CRC-32 block headers (`simos-crc`) and the ECM3
  summation (`ecm3`), and both are already implemented.

**Recommendation.** Close the "counter-XOR absorb" remainder of CHK-12. It is
implemented as a container cipher and is not a missing checksum. Reopen only if
a real Simos image shows an integrity field that `simos-crc` and `ecm3` do not
explain.

## Licences checked

| Source | Licence evidence |
|---|---|
| miikasyvanen/FastECU | `LICENSE` = GPL-3.0 text (read at HEAD `7a6ccea`) |
| bri3d/VW_Flash | `LICENSE` = BSD-2-Clause; the `lzss/` subdirectory is GPL |
| dspl1236/simos-suite | `LICENSE` = MIT (GitHub API `spdx_id: MIT`) |
| prometey1982/VolvoTools | no LICENSE file; GitHub API `license: null` |
| rlinewiz/OpenMoose | no licence |
