//! opentune-containers — automotive container formats, consolidated.
//!
//! Two former crates as modules:
//! - [`container`]: decode (and where feasible repack) VAG/Ford/BMW flash
//!   containers — FRF, ODX / ODX-F, SGO, Ford/Volvo/Mazda VBF and the BMW
//!   PSdZData SWE container. Ships no key material; the caller supplies every key.
//! - [`cbf`]: parse Mercedes-Benz CBF (CAESAR) diagnostic-description files,
//!   extracting ECU variants, diagnostic services and DTC definitions.

pub mod cbf;
pub mod container;
