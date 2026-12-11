//! The guided wizards' logic, shared by the OpenTune frontends (roadmap
//! APP-09). Pure: no UI toolkit, no adapter, no file I/O. Everything a
//! wizard step SAYS is decided here, so it is unit-tested once and reads the
//! same in every frontend.
//!
//! * [`guided`] — the OFFLINE guided tasks (check a .bin before you flash,
//!   compare stock vs tuned, import a definition). Each frontend fills a
//!   small facts struct from the engines it has ([`guided::PrecheckFacts`],
//!   [`guided::CompareFacts`], [`guided::ImportFacts`]) and renders the
//!   findings. The native app and the Android app (through `opentune-ffi`)
//!   use it.
//! * `car` (feature `car`, on by default) — "Check my car": the step
//!   machine, plain-language errors, voltage bands, scan summary,
//!   explanations, live-snapshot rating and report renderers. Read-only by
//!   design. Only the native app uses it; the Android binding builds without
//!   the feature until it has a diagnostic transport (AND-02).
//!
//! Findings say what the data shows; they never name a cause or claim that a
//! file is right for a car. No wizard may gain a write path.

#[cfg(feature = "car")]
pub mod car;
pub mod guided;
