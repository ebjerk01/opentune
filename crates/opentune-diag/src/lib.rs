//! opentune-diag — OpenTune's diagnostics domain.
//!
//! Consolidates six former crates as modules:
//! - [`diaglog`]: the front-end-neutral local diagnostics log — size-capped,
//!   rotating JSON-lines records with write-time masking, a chained panic
//!   hook and rate-limited read-back.
//! - [`coding`]: coding-label sets (Ford as-built `.ab`, CCF/CCC, EGS52).
//! - [`adaptation`]: adaptation channels + actuator tests over KWP/UDS, with
//!   a simulated unit.
//! - [`scan`]: the offline ECU-file scanner — structural family + identity
//!   string extraction + catalog/VIN matching.
//! - [`autoscan`]: full-vehicle module scan (presence, identity, stored DTCs).
//! - [`servicefn`]: declarative service-function scripts run by one safe
//!   executor.

pub mod adaptation;
pub mod autoscan;
pub mod coding;
pub mod diaglog;
pub mod scan;
pub mod servicefn;
