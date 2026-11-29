//! opentune-drivetrain — driveline units, consolidated.
//!
//! Three former crates as modules:
//! - [`ctrldef`]: one data-defined shape for drivetrain controllers (automatic /
//!   dual-clutch TCUs and AWD/4WD couplings) — identity, diagnostics addressing,
//!   CAN broadcast decode, live channels, adaptations, tables, gear ratios;
//!   loader, validation and CAN decoder.
//! - [`dsg`]: VAG DQ250 02E (6-speed wet DSG) read-only diagnostics over
//!   KWP2000 on a VW TP2.0 channel.
//! - [`haldex`]: BorgWarner Haldex AWD support — read-only Gen4 KWP2000/TP2.0
//!   engine, passive CAN decoder + log readers, OpenHaldex backend.

pub mod ctrldef;
pub mod dsg;
pub mod haldex;
