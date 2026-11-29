//! opentune-flashing — OpenTune's write path.
//!
//! Consolidates two former crates as modules:
//! - [`flash`]: safe calibration flashing and UDS module flashing — the
//!   safety policy (voltage, identity, checksum attestation), the on-disk
//!   backup vault, the flash transcript and resume, built on a driver and
//!   decoded flash containers.
//! - [`ecuflash`]: import EcuFlash / RomRaider / FastECU XML ROM definitions
//!   into OpenTune `MapDef`s, reusing the XDF linear-equation fitter
//!   ([`opentune_definitions::xdf::math`]) so scalings import the same way as XDF.

pub mod ecuflash;
pub mod flash;
