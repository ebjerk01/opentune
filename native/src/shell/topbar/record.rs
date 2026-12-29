//! Session recordings in the top bar: the record switch with its indicator,
//! and opening a recording as the `replay` cable.

use super::{menu_heading, TopBar};
use crate::icons;
use crate::settings::{AdapterSettings, Settings};
use crate::theme::{self, Tokens, Tone, RADIUS_SM};
use eframe::egui::{self, CornerRadius, RichText, Stroke, Ui, Vec2};
use opentune_core::REPLAY_DRIVER;
use opentune_hub::recording::{self, Status, Timing};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Does this Port field name a recording file?
pub(super) fn is_recording(port: &str) -> bool {
    Path::new(port.trim())
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case(recording::EXTENSION))
}

/// Why `driver` cannot be recorded, if so.
fn no_recording(driver: &str) -> Option<&'static str> {
    match driver {
        REPLAY_DRIVER => Some("This is a recording already"),
        "mock" => Some("The file driver has no car to record"),
        _ => None,
    }
}

/// `<dir>/car-<UTC time>.otrec`
fn new_file(dir: &Path, unix_ms: u64) -> PathBuf {
    let stamp = crate::views::livelog::utc_stamp(unix_ms);
    dir.join(format!("car-{stamp}.{}", recording::EXTENSION))
}

fn summary(s: &Status) -> String {
    let mut t = format!(
        "{} requests, {} CAN frames, {} kB",
        s.exchanges,
        s.frames,
        s.bytes.div_ceil(1000)
    );
    if s.dropped > 0 {
        t.push_str(&format!(
            "\n{} records are missing: the disk was too slow",
            s.dropped
        ));
    }
    t
}

/// Where this app keeps its recordings.
fn recordings_dir(app_id: &str) -> Option<PathBuf> {
    eframe::storage_dir(app_id).map(|d| d.join("recordings"))
}

/// Make `path` the connected cable.
fn select(a: &mut AdapterSettings, path: &Path) {
    a.driver = REPLAY_DRIVER.into();
    a.port = path.display().to_string();
}

impl TopBar {
    /// Say what a replayed recording could not answer: a view may show it as a
    /// module that is not there.
    pub(super) fn report_missing(&mut self) {
        let missing = recording::take_not_recorded();
        let Some(first) = missing.first() else { return };
        let more = match missing.len() - 1 {
            0 => String::new(),
            n => format!("\n(and {n} more)"),
        };
        self.notify(&format!("Not in this recording: {first}{more}"), Tone::Warn);
    }

    /// The record switch: a red "Recording" button while one runs.
    pub(super) fn record_button(&mut self, ui: &mut Ui, t: &Tokens, driver: &str) {
        let status = recording::status();
        if let Some(e) = status.as_ref().and_then(|s| s.error.clone()) {
            recording::stop();
            self.notify(&e, Tone::Crit);
            return;
        }
        let Some(s) = status else {
            let why_not = no_recording(driver);
            let r = ui
                .add_enabled_ui(why_not.is_none(), |ui| {
                    theme::icon_button(
                        ui,
                        t,
                        icons::RECORD,
                        "Record what is read from the car, to play it back later",
                    )
                })
                .inner
                .on_disabled_hover_text(why_not.unwrap_or_default());
            if r.clicked() {
                self.start_recording();
            }
            return;
        };
        // Errors and counts come from another thread.
        ui.ctx().request_repaint_after(Duration::from_secs(1));
        let text = RichText::new(format!("{} Recording", icons::STOP)).color(t.crit);
        let r = ui
            .add(
                egui::Button::new(text)
                    .min_size(Vec2::new(0.0, 34.0))
                    .fill(t.crit_soft)
                    .stroke(Stroke::new(1.0, t.crit))
                    .corner_radius(CornerRadius::same(RADIUS_SM)),
            )
            .on_hover_text(format!(
                "Stop recording\n{}\n{}\n{}",
                s.path.display(),
                summary(&s),
                recording::PRIVACY_NOTE
            ));
        if r.clicked() {
            if let Some(s) = recording::stop() {
                self.notify(
                    &format!("Saved {}\n{}", s.path.display(), summary(&s)),
                    Tone::Ok,
                );
            }
        }
    }

    fn start_recording(&mut self) {
        let Some(dir) = recordings_dir(&self.app_id) else {
            self.notify("This system has no folder for the app's files", Tone::Crit);
            return;
        };
        let now = opentune_core::monitor::unix_us(std::time::SystemTime::now()) / 1000;
        let path = new_file(&dir, now);
        let app = concat!("OpenTune native ", env!("CARGO_PKG_VERSION"));
        match recording::start(&path, app) {
            Ok(()) => self.notify(
                &format!(
                    "Recording to {}\n{}",
                    path.display(),
                    recording::PRIVACY_NOTE
                ),
                Tone::Warn,
            ),
            Err(e) => self.notify(&e, Tone::Crit),
        }
    }

    /// The "Session recordings" part of the cable menu.
    pub(super) fn recordings_menu(&mut self, ui: &mut Ui, t: &Tokens, settings: &mut Settings) {
        menu_heading(ui, t, "Session recordings");
        let current = settings.adapter.driver == REPLAY_DRIVER;
        if ui
            .selectable_label(current, "Open a recording…")
            .on_hover_text("Use a recorded car session as the cable. Read-only.")
            .clicked()
        {
            self.open_recording(settings);
            ui.close();
        }
        if current {
            let tip = "Answer as slowly as the car did, timeouts included. Off: answer at once.";
            if ui
                .checkbox(&mut self.recorded_timing, "At the car's own speed")
                .on_hover_text(tip)
                .changed()
            {
                self.apply_timing();
            }
        }
        let dir = recordings_dir(&self.app_id).filter(|d| d.is_dir());
        if let Some(dir) = dir {
            if ui.selectable_label(false, "Show the folder").clicked() {
                if let Err(e) = crate::views::vault::reveal(&dir) {
                    self.notify(
                        &format!("Could not open {}: {e}", dir.display()),
                        Tone::Crit,
                    );
                }
                ui.close();
            }
        }
    }

    pub(super) fn apply_timing(&self) {
        recording::set_default_timing(if self.recorded_timing {
            Timing::Recorded
        } else {
            Timing::Fast
        });
    }

    fn open_recording(&mut self, settings: &mut Settings) {
        let mut d = rfd::FileDialog::new()
            .set_title("Open a session recording")
            .add_filter("Session recording", &[recording::EXTENSION]);
        if let Some(dir) = recordings_dir(&self.app_id).filter(|d| d.is_dir()) {
            d = d.set_directory(dir);
        }
        let Some(path) = d.pick_file() else { return };
        if recording::status().is_some_and(|s| s.path == path) {
            self.notify("Stop recording before you open this file", Tone::Warn);
            return;
        }
        match recording::Recording::load(&path) {
            Ok(rec) => {
                let info = recording::Info::of(&rec);
                recording::rewind(&path);
                select(&mut settings.adapter, &path);
                self.notify(
                    &format!(
                        "Recording of {} module(s) chosen: press Connect",
                        info.modules.len()
                    ),
                    Tone::Ok,
                );
            }
            Err(e) => self.notify(&e, Tone::Crit),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recordings_are_recognised_and_named() {
        assert!(is_recording(" /home/me/car.otrec ") && is_recording(r"C:\rec\car.OTREC"));
        assert!(!is_recording("COM3") && !is_recording("otrec"));
        let p = new_file(Path::new("r"), 1_797_508_800_000);
        assert_eq!(p, Path::new("r").join("car-20261217-120000.otrec"));
        assert!(no_recording("replay").is_some() && no_recording("elm327obd").is_none());
    }
}
