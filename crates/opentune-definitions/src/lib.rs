//! opentune-definitions — OpenTune's definition importers and log/map tooling.
//!
//! Consolidates five former crates as modules:
//! - [`a2l`]: import ASAM MCD-2 MC (A2L) calibration descriptions into
//!   OpenTune `MapDef`s (A2L export too).
//! - [`xdf`]: import TunerPro XDF map definitions; the shared linear-equation
//!   fitter ([`xdf::math`]) and per-object clean/warned/refused report
//!   ([`xdf::report`]).
//! - [`ols`]: read WinOLS `.ols` project containers (ROM image + map defs).
//! - [`logdef`]: parse RomRaider-style `logger.xml` live-data definitions and
//!   run the live loop; optional GPS channels re-export
//!   [`opentune_telemetry::gps`](logdef::opentune_gps).
//! - [`mapfind`]: single-image calibration map finder and content-signature
//!   relocation of a definition onto sibling software.

pub mod a2l;
pub mod logdef;
pub mod mapfind;
pub mod ols;
pub mod xdf;
