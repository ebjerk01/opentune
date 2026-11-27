# Guided wizards on Android (design note)

Roadmap APP-09 asks for "wizard on Android". This note records where the
wizards live, how they are shared, and what the Android app runs. Steps 1–3
below are implemented: the shared crate, the FFI call and the Android
"Check a .bin before you flash" screen. Step 4 (Check my car) waits on AND-02.

## Where the wizards live

| Wizard | Native (egui, `native/`) | Android (`android/`) |
|---|---|---|
| Check my car (car, read-only, Bench) | `views/wizard.rs` over `opentune_wizard::car` | — (AND-02) |
| Check a .bin before you flash (offline) | `views/guided.rs` over `opentune_wizard::guided` | `WizardScreen.kt` (Check tab) via FFI `precheck` |
| Compare stock vs tuned (offline) | `views/guided.rs` | — |
| Import a definition (offline) | `views/guided.rs` | — |

The native app is the only desktop frontend (the Tauri app was removed after
v0.8.0).

The wizard logic is shared through the workspace crate
`crates/opentune-wizard` (pure: no UI, no adapter, no file I/O). The native app
renders the crate's models; the Android app reaches the offline part through
the UniFFI binding `crates/opentune-ffi` (`precheck(path, ecudefs_dir,
label)`), next to its other offline calls (`open_image`, `identify`,
`checksum_verify` / `checksum_fix`, `find_maps`, `list_ecudefs`, `list_maps`,
`decode_map`, the file-target mock `flash`). The binding builds
`opentune-wizard` without its `car` feature, so the Check-my-car code is not
even compiled into the Android library.

## Why "Check my car" cannot run on Android yet

"Check my car" needs a diagnostic link to a car. The Android app has no
transport: USB-OTG and BLE adapters are roadmap AND-02, blocked on hardware.
The FFI has no adapter, session or OBD calls. Exposing the wizard before that
would show steps that can only fail, so it is not done.

## Steps

Steps 1–3 are done: the crate, the FFI `precheck` call (records
`PrecheckReport`, `WizardFinding`, `FindingLevel`, `PrecheckChecksum`) and the
Compose screen (Check tab, with a JVM unit test of its step bar). The facts on
Android come from `opentune_diag::scan` + the core checksum set (no plugin
resolvers, no catalog), so a family / definition / algorithm is picked the way
the native Analyze bin picks it. Compare and Import are not on Android yet.

1. **The pure wizard logic in a workspace crate** (`crates/opentune-wizard`):
   `car` is the Check-my-car step machine, error wording, voltage bands, scan
   summary, explanations, live-snapshot rating and report renderers (feature
   `car`, deps `opentune-diag`, `-dtc`, `-vin`); `guided` is the offline
   findings, which take small facts structs (`PrecheckFacts`, `CompareFacts`,
   `ImportFacts`) that each frontend fills from its own engines. No change in
   native behaviour; the model tests moved with the code.
2. **Exposed through `opentune-ffi`**: `precheck(path, ecudefs_dir, label) ->
   PrecheckReport`, offline, built from what the FFI already does (identify,
   checksum verify). It ships before AND-02.
3. **Compose screen**: `WizardScreen` renders a step bar, a step's findings
   (level pill, title, text) and Next / Back, driven by the FFI result, for
   "Check a .bin before you flash".
4. **Check my car on Android after AND-02**: once a USB-OTG / BLE transport
   implements `Interface` and the FFI gains a read-only session (the native
   app's `READ_SERVICES` allow-list, no `mutate`, no `actuate`, no code
   clearing), expose the wizard's steps as FFI calls (`wizard_connect`,
   `wizard_identify`, `wizard_scan`, `wizard_live`), each one short read job,
   with the same report renderer. It stays Bench / alpha until it is
   vehicle-tested.

## Safety rules that carry over

- The wizards are read-only. No wizard on any frontend may gain a write path;
  a write stays in the panels that confirm and back up first (`confirm_ecu` +
  `backup` + `mutate` on native, `opentune-flashing` inside the core on
  Android).
- No test-only constructors for `Ack` or `BackupReceipt` downstream of the core,
  including in an FFI test.
- Findings say what the data shows and never name a cause or claim a file is
  right for a car.

## What is left

- Step 4 (Check my car on Android) after AND-02.
- Compare stock vs tuned and Import a definition on Android: the wording is
  already in `opentune_wizard::guided` (`CompareFacts`, `ImportFacts`); the
  FFI needs a compare-facts call (from `opentune_definitions::mapfind` / the
  hub compare) and a definition import.
