# Architecture

OpenTune is layered so that a new app or a new piece of hardware is an additive
change, never a rewrite. The rule is one-directional: **apps depend on the core,
the core defines one driver trait, and drivers implement that trait.** Nothing
above the core talks to hardware, and no driver can bypass the safety rules.

```
          ┌───────────────────────────────────────────────┐
  apps    │   CLI        Desktop (native egui)  Android     │
          │  opentune-cli   native/           android/      │
          └───────────────────────┬───────────────────────┘
                                  │  trait Interface (+ Registry)
          ┌───────────────────────┴───────────────────────┐
  core    │   opentune-core                                │
          │     Interface trait · Registry · types         │
          │     protocol: ISO-TP(-FD) · UDS · KWP2000 ·     │
          │       VW TP2.0 · CAN-FD · DoIP · seed/key       │
          │     diag (RawDiag/CoreDiag) · catalog · validate│
          │     ECU definitions (ecudef)                    │
          │                                                 │
          │   opentune-checksum   opentune-flashing         │
          │     ChecksumAlgo        safety orchestrator     │
          │   + format / engine crates (see table below)    │
          └───────────────────────┬───────────────────────┘
                                  │  implements Interface (and/or CanLink)
   ┌───────────────┬─────────────┼───────────────┬──────────────────┐
 mock/file     OpenPort 2.0    SocketCAN     ELM327 / K-line    J2534 · slcan ·
 (offline)     (CDC-ACM)       (Linux CAN)   + own firmware     gs_usb · …
```

## Layers

### Apps
Thin shells that wire drivers into a `Registry` and drive core operations.

- **`opentune-cli`** — the reference app. Offline-capable operations (identify,
  read, diff, checksum) plus a safety-gated `flash`. With the `mock` driver
  everything works against local files. A library (`opentune_cli`: clap tree,
  driver registry, `commands/<area>.rs` handlers) plus a thin `opentune`
  binary; other front ends embed it through `run_with(CliConfig)` to add
  subcommands, drivers, checksum and seed-key resolvers (see
  [`PLUGINS.md`](PLUGINS.md#cli-host-api)).
- **`native/`** — the desktop app: egui/eframe on wgpu, calling the core
  in-process (lives outside the workspace, builds on its own; a library,
  `opentune_native`, that plugin builds embed with `run(NativeConfig)`, see
  [`PLUGINS.md`](PLUGINS.md)). It replaced the Tauri app (`desktop/`, removed
  after v0.8.0).
  Its adapter/session layer lives in the workspace crate **`opentune-hub`**
  so any front end can use the same code: the app-wide adapter hub (one
  worker thread owning the opened driver, one operation at a time, a reused
  connection), module addressing (`Addr`, `ConnKey`, `resolve`, refusal of
  writes to an unknown target), the driver registry and adapter probe,
  plugin seed/key lookup with the built-in SA2 interpreter and the seed/key
  calculator's generic transforms (`seedkeys::generic`), the build
  channel, map cell codecs, vault listing, the Find maps / Compare payloads
  (`compare`, over `opentune_definitions::mapfind::diff`), the "What's new" changelog
  highlights, semver order and seen-version check (`whatsnew`) and the
  live-log session engine (`opentune_hub::livelog`: the `0x2C` fast / SSM
  live session held as one long hub operation, link-loss detection and
  opt-in reconnect, the stateless poll).
  The long-running adapter operations live there too (`opentune_hub::ops`):
  the CAN capture job (`ops::candump`) and the actuator-test gates, run,
  stop and return of control (`ops::actuator`), each on
  `AdapterHub::start_op`.
  Its local diagnostics log lives in the workspace crate
  **`opentune-diag`** (the `diaglog` module).
  It also holds panel logic that joins several crates:
  `opentune_hub::controllers` (the controller catalog over `ctrldefs/` and
  definition packs, link validation, CAN-log decode) and
  `opentune_hub::logoverlay` (a log's map overlay: axis breakpoints from the
  definition and image, unit checks, the binned payload over
  `opentune_telemetry::logview::overlay`).
- **`android/`** — a Kotlin/Compose app over the same core via UniFFI
  (`opentune-ffi`); the APK builds in CI and has been run on a real device
  (see [`android.md`](android.md)).

#### CLI commands

`opentune --help` is authoritative; `opentune <command> --help` gives the
options. A doc-drift test (`crates/opentune-cli/tests/doc_drift.rs`) fails when
a top-level command is added without a row here.

| Command | Purpose |
|---|---|
| `opentune drivers` | List the interface drivers this build knows about |
| `opentune info` | Open a driver and print ECU identity + battery voltage |
| `opentune read` | Read a memory region to a file; `--plan` prints the requests without sending them |
| `opentune diff` | Byte-diff two images and summarise changed regions |
| `opentune checksum` | Verify / correct checksums; `checksum algos` lists the algorithms |
| `opentune flash` | Write a region through the safety orchestrator (backup → write → verify) |
| `opentune dump` | Full read via a driver, archived to the backup vault with ECU id |
| `opentune findmaps` | Find candidate calibration maps in one image (scored, with evidence), or from the diff of two images |
| `opentune recipe` | Portable tune recipes: `create` from a stock/tuned pair, `apply` only to a matching image (checksum-fixed + attested), `show` |
| `opentune ecudefs` | List / validate ECU-definition files (`validate --require-provenance` is the CI gate; includes the privacy scan); `relocate` moves a definition's maps onto a sibling software's read by content signature |
| `opentune identify` | Read the connected ECU's identity and match it to a definition |
| `opentune db` | Control-unit reference database: list, show, validate |
| `opentune dtc` | Look up a diagnostic trouble code |
| `opentune vin` | Decode a VIN |
| `opentune decode-part` | Parse a VAG or Bosch ECU part number |
| `opentune compare` | Compare two calibrations map-by-map through an ECU definition |
| `opentune import-xdf` | Import a TunerPro XDF definition (per-object clean/warned/refused report, `-o` JSON, `--strict`) |
| `opentune import-ecuflash` | Import an EcuFlash / RomRaider XML ROM definition |
| `opentune import-romraider-logger` | Import a RomRaider logger definition (`logger.xml`) as an OpenTune JSON logger definition: one protocol (`--protocol`), one ECU's `<ecuparam>`s (`--ecu`), per-parameter linear/expression/calculated/switch/text/refused report (`--report`), `-o` ([`LIVE-LOGGING.md`](LIVE-LOGGING.md#romraider-logger-definitions)) |
| `opentune export-romraider-logger` | Export an OpenTune logger definition as a RomRaider `logger.xml` (representable subset; omissions listed) |
| `opentune import-fastecu` | Import a definition the way FastECU reads it (EcuFlash/RomRaider XML + FastECU extensions, or a WinOLS MapPack CSV; `--rom`, `--base-dir`, `-o`, `--strict`) |
| `opentune import-ols` | Import a WinOLS `.ols` project's map definitions |
| `opentune import-a2l` | Import an ASAM A2L description |
| `opentune a2l2xdf` | Convert an A2L straight into a TunerPro XDF |
| `opentune export-xdf` | Export an ECU definition's maps as a TunerPro XDF |
| `opentune export-a2l` | Export an ECU definition's maps as an ASAM A2L |
| `opentune packs` | Load definition packs and report their contents; `packs validate <dir>` is the contributor gate (manifest provenance, every file loads, privacy scan) |
| `opentune privacy-scan` | Scan data files for VIN-like identifiers, e-mail addresses and serial-number-like values (redacted output, `--allow` list, `--github` annotations) ([`CONTRIBUTING.md`](../CONTRIBUTING.md)) |
| `opentune vault` | List archived reads in a backup vault directory |
| `opentune scan` | Scan a directory of ECU dumps offline, emit identification JSON |
| `opentune container` | Decode a flash container (VAG FRF / ODX / ODX-F / SGO, Ford VBF, BMW PSdZData SWE `.bin`+`.xml`, [`BMW-CONTAINERS.md`](BMW-CONTAINERS.md)); lists the SA2 seed/key scripts it declares; `--flat` writes a flat image; `container identify` names a file's format |
| `opentune seedkey` | Run a user-supplied seed/key script offline: `seedkey sa2` computes a VAG SA2 key from a script (`--script` hex, `--script-file`, or `--container` your own FRF/ODX/SGO) and a seed, `--disasm` lists it, `--trace` steps it ([`SEEDKEY.md`](SEEDKEY.md#vag-sa2-scripts)); `seedkey defs <FILE>` checks your own UnlockECU-format definitions file (what loads, is refused, is rejected; never values) for use with the global `--seedkey-defs` / `--seedkey-provider` flags ([`SEEDKEY-LOADER.md`](SEEDKEY-LOADER.md)) |
| `opentune cbf` | Parse a Mercedes CBF diagnostic-description file |
| `opentune coding` | Module coding over UDS (read, decode, edit, write), offline EGS52 candidate coding CRC (`egs52-crc`), Ford As-Built checksum check / store export (`asbuilt`) and CCF/CCC descriptor import (`import-ccf`) ([`CODING.md`](CODING.md)) |
| `opentune adaptation` | Adaptation channels: UDS value / routine / actuator, timed actuator tests on declared channels (`actuator list`, `actuator run`: plan by default, `--ack` executes, control always returned), and VAG KWP2000 over TP2.0 or K-line (`kwp-read`, `kwp-basic`, `kwp-test`, `kwp-save`; [`ADAPTATION.md`](ADAPTATION.md)) |
| `opentune autoscan` | Scan every module in a vehicle map: presence, identity, DTCs (`--json` for the full result incl. codes/status/descriptions/identity DIDs; `--verbose` lists each code in text mode; codes the module lists without a fault, i.e. not tested yet or passed, are shown apart; `--port`/`--baud`/`--bus`/`--opt` set the adapter link) |
| `opentune uds` | Generic UDS services over the adapter: `read-did <DID>…` reads arbitrary ReadDataByIdentifier (0x22) DIDs and prints raw bytes + ASCII (`--tx-id`/`--rx-id` pick the module, `--json`); read-only |
| `opentune service` | Plan or run a service-function script |
| `opentune log` | Log live data from a RomRaider-style `logger.xml` or an OpenTune JSON logger definition to CSV (calculated `<depends>` channels computed each round) (`--fast`: UDS `0x2C` dynamic DIDs; `--gps <port\|file>`: GPS channels + `speed_error_kmh`, see [`LIVE-LOGGING.md`](LIVE-LOGGING.md#gps-channels); `--transport ssm\|ssm-can`: Subaru SSM2, [`LIVE-LOGGING.md`](LIVE-LOGGING.md#subaru-ssm2)) |
| `opentune gps` | GPS/GNSS receiver (NMEA 0183 over serial / USB CDC-ACM, e.g. u-blox): one CSV row per fix with NMEA line counters, replay a recorded NMEA file, `--list-ports` ([`LIVE-LOGGING.md`](LIVE-LOGGING.md#gps-channels)) |
| `opentune obd` | Generic OBD-II: mode-01 live data, readiness, freeze frame, mode-09 info (VIN/CALID/CVN), stored/pending/permanent DTCs |
| `opentune candump` | Capture a CAN bus to a candump / CSV / ASC log, listen-only where possible |
| `opentune recording` | Session recordings made with the global `--record FILE`: `info` lists what is in one, `sanitize` writes a copy without the VIN and known serial numbers; `--driver replay --port FILE` plays one back, read-only ([`SESSION-REPLAY.md`](SESSION-REPLAY.md)) |
| `opentune simulate` | Exchange raw requests with the offline UDS conformance server |
| `opentune haldex` | Haldex AWD: `decode` Haldex CAN frames in a log, read-only `gen4` controller read (KWP2000/TP2.0), OpenHaldex `status`, offline `payload` decode (BLE / ESP-NOW) and `mode list`/`set` (see [`HALDEX.md`](HALDEX.md)) |
| `opentune dsg` | VAG DQ250 02E DSG gearbox, read-only, KWP2000 over VW TP2.0 at `0x02`: `identify` (0x1A), `dtcs` (0x18), `groups <n...>` (0x21, numbered raw/formula-decoded cells, meanings only from the `vag-dq250-02e` controller definition); `--sim`, `--json` (see [`DSG.md`](DSG.md#read-only-diagnostics-opentune-dsg)) |
| `opentune doip` | DoIP (ISO 13400) over Ethernet: `discover` entities by vehicle identification request (all / `--eid` / `--vin`, broadcast, unicast or IPv6 multicast) or `--listen` for announcements, optionally `--activate` routing on each; `status` (entity status) and `power` (diagnostic power mode) over UDP; `--sim` for the simulated entity, `--json` |
| `opentune controller` | Drivetrain controller definitions (TCU, AWD; [`ctrldefs/`](../ctrldefs/)): `list`, `show`, `validate`, `match` a part number / gearbox code, `decode` a CAN log with a definition's frame sets, e.g. Mercedes 722.6 EGS51 (see [`CONTROLLER-DEFS.md`](CONTROLLER-DEFS.md)) |
| `opentune ts` | TunerStudio-compatible aftermarket ECUs (Speeduino, rusEFI, MegaSquirt): `ini info`/`tables`, `msq show`/`diff`, `read`, `write` (dry run unless `--confirm`; backup, verify, burn), `log`; `--port sim` for the simulated ECU ([`AFTERMARKET-ECUS.md`](AFTERMARKET-ECUS.md)) |
| `opentune bsl` | C167/ST10 bootstrap-mode memory read for EDC15 and EGS52 boards: `presets`, `plan` (dry run, every byte exchange), `read` (unverified on hardware, needs `--i-understand`; `--port sim` for the simulated C167) ([`C167-BSL.md`](C167-BSL.md)) |

### Core — `opentune-core`
The abstraction every app talks to and every driver implements.

- `interface` — the `Interface` trait: `open`/`close`, `read_ecu_id`,
  `read_memory`, `write_memory`, `battery_millivolts`, plus `info` and
  `capabilities`, and `diag()` — which hands out the driver's `DiagTransport`
  (default `None`) for the service engines. This is the whole surface an app
  uses.
- `diag` — `RawDiag` (one `request(&[u8]) -> Vec<u8>`) and `CoreDiag`, the
  adapter that wraps a driver's `DiagTransport` so the coding / adaptation /
  service / auto-scan / logging engines run over any driver; `OwnedDiag` /
  `InterfaceDiag` own the transport (or driver) instead of borrowing it.
- `resilient` — `run_resilient`: the live-log loop behind `log` and
  `obd read` that survives a dropped link (dead-round detection, reopen hook
  with backoff, give-up policy, marker events, injectable `Clock`). See
  [`LIVE-LOGGING.md`](LIVE-LOGGING.md#running-over-your-own-transport).
- `catalog` — the vehicle → ECU identification catalog behind `identify`.
- `validate` — machine review of ECU definitions (`ecudefs validate`).
- `provenance` — the `sources` / `license` / `evidence` block of contributed
  data (ECU definitions, pack manifests) and its checks.
- `privacy` — the heuristic personal-data scan behind `privacy-scan` and the
  validators (VIN-like ids, e-mail addresses, serial-number-like values).
- `redact` — replaces personal data in text that leaves the machine (VINs,
  part numbers, paths, user / host names, IP / MAC / e-mail addresses,
  seeds / keys) with markers; used by the diagnostics report upload
  ([`DIAGNOSTICS.md`](DIAGNOSTICS.md#redaction)).
- `registry` — `Registry`/`DriverEntry`: enumerate and construct drivers by id,
  so apps don't hard-code which drivers exist.
- `capabilities` — `Capabilities`: what a driver supports (CAN/CAN-FD, K-line,
  read/write memory, bench/boot, battery/programming voltage), so apps can grey
  out actions.
- `types` — shared values: `Protocol`, `DiagLayer`, `MemoryRegion`, `EcuId`,
  `ConnectConfig`, `Progress`/`Phase`.
- `error` — `Error`/`Result`, including structured `NegativeResponse` (NRC).
- `protocol` — the diagnostic stack reused by every CAN/K-line driver:
  - `isotp` — `CanLink` (raw-frame send/recv, provided by a driver) and `IsoTp`
    (ISO 15765-2 transport that implements `DiagTransport`).
  - `diag` — the `DiagTransport` request/response trait and NRC helpers.
  - `uds` — `UdsClient` (ISO 14229 services over a `DiagTransport`).
  - `kwp2000` — `Kwp2000Client`.
  - `vwtp20` — VW TP2.0 transport (KWP2000 over CAN on older VAG).
  - `vagmeas` — VAG measuring-block cells and the one shared formula table
    (used by `opentune-drivetrain`'s `haldex` and `dsg` modules).
  - `canfd` — CAN-FD frames + `IsoTpFd` (ISO-TP over CAN-FD).
  - `doip` — `DoIpTransport` (ISO 13400 diagnostics over IP).
  - `doip_discovery` — `DoIpUdpClient`: UDP vehicle identification (all / by
    EID / by VIN, de-duplicated), announcement listening, entity status and
    power mode, strict header checks; `connect_entity` turns a discovered
    entity into an activated `DoIpTransport`. The `doip` driver
    (`opentune-driver-doip`) wraps both behind `Interface`.
  - `seedkey` — the `SeedKey` plugin interface for security access.
  - `kline` — `KLineRaw`, the unframed K-line a driver can offer through
    `Interface::kline()` for self-framing protocols.
  - `ssm` — Subaru SSM2: packets, echo check, init/capability decoding,
    batched `A8` reads; `SsmKLine` over a `KLineRaw`, `SsmClient` (writes
    refused unless armed). `ssmsim` — a simulated SSM module.
  - `faultlink` — a simulated ISO-TP bus with fault injection (quiet bus,
    foreign ids, several functional responders, `0x78`, dropped / re-opened
    links) for testing anything over a `CanLink`; `tp20sim` is its TP2.0
    counterpart.
- `ecudef` — `EcuDef` and `load_dir`: data describing a known ECU (protocol,
  memory map, checksum id, seed/key id), loaded from JSON in
  [`ecudefs/`](../ecudefs/). See [`ECU-DEFS.md`](ECU-DEFS.md).

### Core helpers — `opentune-checksum`, `opentune-flashing`
Kept as separate crates so apps and drivers can pull in only what they need.

- **`opentune-checksum`** — the `ChecksumAlgo` trait (`verify`/`correct`) with a
  per-family lookup (`get`), a generic CRC32-tail example and the `edc15`,
  `edc16`, `edc17`, `pcr21`, `me7` and `tcu` (DQ250 / DQ381 / ZF 8HP / Haldex /
  CCITT trailer) modules. The id used here is what an ECU definition names in
  its `checksum` field (`opentune checksum algos` lists them). Parametrised
  CRC / word-sum layouts can also be loaded from JSON descriptor files at run
  time (`datadef`, `--algo file:PATH[#ID]`; see
  [CHECKSUM-DESCRIPTORS.md](CHECKSUM-DESCRIPTORS.md)).
- **`opentune-flashing`** — the write path, in two modules. The `flash` module
  is the flash orchestrator: `flash_calibration` enforces the safety sequence
  **voltage gate → verified backup → write → read-back verify**. These rules
  live here, not in drivers, so no driver can skip them.
  `opentune_flashing::flash::module` programs a control module over UDS from a
  decoded container (erase → 0x34/0x36/0x37 → checksum routine per block,
  resumable) under the same policy — see [FLASHING.md](FLASHING.md). The
  `ecuflash` module imports EcuFlash/RomRaider/FastECU XML ROM definitions
  (listed with the other importers below).

### Format and engine crates
Each is standalone (pure parsing / logic, tested offline) and pulled in by the
apps that need it.

| Crate | Role |
|---|---|
| `opentune-definitions` | OpenTune's definition importers + log/map tooling, in five modules. `a2l`: import ASAM MCD-2 MC (A2L) calibration descriptions (A2L export too). `xdf`: import TunerPro XDF; the shared linear-equation fitter (`xdf::math`, also reused by `opentune-flashing`'s `ecuflash` importer) and the per-object clean/warned/refused report (`xdf::report`). `ols`: read WinOLS `.ols` project containers (ROM image + map defs). `logdef`: RomRaider-style `logger.xml` parser + import/export, `LogDef::validate` and the live-logging loop (per-channel polling, UDS `0x2C` fast mode, Subaru SSM2 batched `A8` reads, datalogging triggers), plus optional GPS channels ([LIVE-LOGGING.md](LIVE-LOGGING.md)). `mapfind`: single-image map finder (scored candidate tables with evidence) and `diff` (stock/tuned clustering, 16-bit shape guess, per-map cell deltas) |
| `opentune-image` | Sparse addressed image model with Intel HEX / Motorola SREC I/O |
| `opentune-containers` | Automotive container formats in two modules. `container`: flash containers — VAG (FRF / ODX / ODX-F / SGO), Ford VBF and BMW PSdZData SWE (read-only, NRV2B). `cbf`: Mercedes CBF diagnostic-description parser |
| `opentune-diag` | OpenTune's diagnostics domain, in six modules. `diaglog`: front-end-neutral local diagnostics log (size-capped rotating JSON-lines records, write-time masking of SecurityAccess seeds/keys and long hex, a chained panic hook, rate-limited read-back; local only). `coding`: module coding engine (read / decode / edit / safe write-back; Ford As-Built `.ab` reader in `asbuilt`, CCF/CCC descriptor importer in `ccf`). `adaptation`: adaptation channels, basic-settings routines and actuator tests over UDS/KWP2000 (timed IO-control in `actuator`; `kwp` measuring blocks and gated writes; synthetic unit in `sim`). `scan`: offline ECU-file scanner (structural family + identity-string extraction + catalog/VIN matching). `autoscan`: full-vehicle module scan (presence, identity, stored DTCs). `servicefn`: declarative service-function scripts run by one safe executor ([`CODING.md`](CODING.md), [`ADAPTATION.md`](ADAPTATION.md)) |
| `opentune-telemetry` | Telemetry capture and log analysis in three modules. `candump`: full CAN dump over a driver's `CanMonitor` (candump / CSV / Vector ASC writers, live stats, capture loop). `logview`: log file reader (Live log + generic CSV), series decimation/stats, map-overlay binning. `gps`: optional GPS/GNSS source for live logging (own NMEA 0183 parser — `$--RMC`/`GGA`/`VTG`, any talker, checksum-verified, rejected lines counted; latest-fix tracker with staleness; background serial reader, u-blox style CDC-ACM, no gpsd; deterministic file replay); `opentune_definitions::logdef::gps` turns it into `gps_*` channels ([LIVE-LOGGING.md](LIVE-LOGGING.md#gps-channels)) |
| `opentune-recipe` | Portable tune recipes: anchored patches + source identity, strict/relocating apply |
| `opentune-data` | OpenTune's data layer, in two modules. `packs`: versioned definition packs (defs, labels, channels, scripts, …); discovery, loading and validation. `db`: the control-unit reference database (ECU / TCU / AWD units in [`database/`](../database/)) — load, search, validate |
| `opentune-security` | Seed/key security access in two modules. `sa2`: VAG SA2 seed→key script VM (real instruction set; the script is always the user's own), disassembler and assembler. `seedkey_loader`: off-by-default interop loader for the user's own UnlockECU-format seed/key definitions (`unlockecu:<name>` ids) — strict validation, immobiliser/anti-theft refuse-list, external provider program over JSON stdin/stdout or the built-in SA2 VM; ships no algorithm or data ([SEEDKEY-LOADER.md](SEEDKEY-LOADER.md)) |
| `opentune-vin`, `opentune-dtc`, `opentune-cvnref` | VIN / part-number decoding; DTC database + decoder; community CALID→known-stock CVN reference for the OBD mode-09 stock-vs-modified verdict |
| `opentune-udssim` | In-memory UDS ECU + DoIP entity (TCP data side and UDP discovery / status side, loopback socket servers) for conformance tests; optional flashable-ECU model with fault injection |
| `opentune-attest` | Flash checksum attestation bound to an image's bytes |
| `opentune-drivetrain` | Driveline units in three modules. `ctrldef`: data-defined drivetrain controller definitions ([`ctrldefs/`](../ctrldefs/), schema `docs/ctrldef.schema.json`) — identity, ecudef/unit links, diagnostic channels, DBC-style CAN frame sets, live channels, adaptations, tables with axes, gear ratios; loader, validation, CAN decoder + log summary ([`CONTROLLER-DEFS.md`](CONTROLLER-DEFS.md), [`MERCEDES-722.6.md`](MERCEDES-722.6.md)). `dsg`: VAG DQ250 02E read-only diagnostics engine — KWP2000 over a core TP2.0 channel to address `0x02` (identification, DTCs with KWP status-byte decode, measuring groups as unconfirmed numbered cells with the shared VAG formula table in `opentune_core::protocol::vagmeas`, meanings hooked from the controller definition's `live[]`; scripted DQ250 responder, [`DSG.md`](DSG.md)). `haldex`: Haldex AWD — read-only Gen4 KWP2000/TP2.0 engine, passive Haldex CAN decoder + candump/SavvyCAN log readers, OpenHaldex backend (modes, 0x6B0/0x6A0 frames, UDS DIDs, BLE status), chart series + decimation and Live-log CSV export of a decoded log (`series`), simulated units ([`HALDEX.md`](HALDEX.md)) |
| `opentune-aftermarket` | TunerStudio-compatible aftermarket ECUs, in two modules. `tsini`: INI ECU definitions (pages, constants, output channels, table/curve editors, menus, `#if` conditions) and `.msq` tunes; constant ↔ page-byte mapping, realtime channel decoding; a tune editor's presentation helpers (`present`: values as text, per-constant diffs, UI value parsing, JSON summaries). `tsproto`: the serial protocol from the INI's command strings (msEnvelope CRC32 or plain framing, chunked page read/write, burn, CRC32 check, realtime block), verified-write orchestration and a simulated ECU |
| `opentune-c167bsl` | C167/ST10 bootstrap-loader (BSL) client, read only: autobaud + ID byte, 32-byte loader, user-supplied monitor kernel, register setup with read-back, checksummed block reads; EDC15 and EGS52 presets as data, dry-run plan, simulated BSL responder ([`C167-BSL.md`](C167-BSL.md)) |
| `opentune-ffi` | UniFFI binding used by the Android app |
| `opentune-wizard` | The guided wizards' pure logic shared by the frontends: the offline guided tasks (`guided`: check a .bin before you flash, compare stock vs tuned, import a definition; findings, verdicts, step bar) and, behind the default `car` feature, "Check my car" (`car`: read-only step machine, voltage bands, scan summary, explanations, live rating, report renderers). The native app uses both; the Android binding builds it without `car` until AND-02 ([`ANDROID-WIZARDS.md`](ANDROID-WIZARDS.md)) |

### Drivers — `crates/drivers/*`
Each implements `Interface`. CAN drivers typically implement the lighter
`CanLink` trait and let the core's `IsoTp` + `UdsClient` do the protocol work.

| Crate | Driver id | Hardware |
|---|---|---|
| `opentune-driver-mock` | `mock` | none — local `.bin` files |
| `opentune-driver-openport2` | `openport2` | Tactrix OpenPort 2.0 (CDC-ACM) |
| `opentune-driver-socketcan` | `socketcan` | any Linux CAN interface |
| `opentune-driver-elm327` | `elm327` | ELM327 / OpenTune's own K-line firmware |
| `opentune-driver-kkl` | `kkl` | KKL 409.1 raw K-line cable (FTDI/CH340) |
| `opentune-driver-kline-bridge` | `kline-bridge` | Arduino K-line bridge (OpenTune firmware) |
| `opentune-driver-slcan` | `slcan` | slcan USB-CAN (CANable/CANtact) |
| `opentune-driver-j2534` | `j2534` | generic J2534 PassThru (Windows) |
| `opentune-driver-gsusb` | `gsusb` | gs_usb / candleLight USB-CAN |
| `opentune-driver-elm327net` | `elm327net` | ELM327 over WiFi / Bluetooth |
| `opentune-driver-elm327-obd` | `elm327obd` | ELM327 serial, OBD/UDS diagnostics (exposes `diag()`) |
| `opentune-driver-efp02c` | `efp02c` | EFI Technology EFP02C USB-CAN, via `nusb` (unverified: 1 Mbit/s, 11-bit, no writes) |
| `opentune-driver-vcar` | `vcar` | none — a simulated six-module vehicle ([`VIRTUAL-CAR.md`](VIRTUAL-CAR.md)) |
| `opentune-driver-replay` | `replay` | none — plays back a recorded session, read-only; also holds the recorder that goes around every other driver, the file format and the sanitizer ([`SESSION-REPLAY.md`](SESSION-REPLAY.md)) |
| `opentune-driver-isotp-ble` | `isotp-ble` | ESP32 running the open-source esp32-isotp-ble-bridge firmware, over USB serial or BLE (optional `btleplug` feature); unverified ([`ISOTP-BLE-BRIDGE.md`](ISOTP-BLE-BRIDGE.md)) |
| `opentune-driver-esp32` | `esp32-opentune` | OpenTune's own ESP32-S3 interface (`hardware/firmware/esp32-s3`): CAN/ISO-TP + K-line over a framed USB-CDC protocol (exposes `diag()`); unverified — the firmware is compile-only, never flashed ([`hardware.md`](hardware.md#host-driver)) |
| `opentune-driver-doip` | `doip` | none — an Ethernet port to the vehicle's DoIP (ISO 13400) entity: UDS over TCP after routing activation, optional UDP discovery (exposes `diag()`; loopback-tested only, [`DRIVERS.md`](DRIVERS.md#3i-doip-uds-over-ethernet-iso-13400)) |

These sixteen are registered in the CLI's `Registry` (`opentune drivers`); the
desktop app's list (`opentune-hub`) offers `isotp-ble`, `doip` and
`esp32-opentune` in alpha builds only (Bench tier).

Writing a new one is covered in [`DRIVERS.md`](DRIVERS.md).

## Data flow of a flash

1. The app picks a driver from the `Registry` and `open`s it with a
   `ConnectConfig` derived from the chosen `EcuDef`.
2. `read_ecu_id` confirms identity; the app loads the matching `EcuDef`.
3. **Before flashing**, the image is prepared and its checksums corrected as a
   separate, deliberate step: `opentune-checksum` (`opentune checksum fix`)
   rewrites the family checksum fields from the image's own bytes, using the
   algorithm named in the `EcuDef`. The owner's stock read can only verify an
   image (`--reference` is verify-only: it never writes, because nothing proves
   the reference is the same ECU and software). Then
   `opentune-attest` re-verifies the corrected bytes and produces a
   `ChecksumAttestation` bound to their SHA-256.
4. For a calibration change, the app calls
   `opentune_flashing::flash::flash_calibration_checked` with the target
   `MemoryRegion`, the prepared bytes, a `FlashTarget` (identity, writable
   regions, attestation) and a `FlashSafetyPolicy` (the legacy
   `flash_calibration` path is kept for the offline mock pipeline).
5. The orchestrator checks the payload length, that the region is writable and
   that the attestation is satisfied and bound to these exact bytes, reads the
   ECU identity and battery voltage (gates), takes a verified backup via
   `read_memory`, writes via `write_memory`, then reads back and compares. It
   **writes the supplied bytes unchanged**: it never recomputes or corrects a
   checksum itself, so an uncorrected image is refused (unsatisfied
   attestation) under the production policy, never silently fixed.

Every long operation reports `Progress { phase, done, total }` so any app can
show a meaningful progress bar without knowing driver internals.
