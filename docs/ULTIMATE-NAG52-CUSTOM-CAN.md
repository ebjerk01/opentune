# Ultimate-NAG52 custom CAN (monitor profile)

The open-source [Ultimate-NAG52](https://github.com/rnd-ash/ultimate-nag52-fw)
TCU can drive a Mercedes 722.6 in a car that has no Mercedes CAN: with
`egs_can_type = 5` it runs its **custom CAN layer** (`CustomCan`), a small set
of frames that an engine-side emitter (for example an ESP32 reading the
engine's rpm, pedal and temperatures) feeds to it, and two frames it
broadcasts back. OpenTune decodes that layer **read-only**: from a log, or
live from a CAN adapter.

Definition:
[`ctrldefs/ultimate-nag52-custom-can.json`](../ctrldefs/ultimate-nag52-custom-can.json)
(format: [CONTROLLER-DEFS.md](CONTROLLER-DEFS.md)), frame set `customcan`,
matched by the codes `Ultimate-NAG52` / `UN52`. The stock-TCU decode of the
same gearbox is a separate definition, [`mercedes-egs5x-7226`](MERCEDES-722.6.md);
the TCU's configuration record is the [`ultimate-nag52` coding pack](../packs/ultimate-nag52/).

**Status:** synthetic-tested. The test vectors were produced by compiling the
firmware's own generated headers and serialising them with its `to_bytes`
(see [Tests](#tests)); nothing has been checked against a capture from a
real TCU yet. OpenTune never transmits on this bus.

## Use

```sh
# Decode a capture (can-utils candump, OpenTune CSV, SavvyCAN CSV or Vector ASC)
opentune controller decode UN52 bench.log [--frames] [--json]

# Watch live from a SocketCAN interface (listen-only where the adapter allows),
# print the latest values every second, and keep a raw log at the same time
sudo ip link set can0 type can bitrate 500000 listen-only on
sudo ip link set can0 up
opentune controller watch UN52 --driver socketcan --port can0 --out run1.log

# Every decoded frame as it arrives instead of snapshots; stop after 60 s
opentune controller watch UN52 --driver socketcan --port can0 --frames --duration 60

# Capture now, decode later
opentune candump --driver socketcan --port can0 --out run2.log
opentune controller decode UN52 run2.log
```

`watch` works with every driver that has a raw CAN monitor (`socketcan`,
`gsusb`, `slcan`, `elm327obd`, `efp02c`, receive-only `openport2`; `mock` for
a synthetic bus). It uses the frame set's 500 kbit/s unless `--bitrate` says
otherwise. Without `--out` it asks the adapter for the six ids only; with
`--out` it records every frame. Ctrl-C (or `--duration`) ends it and prints
the same per-frame summary as `decode` (`--json` for a machine-readable one).
In the desktop app the **Controllers** panel decodes a saved log with the
same definition.

## Frames

500 kbit/s, 11-bit ids, 8-byte frames; the TCU sends `0x400` then `0x410`
every 20 ms. The firmware treats every frame as a **big-endian u64** (receive:
`data[i] << 8*(7-i)`; transmit: `to_bytes`, `dst[7-i] = raw & 0xFF`) and its
packed bit-field structs put their first field at bit 0 of that u64, so all
signals are Motorola (DBC `@0`). Byte numbers below are payload bytes; bit 7
is the most significant bit of a byte.

### Consumed by the TCU

| Id | Frame | Signal | Bytes / bits | Scaling | Not available |
|---|---|---|---|---|---|
| `0x100` | `ENGINE_100` | `T_COOLANT` coolant temperature | byte 0 | raw - 40 degC | `0xFF` |
| | | `T_OIL` engine oil temperature | byte 1 | raw - 40 degC | `0xFF` |
| | | `RPM` engine speed | bytes 2-3 | rpm | `0xFFFF` |
| | | `PEDAL` accelerator | byte 4 | raw x 0.4 % (0-250) | `0xFF` |
| | | `KD` kickdown | byte 5 bit 7 | flag (ignored by the TCU, see below) | |
| `0x120` | `ENGINE_102` | `MAX_TORQUE` | bytes 0-1 | raw / 4 - 500 Nm | `0xFFFF` |
| | | `MIN_TORQUE` | bytes 2-3 | raw / 4 - 500 Nm | `0xFFFF` |
| | | `DRIVER_TORQUE` driver demand | bytes 4-5 | raw / 4 - 500 Nm | `0xFFFF` |
| | | `STATIC_TORQUE` current torque | bytes 6-7 | raw / 4 - 500 Nm | `0xFFFF` |
| `0x300` | `WHEELS_300` | `RPM_2X_FR` / `RPM_2X_RL` / `RPM_2X_RR` | bytes 0-1 / 2-3 / 4-5 | raw / 2 rpm | `0xFFFF` |
| `0x230` | `EWM_230` | `WHC` selector, `SPERR`, `KD`, `FPT`, `W_S` | byte 0 bits 3-0, 4, 5, 6, 7 | enum / flags | `WHC` 15 |

### Sent by the TCU

| Id | Frame | Signal | Bytes / bits | Scaling |
|---|---|---|---|---|
| `0x400` | `UN52_400` | `A_GEAR` actual gear | byte 0 | P 0, N 1, R1 2, R2 3, D1-D5 4-8 (D6-D9 9-12), P_FREE 13 (loss of drive), SNV 255 |
| | | `PROFILE` | byte 1 | S C W A M R U = 0-6, SNV 255 |
| | | `INPUT_RPM` / `OUTPUT_RPM` | bytes 2-3 / 4-5 | rpm |
| | | `T_OEL` ATF temperature | byte 6 | raw - 50 degC |
| | | `G_SHIFT` garage shift, `GB_OK` gearbox OK | byte 7 bit 7, bit 6 | flags |
| `0x410` | `UN52_410` | `TRQ_REQ_CTRL` request type | byte 0 bits 7-6 (CTRL0, CTRL1) | none 0, fast_as_possible 1, normal_speed 2, back_to_demand 3 |
| | | `TRQ_REQ_BOUND` | byte 0 bits 5-4 (MIN, MAX) | none 0, more_than 1, less_than 2, exact 3 |
| | | `TRQ_REQ_TOGGLE` watchdog | byte 0 bit 3 | flips every frame |
| | | `TRQ_REQ_TRQ` requested torque | bytes 6-7 | raw / 4 - 500 Nm; raw 0 (no request) shown as n/a |

The definition's live channels name the values worth watching first: actual
gear, ATF temperature, gearbox OK, garage shift, torque-request type and
amount, engine speed, pedal, coolant temperature, static and driver torque.

## What the firmware really puts on the wire

The layouts come from the **generated headers the firmware is compiled from**
(`lib/customcan_ecus/src/*.h`), not from the `can_data.txt` they were
generated from: that text file gives overlapping offsets for `0x300` and
`0x400`, and the generator then emitted structs wider than 64 bits. At
firmware commit `02562b9` this means:

- **`0x400` has no target gear.** `T_GEAR` lands at bits 64-71 of a 72-bit
  struct; only the first 64 bits are sent. Watch `A_GEAR` change instead.
- **`0x300` has no front-left wheel.** `RPM_2X_FL` lands at bits 64-79, so the
  TCU reads it as 0; bytes 6-7 of the frame are unused.
- **Always 0 in `0x400`:** `INPUT_RPM`, `OUTPUT_RPM` (the custom layer's
  `set_input_shaft_speed` is empty and nothing sets the output speed) and
  `PROFILE` (`set_drive_profile` is empty, so it reads `S` whatever profile is
  active).
- **Ignored by the TCU:** the kickdown bit of `0x100` (`get_kickdown` returns
  false) and the whole `0x230` selector frame (imported, but no custom-mode
  getter reads it; a TRRS or other shifter is what the TCU uses).
- `0x410` is a request only. An engine ECU that does not listen to it (an
  OM611 EDC15, say) ignores it: shifts still happen, without the torque
  dip.

The Rust port ([ultimate-nag52-fw-rs](https://github.com/rnd-ash/ultimate-nag52-fw-rs))
has its own `can_data/custom_can.txt` with some `0x300` / `0x400` fields
elsewhere; this profile follows the ESP32 C++ firmware. If a TCU on a newer
firmware disagrees with a decode, compare its headers with the table above.

## Tests

`crates/opentune-drivetrain/tests/ctrldef_ultimate_nag52_custom_can.rs`:

- **Golden vectors.** Payloads made by compiling the firmware's
  `ENGINE.h`, `WHEELS.h`, `EWM.h` and `UN52.h` with GCC on a little-endian
  host (the same packed bit-field layout as the ESP32), setting the fields,
  and serialising `raw` with the firmware's `to_bytes`. Fields that fall off
  the end were set too, and the vectors show them lost.
- **Struct builder.** An independent encoder that places each field at its
  bit offset in declaration order, checked against the golden vectors, then
  used to round-trip every signal at 0, 1, a bit pattern and its maximum with
  all neighbouring fields set to ones.
- **Torque request.** Every control type and bound that
  `set_torque_request` writes, with and without the toggle bit.
- **Session summary.** A synthetic 1-2 upshift with a torque request,
  through the same summariser as `decode` and `watch`.

The CLI tests (`crates/opentune-cli/tests/controller.rs`, and the scripted
monitor tests in `ctrldef_cmd.rs`) run `decode` on a candump log of those
vectors and `watch` on the mock bus and a scripted monitor.

## Safety

- Monitor only. OpenTune listens (listen-only where the adapter supports it)
  and never transmits on this bus.
- Never replay a capture onto a running car: `0x100` / `0x120` drive the
  TCU's shift and pressure logic, and `0x410` asks the engine for torque.
- Connect with the engine off. The TCU's settings, including
  `egs_can_type`, are changed with the Ultimate-NAG52 config app or the
  coding pack, not here.

## Sources and provenance

- [rnd-ash/ultimate-nag52-fw](https://github.com/rnd-ash/ultimate-nag52-fw)
  @ `02562b9` (GPL-3.0): frame ids and bit-field layouts
  (`lib/customcan_ecus/src/{ENGINE,WHEELS,EWM,UN52}.h`, `lib/egs52_ecus/src/EWM.h`),
  scaling and which fields the layer reads or fills
  (`src/canbus/can_custom.cpp`, `can_custom.h`, `can_defines.h`), the
  big-endian frame convention (`src/canbus/can_hal.cpp`, `can_hal.h`),
  `egs_can_type` 5 and the 20 ms / 500 kbit/s setup (`src/main.cpp`).
  Layouts are written down as data; no firmware code is copied.
- [rnd-ash/ultimate-nag52-fw-rs](https://github.com/rnd-ash/ultimate-nag52-fw-rs)
  @ `ec013e7` (GPL-3.0): comparison only.
