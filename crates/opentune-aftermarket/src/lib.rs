//! opentune-aftermarket — support for TunerStudio-compatible aftermarket ECUs
//! (Speeduino, rusEFI, Megasquirt, …).
//!
//! Consolidates two former crates as modules:
//! - [`tsini`]: parse TunerStudio INI definitions and `.msq` tunes, and map
//!   constants to page bytes / decode realtime channels.
//! - [`tsproto`]: read/write/burn pages and stream realtime data from a
//!   TunerStudio-compatible ECU over serial, with a simulated ECU.

pub mod tsini;
pub mod tsproto;
