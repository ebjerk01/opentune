# Guided wizards on Android (design note)

Roadmap APP-09 asks for "wizard on Android". This note records where the
wizards live today, why the Android app cannot run them yet, and the clean way
to get there. Nothing in it is implemented on Android yet.

## Where the wizards live

| Wizard | Desktop (Tauri, `desktop/`) | Native (egui, `native/`) | Android (`android/`) |
|---|---|---|---|
| Check my car (car, read-only, Bench) | `feat_wizard.js` + `wizard-core.js` | `views/wizard.rs` + `wizard/model.rs` | — |
| Check a .bin before you flash (offline) | — | `views/guided.rs` | — |
| Compare stock vs tuned (offline) | — | `views/guided.rs` | — |
| Import a definition (offline) | — | `views/guided.rs` | — |

The native app is the primary desktop frontend; the Tauri app is due to be
retired, so new wizards land in `native/` only.

There is **no shared wizard engine**. Each frontend owns its wizard code: the
Tauri app in JavaScript, the native app in Rust modules inside the
`opentune-native` crate (which depends on eframe/egui). The Android app talks to
the core only through the UniFFI binding `crates/opentune-ffi`, which exposes
offline calls (`open_image`, `identify`, `checksum_verify` / `checksum_fix`,
`find_maps`, `list_ecudefs`, `list_maps`, `decode_map`, the file-target mock
`flash`). None of the wizard logic is reachable from there.

## Why "Check my car" cannot run on Android yet

"Check my car" needs a diagnostic link to a car. The Android app has no
transport: USB-OTG and BLE adapters are roadmap AND-02, blocked on hardware.
The FFI has no adapter, session or OBD calls. Exposing the wizard before that
would show steps that can only fail, so it is not done.

## The clean path

1. **Move the pure wizard logic into a workspace crate** (proposed
   `crates/opentune-wizard`): the Check-my-car step machine, error wording,
   voltage bands, scan summary, explanations, live-snapshot rating and report
   renderers from `native/src/views/wizard/model.rs` (no egui; it already
   depends only on `opentune-core`, `-autoscan`, `-dtc` and `-vin`), plus the
   offline findings from `native/src/views/guided/model.rs`. The offline
   findings take an Analyze-bin report today; the crate would take a small
   facts struct (`PrecheckFacts`, `CompareFacts` already are), filled by each
   frontend from `opentune-scan` / `opentune-hub::compare`. `native/` then
   depends on the crate. That is a refactor with no change in behaviour, and
   the existing model tests move with it.
2. **Expose it through `opentune-ffi`**: UniFFI records for `Finding` /
   `Level` / the step list, and functions such as
   `precheck(path, ecudefs_dir, label) -> Vec<Finding>` and
   `compare_files(stock, tuned, ecudef) -> CompareSummary`, built from calls the
   FFI already makes (`identify`, `checksum_verify`, `find_maps`). This is
   offline, so it can ship before AND-02.
3. **Compose screens**: one `WizardScreen` that renders a step bar, a step's
   findings (level pill, title, text) and Next / Back, driven by the FFI
   results. Start with "Check a .bin before you flash", the offline task that
   fits the Android app's existing Open → Identify → Checksum screens.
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
  `backup` + `mutate` on native, `opentune-flash` inside the core on Android).
- No test-only constructors for `Ack` or `BackupReceipt` downstream of the core,
  including in an FFI test.
- Findings say what the data shows and never name a cause or claim a file is
  right for a car.

## Why it is not done in this change

Step 1 moves code that other work is also touching (the native Check-my-car
model), and steps 2–3 need an Android toolchain to compile and test the
Kotlin side, which is not available on the build host used here. Each step is
small on its own and can land separately.
