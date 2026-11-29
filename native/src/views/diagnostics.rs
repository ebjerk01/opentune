//! Diagnostics (Help group, Public tier): the in-app diagnostics-report
//! upload, and (added alongside) the local diagnostics-log viewer.
//!
//! This module mirrors the Tauri reference (`desktop/src-tauri/src/diagupload/`
//! and `ui/src/diagup.js`) with native's in-process model: there is no IPC
//! and no built-in HTTP endpoint. The transport is the build's
//! [`DiagnosticsSink`](crate::host::DiagnosticsSink); the payload and its
//! redaction are built by the shared [`report`] core logic (the same
//! `assemble` / `prepare` the Bench Debug panel uses), so nothing about the
//! payload or the redaction is duplicated here — this view only drives it.
//!
//! Every send needs consent: opt in, add a note, preview the EXACT redacted
//! payload (which includes a tail of the local diagnostics log), then Send.
//! The public build has no sink, so nothing is ever sent from it.

use super::debug::report;
use crate::host::{Host, JobHandle, NativeView, Tier, ViewGroup};
use crate::icons;
use crate::theme::{self, font, Tokens, Tone, DISPLAY_MEDIUM, MONO_MEDIUM};
use eframe::egui::{self, Margin, RichText, Ui};
use opentune_diag::diaglog::{self, Level, Record};

/// Registration tier: Public (the log is local, and the upload is inert
/// without a configured sink), so the view is in every build.
pub const TIER: Tier = Tier::Public;

pub fn create() -> Box<dyn NativeView> {
    Box::new(DiagnosticsView::default())
}

/// Records read into the viewer (the newest are kept).
const VIEW_RECORDS: usize = 500;

/// What an uploaded report contains, shown before the first send.
const WHAT_IS_SENT: &str = "Only this machine's diagnostics log (errors, crashes, failed commands, \
    startup steps) and a short summary \u{2014} app version, build channel and OS \u{2014} plus your \
    note. Before anything is shown or sent, file paths, user and host names, IP and MAC addresses, \
    e-mail addresses, VINs, part and serial numbers and SecurityAccess seeds and keys are replaced \
    by markers, and long hex payloads are cut. Never sent: flash images, datalogs, definitions, CAN \
    captures or any other file you opened.";

struct HistItem {
    time: String,
    bytes: usize,
    status: String,
}

pub struct DiagnosticsView {
    // -- log viewer (M3)
    level: Level,
    records: Vec<Record>,
    info: String,
    loaded: bool,
    log_msg: Option<(Tone, String)>,
    // -- report upload (M2)
    note: String,
    /// "Allow sending diagnostics" (off by default, this session only): the
    /// extra opt-in on top of the per-send preview + click.
    allow_send: bool,
    /// The redacted report on screen, waiting for Send / Cancel.
    pending: Option<report::Pending>,
    /// Bytes of the pending / just-sent payload (for the history row).
    pending_bytes: usize,
    /// The report the user just clicked Send on (submitted next frame).
    send_now: Option<report::Pending>,
    upload_job: Option<JobHandle<String>>,
    upload_out: Option<Result<String, String>>,
    history: Vec<HistItem>,
}

impl Default for DiagnosticsView {
    fn default() -> Self {
        Self {
            level: Level::Debug,
            records: Vec::new(),
            info: String::new(),
            loaded: false,
            log_msg: None,
            note: String::new(),
            allow_send: false,
            pending: None,
            pending_bytes: 0,
            send_now: None,
            upload_job: None,
            upload_out: None,
            history: Vec::new(),
        }
    }
}

impl NativeView for DiagnosticsView {
    fn id(&self) -> &str {
        "diagnostics"
    }
    fn label(&self) -> &str {
        "Diagnostics"
    }
    fn icon(&self) -> &str {
        icons::FIRST_AID
    }
    fn group(&self) -> ViewGroup {
        ViewGroup::Help
    }
    fn tier(&self) -> Tier {
        TIER
    }
    fn ui(&mut self, ui: &mut egui::Ui, host: &mut Host<'_>) {
        let t = *host.tokens();
        if !self.loaded {
            self.refresh_log();
        }
        self.poll(host);
        theme::panel(
            ui,
            &t,
            "Diagnostics",
            |_ui| {},
            |ui| {
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        egui::Frame::new()
                            .inner_margin(Margin::same(14))
                            .show(ui, |ui| {
                                crate::shell::topbar::help::strip(ui, &t, "diagnostics");
                                ui.add_space(theme::GAP);
                                self.log_card(ui, &t);
                                self.upload_card(ui, &t, host);
                            });
                    });
            },
        );
        self.upload_modal(ui.ctx(), &t);
    }
}

// ---------------------------------------------------------------------------
// Pure helpers (unit-tested)
// ---------------------------------------------------------------------------

/// A byte count as `512 B` / `2.0 KiB` / `3.00 MiB`.
fn fmt_bytes(n: u64) -> String {
    if n < 1024 {
        format!("{n} B")
    } else if n < 1024 * 1024 {
        format!("{:.1} KiB", n as f64 / 1024.0)
    } else {
        format!("{:.2} MiB", n as f64 / (1024.0 * 1024.0))
    }
}

/// The one-line log summary: size, file count and where it lives, or why it
/// is off for this session.
fn info_line(state: &str, bytes: u64, files: usize, path: Option<&str>) -> String {
    if state != "on" {
        return "The diagnostics log is off for this session (see the Debug session log for why)."
            .into();
    }
    format!(
        "{} in {} file{} \u{2014} {}",
        fmt_bytes(bytes),
        files,
        if files == 1 { "" } else { "s" },
        path.unwrap_or(""),
    )
}

fn level_label(l: Level) -> &'static str {
    match l {
        Level::Debug => "all",
        Level::Info => "info and up",
        Level::Warn => "warnings and errors",
        Level::Error => "errors only",
    }
}

// ---------------------------------------------------------------------------
// Small shared UI helpers (match the Debug view's conventions)
// ---------------------------------------------------------------------------

fn card(ui: &mut Ui, t: &Tokens, icon: &str, title: &str, add: impl FnOnce(&mut Ui)) {
    egui::Frame::new()
        .fill(t.surface)
        .stroke(egui::Stroke::new(1.0, t.border))
        .corner_radius(egui::CornerRadius::same(theme::RADIUS_SM))
        .inner_margin(Margin::same(14))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(
                RichText::new(format!("{icon}  {title}"))
                    .font(font(DISPLAY_MEDIUM, 14.0))
                    .color(t.fg),
            );
            ui.add_space(6.0);
            add(ui);
        });
    ui.add_space(theme::GAP);
}

fn muted(ui: &mut Ui, t: &Tokens, s: &str) {
    ui.add(egui::Label::new(RichText::new(s).size(12.0).color(t.fg_faint)).wrap());
}

fn mono_line(ui: &mut Ui, s: &str, color: egui::Color32) {
    ui.add(egui::Label::new(RichText::new(s).font(font(MONO_MEDIUM, 12.0)).color(color)).wrap());
}

impl DiagnosticsView {
    // -- log viewer (M3) --------------------------------------------------

    fn refresh_log(&mut self) {
        self.records = match diaglog::log_dir() {
            Some(dir) => diaglog::read_tail(&dir, VIEW_RECORDS, self.level),
            None => Vec::new(),
        };
        self.info = self.compute_info();
        self.loaded = true;
    }

    fn compute_info(&self) -> String {
        let state = diaglog::global().state_name();
        match diaglog::log_dir() {
            Some(dir) => {
                let files = diaglog::log_files(&dir);
                let bytes: u64 = files
                    .iter()
                    .filter_map(|p| std::fs::metadata(p).ok())
                    .map(|m| m.len())
                    .sum();
                info_line(state, bytes, files.len(), Some(&dir.display().to_string()))
            }
            None => info_line(state, 0, 0, None),
        }
    }

    fn open_folder(&mut self) {
        match diaglog::log_dir() {
            Some(dir) => {
                self.log_msg = Some(match super::vault::reveal(&dir) {
                    Ok(()) => (Tone::Ok, format!("Opened {}", dir.display())),
                    Err(e) => (Tone::Crit, format!("Cannot open the folder: {e}")),
                });
            }
            None => {
                self.log_msg = Some((
                    Tone::Muted,
                    "The diagnostics log is off for this session.".into(),
                ));
            }
        }
    }

    fn log_card(&mut self, ui: &mut Ui, t: &Tokens) {
        card(ui, t, icons::LIST_DASHES, "Diagnostics log", |ui| {
            muted(
                ui,
                t,
                "Errors, crashes, failed commands and startup steps, kept in a local file on this \
                 machine. SecurityAccess seeds and keys are masked and long hex payloads cut \
                 before they are written; file contents are never recorded. It leaves the machine \
                 only through the Diagnostics report below, redacted and after a preview.",
            );
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("Level").color(t.fg_dim));
                let mut lvl = self.level;
                egui::ComboBox::from_id_salt("diag-log-level")
                    .selected_text(level_label(lvl))
                    .show_ui(ui, |ui| {
                        for l in [Level::Debug, Level::Info, Level::Warn, Level::Error] {
                            ui.selectable_value(&mut lvl, l, level_label(l));
                        }
                    });
                if lvl != self.level {
                    self.level = lvl;
                    self.refresh_log();
                }
                if theme::button(ui, t, Some(icons::ARROWS_CLOCKWISE), "Refresh").clicked() {
                    self.refresh_log();
                }
                if theme::button(ui, t, Some(icons::FOLDER_OPEN), "Open folder").clicked() {
                    self.open_folder();
                }
                if theme::button(ui, t, Some(icons::COPY), "Copy").clicked() {
                    let text = self
                        .records
                        .iter()
                        .map(report::fmt_record)
                        .collect::<Vec<_>>()
                        .join("\n");
                    ui.ctx().copy_text(text);
                    self.log_msg = Some((
                        Tone::Ok,
                        format!(
                            "Copied {} record(s). Review them before sharing.",
                            self.records.len()
                        ),
                    ));
                }
                if theme::button(ui, t, Some(icons::TRASH), "Clear").clicked() {
                    self.log_msg = Some(match diaglog::global().clear() {
                        Ok(()) => (Tone::Ok, "Cleared. This session's header is kept.".into()),
                        Err(e) => (Tone::Crit, format!("Clear failed: {e}")),
                    });
                    self.refresh_log();
                }
            });
            ui.add(
                egui::Label::new(
                    RichText::new(&self.info)
                        .font(font(MONO_MEDIUM, 11.5))
                        .color(t.fg_dim),
                )
                .wrap(),
            );
            if let Some((tone, m)) = &self.log_msg {
                let c = match tone {
                    Tone::Crit => t.crit,
                    Tone::Ok => t.ok,
                    _ => t.fg_dim,
                };
                ui.label(RichText::new(m).size(12.0).color(c));
            }
            ui.add_space(4.0);
            egui::Frame::new()
                .fill(t.surface2)
                .corner_radius(egui::CornerRadius::same(6))
                .inner_margin(Margin::same(8))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    egui::ScrollArea::vertical()
                        .id_salt("diag-log-tail")
                        .max_height(280.0)
                        .stick_to_bottom(true)
                        .show(ui, |ui| {
                            if self.records.is_empty() {
                                muted(ui, t, "(no records at this level)");
                            }
                            for r in &self.records {
                                let c = match r.level {
                                    Level::Error => t.crit,
                                    Level::Warn => t.warn,
                                    _ => t.fg_dim,
                                };
                                mono_line(ui, &report::fmt_record(r), c);
                            }
                        });
                });
        });
    }

    // -- report upload (M2) -----------------------------------------------

    fn poll(&mut self, host: &mut Host<'_>) {
        if let Some(p) = self.send_now.take() {
            self.upload_out = None;
            self.upload_job = Some(host.spawn_job("diagnostics upload", move |_| p.send()));
        }
        if let Some(r) = self.upload_job.as_mut().and_then(JobHandle::take) {
            self.upload_job = None;
            let status = match &r {
                Ok(id) => format!("sent: {id}"),
                Err(e) => format!("not sent: {e}"),
            };
            let time = diaglog::ts_from(std::time::SystemTime::now()).replacen('T', " ", 1);
            let time = time.strip_suffix('Z').map(str::to_string).unwrap_or(time);
            self.history.insert(
                0,
                HistItem {
                    time,
                    bytes: self.pending_bytes,
                    status,
                },
            );
            self.upload_out = Some(r);
        }
    }

    fn upload_card(&mut self, ui: &mut Ui, t: &Tokens, host: &mut Host<'_>) {
        card(ui, t, icons::CLOUD_ARROW_UP, "Diagnostics report", |ui| {
            let Some(sink) = host.diagnostics() else {
                muted(
                    ui,
                    t,
                    "This build has no upload target: nothing is ever sent. Use the log viewer to \
                     copy the records and share them yourself.",
                );
                return;
            };
            muted(
                ui,
                t,
                &format!(
                    "This build can send a report to {}. You see the redacted report and the \
                     destination first, every time; nothing is sent without your click.",
                    sink.destination()
                ),
            );
            ui.collapsing("What is sent", |ui| muted(ui, t, WHAT_IS_SENT));
            ui.add_space(4.0);
            ui.checkbox(&mut self.allow_send, "Allow sending diagnostics");
            ui.add(
                egui::TextEdit::multiline(&mut self.note)
                    .hint_text("What happened? (optional)")
                    .desired_rows(2)
                    .desired_width(f32::INFINITY),
            );
            let busy = self.upload_job.is_some() || self.send_now.is_some();
            ui.horizontal(|ui| {
                let can_preview = self.allow_send && !busy && self.pending.is_none();
                let preview = ui
                    .add_enabled_ui(can_preview, |ui| {
                        theme::button(
                            ui,
                            t,
                            Some(icons::MAGNIFYING_GLASS),
                            "Preview report\u{2026}",
                        )
                    })
                    .inner;
                if preview.clicked() {
                    let raw = report::assemble(
                        host.channel(),
                        &host.link(),
                        &self.note,
                        &[],
                        &report::log_tail_lines(report::PAYLOAD_LOG_RECORDS),
                    );
                    let p = report::prepare(sink, &raw, &report::redact_context());
                    self.pending_bytes = p.report.len();
                    self.pending = Some(p);
                }
                if busy {
                    ui.spinner();
                }
            });
            if !self.allow_send {
                muted(
                    ui,
                    t,
                    "Turn on \u{201c}Allow sending diagnostics\u{201d} to preview a report.",
                );
            }
            match &self.upload_out {
                Some(Ok(id)) => {
                    ui.label(RichText::new(format!("Sent: {id}")).color(t.ok));
                }
                Some(Err(e)) => {
                    ui.label(RichText::new(format!("Not sent: {e}")).color(t.crit));
                }
                None => {}
            }
            self.history_table(ui, t);
        });
    }

    fn history_table(&self, ui: &mut Ui, t: &Tokens) {
        if self.history.is_empty() {
            return;
        }
        ui.add_space(6.0);
        ui.label(
            RichText::new("Sent this session")
                .color(t.fg_dim)
                .size(12.0),
        );
        egui::Grid::new("diag-upload-history")
            .num_columns(3)
            .spacing([14.0, 4.0])
            .striped(true)
            .show(ui, |ui| {
                for h in &self.history {
                    ui.label(
                        RichText::new(&h.time)
                            .font(font(MONO_MEDIUM, 11.5))
                            .color(t.fg_dim),
                    );
                    ui.label(RichText::new(fmt_bytes(h.bytes as u64)).color(t.fg_dim));
                    let c = if h.status.starts_with("sent") {
                        t.ok
                    } else {
                        t.crit
                    };
                    ui.label(RichText::new(&h.status).color(c));
                    ui.end_row();
                }
            });
    }

    fn upload_modal(&mut self, ctx: &egui::Context, t: &Tokens) {
        let Some(p) = &self.pending else {
            return;
        };
        let (mut send, mut cancel) = (false, false);
        let r = egui::Modal::new(egui::Id::unique("diagnostics-upload-consent"))
            .frame(theme::panel_frame(t).inner_margin(Margin::same(18)))
            .show(ctx, |ui| {
                ui.set_width(560.0);
                ui.label(
                    RichText::new("Send this diagnostics report?")
                        .font(font(DISPLAY_MEDIUM, 16.0))
                        .color(t.fg),
                );
                ui.add_space(6.0);
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new("Destination").color(t.fg_dim));
                    ui.label(
                        RichText::new(&p.destination)
                            .font(font(MONO_MEDIUM, 12.5))
                            .color(t.fg),
                    );
                });
                muted(
                    ui,
                    t,
                    "Below is exactly what is sent, after redaction (paths, user and host names, \
                     addresses, VINs, part numbers, seeds and keys).",
                );
                ui.add_space(4.0);
                egui::Frame::new()
                    .fill(t.surface2)
                    .inner_margin(Margin::same(8))
                    .show(ui, |ui| {
                        egui::ScrollArea::vertical()
                            .max_height(320.0)
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                mono_line(ui, &p.report, t.fg);
                            });
                    });
                ui.add_space(12.0);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if theme::primary_button(ui, t, Some(icons::PAPER_PLANE_RIGHT), "Send")
                        .clicked()
                    {
                        send = true;
                    }
                    if theme::button(ui, t, None, "Cancel").clicked() {
                        cancel = true;
                    }
                });
            });
        if send {
            // Submitted at the start of the next frame (it needs the host).
            self.send_now = self.pending.take();
            ctx.request_repaint();
        } else if cancel || r.should_close() {
            self.pending = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bytes_render_in_the_right_unit() {
        assert_eq!(fmt_bytes(512), "512 B");
        assert_eq!(fmt_bytes(2048), "2.0 KiB");
        assert_eq!(fmt_bytes(3 * 1024 * 1024), "3.00 MiB");
    }

    #[test]
    fn info_line_on_and_off() {
        assert!(info_line("off", 0, 0, None).contains("off for this session"));
        assert!(info_line("pending", 0, 0, None).contains("off for this session"));
        let l = info_line("on", 2048, 2, Some("/x/logs"));
        assert!(l.contains("2.0 KiB"), "{l}");
        assert!(l.contains("2 files"), "{l}");
        assert!(l.contains("/x/logs"), "{l}");
        assert!(
            info_line("on", 1, 1, Some("/x")).contains("1 file "),
            "singular"
        );
    }

    #[test]
    fn level_labels_cover_every_level() {
        for l in [Level::Debug, Level::Info, Level::Warn, Level::Error] {
            assert!(!level_label(l).is_empty());
        }
    }
}
