//! # opentune-packs
//!
//! A **definition pack** is one versioned, loadable bundle of OpenTune's
//! data-defined knowledge for a vehicle/platform: ECU definitions, coding-label
//! sets, adaptation-channel maps, service-function scripts, logger definitions,
//! module lists, drivetrain controller definitions and datalogging triggers. It is how OpenTune's coverage grows by *data* rather than
//! code — the app (or a community contributor) ships a pack, and every service
//! engine (`opentune-diag`'s coding / adaptation / servicefn / autoscan
//! modules, `opentune-definitions`'s logdef, `opentune-drivetrain`) picks up what it needs.
//!
//! ## Layout
//!
//! A pack is a directory containing a `pack.json` manifest and conventional
//! sub-directories of `*.json` definition files:
//!
//! ```text
//!   my-pack/
//!     pack.json           # PackManifest (id, name, version, vehicles, license…)
//!     ecudefs/*.json      # opentune_core::ecudef::EcuDef
//!     coding/*.json       # opentune_diag::coding::CodingDef
//!     adaptation/*.json   # opentune_diag::adaptation::AdaptationDef
//!     services/*.json     # opentune_diag::servicefn::ServiceScript
//!     loggers/*.json      # opentune_definitions::logdef::LogDef
//!     modules/*.json      # opentune_diag::autoscan::VehicleModules
//!     controllers/*.json  # opentune_drivetrain::ctrldef::ControllerDef (TCU / AWD)
//!     triggers/*.json     # opentune_definitions::logdef::TriggerSet (datalogging triggers)
//! ```
//!
//! Loading is **honest**: a file that fails to parse or validate is recorded in
//! the [`LoadReport`] (with the reason) and skipped — it never aborts the whole
//! pack or silently vanishes. [`load_pack`] errors only when the manifest itself
//! is missing or unparseable. Definitions that carry a `validate()` (coding,
//! adaptation, service scripts, ECU defs, controller definitions) are validated
//! on load. A controller definition goes through `opentune-drivetrain`'s own
//! structural/honesty rules plus its file-name rule (the file stem is the id);
//! its links (ecudefs, database units, checksum ids) need the repository and
//! are checked by the consumer that has it (`opentune controller validate`, the
//! desktop Controller panel). A trigger set is validated with
//! [`TriggerSet::validate`]; a non-empty `id` must match the file stem.

#![forbid(unsafe_code)]
#![warn(missing_docs)]

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

use opentune_core::ecudef::{is_scaffolding_file, EcuDef};
use opentune_core::validate::has_errors;
use opentune_definitions::logdef::{LogDef, TriggerSet};
use opentune_diag::adaptation::AdaptationDef;
use opentune_diag::autoscan::VehicleModules;
use opentune_diag::coding::CodingDef;
use opentune_diag::servicefn::ServiceScript;
use opentune_drivetrain::ctrldef::ControllerDef;

mod validate;
pub use validate::{validate_all, validate_pack, PackValidation};

/// The pack manifest (`pack.json`): identity + provenance metadata. Definitions
/// themselves live in the conventional sub-directories (see the crate docs);
/// unknown fields are ignored for forward compatibility.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PackManifest {
    /// Stable pack id, e.g. `"vag-mqb-community"`.
    pub id: String,
    /// Human-readable name.
    pub name: String,
    /// Pack version (semver-style string, e.g. `"1.2.0"`).
    #[serde(default)]
    pub version: String,
    /// Vehicle maker(s) this pack targets.
    #[serde(default)]
    pub maker: String,
    /// Platform / generation, e.g. `"MQB"`, `"E46"`.
    #[serde(default)]
    pub platform: String,
    /// Specific vehicles/models covered.
    #[serde(default)]
    pub vehicles: Vec<String>,
    /// Who authored/curated the pack.
    #[serde(default)]
    pub author: String,
    /// License of the pack's definition data (e.g. `"GPL-3.0-or-later"`).
    #[serde(default)]
    pub license: String,
    /// Free-text description / provenance note.
    #[serde(default)]
    pub description: String,
    /// Where the pack's facts come from: one citation per source (a standard,
    /// an open project with path/commit and licence, or the contributor's own
    /// read/capture). Required by [`validate_pack`].
    #[serde(default)]
    pub sources: Vec<String>,
    /// Validation state of the pack's data, one of
    /// [`opentune_core::provenance::EVIDENCE_LEVELS`]. Required by
    /// [`validate_pack`].
    #[serde(default)]
    pub evidence: String,
}

impl PackManifest {
    /// Parse a manifest from JSON.
    pub fn from_json(s: &str) -> Result<Self, serde_json::Error> {
        serde_json::from_str(s)
    }
}

/// The kinds of definition a pack can carry (and their sub-directory name).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// `ecudefs/` — [`EcuDef`].
    EcuDef,
    /// `coding/` — [`CodingDef`].
    Coding,
    /// `adaptation/` — [`AdaptationDef`].
    Adaptation,
    /// `services/` — [`ServiceScript`].
    Service,
    /// `loggers/` — [`LogDef`].
    Logger,
    /// `modules/` — [`VehicleModules`].
    Modules,
    /// `controllers/` — [`ControllerDef`] (drivetrain TCU / AWD definitions,
    /// the same files as the repository's `ctrldefs/`).
    Controller,
    /// `triggers/` — [`TriggerSet`] (datalogging triggers for `log` /
    /// `obd read --trigger`).
    Trigger,
}

impl Kind {
    /// The pack sub-directory this kind lives in.
    pub fn dir(self) -> &'static str {
        match self {
            Kind::EcuDef => "ecudefs",
            Kind::Coding => "coding",
            Kind::Adaptation => "adaptation",
            Kind::Service => "services",
            Kind::Logger => "loggers",
            Kind::Modules => "modules",
            Kind::Controller => "controllers",
            Kind::Trigger => "triggers",
        }
    }
    /// Singular name of the kind (`ecudef`, `coding`, …, `trigger`).
    pub fn name(self) -> &'static str {
        match self {
            Kind::EcuDef => "ecudef",
            Kind::Coding => "coding",
            Kind::Adaptation => "adaptation",
            Kind::Service => "service",
            Kind::Logger => "logger",
            Kind::Modules => "modules",
            Kind::Controller => "controller",
            Kind::Trigger => "trigger",
        }
    }
    /// All kinds, in load order.
    pub fn all() -> [Kind; 8] {
        [
            Kind::EcuDef,
            Kind::Coding,
            Kind::Adaptation,
            Kind::Service,
            Kind::Logger,
            Kind::Modules,
            Kind::Controller,
            Kind::Trigger,
        ]
    }
}

/// A per-file note from loading a pack (parse error, validation issue, skip).
#[derive(Debug, Clone)]
pub struct LoadNote {
    /// Pack-relative path of the file.
    pub file: String,
    /// What kind the file was being loaded as.
    pub kind: Kind,
    /// The problem.
    pub message: String,
}

/// Summary of a pack load.
#[derive(Debug, Clone, Default)]
pub struct LoadReport {
    /// Number of definition files successfully loaded (and validated).
    pub loaded: usize,
    /// Files skipped because they failed to parse or validate, with the reason.
    pub notes: Vec<LoadNote>,
}

impl LoadReport {
    /// Whether every discovered file loaded cleanly.
    pub fn is_clean(&self) -> bool {
        self.notes.is_empty()
    }
}

/// One definition file that loaded (and validated) cleanly: where it lives in
/// the pack and how to label it in a picker. A UI or CLI that runs an engine on
/// a *file* (the coding / adaptation / service / logger / auto-scan engines all
/// take a path) resolves `root.join(file)`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackEntry {
    /// What kind of definition the file holds.
    pub kind: Kind,
    /// Pack-relative path, e.g. `coding/bcm.json`.
    pub file: String,
    /// The definition's own id (the file stem for kinds without one: logger
    /// definitions and module lists).
    pub id: String,
    /// Human-readable name (`name`, the vehicle of a module list, or empty).
    pub name: String,
}

/// A loaded definition pack.
#[derive(Debug, Clone)]
pub struct Pack {
    /// The manifest.
    pub manifest: PackManifest,
    /// The pack's root directory.
    pub root: PathBuf,
    /// ECU definitions.
    pub ecudefs: Vec<EcuDef>,
    /// Coding-label sets.
    pub coding: Vec<CodingDef>,
    /// Adaptation-channel maps.
    pub adaptation: Vec<AdaptationDef>,
    /// Service-function scripts.
    pub services: Vec<ServiceScript>,
    /// Logger definitions.
    pub loggers: Vec<LogDef>,
    /// Module lists (for auto-scan).
    pub modules: Vec<VehicleModules>,
    /// Drivetrain controller definitions (TCU / AWD).
    pub controllers: Vec<ControllerDef>,
    /// Datalogging trigger sets.
    pub triggers: Vec<TriggerSet>,
    /// Every definition file that loaded, in load order (kind, then file name).
    pub entries: Vec<PackEntry>,
    /// Load diagnostics.
    pub report: LoadReport,
}

/// Error opening a pack (the manifest is what makes a directory a pack).
#[derive(Debug)]
pub enum PackError {
    /// The directory has no `pack.json`.
    NoManifest(PathBuf),
    /// `pack.json` could not be read.
    Io(String),
    /// `pack.json` could not be parsed.
    Manifest(String),
}

impl std::fmt::Display for PackError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PackError::NoManifest(p) => write!(f, "no pack.json in {}", p.display()),
            PackError::Io(s) => write!(f, "reading pack.json: {s}"),
            PackError::Manifest(s) => write!(f, "parsing pack.json: {s}"),
        }
    }
}
impl std::error::Error for PackError {}

/// List the `*.json` files in a pack sub-directory (sorted; scaffolding skipped).
fn list_json(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Ok(rd) = std::fs::read_dir(dir) {
        for e in rd.flatten() {
            let p = e.path();
            let name = p.file_name().and_then(|s| s.to_str()).unwrap_or("");
            if is_scaffolding_file(name) {
                continue;
            }
            if p.extension().and_then(|s| s.to_str()) == Some("json") {
                out.push(p);
            }
        }
    }
    out.sort();
    out
}

/// Load a pack from a directory. Errors only when the manifest is missing or
/// unparseable; per-file failures become [`LoadReport`] notes.
pub fn load_pack(dir: &Path) -> Result<Pack, PackError> {
    let manifest_path = dir.join("pack.json");
    if !manifest_path.is_file() {
        return Err(PackError::NoManifest(dir.to_path_buf()));
    }
    let raw = std::fs::read_to_string(&manifest_path).map_err(|e| PackError::Io(e.to_string()))?;
    let manifest = PackManifest::from_json(&raw).map_err(|e| PackError::Manifest(e.to_string()))?;

    let mut pack = Pack {
        manifest,
        root: dir.to_path_buf(),
        ecudefs: Vec::new(),
        coding: Vec::new(),
        adaptation: Vec::new(),
        services: Vec::new(),
        loggers: Vec::new(),
        modules: Vec::new(),
        controllers: Vec::new(),
        triggers: Vec::new(),
        entries: Vec::new(),
        report: LoadReport::default(),
    };

    for kind in Kind::all() {
        let sub = dir.join(kind.dir());
        for path in list_json(&sub) {
            let rel = path
                .strip_prefix(dir)
                .unwrap_or(&path)
                .to_string_lossy()
                .into_owned();
            let text = match std::fs::read_to_string(&path) {
                Ok(t) => t,
                Err(e) => {
                    pack.report.notes.push(LoadNote {
                        file: rel,
                        kind,
                        message: format!("read error: {e}"),
                    });
                    continue;
                }
            };
            let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("");
            match load_one(kind, &text, stem, &mut pack) {
                Err(message) => pack.report.notes.push(LoadNote {
                    file: rel,
                    kind,
                    message,
                }),
                Ok((id, name)) => {
                    pack.report.loaded += 1;
                    pack.entries.push(PackEntry {
                        kind,
                        file: rel.replace('\\', "/"),
                        id: if id.is_empty() { stem.to_string() } else { id },
                        name,
                    });
                }
            }
        }
    }
    Ok(pack)
}

/// Parse + validate one definition of `kind` from `text`, pushing it into the
/// right vec. Returns its `(id, name)` (an empty id means "use the file stem"),
/// or `Err(reason)` if it should be skipped (not counted). `stem` is the file
/// stem (controller definitions must be named after their id).
fn load_one(
    kind: Kind,
    text: &str,
    stem: &str,
    pack: &mut Pack,
) -> Result<(String, String), String> {
    match kind {
        Kind::EcuDef => match serde_json::from_str::<EcuDef>(text) {
            Ok(d) => {
                let issues = d.validate();
                if has_errors(&issues) {
                    return Err(format!(
                        "ECU def validation errors: {}",
                        issues
                            .iter()
                            .filter(|i| i.severity == opentune_core::Severity::Error)
                            .map(|i| i.message.clone())
                            .collect::<Vec<_>>()
                            .join("; ")
                    ));
                }
                let label = (d.id.clone(), d.name.clone());
                pack.ecudefs.push(d);
                Ok(label)
            }
            Err(e) => Err(format!("parse error: {e}")),
        },
        Kind::Coding => match serde_json::from_str::<CodingDef>(text) {
            Ok(d) => match d.validate() {
                Ok(()) => {
                    let label = (d.id.clone(), d.name.clone());
                    pack.coding.push(d);
                    Ok(label)
                }
                Err(e) => Err(format!("coding validation: {e}")),
            },
            Err(e) => Err(format!("parse error: {e}")),
        },
        Kind::Adaptation => match serde_json::from_str::<AdaptationDef>(text) {
            Ok(d) => match d.validate() {
                Ok(()) => {
                    let label = (d.id.clone(), d.name.clone());
                    pack.adaptation.push(d);
                    Ok(label)
                }
                Err(e) => Err(format!("adaptation validation: {e}")),
            },
            Err(e) => Err(format!("parse error: {e}")),
        },
        Kind::Service => match serde_json::from_str::<ServiceScript>(text) {
            Ok(d) => match d.validate() {
                Ok(()) => {
                    let label = (d.id.clone(), d.name.clone());
                    pack.services.push(d);
                    Ok(label)
                }
                Err(e) => Err(format!("service-script validation: {e}")),
            },
            Err(e) => Err(format!("parse error: {e}")),
        },
        Kind::Logger => match serde_json::from_str::<LogDef>(text) {
            Ok(d) => {
                let errs = d.validate();
                if !errs.is_empty() {
                    return Err(format!("logger validation: {}", errs.join("; ")));
                }
                pack.loggers.push(d);
                Ok((String::new(), String::new()))
            }
            Err(e) => Err(format!("parse error: {e}")),
        },
        Kind::Modules => match serde_json::from_str::<VehicleModules>(text) {
            Ok(d) => {
                let label = (String::new(), d.vehicle.clone());
                pack.modules.push(d);
                Ok(label)
            }
            Err(e) => Err(format!("parse error: {e}")),
        },
        Kind::Controller => match ControllerDef::from_json(text) {
            Ok(d) => {
                let issues: Vec<_> = d
                    .validate()
                    .into_iter()
                    .chain(d.validate_filename(stem))
                    .filter(|i| i.severity == opentune_drivetrain::ctrldef::Severity::Error)
                    .collect();
                if !issues.is_empty() {
                    return Err(format!(
                        "controller validation errors: {}",
                        issues
                            .iter()
                            .map(|i| i.to_string())
                            .collect::<Vec<_>>()
                            .join("; ")
                    ));
                }
                let label = (d.id.clone(), d.name.clone());
                pack.controllers.push(d);
                Ok(label)
            }
            Err(e) => Err(format!("parse error: {e}")),
        },
        Kind::Trigger => match TriggerSet::from_json(text) {
            Ok(d) => {
                let mut errs = d.validate();
                if !d.id.is_empty() && d.id != stem {
                    errs.push(format!(
                        "id '{}' does not match the file name '{stem}.json'",
                        d.id
                    ));
                }
                if !errs.is_empty() {
                    return Err(format!("trigger validation: {}", errs.join("; ")));
                }
                let label = (d.id.clone(), d.name.clone());
                pack.triggers.push(d);
                Ok(label)
            }
            Err(e) => Err(format!("parse error: {e}")),
        },
    }
}

/// Find every pack directory (one that contains a `pack.json`) under `root`,
/// recursively. `root` itself is included if it is a pack. Sub-directories
/// whose name starts with `_` or `.` (e.g. the `_template/` scaffold) are
/// skipped, mirroring [`is_scaffolding_file`] for definition files.
pub fn discover(root: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    fn walk(dir: &Path, found: &mut Vec<PathBuf>) {
        if dir.join("pack.json").is_file() {
            found.push(dir.to_path_buf());
            return; // a pack's sub-dirs are its contents, not nested packs
        }
        if let Ok(rd) = std::fs::read_dir(dir) {
            let mut subs: Vec<PathBuf> = rd
                .flatten()
                .map(|e| e.path())
                .filter(|p| p.is_dir())
                .filter(|p| {
                    let name = p.file_name().and_then(|s| s.to_str()).unwrap_or("");
                    !(name.starts_with('_') || name.starts_with('.'))
                })
                .collect();
            subs.sort();
            for s in subs {
                walk(&s, found);
            }
        }
    }
    walk(root, &mut found);
    found
}

/// A collection of loaded packs, with simple cross-pack lookups.
#[derive(Debug, Clone, Default)]
pub struct PackLibrary {
    /// The loaded packs.
    pub packs: Vec<Pack>,
    /// Pack directories that failed to open, with the reason.
    pub failed: Vec<(PathBuf, String)>,
}

impl PackLibrary {
    /// Discover and load every pack under `root`.
    pub fn load_all(root: &Path) -> Self {
        let mut lib = PackLibrary::default();
        for dir in discover(root) {
            match load_pack(&dir) {
                Ok(p) => lib.packs.push(p),
                Err(e) => lib.failed.push((dir, e.to_string())),
            }
        }
        lib
    }

    /// Total definitions loaded across all packs, by kind.
    pub fn counts(&self) -> [(Kind, usize); 8] {
        let mut c = [
            (Kind::EcuDef, 0usize),
            (Kind::Coding, 0),
            (Kind::Adaptation, 0),
            (Kind::Service, 0),
            (Kind::Logger, 0),
            (Kind::Modules, 0),
            (Kind::Controller, 0),
            (Kind::Trigger, 0),
        ];
        for p in &self.packs {
            c[0].1 += p.ecudefs.len();
            c[1].1 += p.coding.len();
            c[2].1 += p.adaptation.len();
            c[3].1 += p.services.len();
            c[4].1 += p.loggers.len();
            c[5].1 += p.modules.len();
            c[6].1 += p.controllers.len();
            c[7].1 += p.triggers.len();
        }
        c
    }

    /// All coding defs across packs.
    pub fn coding(&self) -> impl Iterator<Item = &CodingDef> {
        self.packs.iter().flat_map(|p| p.coding.iter())
    }
    /// All adaptation defs across packs.
    pub fn adaptation(&self) -> impl Iterator<Item = &AdaptationDef> {
        self.packs.iter().flat_map(|p| p.adaptation.iter())
    }
    /// All service scripts across packs.
    pub fn services(&self) -> impl Iterator<Item = &ServiceScript> {
        self.packs.iter().flat_map(|p| p.services.iter())
    }
    /// All ECU defs across packs.
    pub fn ecudefs(&self) -> impl Iterator<Item = &EcuDef> {
        self.packs.iter().flat_map(|p| p.ecudefs.iter())
    }
    /// All controller definitions across packs.
    pub fn controllers(&self) -> impl Iterator<Item = &ControllerDef> {
        self.packs.iter().flat_map(|p| p.controllers.iter())
    }
    /// All datalogging trigger sets across packs.
    pub fn triggers(&self) -> impl Iterator<Item = &TriggerSet> {
        self.packs.iter().flat_map(|p| p.triggers.iter())
    }
    /// Find a coding def by its `id`.
    pub fn coding_by_id(&self, id: &str) -> Option<&CodingDef> {
        self.coding().find(|d| d.id == id)
    }
    /// Find a service script by its `id`.
    pub fn service_by_id(&self, id: &str) -> Option<&ServiceScript> {
        self.services().find(|s| s.id == id)
    }
    /// Find a controller definition by its `id`.
    pub fn controller_by_id(&self, id: &str) -> Option<&ControllerDef> {
        self.controllers().find(|d| d.id == id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    /// Create a unique temp directory for a test pack.
    fn temp_dir(tag: &str) -> PathBuf {
        let mut p = std::env::temp_dir();
        let n = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        p.push(format!("opentune-packs-{tag}-{}-{}", std::process::id(), n));
        std::fs::create_dir_all(&p).unwrap();
        p
    }

    fn write(dir: &Path, rel: &str, content: &str) {
        let path = dir.join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let mut f = std::fs::File::create(path).unwrap();
        f.write_all(content.as_bytes()).unwrap();
    }

    const CODING: &str = r#"{"id":"test-bcm","name":"BCM","addressing":{"kind":"did","dids":[1025]},
      "params":[{"name":"X","byte":0,"bit":0,"len":1,"kind":"bool"}]}"#;

    #[test]
    fn manifest_parses_with_defaults() {
        let m = PackManifest::from_json(r#"{"id":"p","name":"P"}"#).unwrap();
        assert_eq!(m.id, "p");
        assert!(m.version.is_empty() && m.vehicles.is_empty());
    }

    #[test]
    fn loads_a_pack_and_counts_definitions() {
        let d = temp_dir("load");
        write(
            &d,
            "pack.json",
            r#"{"id":"vag-test","name":"VAG test","version":"1.0.0","license":"GPL-3.0-or-later"}"#,
        );
        write(&d, "coding/bcm.clb.json", CODING);
        // a deliberately broken coding file -> should be noted, not fatal
        write(&d, "coding/broken.json", r#"{"id":"dup","name":"bad"}"#); // missing addressing -> parse error
        let pack = load_pack(&d).unwrap();
        assert_eq!(pack.manifest.id, "vag-test");
        assert_eq!(pack.coding.len(), 1);
        assert_eq!(pack.report.loaded, 1);
        assert_eq!(pack.report.notes.len(), 1);
        assert_eq!(pack.report.notes[0].kind, Kind::Coding);
        // only the clean file is an entry, with its id, name and relative path
        assert_eq!(
            pack.entries,
            vec![PackEntry {
                kind: Kind::Coding,
                file: "coding/bcm.clb.json".into(),
                id: "test-bcm".into(),
                name: "BCM".into(),
            }]
        );
        std::fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn entries_fall_back_to_the_file_stem() {
        let d = temp_dir("entries");
        write(&d, "pack.json", r#"{"id":"p","name":"P"}"#);
        write(
            &d,
            "modules/car.json",
            r#"{"vehicle":"Demo car","modules":[]}"#,
        );
        let pack = load_pack(&d).unwrap();
        assert_eq!(pack.entries.len(), 1);
        assert_eq!(pack.entries[0].kind, Kind::Modules);
        assert_eq!(pack.entries[0].id, "car");
        assert_eq!(pack.entries[0].name, "Demo car");
        assert_eq!(pack.entries[0].file, "modules/car.json");
        std::fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn invalid_coding_def_is_noted_not_loaded() {
        let d = temp_dir("invalid");
        write(&d, "pack.json", r#"{"id":"p","name":"P"}"#);
        // valid JSON + valid shape but semantically invalid: duplicate DID
        write(
            &d,
            "coding/dupdid.json",
            r#"{"id":"x","name":"X","addressing":{"kind":"did","dids":[1,1]},"params":[]}"#,
        );
        let pack = load_pack(&d).unwrap();
        assert_eq!(pack.coding.len(), 0);
        assert_eq!(pack.report.notes.len(), 1);
        assert!(pack.report.notes[0].message.contains("validation"));
        std::fs::remove_dir_all(&d).ok();
    }

    /// A minimal controller definition that passes `opentune-drivetrain`'s rules.
    fn controller(id: &str) -> String {
        format!(
            r#"{{"id":"{id}","name":"Demo TCU","kind":"tcu","maker":"Demo","family":"T1",
              "validation":"implemented","identify":{{"part_numbers":["DEMO-1"]}},
              "safety":["synthetic test definition"],
              "sources":[{{"title":"test","license":"GPL-3.0-or-later","used_for":"test"}}]}}"#
        )
    }

    #[test]
    fn loads_controller_definitions_with_ctrldef_validation() {
        let d = temp_dir("ctrl");
        write(&d, "pack.json", r#"{"id":"p","name":"P"}"#);
        write(&d, "controllers/demo-tcu.json", &controller("demo-tcu"));
        // named after a different id: the ctrldef file-name rule rejects it
        write(&d, "controllers/wrong-name.json", &controller("demo-other"));
        // unknown fields are rejected by the ctrldef schema
        write(
            &d,
            "controllers/typo.json",
            &controller("typo").replacen(r#""kind""#, r#""kindd":1,"kind""#, 1),
        );
        // structurally invalid: no safety notes, no sources
        write(
            &d,
            "controllers/no-safety.json",
            r#"{"id":"no-safety","name":"X","kind":"awd","maker":"M","family":"F",
               "validation":"implemented","safety":[],"sources":[]}"#,
        );
        let pack = load_pack(&d).unwrap();
        assert_eq!(pack.controllers.len(), 1);
        assert_eq!(pack.controllers[0].id, "demo-tcu");
        assert_eq!(
            pack.entries,
            vec![PackEntry {
                kind: Kind::Controller,
                file: "controllers/demo-tcu.json".into(),
                id: "demo-tcu".into(),
                name: "Demo TCU".into(),
            }]
        );
        assert_eq!(pack.entries[0].kind.name(), "controller");
        assert_eq!(pack.entries[0].kind.dir(), "controllers");
        let mut notes: Vec<(&str, &str)> = pack
            .report
            .notes
            .iter()
            .map(|n| (n.file.as_str(), n.message.as_str()))
            .collect();
        notes.sort();
        assert_eq!(notes.len(), 3, "{notes:?}");
        assert!(pack.report.notes.iter().all(|n| n.kind == Kind::Controller));
        assert!(notes[0].0.ends_with("no-safety.json") && notes[0].1.contains("validation"));
        assert!(notes[1].0.ends_with("typo.json") && notes[1].1.contains("parse error"));
        assert!(notes[2].0.ends_with("wrong-name.json") && notes[2].1.contains("id.filename"));
        let lib = PackLibrary {
            packs: vec![pack],
            failed: Vec::new(),
        };
        assert!(lib.controller_by_id("demo-tcu").is_some());
        assert_eq!(lib.counts()[6], (Kind::Controller, 1));
        std::fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn controller_edge_cases_are_noted_never_fatal() {
        let d = temp_dir("ctrl-edge");
        write(&d, "pack.json", r#"{"id":"p","name":"P"}"#);
        let with = |id: &str, extra: &str| {
            controller(id).replacen(r#""safety""#, &format!(r#"{extra},"safety""#), 1)
        };
        // Only a warning (partly overlapping signals): loads.
        write(
            &d,
            "controllers/warn-only.json",
            &with(
                "warn-only",
                r#""buses":[{"name":"main","bitrate":500000,"frames":[{"id":"0x100","name":"F",
                  "signals":[{"name":"a","start":0,"len":16},{"name":"b","start":8,"len":4}]}]}]"#,
            ),
        );
        // An error the ctrldef rules added later (one cell, two meanings).
        write(
            &d,
            "controllers/dup-cell.json",
            &with(
                "dup-cell",
                r#""live":[{"name":"x","source":{"kind":"kwp_measuring_block","group":1,"cell":0}},
                  {"name":"y","source":{"kind":"kwp_measuring_block","group":1,"cell":0}}]"#,
            ),
        );
        // Not JSON at all, empty, and a JSON array.
        write(&d, "controllers/binary.json", "\u{feff}\u{0}\u{1}PK");
        write(&d, "controllers/empty.json", "");
        write(&d, "controllers/array.json", "[]");
        let pack = load_pack(&d).unwrap();
        let ids: Vec<&str> = pack.controllers.iter().map(|c| c.id.as_str()).collect();
        assert_eq!(ids, vec!["warn-only"]);
        assert_eq!(pack.report.notes.len(), 4, "{:?}", pack.report.notes);
        let dup = pack
            .report
            .notes
            .iter()
            .find(|n| n.file.ends_with("dup-cell.json"))
            .unwrap();
        assert!(
            dup.message.contains("live.kwp_duplicate"),
            "{}",
            dup.message
        );
        std::fs::remove_dir_all(&d).ok();
    }

    const TRIGGERS: &str = r#"{"format":"opentune-triggers","version":1,"id":"wot","name":"WOT",
      "triggers":[{"name":"pull","action":"record",
        "when":{"channel":"rpm","op":">","value":3000,"units":"rpm"},"pre_ms":1000}]}"#;

    #[test]
    fn loads_trigger_sets_with_validation() {
        let d = temp_dir("trig");
        write(&d, "pack.json", r#"{"id":"p","name":"P"}"#);
        write(&d, "triggers/wot.json", TRIGGERS);
        // named after a different id
        write(&d, "triggers/other.json", TRIGGERS);
        // parses, fails validation (mark with a pre window, no triggers)
        write(
            &d,
            "triggers/bad.json",
            r#"{"triggers":[{"name":"m","action":"mark","pre_ms":5,
               "when":{"channel":"c","op":">","value":1}}]}"#,
        );
        write(&d, "triggers/typo.json", r#"{"triggers":[],"trigers":[]}"#);
        let pack = load_pack(&d).unwrap();
        assert_eq!(pack.triggers.len(), 1);
        assert_eq!(
            pack.entries,
            vec![PackEntry {
                kind: Kind::Trigger,
                file: "triggers/wot.json".into(),
                id: "wot".into(),
                name: "WOT".into(),
            }]
        );
        let mut notes: Vec<(&str, &str)> = pack
            .report
            .notes
            .iter()
            .map(|n| (n.file.as_str(), n.message.as_str()))
            .collect();
        notes.sort();
        assert_eq!(notes.len(), 3, "{notes:?}");
        assert!(notes[0].0.ends_with("bad.json") && notes[0].1.contains("not mark"));
        assert!(notes[1].0.ends_with("other.json") && notes[1].1.contains("file name"));
        assert!(notes[2].0.ends_with("typo.json") && notes[2].1.contains("parse error"));
        let lib = PackLibrary {
            packs: vec![pack],
            failed: Vec::new(),
        };
        assert_eq!(lib.triggers().count(), 1);
        assert_eq!(lib.counts()[7], (Kind::Trigger, 1));
        assert_eq!(Kind::Trigger.dir(), "triggers");
        std::fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn missing_manifest_is_an_error() {
        let d = temp_dir("nomanifest");
        assert!(matches!(load_pack(&d), Err(PackError::NoManifest(_))));
        std::fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn discover_and_library_merge() {
        let root = temp_dir("lib");
        write(&root.join("packA"), "pack.json", r#"{"id":"a","name":"A"}"#);
        write(&root.join("packA"), "coding/c.json", CODING);
        write(
            &root.join("sub").join("packB"),
            "pack.json",
            r#"{"id":"b","name":"B"}"#,
        );
        // scaffolding directories are not packs
        write(
            &root.join("_template"),
            "pack.json",
            r#"{"id":"t","name":"T"}"#,
        );
        write(
            &root.join(".hidden"),
            "pack.json",
            r#"{"id":"h","name":"H"}"#,
        );
        let found = discover(&root);
        assert_eq!(found.len(), 2);
        // ...but a scaffold can still be opened directly
        assert_eq!(discover(&root.join("_template")).len(), 1);
        let lib = PackLibrary::load_all(&root);
        assert_eq!(lib.packs.len(), 2);
        assert_eq!(lib.coding().count(), 1);
        assert!(lib.coding_by_id("test-bcm").is_some());
        assert_eq!(lib.counts()[1], (Kind::Coding, 1));
        std::fs::remove_dir_all(&root).ok();
    }
}
