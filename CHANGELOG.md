# Changelog

All notable changes to OpenTune. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/); versions follow
[Semantic Versioning](https://semver.org/).

OpenTune is **early alpha**. Unless an entry says otherwise, a feature is tested
offline only (unit tests, simulators, synthetic fixtures) and is **not yet proven
on a real car or adapter**. Car-facing panels stay in the desktop app's Bench
section (alpha/bench builds) until they are vehicle-tested.

## [Unreleased]

### Changed
- **Auto-scan no longer counts untested codes as faults.** A UDS module asked
  for its codes also lists those whose test has not run yet. They are now shown
  as a separate list ("without a fault") in the CLI, the native app, the wizard
  and the saved report, and `--json` has them in `no_fault` instead of `dtcs`.
  Codes are shown with their failure type byte and raw bytes, e.g. `P0012-08
  (0x001208)`; `--json` adds `raw`. "Clear" is offered only for modules with
  real faults. The ELM327 driver's `read_dtcs` returns the same split.
- **`opentune autoscan` takes `--port`, `--baud`, `--bus` and `--opt`**, which
  win over `OPENTUNE_PORT` / `OPENTUNE_BAUD`.
- **Native map editor keys:** `-` starts a negative number; it stepped the cell
  down before. Ctrl+Up / Ctrl+Down step by one raw value (Shift: 10); `+` still
  steps up.
- **A2L maps stored with `COLUMN_DIR` are imported with their X and Y axes
  exchanged.** They are stored column by column and were read row by row, which
  put values at the wrong breakpoints. Definitions made from such an A2L should
  be imported again. The A2L export now writes `ROW_DIR`, which is how OpenTune
  stores maps; files exported by older versions say `COLUMN_DIR` and should be
  exported again.
- **EcuFlash / RomRaider / FastECU tables with `swapxy="true"`** are imported with
  their axes exchanged for the same reason; the attribute was ignored.
- **MS4x: a calibration or program checksum match is reported as consistent
  only.** Its start value is found by searching, so a wrong checksum can match by
  chance. Only the code/boot section, with its fixed start value, counts as
  recognised, so the native app now saves an MS4x image without correcting it and
  says so.

### Fixed
- **A late reply no longer shifts every following request by one** (ISO-TP,
  classic and CAN FD). A reply that belongs to an earlier, timed-out request is
  skipped, and after a failure what is still queued is cleared before the next
  request. Requests are still sent exactly once.
- **ISO-TP waits up to 5 s (P2*) after "response pending"** instead of the short
  request timeout, so slow routines and erases are no longer reported as failed
  while the ECU is still working. On CAN FD, other modules' traffic can no
  longer keep a wait going forever.
- **Live logging reconnects when a link only returns answers to other
  requests**; such replies counted as a live link before.
- Auto-scan checks the code count a KWP2000 module announces: a cut-off list is
  reported as incomplete instead of passing for complete or empty.
- Native app: an auto-scan or clear of a KWP2000 module now goes over a VW
  TP2.0 channel to its logical address. It was sent as ISO-TP to the entry's
  informational CAN ids. A cable that cannot carry TP2.0 is refused per module.
- Native map editor: **opening a cell and pressing Enter, or copying and pasting
  cells, no longer rounds finely scaled values to two decimals**. The editor,
  the clipboard and the hover text show a value that is stored as the same raw
  number again, the grid shows as many decimals as the scaling needs, and Enter
  on an unchanged value is not an edit.
- Native projects: saving keeps the map edits made through every definition, not
  only the selected one, and drops the record of a map that was put back.
- Native app: opening a dump no definition matches no longer keeps the previous
  dump's definition and checksum algorithm.
- Native updater: "Install and restart" is refused while the dump has unsaved
  edits or a job runs; it restarted and lost them. Quitting asks when a job is
  running.
- Native dump: all reads, the comparison and the archiving run as one job that
  goes on when another view is opened and can be cancelled. A single read is no
  longer called verified.
- Native top bar: the virtual car no longer disconnects at once when a hardware
  port (e.g. `COM3`) is left in the settings.
- **Checksum correction refuses or reports what it cannot confirm.** EDC16 with an
  on-image directory is refused when not one block verifies. Simos CRC also
  updates headers that cover a rewritten checksum field, and refuses when that
  would touch the startup boot. A DQ381 full read lists a block whose header is
  missing as "not located" instead of passing on the others. A data descriptor
  whose table has no enabled entry is refused. `checksum fix` and the native app
  name the blocks that are still not verified, e.g. EDC17 blocks without a known
  constant, instead of only saying "No corrections needed".
- **A2L import**: `BYTE_ORDER` on a characteristic or axis wins over the record
  layout; shared-axis breakpoints start after a point count stored before them,
  or get no address when that offset is unknown; interleaved values
  (`ALTERNATE_…`) are flagged.
- **Flash containers**: ODX start addresses are read as hexadecimal without a
  `0x` as well; a block with an unknown compression method is marked as not
  decoded; a VBF whose `file_checksum` does not match is noted on every block and
  refused for module flashing.
- **VIN**: the position-7 rule for the model year and a failed check digit apply
  only to North-American VINs. Other cars show both possible years, unless one is
  still in the future.
- **CSV logs with clock times** that run past midnight keep their order; the part
  after midnight was sorted to the front.
- Recipe files with damaged hex or an extreme offset, and very long or deeply
  nested expressions in definition files, are reported as errors instead of
  crashing.

### Added
- **Record a car session and play it back without the car.** `--record FILE` on
  any CLI command, or the record button in the native app, writes every request
  with its answer, timing and errors to a private `.otrec` file, and the CAN
  frames of a bus capture. The new `replay` driver answers from it like the car
  did. A request that was not recorded fails with "not in this recording", and
  everything that could change a car is refused. Security-access exchanges are
  never recorded. `opentune recording info` shows what a file holds;
  `opentune recording sanitize` writes a copy without the VIN and the known
  serial numbers and lists what it changed. Tested with the simulators and a
  converted capture of a real engine; not yet recorded in a car.
  `docs/SESSION-REPLAY.md`, `guide/46-session-recording.md` (with a list for a
  car visit).
- **Auto-scan list for PQ35 / PQ46 cars** (`vag-modules`, KWP2000 over VW
  TP2.0): engine, DSG DQ250, ABS, power steering and Haldex Gen4, at the
  addresses read on two real cars.
- **Ultimate-NAG52 custom CAN monitor profile** (`ctrldefs/ultimate-nag52-custom-can.json`,
  matched by `UN52`): read-only decode of the open-source 722.6 TCU's custom
  CAN layer (`egs_can_type` 5): the engine frames it consumes (`0x100` rpm,
  pedal, temperatures; `0x120` torques), `0x300` wheels, `0x230` selector, and
  what it broadcasts (`0x400` actual gear, ATF temperature, garage shift,
  gearbox OK; `0x410` torque request with type, bound and watchdog toggle).
  Layouts follow the firmware's compiled headers (ultimate-nag52-fw @
  `02562b9`, GPL-3.0); the guide lists what that firmware never puts on the
  wire (target gear, front-left wheel) or leaves at 0. synthetic-tested
  (vectors from the compiled headers), not yet checked on a real TCU.
  `docs/ULTIMATE-NAG52-CUSTOM-CAN.md`.
- **`opentune controller watch`**: decode a live bus with any controller
  definition through the driver's receive-only CAN monitor (listen-only where
  the adapter allows): latest values every `--interval` or every frame with
  `--frames`, optional raw recording with `--out`, summary at the end. Never
  transmits. synthetic-tested (mock bus, scripted monitor).
- **OpenHaldex offline decoders**: BLE Settings and Diag records, the ESP-NOW
  `OHX` status packet and `CANN` CAN-frame relay (read-only; the signed OHX
  command is not built), simulator payloads, and
  `opentune haldex payload <kind> <hex>`. synthetic-tested.
- **Map library: seven imported community definitions** (evidence
  `implemented`, not checked against an own read). Five more BMW Siemens MS43
  software variants (430037, 430055, 430056, 430064, 430066) from ms4x-net
  (GPL-3.0), each resolving by its own software number; BMW Siemens MSS52 (S62)
  from kmalinich/MSS52-XDF (MIT); Suzuki Liana 33920-68J (Denso) from
  zelenecul's community XDF (MIT). Immobiliser and DTC-suppression entries were
  left out. Sources, commits, licence notices and the licence survey of the
  other public definition repos: `docs/COMMUNITY-XDF-IMPORTS.md`,
  `docs/BMW-MS4X-IMPORT.md`.
- **XDF import tolerates illegal character references.** A `&#001;`-style
  reference (TunerPro writes raw description bytes that way) no longer refuses
  the whole file; it becomes U+FFFD.
- **Native app: Guided tasks** (Calibration): three offline, step-by-step
  wizards over existing engines. *Check a .bin before you flash* identifies
  a file, verifies its checksums with validated algorithms only and gives a
  plain-language verdict, optionally against the part / software number on
  the ECU's label. *Compare stock vs tuned* flags pairs of different size or
  software, suggests the stock file's definition and explains which maps
  changed. *Import a definition* previews an XDF / A2L, checks that its maps
  fit the open dump and adds it for the session. Nothing is sent to a car and
  no file is written. Synthetic-tested. Guide page 45; Android plan in
  docs/ANDROID-WIZARDS.md.
- **Android: Check a .bin before you flash** (new Check tab, read-only):
  pick a file or use the opened image, identify, verify checksums and read
  the verdict, with the same findings as the native app. The wizard logic
  moved into a shared crate, `opentune-wizard` (native behaviour unchanged);
  the UniFFI binding gains `precheck`. "Check my car" stays off Android until
  it has an adapter transport (AND-02). Compiled into a debug APK; not yet
  run on a device.
- **Coding over KWP2000 local identifiers + the `ultimate-nag52` pack.** A
  coding definition can address a KWP2000 module (`kind: kwp_local_id`): blocks
  are read with `21 <id>` and written whole with `3B <id>` (echoes checked, KWP
  NRCs named); the programming session `0x85` is refused, a record of another
  length is refused, and a module that applies a record only after a restart
  reports `pending restart`, never `verified`. The native Coding panel (Bench
  tier) runs these writes through the same confirm -> pre-read -> vault backup
  -> mutate pipeline, starting the definition's session inside `mutate`. New
  pack `ultimate-nag52`: the configuration record of the open-source
  Ultimate-NAG52 TCU (722.6), 19 parameters over LID `0xFE`, derived from the
  project's own GPL-3.0 firmware and config app. `opentune-udssim` gains opt-in
  KWP2000 local identifiers. synthetic-tested only; never run on a real TCU.
- **Checksum descriptor files (`--algo file:PATH[#ID]`).** A parametrised CRC
  (any Rocksoft-model CRC-8/16/32) or word sum over fixed ranges, skip regions,
  a balance word, or a fixed-position checksum table in the image can be
  described in a JSON descriptor and loaded at run time
  (`opentune_checksum::datadef`). It runs through the same verify / fix / attest
  path as a compiled algorithm, and complements the built-in data-driven
  descriptor-CRC engine (CHK-10, `datadriven`), which covers the in-image
  descriptor walk. Conservative by design: results are consistent-only, a
  mismatch is corrected only by a `real-image-tested` descriptor that declares
  standalone correction (a `--reference` only verifies), `example`
  descriptors never write, ambiguous layouts are refused at load time, and
  provenance is mandatory. Attestations made with a descriptor record its
  SHA-256, and the new `opentune checksum recheck` refuses a changed image or
  descriptor. SHA-256 moved to `opentune_core::hash` (re-exported by
  `opentune_flashing::flash::hash`). Format and safety rules:
  `docs/CHECKSUM-DESCRIPTORS.md`. synthetic-tested.
- **Subaru Denso ECU table checksums as descriptors**
  (`docs/checksum-descriptors/subaru-denso-ecu-tables.json`): SH7055, SH7058,
  SH72531, 1N83M 4M and the SH7058/SH7059/SH72543 diesels, from
  miikasyvanen/FastECU (GPL-3.0). synthetic-tested only, so they never correct
  an image; your own stock read can verify one with `--reference`.
- **Research notes for the CHK-11 / CHK-12 checksum leads**
  (`docs/research/checksum-leads-chk11-chk12.md`): Volvo TF80-SC / AW55 have no
  licence-compatible source (own black-box analysis is the clean path); the
  Simos "counter-XOR" is the transport cipher already implemented, not a
  missing checksum.
- **Coding pack `vag-mqb-gateway-coding`**: the 32 drive-profile participant
  bits (bytes 9-12) of the MQB gateway (module 19) long coding, DID `0x0600`,
  from jilleb/MQB-FPA (GPL-3.0). synthetic-tested (udssim round trip); never
  run against a real gateway.

### Removed
- **Reference correction is now verify-only.** `checksum fix --reference`
  and the library's `ChecksumAlgo::correct_with_reference` used to write
  checksums derived from a stock reference (EDC17's firmware constant, ZF 8HP,
  Haldex, MS4x, the Subaru TCUs, ECM3, EGS52/53, Simos CRC headers,
  crc32-tail, CRC-CCITT, data-driven and descriptor checksums). Nothing checked
  that the reference was the same ECU and software as the image, so a valid
  stock reference could "correct" an unrelated image, even a blank 512 KiB
  one, which then verified against that same reference. The trait method (and
  `ecm3::correct_with_asw1_and_reference`) is removed; `fix --reference` now
  only verifies the file against the reference, prints every block and writes
  nothing (non-zero exit unless every block verifies), and the refusals say
  why (`opentune_checksum::REFERENCE_VERIFY_ONLY`). Standalone correction with
  proven algorithms (EDC16, EDC17 library constants, PCR2.1, EDC15, ME7, DQ
  TCUs, match-first engines) is unchanged. Recipe `apply` now corrects
  standalone only and attests against the target as before; `create` finds
  checksum fields with the standalone correction, so a field only a reference
  could recompute (an EDC17 block without a library constant) travels as patch
  data. Edited images of reference-gated families (EDC17 without a library
  constant, ZF 8HP, Subaru TCUs, MS4x cal, ECM3, `with-reference`
  descriptors) can no longer be corrected by OpenTune.
- **The Tauri desktop app (`desktop/`).** The native egui/wgpu app (`native/`)
  is now the only desktop frontend; v0.8.0 was the last release with Tauri
  bundles. Installed Tauri AppImages already moved to the native app with the
  v0.8.0 update. Installed Tauri apps on **Windows and macOS** (and the Linux
  `.deb`) get no further updates: there is no Windows/macOS updater target, so
  install the native app by hand (Linux AppImage, or the Windows zip when a
  release attaches one). The release workflow builds only the CLI and the
  native AppImage; the updater key and endpoint now live in
  `native/updater.json` (same key, checked against the app by a unit test);
  CI gains a `native` job (fmt, clippy, test, `--locked`) in place of the
  desktop and UI jobs; the user guide moved to `guide/`; the Tauri-only
  `docs/TROUBLESHOOTING-STARTUP.md` was removed.

### Fixed
- **`ecudefs validate` no longer panics on non-ASCII map notes.** The scope
  (defeat) scan cut its look-ahead window by bytes and could split a
  multi-byte character (Cyrillic notes did); the window now ends on a
  character boundary.
- **Subaru M32R TCU checksum: an ambiguous sum 2 never verifies.** When sum 2
  has a zero low byte, the true negation and FastECU's carry-less form differ
  by `0x100` and nothing shows which one the TCU checks. `verify` used to accept
  either stored candidate, so such an image could attest as flash-ready; both
  sum-2 blocks now report not OK and `correct_with_reference` refuses (nothing
  written). Found by the Codex CHK11 review.
- **docs/ARCHITECTURE.md flash data flow:** the orchestrator does not correct
  checksums. They are corrected (`opentune checksum fix`) and attested
  (`opentune-attest`) before flashing; `flash_calibration_checked` checks the
  attestation bound to the exact bytes and writes them unchanged.

## [0.8.0] - 2026-12-11

### Added
- **Updater flipped to the native app (Linux).** On a full release,
  `latest.json`'s Linux AppImage target is now the native (egui) app, so
  installed apps auto-update their Linux frontend from the Tauri desktop to
  native (the desktop AppImage still ships as a downloadable asset). The native
  app's car-facing panels stay tier-gated until vehicle-tested, so regular users
  get the tested offline tooling. Windows/macOS updater targets are unchanged
  (the native self-updater is Linux/AppImage only). Versioning: the native app
  now follows the 0.x release line; the hand-installed `1.0.0-beta.1` native
  preview ranks above `0.8.0` in semver and is not offered this update, so
  reinstall it by hand.
- **Mercedes diesel map authoring reference (`docs/MERCEDES-DIESEL-MAPS.md`) +
  `findmaps` coverage for the Mercedes-relevant common-rail shapes.** OpenTune
  has no W211 EDC16C2 flash dump, so instead of a fabricated address-bearing
  def this ships an honest authoring guide: the Bosch EDC-CR tuning-map families
  (driver-wish → torque → injected-quantity → limits flow, with axes, units,
  typical dims and generic A2L label names) for W211 EDC16C2 (OM646/647/648)
  and W210 EDC15C6 (OM611/612/613 CDI), how to build the W211 map def from an
  owner dump with `findmaps` + the diesel signature library, and the public
  third-party OM648 offset catalog recorded explicitly as **UNVERIFIED**
  hypotheses (copyright-flagged, not OpenTune-verified, never shipped). Confirms
  Mercedes CDI is common-rail (not PD) and points to the already-shipped
  `bosch-edc15c6.json` as the worked example. No verified Mercedes map address
  was invented. The `mapfind` diesel signature library
  (`crates/opentune-definitions/src/mapfind/diesel.rs`) gains three generic,
  public common-rail shapes it did not previously name — boost/charge-pressure
  target (rpm×IQ→hPa), boost-pressure-indexed smoke/IQ limiter
  (rpm×boost→mg/stroke) and the CR injector energising-time characteristic
  (rail-pressure×IQ→µs) — as heuristic candidate labels only, with tests. No
  Mercedes-specific addresses were added to the signature library.
- **Stock Mercedes 722.6 EGS52 diagnostic profile** on the
  `mercedes-egs5x-7226` controller def: EGS52 identity matching (part
  `A0305454032` and the 10-digit diagnostic number `0305454032` = part minus
  the leading `A`, leading zeroes kept; function-software/data-set example
  codes), KWP2000 `0x1A` `0x86`/`0x87` identification, two read-access channels
  (W210/W211 K-line and W211 KWP2000-over-ISO-TP @ 500 kbit/s via the gateway),
  the `21 33` live-data block (shift/modulating pressure, regulator
  target/actual currents, shift-valve states, oil temperature) via a new
  `kwp_local_id` live source, and the HHT adaptation UI labels (fill-pressure
  1→2/2→3 in mbar, fill-time K1-2nd/K2/K3/B1/B2/K1-4th in cycles, shift-time in
  Nm). The passive EGS51 CAN decode is unchanged. The EGS52 diagnostic tier is
  **documented but wire-unverified** (the `21 33` byte offsets/scaling are
  candidates, adaptation wire IDs are unknown, OBD flash/cal read is
  unverified, security `0x27` is unknown per operation), kept distinct from the
  hardware-confirmed CAN decode and the real-image-tested `egs52` flash
  checksum. The unit `mercedes-egs52-7226` access profile and
  `docs/MERCEDES-722.6.md` are updated (incl. correcting the stale
  "flash checksum unknown" note). See `docs/MERCEDES-722.6.md`.
- **Labelled engine measuring blocks for the 1.9 TDI PD (BKC) + a datalogger
  definition.** New data-driven engine measuring-block label format
  (`enginedefs/*.json`, `opentune_core::enginedef`): each entry maps a KWP
  `0x21` `(group, cell)` to a name + unit hint, keyed by engine part number, the
  engine counterpart of the drivetrain controller def's `live[]`
  `kwp_measuring_block` entries. `opentune obd engine` now loads the matching
  profile (`--enginedefs`, default `enginedefs/`) and prints each decoded cell's
  label (text and JSON), so a Golf 1.9 TDI (Bosch EDC16U34, `03G906021PL`) shows
  `cell 0 … 882.0 rpm  Engine speed` instead of a bare formula. Ships
  `enginedefs/vag-edc16-bkc.json` covering groups 001-013, 015-018, 020-023 and
  025 (partial); groups 014/019/024 and the research's unknown cells are left
  unlabeled, not guessed. The labels are **community/documented**
  (Ross-Tech BKC numbered profile restated, owner VCDS BKC/BXE logs, VW SSP 209)
  and **cross-checked against a real on-car idle capture** — a tier below the
  flash-verified ecudef maps, carried in the def's `tier`/`provenance`. A
  companion RomRaider-style logger definition
  (`enginedefs/vag-edc16-bkc.logger.json`, consumed by `log --def`) exposes the
  labelled channels as named live parameters. See
  `docs/ENGINE-MEASURING-BLOCKS.md`.
- **Engine over VW TP2.0 / KWP2000 wired into `identify` / `obd` / `read`**, so a
  VAG EDC16-era engine (which does not answer UDS/ISO-TP) is reachable without a
  hand-authored autoscan module map. `identify` gains `--transport
  auto|uds|tp20-kwp` (default `auto`): it tries UDS/ISO-TP and, on no answer from
  a TP2.0-capable adapter, falls back to KWP2000 over a VW TP2.0 channel at the
  engine logical address **0x01** (setup `0x200`/`0x201`, `0x1A`
  readEcuIdentification), decoding the `0x9B` record to part number / software /
  component with the shared VAG-9B parser — so on a Golf 1.9 TDI (Bosch EDC16,
  `03G906021PL`) `opentune identify --driver openport2 --port COM3` now returns
  the engine identity. New `opentune obd engine` reads identity, stored trouble
  codes and measuring blocks (`0x21`, scaled via `vagmeas`) over the same
  channel, with `--sim`. `opentune read --transport tp20-kwp` routes
  readMemoryByAddress (`0x23`) over the engine TP2.0/KWP channel; a real EDC16
  refuses this without SecurityAccess and the KWP NRC is surfaced verbatim. Core
  `opentune_core::protocol::engine_tp20` (reader + connect config + simulator)
  reuses the existing KWP client and TP2.0 channel; no KWP client is duplicated.
- **VAG measuring-block decoder learns two more formula bytes from an EDC16
  1.9 TDI capture** (`opentune-core::protocol::vagmeas`): `0x22`
  (`(b-128)*0.01*a` kW, idle/segment correction) and `0x31` (`a*b/40`
  air mass per stroke, mg/stroke). Both are ported from the two GPL decoders
  (jazdw/vag-blocks and domnulvlad/KLineKWP1281Lib) and added only where both
  agree on the expression, validated against a real Golf idle sweep (air mass
  ~450 mg/stroke). Bytes seen on-car but left raw: `0x27` (sources disagree on
  `/256` vs `/255`), `0x05`/`0x34` (present only in KLineKWP1281Lib, not
  cross-confirmed), and `0x25` (a text-table key, not a scalar).
- **EDC16 KWP DTC read tries a longer fallback chain.** On-car the Golf EDC16
  (`03G906021PL`) refused both documented `readDTCByStatus` forms (`18 02 FF 00`
  and `18 00 FF 00`) with NRC `0x12` (which ISO/DIS 14230-3 defines as
  *subfunction unsupported OR invalid format*, so the group bytes, not SID
  `0x18`, may be the problem). The autoscan KWP path and the engine TP2.0 reader
  now also try `18 02 FF FF` (the four bytes `TBK/vag-tool` (MIT) sends for its
  VW TP2.0 fault-memory read) and the short `18 02` before reporting DTC read
  *unsupported in this format*, treating NRC `0x12`/`0x11`/`0x31` as "try the
  next form". Both new forms are unverified on this exact Bosch ECU. New
  `opentune-core` KWP helper `read_dtcs_request` sends an explicit `0x18`
  payload (for the group-less short form).
- **Real-data engine-TP2.0 regression fixture** from the same on-car Golf run:
  `engine_tp20::sim` now ships the captured idle measuring blocks (groups 1-20,
  exact `0x61` bytes) and identity as a scripted `SimEngine`
  (`golf_idle_engine`), with tests that reading them back over the core TP2.0
  sim reproduces the observed decoded values (rpm 882, MAP ~1000 mbar, fuel
  0.8 L/h, 14.44 V).
- **Public EDC16U34 BKC access profile** (`database/units/bosch-edc16u34-vag.json`):
  records the hardware-confirmed read path - identify and live measuring blocks
  over TP2.0/KWP at `0x01` with no security, DTC via `18 02 FF FF`/`18 02` still
  to validate, and a complete calibration read gated by SecurityAccess (seed/key,
  none shipped) so a full original read is bench/boot only.
- **Stock CALID→CVN reference, so OBD mode-09 reads can call stock vs. modified**
  (new crate `opentune-cvnref`; wired through `opentune-core::obd::inspect`
  (`VehicleInfo::cvn_status`, `CvnStatus`) and surfaced by `opentune obd info`).
  OpenTune already reads a calibration ID (CALID) and calibration verification
  number (CVN), and prints that *"a CVN that differs from the stock value for
  its CALID means the calibration was modified"* — but shipped no reference, so
  on-car (Passat, CALID `03L906018BNQ9977`, CVN `02808FA0`) it could only state
  the principle, never make the call. The new crate embeds a community/user TSV
  (`CALID<TAB>CVN<TAB>PROVENANCE`) and resolves a read to a **three-state,
  honest** verdict: `stock` (CVN matches a recorded known-stock value),
  `modified` (CALID known, CVN differs — the known-stock CVN(s) are reported) or
  `unknown` (no reference for this CALID). The reference is user/community data
  like the VCDS label files: it ships **empty of real-vehicle data** (only the
  two OpenTune simulator fixtures, clearly marked as not real-vehicle claims),
  and the loader **never invents a stock CVN** — an absent CALID is `unknown`,
  never `stock`. `opentune obd info` prints the verdict per CALID/CVN pair and
  emits it in `--json` (`cvn_status`); `--cvn-ref <FILE>` layers the owner's own
  verified stock reads on top of the built-in table without a rebuild.
- **`findmaps` diesel map-shape signature library** (`mapfind::diesel`). The
  single-image map finder now consults a data-driven table of common Bosch
  EDC16/EDC17 diesel map shapes (torque limiter `EngPrt_trqLimP_MAP` /
  `CoEng_trqLimAP_MAP`, driver-wish, torque-to-IQ `CnvSet_trq2qRgn1_MAP`,
  rail-pressure target/limit `Rail_pSetPointBase1_MAP` / `Rail_pSetPointMax_MAP`,
  smoke limiter, injection duration `InjVlv_tiET_MAP`, SOI/main timing) keyed on
  axis roles + typical cell shape + output unit, and tags a detected region with
  any signature it fits. Names/shapes are **generic, publicly-documented Bosch**
  conventions used as **heuristic candidate labels only** — every hint is marked
  `HEURISTIC` / `NOT a verified address`, and shape alone cannot disambiguate the
  rpm x injected-quantity family (so several candidate labels may be offered for
  one region). No per-ECU addresses are claimed; add shapes by appending a
  `DieselSignature` to the table, no code changes needed.
- **Mercedes-Benz W210 / W211 diesel ECU identification profiles.** OpenTune
  now recognises these ECUs by Bosch and Mercedes part number (identify-first;
  no read/flash claims beyond honest capability flags):
  - **W211 Bosch EDC16C2 (CR3)** - new identification `ecudef`
    `bosch-edc16c2-mercedes-ident` and database unit `bosch-edc16c2-mercedes`
    for OM646.961 (E220 CDI), OM647.961 (E270 CDI) and OM648.961 (E320 CDI),
    with the documented Bosch<->Mercedes assembly pairs, the CR3.11/3.12/3.23
    labels, processor MPC5xx (MPC556/563 - exact device disputed) and external
    flash AM29BL802CB (~1 MiB). **identify = yes; checksum = unverified**
    (left null - the edc16 verifier is validated only on BMW EDC16C35 / Kia
    EDC16C39, so Mercedes CR3 needs an owner dump); **read** documented over
    K-line KWP2000 (cal) and bench/BDM (full), **not implemented in-tool**;
    **map-tune not implemented**.
  - **W210 Bosch EDC15C6** - the existing `bosch-edc15c6` definition now
    carries the W210 OM611/612/613 CDI part numbers (E200/E220/E270/E320 CDI)
    and software `1037351207`, so W210 units are matched by part number;
    checksum stays the existing `edc15c6` Mercedes engine (edc15.rs).
  - **Early OM611 EDC15C0/C5** - new SEPARATE identification `ecudef`
    `bosch-edc15c0-mercedes-ident` (C0/C5 are aliases for the early 512 KiB /
    AM29F400BT CR1 platform). **checksum deliberately left null** - the
    edc15c6 1 MiB checksum is not auto-extended to these 512 KiB images.

  Part numbers are restated from public Bosch / parts-catalogue sources; no
  commercial-tool data is used.
- **VAG measuring-block text formula `0x5F` (ASCII) now decodes**
  (`opentune-core::protocol::vagmeas`). On-car, DSG groups 80/81 answer with
  `0x5F` text cells whose two data bytes are ASCII characters (e.g. a
  mechatronic ID `TFK-030 10.10.10 05351112 8503 1693`). `scale()` cannot
  return text, so a measuring-block `Cell` now carries an optional decoded
  `text`, and a `0x5F` cell surfaces its two characters there; the numeric
  path and the `KNOWN_FORMULAS` invariant are unchanged. `opentune-drivetrain`
  propagates it on each DSG `GroupCell`, adds `Group::text()` to reassemble the
  string, and the `dsg groups` CLI prints the assembled text.
- **Shared VAG `1A 9B` identification parser**
  (`opentune-core::protocol::vagident`). `parse_vag_9b()` decodes the generic
  VAG `readEcuIdentification 0x9B` long-identification record into structured
  fields — part number, software version, coding, workshop/importer-equipment
  and component text — returning `None` for a short/garbage record (never
  panics). Sourced from `jazdw/vag-blocks` (GPL-3.0-or-later, `kwp2000.cpp`
  `longIdHandler`) and `gmenounos/kw1281test` (MIT, `FormatKwp2000Identity`).
  Wired into the Haldex Gen4 identify path
  (`opentune-drivetrain::haldex::gen4`), which now surfaces the coding and
  workshop bytes. **Honesty:** this is the generic VAG-9B layout parsed
  best-effort; its applicability to a real `0AY`/`0BR` Gen4 reply is
  **unverified** (no public Gen4 raw `1A 9B` trace), not a hardware-confirmed
  Gen4 mapping.
- **VAG measuring-block formula table: eight more formula bytes**
  (`opentune-core::protocol::vagmeas`). `scale()` now decodes `0x01` (rpm),
  `0x07` (km/h), `0x12` (mbar), `0x15` (V), `0x16` (ms), `0x17` (%), `0x23`
  (L/h) and `0x37` (s), each ported from two GPL-licensed decoders
  (`jazdw/vag-blocks`, GPL-3.0-or-later; `domnulvlad/KLineKWP1281Lib`,
  GPL-3.0) and added **only where both tables agree** on expression and unit.
  Bytes where the sources disagree (`0x14/0x22/0x27/0x31/0x33`) and the
  text/binary formulas (`0x08/0x10/0x11/0x25/0x36`) stay raw. (`0x21`'s
  product-vs-ratio discrepancy is now resolved — see **Fixed** above.)
- **Haldex Gen4: measuring-group cell labels for groups 4, 5, 6, 10, 125 and
  126** (`opentune-drivetrain::haldex::gen4::gen4_label`). Pump status (group
  4), Monitoring I/II/III (groups 5/6/10) and the CAN-Data Bus Communication
  participant lists (groups 125/126) are now named. These are
  **documentation/screenshot-sourced** (Augie Ferron, *VW Haldex 4Motion
  Generation IV*, derFix, VCDS screenshots of a real `0AY 907 554 C`,
  cross-checked against `Forbes-Automotive/OpenHaldex-C6`, MIT), not an
  OpenTune hardware capture; group 1 stays the only real-capture anchor.
  Ferron's "group 003" is not shown in the PDF and was not added; groups
  011/012 have no public per-cell breakdown and stay unlabeled.
- **DQ250 (02E DSG) measuring-block group labels from Škoda SSP 094** — the 02E
  KWP `0x21` group/cell meanings documented in the factory Self-Study Programme
  (pp. 23-27, every row PDF-verified): ~30 groups of live values (speeds, clutch
  torques/currents/pressures, selector-fork travel, temperatures, gear state),
  identification/counter/history blocks (54, 64, 80, 109, 140, 141) and the two
  fault-environment snapshots (90-93/104/105/110 and 94-97/106/107/111), added
  to `ctrldefs/vag-dq250-02e.json` (97 cells). Documentation-sourced, not
  hardware-validated; group 019 cell 0 keeps its Ross-Tech provenance. Rows the
  SSP does not print (group-level-only ID blocks 81/82/84, K1/K2 slip, a
  separate line pressure) are deliberately left `unconfirmed`.
- **DQ250 (02E DSG) measuring-block group labels beyond SSP 094 — community
  tier** — 48 more cells added to `ctrldefs/vag-dq250-02e.json` for the groups
  SSP 094 does not break down: new groups 2, 6, 7, 9, 13, 14, 15, 17, 18, 41,
  65 and extra cells of 3, 5, 10, 19. These sit in a **distinct, clearly lower
  provenance `community-02e` tier** (its own `sources[]` entries; every cell's
  notes carry the `community-02e tier` marker), separate from the SSP094
  ("facts") and Ross-Tech anchors. They rest on a community J743/DQ250-6Q table
  (cross-checked against audi-sport.net post #67; a Polish copy and an ATSG
  manual share its structure *and* errors = one line of evidence), with valve
  identities (N215/N216/N217/N233/N371/N88-N91) from VW SSP 308 and a few
  actuator readouts from public vehicle logs. **Documentation/community-sourced,
  not hardware-captured** — the owner's Passat sweep stays the only real-capture
  anchor. Honesty flags on the cells: 006/007 cell 3 are the main-pressure valve
  **current (A)**, not a pressure and not N218; 015 is a **raw count** (not
  clamped to 1023); 017 cell 2 "Neutral" **conflicts** with the J743 table's
  "vacant" and rests on one vehicle log (lowest confidence); 041 is a single
  logical id (**no byte decode**); 065 keeps the word **"correction"**.
- **Crate restructure** — the ~55 single-purpose crates consolidated into ~37
  domain crates (aftermarket, telemetry, data, flashing, definitions, diag,
  containers, security, drivetrain). Internal reorganisation; no behaviour
  change and the public surface is preserved.
- **Native in-app self-updater** (`native/`) — checks the project's signed
  `latest.json`, downloads the Linux AppImage, verifies its minisign signature
  against the embedded key and replaces + relaunches in place. Opt-in, every
  step behind a click; reuses the desktop updater's manifest, scheme and key.
- **Native diagnostics view** — a local diagnostic-log viewer and a redacted
  diagnostic-report upload card (reusing the shared redaction + diaglog
  primitives).
- **Car selector** — pick your ECU/unit once (top-bar “My vehicle”); the app
  derives honestly which features that unit supports (read / backup / checksum
  / flash / security), each marked supported / not / unknown.
- **BMW MS4x (MS42/MS43) flash checksum** — CRC-16/ARC over descriptor-defined
  blocks, per-section init derived from the firmware-ID strings; validated
  against the owner's own stock dumps (MS42 cal 32/32, MS43 13/13). MS41 is
  refused (unvalidated). `needs_reference`.
- **EDC17 constants pinned for VAG CFGB + Hyundai/Kia ME17.9.x** — the per-block
  checksum constants, validated against multiple dumps including own stock
  reads.
- **EDC16-diesel access profiles** (Opel/Vauxhall, Alfa/Fiat/Lancia, PSA) for
  EDC16C39 / C9 / C34, public-sourced; OBD / boot / security scope left
  `unknown` where no public source establishes it (Renault deliberately
  skipped).
- **ME7 validated on VAZ ME7.9.7** plus a VAZ K-line / ST10 BSL access profile.
- **Data-driven checksum loading (CHK-10)** — a generic descriptor-CRC engine
  (`datadriven`) configured by shipped JSON, reproducing the EGS-style
  descriptor families as data. Additive; the hardcoded engines are unchanged.
- **Release pipeline builds + signs the native AppImage** and holds the native
  crate's version in lockstep with the release tag (`bump-version.sh`). The
  native AppImage ships as a signed, downloadable asset but is **not** yet an
  updater target — the frontend flip stays gated on on-car validation.
- **OpenPort 2.0: KWP2000 + VW TP2.0 over CAN** (driver audit A1–A3), and
  `opentune dsg` / `opentune haldex gen4` now accept `--driver openport2` (VW
  TP2.0 via the adapter), not only the raw-CAN drivers.
- **TP2.0 channel setup retries a transient “no free resources” refusal** — a
  module still releasing a previous channel no longer fails a re-opened
  request; a permanent refusal (`0xD6`) still fails at once.
- **On-car validation (read-only, OpenPort 2.0, VW Passat CC):** engine (EDC17)
  identify + fault codes + live data + calibration ID/CVN over UDS/ISO-TP, and
  read-only DSG (DQ250) and Haldex Gen4 reads over VW TP2.0. Coding, adaptation
  and flashing remain vehicle-untested.
- **DQ250 02E DSG: transmission fluid-temperature measuring-group label**
  (`ctrldefs/vag-dq250-02e.json`). `opentune dsg groups` now decodes KWP `0x21`
  **group 019 cell 0** to a named "Transmission fluid temperature" (degC)
  instead of an unconfirmed raw cell. The meaning is from the Ross-Tech VCDS
  wiki 02E page (documented, re-expressed in our own words; no proprietary
  VCDS/ODIS label file). This is the only 02E measuring group/cell with a
  licence-compatible public source: every other group stays **unconfirmed**. An
  owner's on-car sweep decodes to plausible values (a ~14.5 V supply cell,
  clutch-solenoid currents, torque-shaped cells, an ASCII mechatronic version
  string) but no public source documents which group/cell is which, so no label
  is guessed from a value.
- **`opentune autoscan --json` / `--verbose`.** The auto-scan previously
  printed only a per-module DTC *count*; the codes were unreachable from the
  CLI. `--json` now emits the full `VehicleScan` as pretty JSON (every DTC
  code, status byte and decoded description, plus each module's identity DIDs);
  `--verbose` lists each code and identity DID under its module in text mode.
  Offline-testable via `--driver vcar` (the virtual car) or `--driver mock
  --store`.
- **`opentune uds read-did <DID>…`.** A generic UDS ReadDataByIdentifier
  (0x22) reader: reads arbitrary DIDs over the adapter and prints each one's
  raw bytes and ASCII rendering (`--json` for machine output). Reuses the core
  `UdsClient` and the `identify` adapter-open path; `--tx-id`/`--rx-id` pick
  the module (default 7E0/7E8, the engine ECU). Read-only.
- **BMW PSdZData SWE checksum verification and file-container SWEs**
  (`opentune-container::bmw`, verify-only). Classic segments: `<CHECKSUM>`
  CRC-16/ARC over the stored bytes, the whole-SWE `Checksum` (CRC-16/ARC or
  CRC-32/ISO-HDLC over the unpacked segments); each segment reports
  Ok / Mismatch / Absent / Unverifiable. The newer file-container format (a
  ustar archive of `gz`/`bz2` members, CRC-32 per member) is now decoded with
  a bounded, read-only parser (member, size and total-output caps). bzip2 is
  pure Rust. Nothing is ever corrected.
- **Key files for flash containers** (`opentune-container::keyfiles`): build
  `Keys` from your own FRF key, 256-byte DSG table or AES-128 key + IV files;
  no keys are bundled and no default paths are searched.
- **EDC15C6 checksum covers the early families** (`CR2/C48`, `C49`, `C4B`,
  OM611/612/613): the same algorithm over a fixed early block directory,
  recognised when at least two blocks verify; validated on own dumps.
- `opentune-checksum`: public `crc16_arc` / `crc16_arc_seeded` (shared by the
  EGS checksums and the BMW SWE verification).
- **OpenPort 2.0 K-line: request length form and five-baud W4.** New
  `length=auto|separate|format` option: `separate` always sends the additional
  length byte (`80 tgt src len …`), an override for an ECU that wants one
  particular form. A five-baud init now writes W4 = 40 ms
  unless `w4_ms` is given: the cable's 50 ms sits on the late edge of the
  ISO 14230 25–50 ms window, where a real ECU stayed silent.
- **EDC15C6 K-line address is `0x12`** (`ecudefs/bosch-edc15c6.json`, was an
  unsourced `0x01`): own-unit identify (`1A 86`) + own-dump analysis show a
  five-baud wake at `0x12` (key bytes `EF 8F`) and the W4 window; the ECU
  accepts both request length forms, and identify is keyless (validated on
  hardware with this driver). Documented in docs/DRIVERS.md §3l.
- **OpenPort 2.0 K-line defaults to host checksums** (`checksum=host`,
  `ISO9141_NO_CHECKSUM`): on a real cable the echo showed the appended sum on
  the wire, while cable-checksum mode (`checksum=cable`) is not yet confirmed
  there. In ISO 9141-2 OBD mode every responder's source address is logged
  (the first answer is used).
- **OpenPort 2.0 K-line request addressing and keyword decoding
  (offline-tested):** after the init the key bytes decide what the link
  speaks. KB2 `8F` is KWP2000: requests go to the `target` option, else the
  five-baud address after a five-baud init, else `--tx-id`, functional
  (`0xC0|len`) for the OBD address `33` and physical otherwise
  (`addressing=physical|functional|none` overrides), and KB1's header bits
  (length in format byte / length byte, with / without address) pick the
  header form or refuse one it rules out. Key bytes `08 08` / `94 94` mean
  the ECU woke as ISO 9141-2 OBD: only OBD read modes go out, with the
  `68 6A F1` header, KWP2000 (identify's `1A`) is refused unsent, and the
  ECU address from the first `48 6B` answer is reported. Other key bytes are
  refused unless a header is forced. New `session=<hex>` option sends
  startDiagnosticSession right after the init (programming sessions
  refused); `opentune obd` takes `--tx-id` and `--opt` for K-line. The
  forms are listed on the firmware line (docs/DRIVERS.md §3l).
- **CLI diagnostic logging** (off by default): `OPENTUNE_LOG` (or `RUST_LOG`)
  turns on stderr logging, e.g. `OPENTUNE_LOG=openport2=trace`. The OpenPort
  2.0 driver logs every command line it sends and every reply and record it
  receives at `trace`, for bringing up a new ECU or cable.
- **OpenPort 2.0 K-line (read-only, offline-tested):** `--driver openport2
  --bus kline` (or `iso9141`, or an ECU definition with a K-line protocol)
  opens the cable's ISO 14230 / ISO 9141 channel, wakes the ECU with the
  cable's fast or five-baud init (`init=fast|5baud|none`, key bytes
  reported), sets P1/P3/P4, W0–W5, TIdle, TiniL, TWUP and FIVE_BAUD_MOD on
  request (range-checked), and runs KWP2000 framing as a `DiagTransport`, so
  `identify` and the core KWP2000 client work over it as over `kkl`. A
  read-only allow-list refuses every non-read service before it is sent;
  writes are refused. Tested against a synthetic KWP2000 ECU in the offline
  fake cable; hardware validation pending (docs/DRIVERS.md §3l).
- **`opentune candump --driver openport2`:** receive-only raw-CAN capture
  (pass-all filter, 11- and 29-bit ids); the monitor has no transmit path and
  its session refuses every bus-writing command unsent.
- **Checksums: Subaru / Mitsubishi TCU balance-word sums** —
  `subaru-tcu-m32r` (Hitachi M32R), `subaru-tcu-sh7055` (Denso SH7055) and
  `subaru-tcu-mh8104` (Mitsubishi MH8104 CVT), reimplemented from FastECU
  (GPL-3.0). Synthetic-tested only: reported *consistent*, and an edited image
  is corrected only against your own validating stock dump.
- **Checksums: VAG Simos ECM3 calibration-monitor sum** (`ecm3`, alias
  `simos-ecm3`), reimplemented from VW_Flash (BSD-2-Clause) for extracted
  Simos 8/10/12/16/18 CAL blocks. Verify-first: reported *consistent*,
  correction only against a validating stock CAL block of the same software;
  full reads are refused.
- **Checksums: Mercedes EGS52 / EGS53 (NAG 722.6 TCU)** (`egs52`, `egs53`):
  per-module descriptor table (`(N << 16) | crc16`, N inclusive 24-bit
  ranges, `0xFFFFFFFF` terminator, descriptor carved out of its ranges) with
  a reflected CRC-16/ARC (poly `0x8005`) seeded `0x7878` (EGS52) or `0xFFFF`
  (EGS53). Clean-room, derived from and validated on the owner's own images
  (34/34 modules over 17 images). Only documented layouts are accepted, and
  only when every descriptor validates structurally; a module is reported
  *recognised* when at least one module in the image matches. Match-first:
  `correct` writes only the low 16 bits (never N) while one module still
  matches; otherwise correct against the untouched stock read.
- Checksum vectors: the public DQ250-MQB trailer vector (`"123456789"` +
  `D9 C6 0B 34`) and the Haldex Gen5 header-window exclusion, per published
  block offset.

### Changed
- **DSG identification reuses the shared VAG-9B parser.**
  `opentune-drivetrain::dsg::parse_vag_record` now decodes a full-length
  `0x9B` record through `opentune-core::protocol::vagident::parse_vag_9b`
  instead of re-slicing the bytes itself, so the field offsets live in one
  place. Behaviour is unchanged: the part number, software version and
  component text are identical, the DSG-specific `extra_hex` (the 10 opaque
  bytes the shared parser splits into marker/coding/workshop) is preserved,
  and a short record still keeps whatever leading fields it has.
- The workspace's declared minimum Rust version is now 1.82 (the pure-Rust
  bzip2 backend needs it); the repository builds with the stable toolchain.
- **One read-only allow-list for every read path.** The list of services a
  read-only path may send now lives in `opentune_core::protocol::readonly`;
  the desktop/native `ReadOnlyDiag` uses it directly and the OpenPort 2.0
  K-line guard derives its narrower K-line set from it (no upload, nothing in
  the KWP2000 manufacturer range, plus Start/StopCommunication). Tests pin
  both sets, so the safety rule cannot drift between them. No behaviour
  change.
- **`kkl` speaks KWP2000 by default.** Without `--opt layer=uds|kwp2000`
  the K-line driver now uses KWP2000 (as `openport2` on K-line does) unless an
  ECU definition with a K-line protocol names its own layer. Before,
  `opentune identify --driver kkl` inherited the CLI's generic UDS default and
  sent UDS requests down the K-line, which a KWP2000 ECU (EDC15, ME7, …) does
  not answer.
- **Checksums: an algorithm not yet validated on a real dump is never reported
  as "supported", and only writes against a proven stored value.** One rule
  for every algorithm, old and new:
  - `haldex` (Haldex Gen5), `dq250` (DQ250-MQB) and `zf8hp` (ZF 8HP CAL) now
    report *consistent* instead of *supported*, even when a stored value
    matches.
  - `haldex` corrects match-first, like `dq250`: standalone correction writes
    only when at least one located block's stored checksum already matches in
    that image. An image whose every block was edited (for example a single
    extracted block) is refused; correct it against your own untouched stock
    dump (correct with a reference), whose blocks must all validate.
  - `tcu-ccitt` no longer rewrites the last two bytes of any image, and
    `crc32-tail` no longer rewrites the last four: standalone correction
    refuses a mismatch, and correcting needs a same-length stock dump whose
    trailer validates. A genuine crc32-tail image that still matches keeps
    working; a normal ECU read is left untouched.
  - No user-selectable algorithm can now overwrite an image blindly: each is
    either validated on real dumps or gated as above. (Tests use a separate,
    test-only algorithm.)
  Each is promoted back once a real dump validates it.

### Fixed
- **Autoscan no longer hard-aborts on an absent module, and reads EDC16 KWP
  DTCs** (`opentune-diag::autoscan`, `opentune autoscan`), from the first on-car
  run (Golf, Bosch EDC16, 1.9 TDI; engine `03G906021PL` answered KWP2000 over VW
  TP2.0 at logical `0x01`). Two findings: (1) probing a module that isn't on the
  bus (the instrument cluster `0x17`, or the gearbox `0x02` on a manual car)
  made the *whole* scan abort with `open openport2: protocol error: ... TP2.0
  channel setup ... logical address 0x02 did not answer within 1000 ms`. A
  per-module transport/channel open failure is now contained at the per-module
  boundary (new `autoscan::scan_each` + `ModuleResult::unreachable`): the module
  is recorded **unreachable** (`present = false`, with the reason) and the scan
  **continues** to the other modules. (2) The engine's KWP DTC read
  (readDTCByStatus, `0x18`) got `negative response 0x12 to service 0x18`
  (subFunctionNotSupported). Autoscan now sends the documented VAG form
  `18 02 FF 00` (statusMask `0x02`, group `0xFF00`), and on NRC `0x12`/`0x11`/
  `0x31` falls back to the alternate all-codes form `18 00 FF 00`; if both are
  refused it reports *"DTC read unsupported in this format"* rather than
  erroring the module out (the module still appears, present, with its
  identity). The UDS DTC path is unchanged. New sim tests in
  `autoscan_sim.rs` + unit tests in `autoscan`.
- **Haldex Gen4 read now reuses one TP2.0 channel for the whole session**
  (`opentune-drivetrain::haldex::gen4`, `opentune haldex gen4`). On-car the read
  was flaky: group 1/126 read but identification, trouble codes and group 3/125
  failed with *"TP2.0 setup rejected by 0x0A on 0x20A: no free resources"*. A VW
  TP2.0 channel is torn down after any failed exchange, so a reader that just
  moved on made the next operation silently re-set-up a channel the one-channel
  Haldex refuses. The new `Gen4Reader` (mirroring the DSG `Dq250Reader`) opens
  one channel/session and, on a session-loss symptom (`is_session_loss`),
  restarts the session on the re-opened channel and retries once
  (`Gen4Report.reestablished`) instead of churning a channel per operation. The
  multi-frame identification reply also gets a longer timeout
  (`Gen4ReadOptions::id_timeout_ms`, default 5000 ms, CLI `--id-timeout-ms`): it
  timed out at 2000 ms on-car while group reads on the same channel answered.
  Addressing is documented and pinned — TP2.0 logical `0x0A` (the working value,
  unchanged) is a different layer from VCDS's "Address 22 — AWD" (KWP diagnostic
  `0x22`, `gen4::VAG_DIAGNOSTIC_ADDRESS`, never on the wire). New
  `tests/haldex_gen4_faults.rs`; see `docs/HALDEX.md`.
- **ecudef corrections from on-car findings.** `bosch-edc16u34` now declares its
  transport as **KWP2000 over VW TP2.0** (`protocol: vwtp20`, `diag_layer:
  kwp2000`) instead of ISO-TP over CAN, which the OpenPort audit and on-car work
  established is wrong for the EDC16U34; `tx_id`/`rx_id` now carry the TP2.0
  logical address (engine `0x01`) and the core default answer id (`0x300`), as
  the sibling TP2.0 definitions do. `bosch-edc17cp14` adds the Passat CC
  hardware part number `03L907309N` to its recognised part list (it was "no
  exact ecudefs match" on-car).
- **TP2.0 / KWP refusals now name the NRC, not just its hex.** The K-line
  startDiagnosticSession and StartCommunication refusals (`j2534-openport`)
  and the extended-diagnostic-session refusal (`opentune-hub`) route the
  negative-response code through `opentune-core::protocol::diag::nrc_name`, so
  a refusal reads `serviceNotSupported (NRC 0x11)` instead of a bare
  `NRC 0x11`. Message text only; behaviour is unchanged.
- **VAG measuring-block formula `0x21` now uses the ratio rule `100*b/a` %**
  (`opentune-core::protocol::vagmeas`). It previously used the product rule
  `0.01*a*b`, which is wrong for the general case. Both GPL sources use the
  ratio — `jazdw/vag-blocks` (GPL-3.0) and `domnulvlad/KLineKWP1281Lib`
  (GPL-3.0) — and a discriminating real capture confirms it: Blafusel, ECU
  `030-906-032E`, `a=133 b=133` reads **100%** (ratio), not 176.9% (product)
  (<https://www.blafusel.de/obd/obd2_kw1281.html>). A zero guard returns
  `100*b` when `a==0`. Where OpenHaldex-C6's Gen4 cells use `a=100` the ratio
  and the old product coincide (`100*b/100 == 0.01*100*b`), so the Haldex Gen4
  values are unchanged; no other formula byte is affected.

## [1.0.0-beta.1] - 2026-11-20

The first beta of the **native desktop app**: every panel of the desktop app
rebuilt as a native egui/wgpu application (`native/`), over the same Rust
core. It is a pre-release: the on-car paths are still unproven on a vehicle
(see the warning in the README), and GitHub pre-releases are not offered by the
in-app updater, so install it by hand.

### Added
- **Native desktop app** (Linux AppImage, Windows zip; macOS builds from
  source with `native/packaging/build-macos.sh`). One window, no web view:
  - Calibration: flash dump (hex, maps, checksums), Analyze bin, map editor,
    compare, project, vault, log viewer with a map-hits overlay, Drive view
    (live tiles and log replay).
  - Vehicle (Bench section of alpha/bench builds until vehicle-tested):
    OBD dashboard, OBD inspection, live log, auto-scan, coding, adaptation,
    actuator tests, service functions, Haldex AWD (OpenHaldex, Gen4 read, CAN
    log decode), CAN capture (candump / CSV / ASC), aftermarket ECUs
    (TunerStudio INI / `.msq`; writing a tune stays in `opentune ts write`)
    and the read-only **Check my car** wizard.
  - Reference: ECU database, interface drivers with a probe, controller
    definitions with link checks and CAN-log decode, utilities (VIN, part
    number, DTC lookup, generic seed/key transforms), SA2 script viewer, and
    the in-app guide.
  - Every change to a module goes through a typed confirmation, a backup that
    must succeed first, and either a guarded write or an action that always
    restores the previous state; reads stay on an allow-list of read-only
    services.
  - Try every live panel offline with the built-in **virtual car**: pick
    "Virtual car (simulator)" as the cable and press **Connect**.
- **Desktop: "What's new" after an update.** The first start after an update
  shows that version's highlights once, from the changelog built into the app
  (nothing is fetched); a fresh install shows nothing. Updates from 0.7.x are
  recognised by the app's own saved UI state.
- Control-unit database: boot points accept `action: "connect"` (attach a
  BDM / JTAG probe to a header or pads), allowed only with `entry: bdm-jtag`
  and never as a pin `strap`.
- Control-unit database: `access.boot.possible` and `access.bench.possible`
  accept `"unknown"` (no public source documents a route) next to `true` /
  `false` (a source says there is none); plain booleans are still accepted.
  The five profiles that said `false` for "not documented" (EDC16U34,
  EDC17CP14, PCR2.1, DQ250 02E, Haldex Gen4) now say `"unknown"`, and the ECU
  database panel shows "unknown (not documented)".
- **Diagnostics log** (desktop, local only, on by default): crashes (Rust
  panics, with location; backtrace with `RUST_BACKTRACE`), uncaught errors in
  the app window, every command that fails (name + error text, never its
  arguments), the Debug session log and the startup steps go to
  `<app data dir>/logs/opentune.log` as JSON lines, 1 MiB per file with five
  rotated files. Each start writes a session header (version, channel, OS,
  WebKit version, DMA-BUF render decision). SecurityAccess seeds/keys are
  masked and hex payloads over 64 bytes cut before anything is written; file
  contents are never recorded; window reports are rate-limited. Debug panel
  card **Diagnostics log**: tail with a level filter, Open folder, Copy last
  200 lines, Clear. Nothing is sent anywhere. Docs:
  [DIAGNOSTICS.md](docs/DIAGNOSTICS.md).
- **Diagnostics upload** (desktop, capability only: the public app ships no
  endpoint and no token and sends nothing). A target comes from a plugin
  build's `DesktopConfig.diagnostics` or from `OPENTUNE_DIAG_ENDPOINT` /
  `OPENTUNE_DIAG_TOKEN` (manual mode only); `OPENTUNE_DIAG=off` turns every
  upload off. **Manual**: needs the per-user setting "Allow sending
  diagnostics" (off by default) and a click on Send after a preview of the
  exact redacted payload; after a crash the next start only offers to send.
  **Automatic** (plugin builds only): crash report on the next start,
  coalesced error reports, optional periodic session summary; one-time notice
  with Turn off, sidebar indicator "Diagnostics: auto → host", a global off
  switch, at most 1 upload per 10 min and 20 a day, a 2 MiB offline queue
  retried at the next slot. Payloads hold only diagnostics-log records, a
  session summary and the note (never images, datalogs, definitions, CAN
  captures or opened files), are redacted as a whole and capped at 2 MiB.
  HTTPS only (reqwest/rustls already used by the updater), Bearer token, 30 s
  timeout, no redirects; the token never appears in logs, previews, history
  or errors. Diagnostics card in About & updates and the Debug panel with the
  upload history (exact payload per upload). Docs:
  [DIAGNOSTICS.md](docs/DIAGNOSTICS.md#uploading-diagnostics).
- **`opentune_core::redact`**: replaces VINs (also inside hex dumps), part
  numbers (VAG, Bosch, Siemens, Mercedes), labelled serials, e-mail, paths,
  user / host names, IP and MAC addresses and SecurityAccess seeds/keys with
  markers (`<VIN>`, `<PART>`, `<PATH>/basename`, …).
- **ECU database access profiles**: each control unit can say how it is
  reached — OBD, bench, boot mode (entry, strap points, whether the case must
  be opened, reset timing) and the security access a read or write needs —
  each part with its own confidence and cited public sources. `read_methods.obd`
  gains `read`, boot pins can carry a `strap`, units a `flash_note`. The
  validator checks the profile against `read_methods`, requires sources,
  boot points and an "OpenTune ships no OEM key" statement; there is no field
  for key material. `opentune db validate --require-access` (CI) fails on any
  new unit without a profile (`database/units/.access-pending` lists the older
  units, and only shrinks). Filled: Bosch EDC15C6 (worked example), EDC15
  (VAG), EDC16U34, EDC16C3x, EDC17CP14, ME7.5, ME7.5.10, Siemens MS41/MS42/MS43,
  PCR2.1, Mercedes EGS52, DQ250 02E, DQ250 MQB, DQ200, DQ381, DL382, ZF 8HP Gen1 and Haldex
  Gen4/Gen5, each from public sources with stated licences; where nobody
  documents a route the profile says "unknown". The ECU database panel shows an
  **Access** card. Docs: [UNIT-ACCESS-PROFILE.md](docs/UNIT-ACCESS-PROFILE.md).
- **Bench wiring diagrams**, drawn from the ECU database: every unit with a
  pinout gets an inline diagram (pins wired to +12 V permanent / ignition,
  ground, K-line, CAN) in the ECU database panel, and guide pages can embed one
  with a ```` ```pinout <unit-id> ```` block. Disputed pins are dashed and marked
  "confirm by continuity"; pins where two sources agree are marked. Design in
  [UNIT-ACCESS-PROFILE.md](docs/UNIT-ACCESS-PROFILE.md).
- Guide: **EDC15C6 on the bench** (Mercedes CDI): wiring diagram and steps,
  with both disputed pins (ground S1-5/S1-6, second terminal 15 S1-7/S1-8)
  called out.
- **BMW PSdZData SWE flash containers (read-only)**: `container unpack` decodes a
  BTLD / SWFL / SWFK / IBAD `.bin` + `.xml` pair (the sibling is found by name, or
  `--pair`): the `FLASH-SEGMENT` table, stored, UCL NRV2B and gzip segments, and
  the Ident / SignatureTable / Checksum metadata. Signature and CRC16 are reported
  **unverified**; CAFD `.caf`, undocumented compression states and ambiguous
  segment lengths are refused, not guessed. New `container identify` and
  `container unpack --flat` (flat image for any container format). Built from
  public sources only ([BMW-CONTAINERS.md](docs/BMW-CONTAINERS.md)); tested on
  synthetic fixtures only, not yet on a real BMW file.
- Clean-room UCL NRV2B decompressor (`opentune_container::nrv2b`), checked
  against the public `uclcli` test vector.
- Evidence level **`example`** (below `implemented`) for placeholder definitions:
  never used to identify a real unit, labelled "Example — placeholder data".
- Load/validate tests for the three imported BMW MS4x definitions (`bmw-ms4x-ms41`,
  `-ms42`, `-ms43`): id, family, size, map count, GPL-3.0-only provenance and
  `implemented` evidence.
- **First community definition pack, `community-drivetrain`**: three drivetrain
  controller definitions not in `ctrldefs/`, transcribed from opendbc (MIT) DBCs
  and firmware-query fingerprints: Hyundai / Kia TCU (`TCU11`-`TCU13`, UDS
  `0x7E1`), Hyundai / Kia 4WD coupling (`_4WD11`-`_4WD13` plus ABS wheel speeds)
  and the Subaru Global-platform transmission (`Transmission`, `CVT`, wheel
  speeds, UDS `0x7E1`). **synthetic-tested** only: every frame is decoded from
  synthetic payloads built from the DBC layouts; the UDS channels are untested
  and nothing has been checked against a real car or capture.
- **[PACK-AUTHORING.md](docs/PACK-AUTHORING.md)**, a step-by-step "write and
  submit a pack" guide worked through on that pack (scope, sources, scaffold,
  DBC transcription, validate, privacy scan, synthetic tests, evidence, pull
  request), linked from CONTRIBUTING.md; the PR template's pack checklist now
  asks for the controller validator and a synthetic test.
- **Brand module coding** ([CODING.md](docs/CODING.md)): pack `vag-mib2-coding`,
  the long coding of the VAG MIB2 High infotainment unit (module 5F, DID
  `0x0600`, 118 parameters), converted from the MIT-licensed mib2-toolbox;
  Ford As-Built format support in `opentune-coding` (line checksum, `.ab` XML
  reader, block = DID `0xDE00 + n - 1`) with `opentune coding asbuilt` (check
  checksums, export a module as a mock coding store); and an importer for a
  user-supplied CCF/CCC parameter descriptor (`opentune coding import-ccf`).
  No Ford labels ship: no openly licensed Ford label source was found.
  Synthetic-tested only (udssim, vcar and mock-store round trips with invented
  coding bytes); never run against a real module.
- **RomRaider logger definitions import / export**: `import-romraider-logger
  <logger.xml> [--protocol SSM|OBD] [--ecu <ROM id>] -o <logdef.json>` turns a
  RomRaider `logger.xml` into an OpenTune JSON logger definition with a
  per-parameter report (linear / expression / calculated / switch / text /
  refused); anything that cannot be logged correctly is disabled with the reason
  (unsupported expression, input not imported — e.g. a per-ECU parameter without
  `--ecu` —, missing unit conversion, cycle, address out of range). DS2 and
  Consult protocols are refused. `export-romraider-logger` writes the
  representable subset back (round-trip tested). Independent implementation of
  the published format; no RomRaider definition files are committed (they carry
  no licence) — validated at development time against four public files and on
  demand with `OPENTUNE_ROMRAIDER_LOGGER`. Synthetic-tested only.
- **Expression conversions and calculated live-log channels**: conversions that
  are not affine (`14.7/(1+x)`) are evaluated per sample by a safe expression
  evaluator (`opentune_logdef::expr`, no `eval`); RomRaider `<depends>`
  parameters (`(P12*60)/P8`, `[P7:psi]-[P24:psi]`, EcuFlash `GetLogParam`) are
  computed each round from the other channels, which are logged automatically
  (polling, `--fast` and SSM). New `ConversionFit::Expression`.
- `LogDef::validate` (duplicate ids, protocol/addressing mismatches, bits outside
  the read, unresolved or cyclic references); `packs validate` now runs it on
  pack loggers. `opentune log --def` reads JSON logger definitions as well as XML.
- **Seed/key definitions loader (UnlockECU format), off by default**: new crate
  `opentune-seedkey-loader` reads the *user's own* UnlockECU-format definitions
  file and answers `--seedkey unlockecu:<EcuName or alias>` through the existing
  `SeedKey` hook, choosing the definition by the requested access level. Loads
  only when both a file and a provider are configured (CLI global flags
  `--seedkey-defs` + `--seedkey-provider`, `CliConfig::seedkey_loader`, or
  `DesktopConfig::seedkey_loader` on alpha / bench channels only). Providers:
  the user's **external provider program** (absolute path, no shell, one JSON
  request on stdin / one JSON response on stdout, 5 s timeout, 64 KiB output
  cap) or `builtin:sa2` (`VolkswagenSA2` entries on the SA2 VM over their own
  `InstructionTape`). Strict validation (file size, lengths, level range,
  parameter types; bad entries rejected and reported), and a hard
  **immobiliser / anti-theft refuse-list** (EZS, ESL, ELV, WFS, immo/immobili*,
  keyless/KESSY, entriegeln, unlock, Wegfahrsperre, theft) applied even to
  user-supplied files. Keys and parameter values are never printed. New
  `opentune seedkey defs <FILE>` checks a file without running anything.
  OpenTune ships **no** provider and **no** definition
  ([SEEDKEY-LOADER.md](docs/SEEDKEY-LOADER.md)); synthetic-tested only (a
  synthetic provider program and the UDS simulator's SecurityAccess).
- **Offline fake OpenPort 2.0** (`opentune_driver_openport2::fake`): a scripted
  cable speaking the documented `at…` protocol with a simulated CAN bus and an
  ISO-TP ECU behind it (the `opentune-udssim` server in the tests), with fault
  injection (`are` replies, silence, stale replies, frames ahead of the ack, no
  bus ACK, background traffic, garbage, loopback echoes) and split/merged read
  chunking. `opentune info` / `identify` / `read --driver openport2` now run end
  to end against it over a pty. Offline only.

- Desktop **Render check** (Debug panel): the WebKit/GTK environment the app
  sees (a fixed whitelist: `WEBKIT_DISABLE_COMPOSITING_MODE`,
  `WEBKIT_DISABLE_DMABUF_RENDERER`, `GDK_BACKEND`, `XDG_SESSION_TYPE`,
  Wayland/X11 display and AppImage presence, `/dev/dri` render nodes), the
  WebGL renderer, and scroll frame timing per panel (fps, p50/p95 frame time,
  long frames) measured while you scroll for ~5 s. Results go to the session
  log; `OPENTUNE_PERF=1` logs the environment at startup and measures every
  panel's first scroll (also on stderr). New commands `render_env` and
  `render_note`.
- Desktop: a one-time, dismissible warning when `WEBKIT_DISABLE_COMPOSITING_MODE`
  is set (everything is CPU-painted, scrolling will be slow).

### Changed
- Internal: the live-log request building (logger definition, SSM or UDS
  addressing with the engine assumed when no ids are given, fast / SSM poll
  options, idle stop, reconnect policy) moved from the desktop's `log_start`
  into `opentune_hub::livelog::live_request`, so the native app starts the
  same sessions. No behaviour change.
- Internal: the desktop's live-log session engine (the `0x2C` fast / SSM
  live session held on the adapter hub, link-loss detection and reconnect,
  the stateless poll and the logger-definition loader) moved from
  `feat_logging.rs` into `opentune_hub::livelog`, so a second front end can
  share it. No behaviour change; the `log_*` commands are thin glue over it.
- Internal: the desktop's local diagnostics log (records, write-time masking
  of SecurityAccess seeds/keys and long hex payloads, size caps and rotation,
  the process-wide log, the chained panic hook, rate-limited frontend reports
  and read-back) moved into the new workspace crate `opentune-diaglog`, so a
  second front end can share it. No behaviour change; the desktop keeps its
  `init` and `diag_log*` commands and re-exports the rest under the same
  `opentune_desktop::diaglog` paths.
- Internal: more pure desktop helpers moved into the workspace crates, so the
  native app can call them. No behaviour change; the desktop's Tauri
  commands call the moved code and the moved unit tests went with it.
  - The Controllers panel's catalog (built-in definitions plus definition
    packs), link-validation context, list / detail rows and the CAN-log
    decode → `opentune_hub::controllers` (not `opentune-ctrldef`:
    `opentune-packs` depends on it).
  - The Log viewer's map overlay (axis breakpoints, unit checks, the binned
    payload) → `opentune_hub::logoverlay` (it reads axes and cells with the
    hub's map codecs).
  - The Haldex panel's chart series, their decimation, the decoded-log
    payload and the Live-log CSV export → `opentune_haldex::series`.
  - The aftermarket-ECU panel's value formatting, per-constant diffs, UI
    value parsing and INI / constant / axis / `.msq` report JSON →
    `opentune_tsini::present`.
- Internal: the desktop's adapter/session layer (adapter hub, sessions,
  module addressing, driver registry and probe, seed/key lookup, build
  channel, SA2 script decoding, map cell codecs, vault listing) moved into
  the new workspace crate `opentune-hub`, so a second front end can share it.
  No behaviour change; the desktop re-exports it under the same public paths.
- Internal: the desktop's long-running adapter operations moved into
  `opentune-hub` as `opentune_hub::ops`: the CAN capture job with its
  counters and stop handling (`ops::candump`), and the actuator-test gates,
  live run, exchange log, STOP and automatic return of control
  (`ops::actuator`), so a second front end runs the same code. The desktop
  keeps only the Tauri commands; its session log plugs in through a small
  `ExchangeLog` trait. No behaviour change.
- Internal: more desktop helpers moved into shared crates, no behaviour
  change: the stock/tuned diff clustering, 16-bit shape guess and map cell
  deltas into `opentune_mapfind::diff` (the CLI's `findmaps` / `compare` and
  the desktop now share one copy), the Find maps / Compare payloads into
  `opentune_hub::compare`, the seed/key calculator's generic transforms into
  `opentune_hub::seedkeys::generic`, and the "What's new" changelog parsing,
  semver order and seen-version check into `opentune_hub::whatsnew`.
- CI and `scripts/check.sh` build, lint and test with `--locked` (the
  workspace, `desktop/src-tauri` and the release builds), so a stale
  `Cargo.lock` fails the run instead of being silently updated.
- **Breaking for embedders: `DesktopConfig` gained a `diagnostics` field**
  (the diagnostics upload target). A plugin that builds `DesktopConfig` with a
  struct literal adds `diagnostics: None` (or its own `DiagUpload`); one that
  uses `..DesktopConfig::default()` needs no change.
- Desktop (Linux): **GPU rendering on by default; DMA-BUF disabled only on
  detected known-bad setups.** OpenTune no longer sets
  `WEBKIT_DISABLE_DMABUF_RENDERER=1` unconditionally: it does so only when
  there is no usable render node, with the NVIDIA proprietary driver, on a
  virtual GPU, with forced software GL, on remote X, or when the last start
  never drew a frame (self-heal: fallback, one retry after 2 clean starts,
  then off for good). Overrides: `OPENTUNE_KEEP_WEBKIT_ENV=1`, a user-set
  `WEBKIT_DISABLE_DMABUF_RENDERER`, and the new `OPENTUNE_DMABUF=auto|on|off`.
  The startup trace, `render_env` and the Render check show the decision and
  the rule. See docs/TROUBLESHOOTING-STARTUP.md.
- Desktop repaint costs: Drive view tiles and the map heat grids use
  `contain: content` (a tile's update repaints only that tile); paused Drive
  view tiles are dimmed with opacity and muted colours instead of a
  `grayscale` filter; the Dashboard gauge arc no longer animates its path on
  every sample.
- **Breaking: ECU definition id renamed** `siemens-pcr21-03l907425c` → `siemens-pcr21-vag16tdi-ident`, so
  the id no longer carries a hardware part number. Identification is unchanged (the
  part number stays a match key); anything referencing the old id (scripts, packs,
  saved sessions) must use the new one. Its `vehicle-tested` evidence now states
  that it covers only the live identity read.
- Evidence levels corrected after review: `bosch-edc16-toyota` is now `example`
  (placeholder addresses and maps); the Haldex Gen4 ECU definition is
  `synthetic-tested` (its decode is checked against a public CAN capture, not a
  flash image).
- **KWP2000 basic settings try without a login first** (engine, `adaptation
  kwp-basic`, desktop KWP card). Many VAG modules allow basic settings without a
  login (as the public kw1281test tool does), so the seed/key handler is no longer
  required up front. It is used only if the module refuses the start with NRC
  0x33 (securityAccessDenied). Without a handler, that refusal reports "this module
  needs a login for basic settings" and starts nothing. NRC 0x22 is not treated as
  a login request. The confirmation gate and Bench tier are unchanged, and
  adaptation test / save still need a login. **Untested on a real car.**
- **Host API: `CliConfig` and `DesktopConfig` gained a `seedkey_loader` field**
  (default `None`). Embedders that build either with a full struct literal
  must add `seedkey_loader: None` (or use `..Default::default()`).

### Fixed
- **Backup vault: two backups in the same second no longer overwrite each other.**
  Backup files were named by ECU, address and Unix second, so a second backup
  of the same ECU within one second replaced the first (e.g. the original dump
  before a quick re-save). A new backup now gets a `_2`, `_3`, … suffix and is
  created exclusively, so no backup is ever replaced.
- ECU identification no longer lets a generic prefix claim an ECU. Every
  Bosch software number starts with `1037`, and `bosch-edc16u34`, `bosch-me7`
  and the EDC16 example carried a bare `1037` software key, so an EDC15C6
  with an unlisted software number, any ME7 and most other Bosch dumps were
  identified as EDC16U34 (and map write-back with checksum fix took that
  definition's checksum). The keys are removed (definitions, the Android
  copies and the demo sample keep their part numbers). The matcher now picks
  the definition whose longest identify key hits instead of the first one in
  file order, ignores keys shorter than 6 characters, and `ecudefs validate`
  rejects such keys as an error (`identify.key_short`, was a warning below
  3). Synthetic tests cover the EDC15C6 case in both load orders and check
  that every shipped key still resolves to its own definition. Pack authors:
  a community definition pack whose identify key is shorter than 6
  characters is now refused when the pack loads (`identify.key_short`); use
  the full part or software number, or a family prefix of at least 6
  characters (e.g. `03G906`).
- ECU identification: the four reference Mercedes EDC15C6 calibrations
  (SW 1037351686 / 351637 / 351736 / 351737) now match the `bosch-edc15c6`
  definition instead of `bosch-edc16u34`, whose broad `1037` software key
  matches any Bosch number. Scanning every owner fixture before and after
  shows no other match changed.
- EDC15C6: `checksum verify` reports a real EDC15C6 (or VAG TDI v4.1v2) image
  as a recognised family instead of "mathematical match only"; the
  `bosch-edc15c6` definition now names the `edc15c6` checksum (map write-back
  can fix it directly) and the 1 MiB flash size the bootstrap read and the
  checksum use.
- Desktop "What's new": versions compare with semver pre-release precedence,
  so an update from a pre-release to its final release (e.g. `1.0.0-rc.1` to
  `1.0.0`) shows the popup instead of being taken for a downgrade.
- Desktop: the sidebar adapter row no longer runs about 20 px past the pane;
  the port field and the HS/MS picker now shrink to fit.
- Desktop: the sidebar's adapter **driver** and **CAN bus** pickers no longer
  open their menu past the screen edge in fullscreen (WebKitGTK placed the
  native `<select>` popup itself). They are now an in-page listbox
  (`listbox.js`) that opens down when it fits, otherwise up, stays inside the
  window and scrolls inside when long; full keyboard support (arrows,
  Home/End, Page Up/Down, type-ahead, Enter/Space, Esc) and combobox/listbox
  ARIA roles. The hidden `<select>` keeps the value, so nothing else changed.
- **`openport2` (Tactrix OpenPort 2.0) driver audited against the public
  protocol notes and rewritten at the wire level** (bisak/openport-j2534,
  Mackanized/op2j2534, roffe/libj2534_openport2; facts only). The old code could
  not have worked on a cable: lines ended in a bare CR (ignored by the device),
  `ato`/`atc`/`att`/`atf` were malformed (spaced protocol digit, missing `ato`
  field, a non-existent channel handle, inline ASCII transmit/filter payloads),
  received-frame lengths were misread by 9 bytes, transmit indications were
  delivered as ECU data, frames arriving before an ack were dropped, replies
  were not matched by sequence number and `atr` was parsed wrongly. Now: CRLF,
  documented command shapes with binary payloads in one write, sequence-matched
  replies with stale-reply dropping, queued interleaved frames, indications
  dropped, J2534 error names, a resync preamble, a CAN bit-rate allow-list and
  a configurable transmit budget (`tx_timeout_ms`). `programming_voltage` is no
  longer advertised (nothing implements it). Every deviation and its source is
  listed in [DRIVERS.md §3l](docs/DRIVERS.md#3l-openport2-tactrix-openport-20-hardware-validation-pending),
  with a hardware-validation checklist. **Hardware validation pending**: tested
  against the offline fake only.
- `j2534` driver: the ISO 15765 flow-control filter now sets
  `ISO15765_FRAME_PAD`, so the interface pads its flow-control frames; the
  Windows FFI no longer reports a real `PassThruReadMsgs` error (e.g. device
  unplugged) as a timeout. Hardware-unproven.
- The placeholder `bosch-edc16-toyota` definition could identify a real Bosch
  EDC16U34: its keys (`0281011…`, software `1037…`) overlap and it sorted first.
  Example definitions are now skipped by identification.
- Logger definitions: a real RomRaider `logger.xml` (with its `<!DOCTYPE>`
  header) failed to parse; an `x` inside a function name or parameter id was
  upper-cased by the equation normalizer; a bit on an OBD PID / UDS DID was
  silently dropped (now left unaddressed with a warning); an OBD `<address
  length>` is now the value width, so one byte of a two-value PID is no longer
  read as both; `<ecuparam>` addresses now honour `bit` and one-address-per-byte
  fragments; DS2 / Consult parameters are no longer read as plain memory.

## [0.7.0] - 2026-11-19

### Added
- **Guide: dumping a Mercedes 722.6 TCU (EGS51/52/53)** — how to tell the three
  generations apart and read your own unit (bench only); states plainly that OpenTune
  has no EGS flash checksum yet.
- **"Check my car" guided wizard** (desktop, Bench): a read-only walk through
  identify → scan → fault codes → live data, tested end to end on the virtual
  car and an OBD simulator.
- **Logging triggers**: start, stop and mark conditions for datalogging
  (`log --trigger`, `--split`, also on `obd read --out`), a `triggers/` pack kind
  and a generic-OBD2 wide-open-throttle pull trigger set.
- **Desktop Live log**: reconnect through the adapter hub with link-lost markers,
  Subaru SSM transports (K-line / CAN) and an offline SSM simulator; a negative
  response now counts as a live link in polling and on the Dashboard.
- Offline EGS52 coding CRC verification and opt-in recomputation. CRC-16/ARC
  is implemented and remains unconfirmed on a real EGS.
- EGS52 C167 flash read preset for the 512 KiB emulator window at `0x80000`.
  Plans name missing board registers. Reads require all values. Simulator coverage only.
- Standalone multithreaded checksum search and stock/modified diff tool under
  `tools/checksum-search/`, with generated synthetic test cases.

### Changed
- **Desktop: the sidebar and the content pane scroll separately.** The window is
  a fixed-height shell; scrolling a long panel no longer moves the sidebar and
  vice versa, and each panel keeps its own scroll position. Sidebar groups
  (Calibration, Vehicle, Reference, Help, Bench) collapse from their header
  button; the choice is remembered, and the open panel's entry stays visible.

### Fixed
- **Desktop: smooth scrolling in WebKitGTK.** Long panels (Maps, Log viewer,
  Inspection, Haldex, Controllers, ECU database) scrolled at 30–48 fps because
  every card's blurred shadow was repainted per frame; they now hold 60 fps.
  On alpha/bench builds the whole page scrolled as one (the sidebar stretched
  the layout to ~1800 px). The panel fade is opacity-only, the dashboard
  paints only while visible, and the dashboard no longer touches the GPS
  card's tiles.

## [0.6.0] - 2026-11-19

### Added
- **Read-only DSG diagnostics** (`opentune dsg identify|dtcs|groups`) for the VAG
  DQ250 02E over KWP2000 / VW TP2.0: identification, trouble codes and measuring
  groups. Group meanings are not assigned yet (raw, marked unconfirmed) until a
  real capture backs them. Never run against a real gearbox yet.
- **VAG KWP2000 adaptation** in the adaptation engine, over TP2.0 and K-line:
  measuring blocks, basic settings, adaptation read / test / save with read-back
  (`opentune adaptation kwp-read|kwp-basic|kwp-test|kwp-save`, desktop KWP card).
  Writes need a session, a caller-supplied login and an explicit confirmation;
  OpenTune ships no VAG login algorithm.
- **Actuator tests** (UDS `0x2F`): timed output tests with tester-present,
  automatic return of control to the ECU (also on stop, error, panel close or
  disconnect), desktop **Actuator tests** panel (Bench) and
  `opentune adaptation actuator list|run` (plan only unless `--ack`).
- **Controller definitions** (`opentune-ctrldef`, `ctrldefs/`): one data-defined
  format for gearbox and AWD units (DQ250 02E/MQB, DQ381, Haldex Gen4/Gen5,
  OpenHaldex, ZF 8HP, Mercedes 722.6 EGS51 CAN decode), `opentune controller
  list|show|validate|match|decode`, a `controllers/` definition-pack kind and a
  desktop **Controllers** panel with offline CAN-log decode (candump, CSV, Vector
  ASC).
- **SA2 seed/key scripts**: the interpreter now runs the real VAG SA2 instruction
  set (differential-tested against a public reference implementation), lists the
  scripts inside your own FRF/ODX/SGO files, `opentune seedkey sa2`, and a desktop
  **SA2 script** panel (disassembly, key preview). No scripts are bundled.
- **DoIP** (ISO 13400) as an interface: `--driver doip` with vehicle discovery
  (UDP identification by VIN/EID, announcements, entity status, power mode),
  routing activation, every engine over Ethernet, and a desktop **Discover**
  button (Bench). Tested against a loopback simulator only.
- **GPS logging**: an NMEA 0183 source (`opentune-gps`, RMC/GGA/VTG) for the
  datalogger (`log --gps <port|file>`) and the desktop Live log / Dashboard,
  with position, true ground speed and the speedometer error.
- **Resilient logging over any transport**: the log/OBD pipeline handles a quiet
  gateway bus and an adapter that drops and reopens mid-log (`--reconnect`,
  `--duration`).
- **Drive view**: an at-a-glance gauge view with peak hold, sparklines and offline
  replay of logs.
- **Subaru SSM2** transport, simulator and logging.
- **New interface drivers** (all unverified on hardware): EFI EFP02C USB-CAN
  (1 Mbit/s, 11-bit, writes disabled), the open ESP32 ISO-TP BLE bridge firmware
  (`isotp-ble`; Bluetooth backend behind an optional feature), DoIP, and the
  ESP32-S3 OpenTune interface now registered in the CLI and (Bench) desktop.
- **C167/ST10 bootstrap-loader client** for EDC15 boards (`opentune bsl
  presets|plan|read`): dry-run plan, read behind `--i-understand`, simulator with
  fault injection. You supply the loader files.
- **Contribution workflow**: `CONTRIBUTING.md`, issue and pull-request templates,
  source / licence / evidence metadata on every ECU definition and pack, a
  privacy scanner (`opentune privacy-scan`), `opentune packs validate` and a CI
  data gate.
- Desktop: a shared definition-pack picker in the engine panels; preview test data
  for every panel.
- An identification-only definition for a VW 1.6 TDI CR engine ECU (likely
  Continental Simos PCR2.1; no maps or checksum).

### Changed
- **VW TP2.0 hardened**: retransmit after a lost acknowledgement, receive-side
  recovery, automatic re-open after a channel break (the module's KWP session
  must then be restarted), bounded waits; a seeded fuzzer runs in every test run.
  It found and fixed two real bugs (sequence numbering after a lost first frame,
  a request executed twice with block size 0).
- KWP2000: full negative-response name table and echo checks on session,
  identification and security replies.
- "Response pending" (`0x78`) is accepted only when it echoes the request's
  service, in all drivers and in the ELM327 reply parser.
- DoIP requests honour the caller's timeout instead of waiting up to 60 s for a
  silent ECU.
- CLI log files gain a `ts` column, so they open in the desktop Log viewer.
- The ELM327 driver's first real-car read (identity over UDS) passed; its clone
  quirks (a receive filter that only `ATZ`/`ATAR`/`ATD` clear) are documented and
  pinned by a test.

### Fixed
- Block reads no longer return short images or shift later addresses when a
  module answers with fewer bytes than asked (slcan, ESP32, K-line bridge, KKL,
  ELM327 K-line drivers).
- A DSG measuring-group answer with no whole value is reported as an error
  instead of an empty group.

## [0.5.0] - 2026-11-18

First signed public release: desktop app (Linux AppImage/.deb, Windows installers)
with signed auto-update, and the `opentune` CLI for Linux, Windows and macOS. See
the [README](README.md) for the feature set at that point.

[Unreleased]: https://github.com/ebjerk01/opentune/compare/v1.0.0-beta.1...HEAD
[1.0.0-beta.1]: https://github.com/ebjerk01/opentune/compare/v0.7.0...v1.0.0-beta.1
[0.7.0]: https://github.com/ebjerk01/opentune/compare/v0.6.0...v0.7.0
[0.6.0]: https://github.com/ebjerk01/opentune/compare/v0.5.0...v0.6.0
[0.5.0]: https://github.com/ebjerk01/opentune/releases/tag/v0.5.0
