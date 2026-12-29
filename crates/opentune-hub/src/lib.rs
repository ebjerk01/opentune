//! The adapter/session layer and the frontend-neutral helpers shared by
//! OpenTune's front ends (the native desktop app embeds it; another front end
//! can use exactly the same code).
//!
//! * [`adapter`] — the app-wide adapter hub ([`adapter::AdapterHub`]: one
//!   worker thread owning the opened driver, one operation at a time), the
//!   reused [`adapter::Session`], module addressing ([`adapter::Addr`],
//!   [`adapter::ConnKey`], [`adapter::resolve`], [`adapter::read_addr`],
//!   [`adapter::write_addr`]) and the UDS session / seed-key helpers.
//! * [`drivers`] — the driver registry, opening a registry driver for a
//!   connection key or the mock/file driver for an offline image, and the
//!   adapter probe.
//! * [`recording`] — record what the drivers exchange with a car, and play a
//!   recording back as the `replay` driver.
//! * [`seedkeys`] — plugin-supplied seed/key lookup ([`seedkeys::SeedKeys`])
//!   with the built-in SA2 interpreter and the optional definitions loader.
//! * [`sa2script`] — SA2 script text / file decoding and size caps.
//! * [`channel`] — the [`BuildChannel`] that gates debug / Bench-tier features.
//! * [`maps`] — map cell / axis decoding and single-cell encoding.
//! * [`vault`] — listing a backup vault directory.
//! * [`livelog`] — the live datalogging session engine (UDS `0x2C` fast
//!   mode, Subaru SSM, link-loss detection and opt-in reconnect) held as one
//!   long-running hub operation, plus the stateless per-tick poll.
//! * [`controllers`] — the drivetrain controller catalog (built-in
//!   definitions plus definition packs), cross-link validation and the
//!   offline CAN-log decode with a definition's frame sets.
//! * [`logoverlay`] — a log's map overlay: axis breakpoints from the
//!   definition and image, channel/axis unit checks and the binned payload.
//!
//! Features: `alpha` registers the Bench-tier drivers and makes
//! [`BuildChannel::compiled`] report `alpha`; `testkit` exposes the simulated
//! bus (`adapter::testkit`) and test-only seed/key resolvers
//! (`seedkeys::testkeys`) to a front end's own tests.

pub mod adapter;
pub mod channel;
pub mod compare;
pub mod controllers;
pub mod drivers;
pub mod livelog;
pub mod logoverlay;
pub mod maps;
pub mod ops;
pub mod recording;
pub mod sa2script;
pub mod seedkeys;
pub mod vault;
pub mod whatsnew;

pub use channel::BuildChannel;
