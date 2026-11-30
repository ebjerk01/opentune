//! The global "My vehicle" selector.
//!
//! The user picks one unit from the `database/units` catalog as "my car"
//! (persisted in [`crate::settings::Settings`] exactly like the adapter the
//! top bar's cable select stores), and OpenTune surfaces what it supports for
//! that unit. Every capability here is derived honestly from the unit's own
//! access-profile fields — there is no per-car hardcoding — and anything the
//! profile does not settle is reported as "unknown", never "supported".
//!
//! v1 scope: the picker chooses a UNIT from the catalog directly. A future
//! extension could add a vehicle (make / model / engine / year) -> unit index
//! so an owner can pick by the car's badge rather than the ECU part number;
//! the data for that index already lives in each unit's `vehicles` array
//! (and is already searchable through [`Unit::matches`]).

use crate::icons;
use crate::theme::{self, font, Tokens, Tone, MONO_MEDIUM, UI_MEDIUM, UI_STRONG};
use eframe::egui::{self, Align, CornerRadius, Label, Layout, Margin, RichText, Stroke, Ui};
use opentune_data::db::{Database, Kind, ObdAccess, Possible, SecurityNeed, Unit};

/// Load the unit catalog (the same `database` folder the ECU database view
/// uses). `None` when no catalog folder is found or it fails to parse.
pub fn load_catalog() -> Option<Database> {
    let dir = crate::paths::candidates("database")
        .into_iter()
        .find(|p| p.is_dir())?;
    Database::load_dir(&dir).ok()
}

/// Whether OpenTune supports a capability for the selected unit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Support {
    Yes,
    No,
    Unknown,
}

impl Support {
    /// The pill text + tone shown for this verdict.
    fn pill(self) -> (&'static str, Tone) {
        match self {
            Support::Yes => ("supported", Tone::Ok),
            Support::No => ("not supported", Tone::Muted),
            Support::Unknown => ("unknown", Tone::Warn),
        }
    }
}

/// One line of the "what you can do with your car" card.
#[derive(Debug, Clone)]
pub struct Capability {
    pub icon: &'static str,
    pub label: &'static str,
    pub support: Support,
    /// A short, honest reason the item is (un)supported. Always set.
    pub detail: String,
}

/// A complete original read over OBD is possible.
fn obd_full_read(o: ObdAccess) -> bool {
    matches!(o, ObdAccess::Read | ObdAccess::ReadWrite)
}

/// Derive the capability list from the unit's profile fields only.
///
/// The read methods (`read_methods` plus the richer `access` profile when the
/// unit carries one) decide the read / backup / flash verdicts; the checksum
/// verdict is `supported` only when `opentune_checksum` actually ships an
/// engine for the unit's declared checksum id.
pub fn capabilities(u: &Unit) -> Vec<Capability> {
    let rm = &u.read_methods;
    let access = u.access.as_ref();
    let bench_unknown = access.map(|a| a.bench.possible) == Some(Possible::Unknown);
    let boot_unknown = access.map(|a| a.boot.possible) == Some(Possible::Unknown);
    let mut caps = Vec::with_capacity(6);

    // Read over the OBD socket (a complete original read).
    let (s, d) = match rm.obd {
        ObdAccess::ReadWrite | ObdAccess::Read => (
            Support::Yes,
            "a complete original read over the OBD diagnostic socket".to_string(),
        ),
        ObdAccess::WriteOnly => (
            Support::No,
            "full read needs bench or boot — OBD is write-only here".to_string(),
        ),
        ObdAccess::None => (
            Support::No,
            "no read access over the OBD socket".to_string(),
        ),
        ObdAccess::Unknown => (
            Support::Unknown,
            "OBD read support is not documented for this unit".to_string(),
        ),
    };
    caps.push(Capability {
        icon: icons::CAR,
        label: "Read over OBD",
        support: s,
        detail: d,
    });

    // Read on the bench (housing closed, normal diagnostic bus).
    let (s, d) = if rm.bench {
        (
            Support::Yes,
            "readable on the bench over its diagnostic bus".to_string(),
        )
    } else if bench_unknown {
        (
            Support::Unknown,
            "a bench read is not documented for this unit".to_string(),
        )
    } else {
        (
            Support::No,
            "no bench read is documented for this unit".to_string(),
        )
    };
    caps.push(Capability {
        icon: icons::PLUGS,
        label: "Read on the bench",
        support: s,
        detail: d,
    });

    // Read via a processor boot / service mode (board level).
    let (s, d) = if rm.boot {
        (
            Support::Yes,
            "a usable processor boot / service mode is documented".to_string(),
        )
    } else if boot_unknown {
        (
            Support::Unknown,
            "a boot-mode read is not documented for this unit".to_string(),
        )
    } else {
        (
            Support::No,
            "no usable boot-mode entry is documented".to_string(),
        )
    };
    caps.push(Capability {
        icon: icons::CIRCUITRY,
        label: "Read via boot mode",
        support: s,
        detail: d,
    });

    // Save a stock backup: needs a complete read by some route.
    let (s, d) = if obd_full_read(rm.obd) || rm.bench || rm.boot {
        (
            Support::Yes,
            "a full-read route exists, so a stock backup can be saved".to_string(),
        )
    } else if rm.obd == ObdAccess::Unknown || bench_unknown || boot_unknown {
        (
            Support::Unknown,
            "backup depends on a read route that is not documented".to_string(),
        )
    } else {
        (
            Support::No,
            "no full-read route (OBD write-only, no bench / boot), so no complete backup"
                .to_string(),
        )
    };
    caps.push(Capability {
        icon: icons::FLOPPY_DISK,
        label: "Save a backup",
        support: s,
        detail: d,
    });

    // Checksum correction, honestly gated on an engine actually existing.
    let (s, d) = match &u.checksum {
        None => (
            Support::No,
            "no checksum engine applies to this family".to_string(),
        ),
        Some(id) if opentune_checksum::get(id).is_some() => (
            Support::Yes,
            format!("OpenTune has the '{id}' checksum engine"),
        ),
        Some(id) => (
            Support::No,
            format!("checksum id '{id}' has no engine in this build"),
        ),
    };
    caps.push(Capability {
        icon: icons::SEAL_CHECK,
        label: "Checksum correction",
        support: s,
        detail: d,
    });

    // Flash / write (programming over OBD).
    let (s, d) = match rm.obd {
        ObdAccess::ReadWrite | ObdAccess::WriteOnly => (
            Support::Yes,
            "calibration / firmware can be written over OBD".to_string(),
        ),
        ObdAccess::Read => (
            Support::No,
            "OBD access is read-only — no OBD programming documented".to_string(),
        ),
        ObdAccess::None => (
            Support::No,
            "no write access over the OBD socket".to_string(),
        ),
        ObdAccess::Unknown => (
            Support::Unknown,
            "OBD programming support is not documented".to_string(),
        ),
    };
    caps.push(Capability {
        icon: icons::WRENCH,
        label: "Flash / write",
        support: s,
        detail: d,
    });

    caps
}

fn kind_label(k: Kind) -> &'static str {
    match k {
        Kind::Ecu => "ECU",
        Kind::Tcu => "TCU",
        Kind::Awd => "AWD coupling",
    }
}

fn sec_pill(s: SecurityNeed) -> (&'static str, Tone) {
    match s {
        SecurityNeed::Required => ("required", Tone::Accent),
        SecurityNeed::NotRequired => ("not required", Tone::Ok),
        SecurityNeed::Unknown => ("unknown", Tone::Warn),
    }
}

/// A one-line fitment summary for the picker tooltip ("VW Golf · Audi S3 …").
pub fn fitment_summary(u: &Unit) -> String {
    if u.vehicles.is_empty() {
        return "No fitment listed.".to_string();
    }
    let mut cars: Vec<String> = u
        .vehicles
        .iter()
        .take(6)
        .map(|v| format!("{} {}", v.make, v.model))
        .collect();
    if u.vehicles.len() > 6 {
        cars.push("…".to_string());
    }
    cars.join("\n")
}

/// The compact "what you can do with your car" card for `u`.
pub fn capability_card(ui: &mut Ui, t: &Tokens, u: &Unit) {
    egui::Frame::new()
        .fill(t.surface2)
        .stroke(Stroke::new(1.0, t.border_soft))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::same(12))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 6.0;

            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 7.0;
                ui.label(RichText::new(icons::CAR_PROFILE).size(16.0).color(t.accent));
                ui.add(
                    Label::new(
                        RichText::new(&u.name)
                            .font(font(UI_STRONG, 13.0))
                            .color(t.fg),
                    )
                    .wrap(),
                );
            });
            ui.label(
                RichText::new(format!("{} · {}", u.maker, kind_label(u.kind)))
                    .font(font(MONO_MEDIUM, 10.5))
                    .color(t.fg_faint),
            );

            theme::hline(ui, t.border_soft);
            for c in capabilities(u) {
                cap_row(ui, t, &c);
            }

            theme::hline(ui, t.border_soft);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 7.0;
                ui.label(RichText::new(icons::SHIELD).size(14.0).color(t.accent));
                ui.label(
                    RichText::new("Security access")
                        .font(font(UI_MEDIUM, 12.0))
                        .color(t.fg),
                );
            });
            match u.access.as_ref() {
                Some(a) => {
                    sec_line(ui, t, "read", a.security.diag_read);
                    sec_line(ui, t, "flash", a.security.flash_write);
                }
                None => {
                    ui.label(
                        RichText::new("unknown — this unit has no access profile yet")
                            .font(font(MONO_MEDIUM, 10.5))
                            .color(t.fg_dim),
                    );
                }
            }
        });
}

fn cap_row(ui: &mut Ui, t: &Tokens, c: &Capability) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 7.0;
        ui.label(RichText::new(c.icon).size(14.0).color(t.fg_dim));
        ui.label(
            RichText::new(c.label)
                .font(font(UI_MEDIUM, 12.0))
                .color(t.fg),
        );
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let (lbl, tone) = c.support.pill();
            theme::pill(ui, t, lbl, tone, false);
        });
    });
    ui.add(
        Label::new(
            RichText::new(&c.detail)
                .font(font(MONO_MEDIUM, 10.0))
                .color(t.fg_faint),
        )
        .wrap(),
    );
}

fn sec_line(ui: &mut Ui, t: &Tokens, what: &str, s: SecurityNeed) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        ui.label(
            RichText::new(what.to_uppercase())
                .font(font(UI_STRONG, 10.0))
                .color(t.fg_faint),
        );
        let (lbl, tone) = sec_pill(s);
        theme::pill(ui, t, lbl, tone, false);
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use opentune_data::db::Unit;

    /// Build a `Unit` from a minimal JSON object with the given overrides
    /// merged in, so each test states only the fields it exercises.
    fn unit(extra: serde_json::Value) -> Unit {
        let mut base = serde_json::json!({
            "id": "t", "kind": "ecu", "maker": "Bosch", "family": "F",
            "name": "Test unit", "aliases": [], "cpu": null, "flash_kib": null,
            "eeprom": null, "bus": ["can"], "protocols": [],
            "read_methods": {"obd": "write-only", "bench": false, "boot": false, "notes": ""},
            "checksum": null, "ecudef": null, "vehicles": [], "part_number_examples": [],
            "notes": "", "connectors": [], "bench": null, "pinout_confidence": null,
            "safety_note": null, "sources": []
        });
        let obj = base.as_object_mut().unwrap();
        for (k, v) in extra.as_object().unwrap() {
            obj.insert(k.clone(), v.clone());
        }
        serde_json::from_value(base).unwrap_or_else(|e| panic!("test unit: {e}"))
    }

    fn find<'a>(caps: &'a [Capability], label: &str) -> &'a Capability {
        caps.iter().find(|c| c.label == label).expect("capability")
    }

    #[test]
    fn write_only_obd_can_flash_but_not_read_or_back_up() {
        let u = unit(serde_json::json!({
            "read_methods": {"obd": "write-only", "bench": false, "boot": false, "notes": ""}
        }));
        let caps = capabilities(&u);
        assert_eq!(find(&caps, "Read over OBD").support, Support::No);
        assert_eq!(find(&caps, "Flash / write").support, Support::Yes);
        // No full-read route at all -> no honest backup.
        assert_eq!(find(&caps, "Save a backup").support, Support::No);
    }

    #[test]
    fn bench_read_enables_backup() {
        let u = unit(serde_json::json!({
            "read_methods": {"obd": "write-only", "bench": true, "boot": false, "notes": ""}
        }));
        let caps = capabilities(&u);
        assert_eq!(find(&caps, "Read on the bench").support, Support::Yes);
        assert_eq!(find(&caps, "Save a backup").support, Support::Yes);
    }

    #[test]
    fn full_obd_read_is_supported() {
        let u = unit(serde_json::json!({
            "read_methods": {"obd": "read+write", "bench": false, "boot": false, "notes": ""}
        }));
        let caps = capabilities(&u);
        assert_eq!(find(&caps, "Read over OBD").support, Support::Yes);
        assert_eq!(find(&caps, "Save a backup").support, Support::Yes);
        assert_eq!(find(&caps, "Flash / write").support, Support::Yes);
    }

    #[test]
    fn unknown_obd_stays_unknown_not_supported() {
        let u = unit(serde_json::json!({
            "read_methods": {"obd": "unknown", "bench": false, "boot": false, "notes": ""}
        }));
        let caps = capabilities(&u);
        assert_eq!(find(&caps, "Read over OBD").support, Support::Unknown);
        assert_eq!(find(&caps, "Flash / write").support, Support::Unknown);
        assert_eq!(find(&caps, "Save a backup").support, Support::Unknown);
    }

    #[test]
    fn checksum_supported_only_when_engine_exists() {
        // None -> not supported.
        let u = unit(serde_json::json!({"checksum": null}));
        assert_eq!(
            find(&capabilities(&u), "Checksum correction").support,
            Support::No
        );
        // A real engine id (opentune_checksum ships "edc17") -> supported.
        let u = unit(serde_json::json!({"checksum": "edc17"}));
        assert_eq!(
            find(&capabilities(&u), "Checksum correction").support,
            Support::Yes
        );
        // An id with no engine in this build -> not supported, not "unknown".
        let u = unit(serde_json::json!({"checksum": "no-such-engine"}));
        assert_eq!(
            find(&capabilities(&u), "Checksum correction").support,
            Support::No
        );
    }
}
