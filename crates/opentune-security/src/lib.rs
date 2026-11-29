//! opentune-security — seed/key security access, consolidated.
//!
//! Two former crates as modules:
//! - [`sa2`]: a virtual machine for VAG SA2 seed/key scripts. Runs a
//!   user-supplied SA2 bytecode program over a seed to compute the UDS service
//!   `0x27` key. Ships no OEM bytecode.
//! - [`seedkey_loader`]: an off-by-default interop loader for seed/key
//!   definition files in the UnlockECU format the *user* supplies, with strict
//!   validation, an immobiliser/anti-theft refuse-list and a runtime provider
//!   boundary (external provider program, or the built-in `sa2` VM). Ships no
//!   algorithm and no data.

pub mod sa2;
pub mod seedkey_loader;
