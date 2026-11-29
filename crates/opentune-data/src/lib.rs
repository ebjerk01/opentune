//! opentune-data — OpenTune's data layer.
//!
//! Consolidates two former crates as modules:
//! - [`db`]: the control-unit reference database (ECU / TCU / AWD units in
//!   `database/`) — what a unit is, how to read it, its checksum family,
//!   vehicles and sourced bench pinouts; load, search and validate.
//! - [`packs`]: versioned, loadable definition packs — one bundle of ECU
//!   defs, coding labels, adaptation channels, service-function scripts,
//!   logger defs, module lists and drivetrain controller definitions;
//!   discovery, loading and validation.

pub mod db;
pub mod packs;
