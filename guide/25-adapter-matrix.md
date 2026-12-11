# Adapter Matrix

Which cable speaks which protocol, which operating system has a driver for it,
and how to install that driver. Pick an adapter by the bus you need to reach:
`ISO-TP` for modern UDS cars, `VW TP2.0` for PQ-era VAG (DSG / Haldex / older
engines), `K-line` for pre-2006 cars, `DoIP` for the newest cars.

Legend: **●** full · **◐** partial / caveat · **·** not supported.

## Protocols by adapter

| Adapter (`--driver`) | ISO-TP | TP2.0 | KWP2000 | K-line | OBD-II | DoIP | Flash |
| --- | :-: | :-: | :-: | :-: | :-: | :-: | :-: |
| OpenPort 2.0 (`openport2`) | ● | ● | ● | ● | ● | · | loader/bench |
| SocketCAN (`socketcan`) | ● | ● | ◐ | · | ◐ | · | CAN |
| CANable / slcan (`slcan`) | ● | ● | ◐ | · | ◐ | · | CAN |
| candleLight (`gsusb`) | ● | ● | ◐ | · | ◐ | · | CAN |
| J2534 PassThru (`j2534`) | ● | · | ◐ | ◐ | ● | ◐ | CAN |
| ELM327 USB (`elm327obd`/`elm327`) | ◐ | · | ◐ | ◐ | ● | · | no |
| ELM327 WiFi/BT (`elm327net`) | ◐ | · | · | · | ● | · | no |
| KKL 409.1 (`kkl`) | · | · | ● | ● | ◐ | · | K-line |
| Arduino K-line (`kline-bridge`) | · | · | ● | ● | ◐ | · | K-line |
| EFP02C (`efp02c`) | ◐ | ◐ | · | · | · | · | CAN |
| ISO-TP BLE (`isotp-ble`) | ◐ | · | · | · | · | · | in principle |
| DoIP (`doip`) | · | · | · | · | · | ● | UDS |

`openport2` is validated on a car (ISO-TP + TP2.0); the CAN drivers are
sim-tested; `kline-bridge`, `efp02c` and `isotp-ble` are unverified (code only).

## Operating-system drivers

| Adapter | Linux | Windows | macOS |
| --- | --- | --- | --- |
| `openport2` | `ttyACM` (in-kernel CDC) | COM port (inbox CDC) | `cu.usbmodem` |
| `socketcan` | kernel SocketCAN | — | — |
| `slcan` | CDC serial | COM port | `cu.usbmodem` |
| `gsusb` | `gs_usb` (in-kernel) | WinUSB via Zadig | — |
| `j2534` | — | vendor PassThru DLL | — |
| `elm327obd`/`elm327` | `ch341` / `ftdi_sio` | CH340 / FTDI VCP | FTDI inbox, CH340 driver |
| `elm327net` | TCP / RFCOMM | TCP / RFCOMM | TCP / RFCOMM |
| `kkl` | `ftdi_sio` / `ch341` | FTDI / CH340 VCP | FTDI inbox, CH340 driver |
| `kline-bridge` | board VCP (in-kernel) | board VCP | board VCP |
| `efp02c` | USB-serial VCP | USB-serial VCP | USB-serial VCP |
| `isotp-ble` | BlueZ (`btleplug`) | WinRT (`btleplug`) | CoreBluetooth (`btleplug`) |
| `doip` | Ethernet (no driver) | Ethernet (no driver) | Ethernet (no driver) |

## Installing drivers

**Serial adapters (OpenPort clone, CANable/slcan, ELM327, KKL)** present as a
COM port (Windows) or `ttyACM`/`ttyUSB` (Linux/macOS). On Linux the CDC and
FTDI/CH340 drivers are in-kernel — nothing to install; just join `dialout`:

```sh
sudo usermod -aG dialout $USER   # Linux serial access (log out/in after)
```

On **Windows**, a genuine FTDI or an inbox-CDC device needs no install; a CH340
or an FTDI that Windows does not recognise needs its **VCP driver**. Prefer a
genuine FTDI — counterfeit-FTDI cables have been bricked by vendor driver
updates.

**SocketCAN** (`socketcan`) is Linux-only — bring the interface up:

```sh
sudo ip link set can0 up type can bitrate 500000
```

**candleLight** (`gsusb`) binds the in-kernel `gs_usb` driver on Linux with no
setup. On **Windows** bind the generic **WinUSB** driver to it with
[Zadig](https://zadig.akeo.ie): select the device, choose WinUSB, Install.

**J2534 PassThru** (`j2534`) is **Windows-only** — install the VCI's own
PassThru driver package (Mongoose, VNCI, SVCI, Scanmatik, generic VCI);
OpenTune loads the registered DLL. CAN-FD / DoIP only on newer VCIs.

**ISO-TP BLE bridge** (`isotp-ble`) needs the driver crate's `btleplug` build
feature; it then reaches the ESP32 over BLE (BlueZ / WinRT / CoreBluetooth). It
speaks ISO-TP on four fixed id pairs only — no TP2.0, K-line or raw CAN.

**DoIP** (`doip`) needs no device driver — just an Ethernet / activation-line
connection to the vehicle's DoIP entity.

## See also

- The **Drivers** page (`opentune drivers`) lists what this build registers and
  its declared capabilities, with a Probe that handshakes one cable.
- `docs/DRIVERS.md` and `docs/CHEAP-INTERFACES.md` carry the per-driver detail,
  clone pitfalls and a recommended cheap kit.
