# Build queue (queue/adapter-matrix)

LOCAL branch, NOT built / not pushed. Owner wants a batch build with their
further changes. Build = compile on gaming, fix, full gate, then PR.

## Implemented here (pending the batch build)

- Adapter-matrix **guide page** (`desktop/src-tauri/guide/25-adapter-matrix.md`).
- In-app **driver-install sections** (`native/src/views/drivers.rs`:
  `os_install()` + a collapsible "Driver install" per card).
- **Fix — car-selector layout**: the capability card is capped in a 240px scroll
  area so a long capability list no longer pushes the search box + vehicle list
  off the window bottom (it became a thin sliver when an ECU was selected).
- **Fix — vcar connect**: vcar reads the Port field as a profile, so a stale
  hardware port (e.g. COM3 from the OpenPort) was loaded as a profile and
  failed (`vcar profile: EOF`). Drop a device-looking Port for vcar → demo car.

## Queued for implementation (then built in a batch)

- **Auto-detect + one-click driver install** pane: enumerate serial / USB / CAN,
  ID by VID:PID, recommend the driver; Linux one-click run (ip link / dialout /
  modprobe); Windows/mac detect the chipset then launch the right installer /
  Zadig (UAC-gated). (~1 week; matrix data + Linux commands already in hand.)
- **One-click dump UI**: read N times, verify the reads agree, progress +
  "completed"; wraps the existing `dump` command. Only helps where a read path
  exists (EDC15 BSL / loader-supported ECUs), not EDC16/17 over OBD.
- **autoscan over VW TP2.0 / KWP2000**: scan DSG / Haldex / PQ-era modules, not
  just the UDS engine (shared ModuleAddr/Protocol model + a KWP DTC shape).
- **Haldex Gen4 identification record**: the Gen4 did not answer `0x1A 0x9B` on
  a car; find the identification request it does answer (needs a car trace).
- **DQ250 02E measuring-group labels**: grow the labelled set from public VAG
  measuring-block documentation (own-car raw sweeps validate the values).
- **EDC16 / EDC17 full flash read via boot/bench** (BDM on MPC55x / TriCore
  boot): the only path to a full image (OBD 0x35 upload is refused). Needs
  bench hardware. The big one.

## On-car tests to queue (need the Passat/Golf + the owner present)

- **EDC16/17 map-tune READ**: `opentune read` (ReadMemoryByAddress `0x23`) at a
  known calibration address — does the ECU answer `0x23` (vs NRC
  securityAccessDenied / serviceNotSupported)? Settles "can we read map-tune
  now?". EDC16 is the likelier yes; EDC17 may need security access.
- **DSG + Haldex over openport2 TP2.0 re-test** after the #14 Haldex channel
  fix is released (groups/DTCs should read clean; identify pending its record).
