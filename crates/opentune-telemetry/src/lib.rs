//! opentune-telemetry — OpenTune's telemetry capture and log-analysis crate.
//!
//! Consolidates three former leaf crates as modules:
//! - [`candump`]: full CAN bus dump over a driver's
//!   [`CanMonitor`](opentune_core::CanMonitor) — candump / CSV / Vector ASC
//!   writers, live stats and the capture loop shared by the CLI and desktop.
//! - [`logview`]: open CSV datalogs (OpenTune Live log or generic wide CSV),
//!   decimate them for plotting and overlay them on a calibration map's axes.
//! - [`gps`]: an optional NMEA 0183 GPS/GNSS source — a dependency-light
//!   parser, a latest-fix tracker, a background serial reader (behind the
//!   `serial` feature) and a deterministic file-replay source.

pub mod candump;
pub mod gps;
pub mod logview;
